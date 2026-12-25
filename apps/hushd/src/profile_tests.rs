use crate::profile::{doh_url, mobileconfig};
use crate::store::devices::Device;

fn device(id: i64, token: &str) -> Device {
    Device {
        id,
        name: "Phone".to_string(),
        token: token.to_string(),
        origin: "https://dns.example.com".to_string(),
    }
}

fn compact(profile: &str) -> String {
    let parts: Vec<&str> = profile.split('<').map(str::trim_end).collect();
    parts.join("<")
}

fn profile() -> String {
    compact(&mobileconfig(&device(1, "secret")))
}

fn entry(key: &str, value: &str) -> String {
    format!("<key>{key}</key><string>{value}</string>")
}

fn values<'a>(profile: &'a str, key: &str) -> Vec<&'a str> {
    let opening = format!("<key>{key}</key><string>");
    profile
        .split(&opening)
        .skip(1)
        .map(|rest| rest.split('<').next().unwrap())
        .collect()
}

#[test]
fn the_doh_url_is_the_origin_and_the_token_path() {
    assert_eq!(
        doh_url(&device(1, "secret")),
        "https://dns.example.com/dns-query/secret"
    );
}

#[test]
fn the_profile_is_an_xml_property_list() {
    let profile = mobileconfig(&device(1, "secret"));
    assert!(profile.starts_with("<?xml version=\"1.0\""));
    assert!(profile.contains("<plist version=\"1.0\">"));
    assert!(profile.trim_end().ends_with("</plist>"));
}

#[test]
fn the_payload_sets_dns_over_https_to_the_device_url() {
    let profile = profile();
    let url = "https://dns.example.com/dns-query/secret";
    assert_eq!(values(&profile, "DNSProtocol"), ["HTTPS"]);
    assert_eq!(values(&profile, "ServerURL"), [url]);
    assert!(profile.contains("<key>DNSSettings</key><dict>"));
}

#[test]
fn there_is_one_managed_dns_payload() {
    let profile = profile();
    let mut types = values(&profile, "PayloadType");
    types.sort();
    assert_eq!(types, ["Configuration", "com.apple.dnsSettings.managed"]);
    assert!(profile.contains("<key>PayloadContent</key><array><dict>"));
}

#[test]
fn the_profile_applies_to_the_whole_system() {
    assert!(profile().contains(&entry("PayloadScope", "System")));
}

#[test]
fn every_payload_has_version_one() {
    let profile = profile();
    let version = "<key>PayloadVersion</key><integer>1</integer>";
    assert_eq!(profile.matches(version).count(), 2);
}

#[test]
fn failover_is_not_allowed() {
    assert!(!profile().contains("AllowFailover"));
}

#[test]
fn payload_identifiers_are_stable_per_device() {
    let (first, again) = (profile(), profile());
    let identifiers = values(&first, "PayloadIdentifier");
    assert_eq!(identifiers.len(), 2);
    assert_ne!(identifiers[0], identifiers[1]);
    assert_eq!(identifiers, values(&again, "PayloadIdentifier"));
}

#[test]
fn payload_identifiers_differ_between_devices() {
    let (first, second) = (profile(), compact(&mobileconfig(&device(2, "other"))));
    let others = values(&second, "PayloadIdentifier");
    for identifier in values(&first, "PayloadIdentifier") {
        assert!(!others.contains(&identifier), "{identifier}");
    }
}

#[test]
fn payload_identifiers_differ_between_servers() {
    let elsewhere = Device {
        origin: "https://dns.example.org".to_string(),
        ..device(1, "token")
    };
    let second = compact(&mobileconfig(&elsewhere));
    let others = values(&second, "PayloadIdentifier");
    for identifier in values(&profile(), "PayloadIdentifier") {
        assert!(!others.contains(&identifier), "{identifier}");
    }
}

#[test]
fn payload_uuids_are_random() {
    let (first, again) = (profile(), profile());
    let mut uuids = values(&first, "PayloadUUID");
    uuids.extend(values(&again, "PayloadUUID"));
    assert_eq!(uuids.len(), 4);
    for uuid in &uuids {
        let groups: Vec<usize> = uuid.split('-').map(str::len).collect();
        assert_eq!(groups, [8, 4, 4, 4, 12], "{uuid}");
        assert!(
            uuid.bytes()
                .all(|byte| byte == b'-' || byte.is_ascii_hexdigit())
        );
    }
    uuids.sort();
    uuids.dedup();
    assert_eq!(uuids.len(), 4);
}

#[test]
fn every_value_is_xml_escaped() {
    let mut odd = device(1, "a<b>&c");
    odd.name = "</string><evil>&".to_string();
    odd.origin = "https://dns.example.com:443/?x&y".to_string();
    let profile = mobileconfig(&odd);
    assert!(!profile.contains("<evil>"));
    assert!(!profile.contains("a<b>"));
    assert!(!profile.contains("x&y"));
    assert!(profile.contains("x&amp;y"));
    assert!(profile.contains("a&lt;b&gt;&amp;c"));
}

#[cfg(target_os = "macos")]
#[test]
fn the_profile_passes_plutil_lint() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut plutil = Command::new("plutil")
        .args(["-lint", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let profile = mobileconfig(&device(1, "secret"));
    let mut input = plutil.stdin.take().unwrap();
    input.write_all(profile.as_bytes()).unwrap();
    drop(input);
    assert!(plutil.wait().unwrap().success());
}
