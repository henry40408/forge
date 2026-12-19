use super::nat64::{Nat64Prefixes, well_known_embedded_ipv4};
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

pub fn is_public(ip: IpAddr, prefixes: &Nat64Prefixes) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6_behind_nat64(ip, prefixes),
    }
}

fn is_public_v6_behind_nat64(ip: Ipv6Addr, prefixes: &Nat64Prefixes) -> bool {
    if let Some(embedded) = well_known_embedded_ipv4(ip) {
        return is_public_v4(embedded);
    }
    if !is_public_v6(ip) {
        return false;
    }
    prefixes
        .discovered_embedded_ipv4(ip)
        .is_none_or(is_public_v4)
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    !BLOCKED_V4.iter().any(|range| in_v4_range(ip, *range))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    in_v6_range(ip, GLOBAL_UNICAST_V6) && !BLOCKED_V6.iter().any(|range| in_v6_range(ip, *range))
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
    prefixes: Nat64Prefixes,
}

impl<R: Resolver> GuardedResolver<R> {
    pub fn new(inner: R, prefixes: Nat64Prefixes) -> Self {
        GuardedResolver { inner, prefixes }
    }
}

impl GuardedResolver<DefaultResolver> {
    pub fn system(prefixes: Nat64Prefixes) -> Self {
        GuardedResolver::new(DefaultResolver::default(), prefixes)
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
        for address in resolved
            .iter()
            .filter(|address| is_public(address.ip(), &self.prefixes))
        {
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
    use std::sync::atomic::{AtomicBool, Ordering};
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
        assert_blocked_with(&Nat64Prefixes::well_known_only(), addresses);
    }

    fn assert_all_allowed(addresses: &[&str]) {
        assert_allowed_with(&Nat64Prefixes::well_known_only(), addresses);
    }

    fn assert_blocked_with(prefixes: &Nat64Prefixes, addresses: &[&str]) {
        for address in addresses {
            assert!(
                !is_public(ip(address), prefixes),
                "{address} must be blocked"
            );
        }
    }

    fn assert_allowed_with(prefixes: &Nat64Prefixes, addresses: &[&str]) {
        for address in addresses {
            assert!(
                is_public(ip(address), prefixes),
                "{address} must be allowed"
            );
        }
    }

    fn prefix_2a00_1234_96() -> Nat64Prefixes {
        Nat64Prefixes::discover(|| Ok(vec![ip("2a00:1234::c000:aa")]))
    }

    fn resolve_with(addresses: &[&str]) -> Result<Vec<IpAddr>, Error> {
        resolve_with_prefixes(Nat64Prefixes::well_known_only(), addresses)
    }

    fn resolve_with_prefixes(
        prefixes: Nat64Prefixes,
        addresses: &[&str],
    ) -> Result<Vec<IpAddr>, Error> {
        let inner = FixedResolver(
            addresses
                .iter()
                .map(|address| SocketAddr::new(ip(address), 80))
                .collect(),
        );
        let uri: Uri = "http://feed.test/".parse().unwrap();
        let kept = GuardedResolver::new(inner, prefixes).resolve(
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
            assert!(
                !is_public(IpAddr::V4(address), &Nat64Prefixes::well_known_only()),
                "{literal} must be blocked"
            );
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
    fn well_known_prefix_follows_the_embedded_ipv4() {
        assert_all_blocked(&[
            "64:ff9b::a00:1",
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::c0a8:1",
            "64:ff9b::6440:1",
            "64:ff9b::",
            "64:ff9b:1::5db8:d822",
        ]);
        assert_all_allowed(&["64:ff9b::5db8:d822", "64:ff9b::808:808"]);
    }

    #[test]
    fn unknown_prefix_is_judged_as_plain_ipv6() {
        assert_all_allowed(&["2a00:1234::a00:1", "2a00:1234::7f00:1"]);
    }

    #[test]
    fn discovered_prefix_blocks_synthesized_special_addresses() {
        assert_blocked_with(
            &prefix_2a00_1234_96(),
            &[
                "2a00:1234::a00:1",
                "2a00:1234::7f00:1",
                "2a00:1234::a9fe:101",
                "2a00:1234::a9fe:a9fe",
                "2a00:1234::6440:1",
                "2a00:1234::c0a8:1",
                "2a00:1234::",
            ],
        );
    }

    #[test]
    fn discovered_prefix_allows_synthesized_public_addresses() {
        assert_allowed_with(
            &prefix_2a00_1234_96(),
            &["2a00:1234::5db8:d822", "2a00:1234::808:808"],
        );
    }

    #[test]
    fn address_outside_the_discovered_prefix_is_judged_as_plain_ipv6() {
        assert_allowed_with(
            &prefix_2a00_1234_96(),
            &[
                "2a00:1234:1::a00:1",
                "2a00:1234::1:a00:1",
                "2a00:1235::a00:1",
            ],
        );
        assert_blocked_with(&prefix_2a00_1234_96(), &["2a00:1234::a00:1"]);
    }

    #[test]
    fn discovered_prefix_of_another_length_blocks_its_synthesized_addresses() {
        let prefixes = Nat64Prefixes::discover(|| Ok(vec![ip("2a00:1234:5678:c000:0:aa00::")]));
        assert_blocked_with(
            &prefixes,
            &[
                "2a00:1234:5678:a00:0:100::",
                "2a00:1234:5678:a00:ff00:100:abcd:1",
            ],
        );
        assert_allowed_with(&prefixes, &["2a00:1234:5678:5db8:d8:2200::"]);
    }

    #[test]
    fn discovered_prefix_never_unblocks_addresses_the_ipv6_rules_block() {
        let hostile = [
            ("fc00::c000:aa", "fc00::5db8:d822"),
            ("fe80::c000:aa", "fe80::5db8:d822"),
            ("::c000:aa", "::5db8:d822"),
            ("2001:db8::c000:aa", "2001:db8::5db8:d822"),
            ("2002::c000:aa", "2002::5db8:d822"),
            ("ff02::c000:aa", "ff02::5db8:d822"),
        ];
        for (synthesized, public) in hostile {
            let prefixes = Nat64Prefixes::with_synthesized(&[ip(synthesized)]);
            let IpAddr::V6(address) = ip(public) else {
                panic!("{public} is not IPv6");
            };
            assert!(prefixes.discovered_embedded_ipv4(address).is_some());
            assert_blocked_with(&prefixes, &[public]);
        }
    }

    #[test]
    fn discovered_prefix_keeps_the_well_known_prefix() {
        assert_blocked_with(&prefix_2a00_1234_96(), &["64:ff9b::a00:1"]);
        assert_allowed_with(&prefix_2a00_1234_96(), &["64:ff9b::5db8:d822"]);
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
    fn resolver_filters_a_synthesized_private_address() {
        let kept = resolve_with_prefixes(
            prefix_2a00_1234_96(),
            &["2a00:1234::a00:1", "2a00:1234::5db8:d822"],
        )
        .unwrap();
        assert_eq!(kept, vec![ip("2a00:1234::5db8:d822")]);
    }

    #[test]
    fn resolver_rejects_when_every_address_is_synthesized_private() {
        let error = resolve_with_prefixes(
            prefix_2a00_1234_96(),
            &["2a00:1234::a00:1", "2a00:1234::a9fe:a9fe"],
        )
        .unwrap_err();
        let Error::Other(inner) = error else {
            panic!("expected Error::Other");
        };
        assert!(inner.is::<BlockedAddress>());
    }

    #[test]
    fn resolver_follows_a_refresh_of_the_shared_prefixes() {
        static NAT64_PRESENT: AtomicBool = AtomicBool::new(false);
        fn lookup() -> std::io::Result<Vec<IpAddr>> {
            if NAT64_PRESENT.load(Ordering::SeqCst) {
                return Ok(vec![ip("2a00:1234::c000:aa")]);
            }
            Ok(Vec::new())
        }
        let prefixes = Nat64Prefixes::discover(lookup);
        let resolver = GuardedResolver::new(
            FixedResolver(vec![SocketAddr::new(ip("2a00:1234::a00:1"), 80)]),
            prefixes.clone(),
        );
        let uri: Uri = "http://feed.test/".parse().unwrap();
        let resolve = || resolver.resolve(&uri, &Config::default(), NextTimeout::default());
        assert!(resolve().is_ok());
        NAT64_PRESENT.store(true, Ordering::SeqCst);
        prefixes.refresh();
        assert!(matches!(resolve(), Err(Error::Other(inner)) if inner.is::<BlockedAddress>()));
    }

    #[test]
    fn resolver_passes_inner_errors_through() {
        assert!(matches!(resolve_with(&[]), Err(Error::HostNotFound)));
    }

    #[test]
    fn localhost_name_is_blocked() {
        let uri: Uri = "http://localhost:9/".parse().unwrap();
        let error = GuardedResolver::system(Nat64Prefixes::well_known_only())
            .resolve(&uri, &Config::default(), NextTimeout::default())
            .unwrap_err();
        assert!(matches!(error, Error::Other(inner) if inner.is::<BlockedAddress>()));
    }
}
