use super::private::is_private;
use std::net::IpAddr;

fn assert_sources(private: bool, sources: &[&str]) {
    for source in sources {
        let address: IpAddr = source.parse().unwrap();
        assert_eq!(is_private(address), private, "{source}");
    }
}

#[test]
fn loopback_is_private() {
    assert_sources(true, &["127.0.0.1", "127.255.255.254", "::1"]);
}

#[test]
fn rfc_1918_ranges_are_private() {
    assert_sources(true, &["10.0.0.1", "10.255.255.255", "192.168.0.1"]);
    assert_sources(true, &["172.16.0.1", "172.31.255.255"]);
    assert_sources(false, &["11.0.0.1", "172.15.255.255", "172.32.0.1"]);
    assert_sources(false, &["192.167.255.255", "192.169.0.1"]);
}

#[test]
fn link_local_is_private() {
    assert_sources(true, &["169.254.0.1", "fe80::1", "febf::1"]);
    assert_sources(false, &["169.253.0.1", "fec0::1"]);
}

#[test]
fn unique_local_ipv6_is_private() {
    assert_sources(true, &["fc00::1", "fdff::1"]);
    assert_sources(false, &["fbff::1", "fe00::1"]);
}

#[test]
fn the_shared_range_used_by_tailscale_is_private() {
    assert_sources(true, &["100.64.0.1", "100.127.255.255"]);
    assert_sources(false, &["100.63.255.255", "100.128.0.1"]);
}

#[test]
fn an_ipv4_mapped_address_is_judged_as_ipv4() {
    assert_sources(
        true,
        &[
            "::ffff:192.168.1.1",
            "::ffff:127.0.0.1",
            "::ffff:100.64.0.1",
        ],
    );
    assert_sources(false, &["::ffff:8.8.8.8", "::ffff:172.32.0.1"]);
}

#[test]
fn public_addresses_are_not_private() {
    assert_sources(
        false,
        &["1.1.1.1", "203.0.113.5", "2001:db8::1", "2606:4700::1111"],
    );
}
