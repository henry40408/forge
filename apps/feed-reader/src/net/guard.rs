use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use ureq::Error;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

type Ipv4Range = (Ipv4Addr, u8);
type Ipv6Range = (Ipv6Addr, u8);

const BLOCKED_V4: &[Ipv4Range] = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

const GLOBAL_UNICAST_V6: Ipv6Range = (Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 0), 3);

const BLOCKED_V6: &[Ipv6Range] = &[
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23),
    (Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 0), 32),
    (Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16),
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20),
];

pub fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => !BLOCKED_V4.iter().any(|range| in_v4_range(ip, *range)),
        IpAddr::V6(ip) => {
            in_v6_range(ip, GLOBAL_UNICAST_V6)
                && !BLOCKED_V6.iter().any(|range| in_v6_range(ip, *range))
        }
    }
}

fn in_v4_range(ip: Ipv4Addr, (network, length): Ipv4Range) -> bool {
    let mask = !(u32::MAX.checked_shr(u32::from(length)).unwrap_or(0));
    u32::from(ip) & mask == u32::from(network) & mask
}

fn in_v6_range(ip: Ipv6Addr, (network, length): Ipv6Range) -> bool {
    let mask = !(u128::MAX.checked_shr(u32::from(length)).unwrap_or(0));
    u128::from(ip) & mask == u128::from(network) & mask
}

#[derive(Debug)]
pub struct BlockedAddress;

impl fmt::Display for BlockedAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("address is not a public unicast address")
    }
}

impl std::error::Error for BlockedAddress {}

#[derive(Debug)]
pub struct GuardedResolver<R> {
    inner: R,
}

impl<R: Resolver> GuardedResolver<R> {
    pub fn new(inner: R) -> Self {
        GuardedResolver { inner }
    }
}

impl GuardedResolver<DefaultResolver> {
    pub fn system() -> Self {
        GuardedResolver::new(DefaultResolver::default())
    }
}

