use super::address::{Address, Kind};

fn parsed(typed: &str) -> Address {
    Address::parse(typed).unwrap_or_else(|| panic!("{typed:?} is refused"))
}

#[test]
fn accepted_input_gets_its_kind() {
    let longest = format!("{}com", "abcdefg.".repeat(31));
    let accepted = [
        ("https://1.1.1.1/dns-query", Kind::Doh),
        ("https://dns.quad9.net/dns-query", Kind::Doh),
        ("https://dns.example.com:8443/q", Kind::Doh),
        ("https://[2606:4700:4700::1111]/dns-query", Kind::Doh),
        ("https://dns.example.com/", Kind::Doh),
        ("HTTPS://DNS.EXAMPLE.COM/dns-query", Kind::Doh),
        ("tls://1.1.1.1", Kind::Dot),
        ("tls://1.1.1.1:8853", Kind::Dot),
        ("tls://[2001:db8::1]", Kind::Dot),
        ("tls://dns.quad9.net", Kind::Dot),
        ("dns.quad9.net", Kind::Dot),
        ("dns.quad9.net:8853", Kind::Dot),
        ("a.bc", Kind::Dot),
        ("xn--fiqs8s.xn--fiqs8s", Kind::Dot),
        (longest.as_str(), Kind::Dot),
        ("192.168.1.1", Kind::Plain),
        ("192.168.1.1:5353", Kind::Plain),
        ("192.168.1.1:65535", Kind::Plain),
        ("::1", Kind::Plain),
        ("[::1]", Kind::Plain),
        ("[2001:db8::1]:5353", Kind::Plain),
        ("  9.9.9.9\t", Kind::Plain),
    ];
    for (typed, kind) in accepted {
        assert_eq!(parsed(typed).kind(), kind, "{typed:?}");
    }
}

#[test]
fn other_input_is_refused() {
    let too_long = format!("{}comm", "abcdefg.".repeat(32));
    let refused = [
        "",
        "   ",
        "localhost",
        "nas",
        "a.b",
        "abc",
        "1.1.1",
        "1.1.1.256",
        "dns.example.123",
        "dns.example.com.",
        "-dns.example.com",
        "dns-.example.com",
        "dns..example.com",
        "dns_1.example.com",
        "dns example.com",
        "例子.台灣",
        "dns.example.com/dns-query",
        "http://1.1.1.1/dns-query",
        "udp://1.1.1.1",
        "https://",
        "https://1.1.1.1",
        "https://dns.example.com",
        "https:///dns-query",
        "https://nas/dns-query",
        "https://user@dns.example.com/dns-query",
        "https://dns.example.com:0/dns-query",
        "https://dns.example.com:65536/dns-query",
        "tls://",
        "tls://nas",
        "tls://dns.example.com/",
        "1.1.1.1:0",
        "1.1.1.1:65536",
        "1.1.1.1:123456",
        "1.1.1.1:dns",
        "1.1.1.1:",
        "[::1]:0",
        too_long.as_str(),
    ];
    for typed in refused {
        assert_eq!(Address::parse(typed), None, "{typed:?}");
    }
}

#[test]
fn parsed_parts_are_kept() {
    assert_eq!(
        parsed("https://DNS.Example.com:8443/Some/Path"),
        Address::Doh {
            host: "dns.example.com".to_string(),
            port: 8443,
            path: "/Some/Path".to_string(),
        }
    );
    assert_eq!(
        parsed("Dns.Example.com"),
        Address::Dot {
            host: "dns.example.com".to_string(),
            port: 853,
        }
    );
    assert_eq!(
        parsed("192.168.1.1"),
        Address::Plain("192.168.1.1:53".parse().unwrap())
    );
    assert_eq!(
        parsed("[::1]:5353"),
        Address::Plain("[::1]:5353".parse().unwrap())
    );
}

#[test]
fn the_default_port_of_doh_is_443() {
    let Address::Doh { port, .. } = parsed("https://1.1.1.1/dns-query") else {
        panic!("not DoH");
    };
    assert_eq!(port, 443);
}

#[test]
fn the_normal_form_is_trimmed_lower_case_and_without_default_ports() {
    let forms = [
        (
            " HTTPS://DNS.Example.COM:443/dns-query ",
            "https://dns.example.com/dns-query",
        ),
        ("https://1.1.1.1/dns-query", "https://1.1.1.1/dns-query"),
        (
            "https://dns.example.com:8443/q",
            "https://dns.example.com:8443/q",
        ),
        (
            "https://[2606:4700:4700::1111]:443/dns-query",
            "https://[2606:4700:4700::1111]/dns-query",
        ),
        ("TLS://1.1.1.1:853", "tls://1.1.1.1"),
        ("tls://1.1.1.1:8853", "tls://1.1.1.1:8853"),
        ("192.168.1.1:53", "192.168.1.1"),
        ("192.168.1.1:5353", "192.168.1.1:5353"),
        ("[2001:DB8::1]:5353", "[2001:db8::1]:5353"),
    ];
    for (typed, normal) in forms {
        assert_eq!(parsed(typed).to_string(), normal, "{typed:?}");
    }
}

#[test]
fn spellings_of_one_address_are_equal() {
    let same = [
        ("dns.quad9.net", "tls://DNS.Quad9.net:853"),
        ("::1", "[::1]:53"),
        ("1.1.1.1", "1.1.1.1:53"),
    ];
    for (one, other) in same {
        assert_eq!(parsed(one), parsed(other), "{one:?} and {other:?}");
        assert_eq!(parsed(one).to_string(), parsed(other).to_string());
    }
}

#[test]
fn the_normal_form_parses_back_to_the_same_address() {
    let typed = [
        "https://1.1.1.1/dns-query",
        "https://dns.example.com:8443/a/b",
        "https://[2001:db8::1]:8443/dns-query",
        "dns.quad9.net",
        "dns.quad9.net:8853",
        "tls://9.9.9.9",
        "tls://[2001:db8::1]",
        "tls://[2001:db8::1]:8853",
        "192.168.1.1",
        "2001:db8::1",
        "[2001:db8::1]:5353",
    ];
    for typed in typed {
        let address = parsed(typed);
        assert_eq!(parsed(&address.to_string()), address, "{typed:?}");
    }
}