impl<R: Resolver> Resolver for GuardedResolver<R> {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, Error> {
        let resolved = self.inner.resolve(uri, config, timeout)?;
        let mut kept = self.empty();
        for address in resolved.iter().filter(|address| is_public(address.ip())) {
            kept.push(*address);
        }
        if kept.is_empty() {
            return Err(Error::Other(Box::new(BlockedAddress)));
        }
        Ok(kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use url::{Host, Url};

    #[derive(Debug)]
    struct FixedResolver(Vec<SocketAddr>);

    impl Resolver for FixedResolver {
        fn resolve(
            &self,
            _uri: &Uri,
            _config: &Config,
            _timeout: NextTimeout,
        ) -> Result<ResolvedSocketAddrs, Error> {
            if self.0.is_empty() {
                return Err(Error::HostNotFound);
            }
            let mut addresses = self.empty();
            for address in &self.0 {
                addresses.push(*address);
            }
            Ok(addresses)
        }
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn assert_all_blocked(addresses: &[&str]) {
        for address in addresses {
            assert!(!is_public(ip(address)), "{address} must be blocked");
        }
    }

    fn assert_all_allowed(addresses: &[&str]) {
        for address in addresses {
            assert!(is_public(ip(address)), "{address} must be allowed");
        }
    }

    fn resolve_with(addresses: &[&str]) -> Result<Vec<IpAddr>, Error> {
        let inner = FixedResolver(
            addresses
                .iter()
                .map(|address| SocketAddr::new(ip(address), 80))
                .collect(),
        );
        let uri: Uri = "http://feed.test/".parse().unwrap();
        let kept = GuardedResolver::new(inner).resolve(
            &uri,
            &Config::default(),
            NextTimeout::default(),
        )?;
        Ok(kept.iter().map(SocketAddr::ip).collect())
    }

    #[test]
    fn every_ipv4_range_is_blocked_at_both_ends() {
        assert_all_blocked(&[
            "0.0.0.0",
            "0.255.255.255",
            "10.0.0.0",
            "10.255.255.255",
            "100.64.0.0",
            "100.127.255.255",
            "127.0.0.0",
            "127.255.255.255",
            "169.254.0.0",
            "169.254.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "192.0.0.0",
            "192.0.0.255",
            "192.0.2.0",
            "192.0.2.255",
            "192.88.99.0",
            "192.88.99.255",
            "192.168.0.0",
            "192.168.255.255",
            "198.18.0.0",
            "198.19.255.255",
            "198.51.100.0",
            "198.51.100.255",
            "203.0.113.0",
            "203.0.113.255",
            "224.0.0.0",
            "239.255.255.255",
            "240.0.0.0",
            "255.255.255.255",
        ]);
    }

    #[test]
    fn every_ipv6_range_is_blocked_at_both_ends() {
        assert_all_blocked(&[
            "::",
            "::1",
            "1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001::",
            "2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:db8::",
            "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff",
            "2002::",
            "2002:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "3fff::",
            "3fff:fff:ffff:ffff:ffff:ffff:ffff:ffff",
            "4000::",
            "fc00::",
            "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fe80::",
            "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fec0::",
            "feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "ff00::",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ]);
    }

    #[test]
    fn special_purpose_addresses_are_blocked() {
        assert_all_blocked(&[
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::7f00:1",
            "::a00:1",
            "64:ff9b::7f00:1",
            "64:ff9b::808:808",
            "64:ff9b:1::1",
            "2002:7f00:1::1",
            "2002:808:808::1",
            "2001::1",
            "2001:db8::1",
            "fc00::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "198.18.0.1",
            "240.0.0.1",
            "192.0.0.1",
            "255.255.255.255",
        ]);
    }

    #[test]
    fn ipv4_mapped_addresses_follow_the_ipv4_rules() {
        assert_all_blocked(&[
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:0.0.0.0",
        ]);
        assert_all_allowed(&["::ffff:8.8.8.8"]);
    }

    #[test]
    fn urls_with_alternative_ipv4_notation_resolve_to_blocked_addresses() {
        for literal in [
            "2130706433",
            "127.1",
            "0x7f.0.0.1",
            "0177.0.0.1",
            "017700000001",
        ] {
            let url = Url::parse(&format!("http://{literal}/")).unwrap();
            let Some(Host::Ipv4(address)) = url.host() else {
                panic!("{literal} is not parsed as an IPv4 address");
            };
            assert!(!is_public(IpAddr::V4(address)), "{literal} must be blocked");
        }
    }

    #[test]
    fn public_addresses_are_allowed() {
        assert_all_allowed(&["1.1.1.1", "8.8.8.8", "2606:4700::1111", "2001:4860::8888"]);
    }

    #[test]
    fn addresses_next_to_blocked_ranges_are_allowed() {
        assert_all_allowed(&[
            "1.0.0.0",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.1.0",
            "192.88.98.255",
            "192.88.100.0",
            "192.167.255.255",
            "192.169.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "198.51.99.255",
            "198.51.101.0",
            "203.0.112.255",
            "203.0.114.0",
            "223.255.255.255",
            "2000::",
            "2001:200::",
            "2001:db7:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:db9::",
            "2001:ffff::",
            "2003::",
            "3ffe::",
            "3fff:1000::",
            "3fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ]);
    }

    #[test]
    fn resolver_keeps_only_public_addresses() {
        let kept = resolve_with(&["127.0.0.1", "1.1.1.1", "::1", "2606:4700::1111"]).unwrap();
        assert_eq!(kept, vec![ip("1.1.1.1"), ip("2606:4700::1111")]);
    }

    #[test]
    fn resolver_blocks_when_every_address_is_private() {
        let error = resolve_with(&["127.0.0.1", "10.1.2.3", "::1"]).unwrap_err();
        let Error::Other(inner) = error else {
            panic!("expected Error::Other");
        };
        assert!(inner.is::<BlockedAddress>());
    }

    #[test]
    fn resolver_passes_inner_errors_through() {
        assert!(matches!(resolve_with(&[]), Err(Error::HostNotFound)));
    }

    #[test]
    fn localhost_name_is_blocked() {
        let uri: Uri = "http://localhost:9/".parse().unwrap();
        let error = GuardedResolver::system()
            .resolve(&uri, &Config::default(), NextTimeout::default())
            .unwrap_err();
        assert!(matches!(error, Error::Other(inner) if inner.is::<BlockedAddress>()));
    }
}
