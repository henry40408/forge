use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::sync::{Arc, PoisonError, RwLock};

const IPV4ONLY_ARPA: &str = "ipv4only.arpa";
const IPV4ONLY_ARPA_ADDRESSES: [Ipv4Addr; 2] =
    [Ipv4Addr::new(192, 0, 0, 170), Ipv4Addr::new(192, 0, 0, 171)];
const PREFIX_LENGTHS: [u8; 6] = [32, 40, 48, 56, 64, 96];
const UNUSED_OCTET: usize = 8;
const WELL_KNOWN: Nat64Prefix = Nat64Prefix {
    network: Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0),
    length: 96,
};

pub type Lookup = fn() -> io::Result<Vec<IpAddr>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Nat64Prefix {
    network: Ipv6Addr,
    length: u8,
}

impl Nat64Prefix {
    fn enclosing(address: Ipv6Addr, length: u8) -> Self {
        let network = Ipv6Addr::from(u128::from(address) & prefix_mask(length));
        Nat64Prefix { network, length }
    }

    fn embedded_ipv4(self, address: Ipv6Addr) -> Option<Ipv4Addr> {
        let inside = Nat64Prefix::enclosing(address, self.length) == self;
        inside.then(|| self.extract(address))
    }

    fn extract(self, address: Ipv6Addr) -> Ipv4Addr {
        let octets = address.octets();
        let first = usize::from(self.length / 8);
        Ipv4Addr::from(std::array::from_fn(|offset| {
            octets[skip_unused_octet(first + offset, self.length)]
        }))
    }
}

fn prefix_mask(length: u8) -> u128 {
    !(u128::MAX >> length)
}

fn skip_unused_octet(index: usize, length: u8) -> usize {
    if length < 96 && index >= UNUSED_OCTET {
        return index + 1;
    }
    index
}

fn system_lookup() -> io::Result<Vec<IpAddr>> {
    let addresses = (IPV4ONLY_ARPA, 0).to_socket_addrs()?;
    Ok(addresses.map(|address| address.ip()).collect())
}

fn discovered_prefixes(addresses: &[IpAddr]) -> Vec<Nat64Prefix> {
    let mut prefixes = Vec::new();
    for prefix in addresses.iter().flat_map(synthesis_prefixes) {
        if !prefixes.contains(&prefix) {
            prefixes.push(prefix);
        }
    }
    prefixes
}

fn synthesis_prefixes(address: &IpAddr) -> Vec<Nat64Prefix> {
    let IpAddr::V6(address) = address else {
        return Vec::new();
    };
    PREFIX_LENGTHS
        .iter()
        .map(|length| Nat64Prefix::enclosing(*address, *length))
        .filter(|prefix| IPV4ONLY_ARPA_ADDRESSES.contains(&prefix.extract(*address)))
        .collect()
}

#[derive(Debug, Clone)]
pub struct Nat64Prefixes {
    discovered: Arc<RwLock<Vec<Nat64Prefix>>>,
    lookup: Lookup,
}

impl Nat64Prefixes {
    pub fn system() -> Self {
        Nat64Prefixes::discover(system_lookup)
    }

    pub fn discover(lookup: Lookup) -> Self {
        let prefixes = Nat64Prefixes {
            discovered: Arc::default(),
            lookup,
        };
        prefixes.refresh();
        prefixes
    }

    pub fn refresh(&self) {
        let Ok(addresses) = (self.lookup)() else {
            return;
        };
        let found = discovered_prefixes(&addresses);
        *self
            .discovered
            .write()
            .unwrap_or_else(PoisonError::into_inner) = found;
    }

    pub fn discovered_embedded_ipv4(&self, address: Ipv6Addr) -> Option<Ipv4Addr> {
        let discovered = self
            .discovered
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        discovered
            .iter()
            .find_map(|prefix| prefix.embedded_ipv4(address))
    }
}

pub fn well_known_embedded_ipv4(address: Ipv6Addr) -> Option<Ipv4Addr> {
    WELL_KNOWN.embedded_ipv4(address)
}

#[cfg(test)]
impl Nat64Prefixes {
    pub fn well_known_only() -> Self {
        Nat64Prefixes::with_synthesized(&[])
    }

    pub fn with_synthesized(addresses: &[IpAddr]) -> Self {
        Nat64Prefixes {
            discovered: Arc::new(RwLock::new(discovered_prefixes(addresses))),
            lookup: || Ok(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const RFC_6052_TABLE: [(&str, u8, &str); 6] = [
        ("2001:db8::", 32, "2001:db8:c000:221::"),
        ("2001:db8:100::", 40, "2001:db8:1c0:2:21::"),
        ("2001:db8:122::", 48, "2001:db8:122:c000:2:2100::"),
        ("2001:db8:122:300::", 56, "2001:db8:122:3c0:0:221::"),
        ("2001:db8:122:344::", 64, "2001:db8:122:344:c0:2:2100:0"),
        ("2001:db8:122:344::", 96, "2001:db8:122:344::c000:221"),
    ];

    fn v6(text: &str) -> Ipv6Addr {
        text.parse().unwrap()
    }

    fn v4(text: &str) -> Ipv4Addr {
        text.parse().unwrap()
    }

    fn prefix(network: &str, length: u8) -> Nat64Prefix {
        Nat64Prefix::enclosing(v6(network), length)
    }

    fn synthesize(prefix: Nat64Prefix, embedded: Ipv4Addr) -> Ipv6Addr {
        let mut octets = prefix.network.octets();
        let first = usize::from(prefix.length / 8);
        for (offset, octet) in embedded.octets().into_iter().enumerate() {
            octets[skip_unused_octet(first + offset, prefix.length)] = octet;
        }
        Ipv6Addr::from(octets)
    }

    fn synthesized_in_2a00_1234(embedded: &str) -> io::Result<Vec<IpAddr>> {
        let address = synthesize(prefix("2a00:1234::", 96), v4(embedded));
        Ok(vec![IpAddr::V6(address)])
    }

    #[test]
    fn rfc_6052_table_extracts_the_embedded_ipv4_for_every_length() {
        for (network, length, address) in RFC_6052_TABLE {
            let embedded = prefix(network, length).embedded_ipv4(v6(address));
            assert_eq!(embedded, Some(v4("192.0.2.33")), "/{length}");
        }
    }

    #[test]
    fn rfc_6052_table_synthesizes_the_address_for_every_length() {
        for (network, length, address) in RFC_6052_TABLE {
            let synthesized = synthesize(prefix(network, length), v4("192.0.2.33"));
            assert_eq!(synthesized, v6(address), "/{length}");
        }
    }

    #[test]
    fn address_outside_the_prefix_embeds_nothing() {
        let known = prefix("2001:db8:122:344::", 96);
        assert_eq!(known.embedded_ipv4(v6("2001:db8:122:345::c000:221")), None);
        assert_eq!(known.embedded_ipv4(v6("2001:db9:122:344::c000:221")), None);
    }

    #[test]
    fn suffix_and_unused_octet_do_not_change_the_embedded_ipv4() {
        let known = prefix("2001:db8:122::", 48);
        let noisy = v6("2001:db8:122:c000:ff02:2100:1234:5678");
        assert_eq!(known.embedded_ipv4(noisy), Some(v4("192.0.2.33")));
    }

    #[test]
    fn discovery_finds_the_prefix_of_every_length_from_either_address() {
        for length in PREFIX_LENGTHS {
            for embedded in IPV4ONLY_ARPA_ADDRESSES {
                let expected = prefix("2a00:1234:5678:9abc::", length);
                let address = IpAddr::V6(synthesize(expected, embedded));
                assert_eq!(discovered_prefixes(&[address]), vec![expected], "/{length}");
            }
        }
    }

    #[test]
    fn discovery_keeps_one_entry_for_both_addresses_of_the_same_prefix() {
        let known = prefix("2a00:1234::", 96);
        let addresses =
            IPV4ONLY_ARPA_ADDRESSES.map(|embedded| IpAddr::V6(synthesize(known, embedded)));
        assert_eq!(discovered_prefixes(&addresses), vec![known]);
    }

    #[test]
    fn discovery_ignores_ipv4_results_and_ipv6_addresses_embedding_something_else() {
        let addresses = [
            IpAddr::V4(v4("192.0.0.170")),
            IpAddr::V4(v4("192.0.0.171")),
            IpAddr::V6(v6("2a00:1234::1")),
            IpAddr::V6(v6("2a00:1234::c000:ac")),
            IpAddr::V6(v6("2a00:1234::5db8:d822")),
        ];
        assert_eq!(discovered_prefixes(&addresses), Vec::new());
    }

    #[test]
    fn discovery_of_no_addresses_finds_nothing() {
        assert_eq!(discovered_prefixes(&[]), Vec::new());
    }

    #[test]
    fn failed_lookup_discovers_nothing() {
        let prefixes = Nat64Prefixes::discover(|| Err(io::Error::other("lookup failed")));
        assert_eq!(
            prefixes.discovered_embedded_ipv4(v6("2a00:1234::a00:1")),
            None
        );
    }

    #[test]
    fn well_known_prefix_embeds_its_ipv4() {
        assert_eq!(
            well_known_embedded_ipv4(v6("64:ff9b::5db8:d822")),
            Some(v4("93.184.216.34"))
        );
        assert_eq!(well_known_embedded_ipv4(v6("64:ff9b:1::5db8:d822")), None);
        assert_eq!(well_known_embedded_ipv4(v6("2a00:1234::5db8:d822")), None);
    }

    #[test]
    fn well_known_prefix_is_not_a_discovered_prefix() {
        let prefixes = Nat64Prefixes::well_known_only();
        assert_eq!(
            prefixes.discovered_embedded_ipv4(v6("64:ff9b::5db8:d822")),
            None
        );
    }

    #[test]
    fn discovered_prefix_embeds_its_ipv4() {
        let prefixes = Nat64Prefixes::discover(|| synthesized_in_2a00_1234("192.0.0.170"));
        assert_eq!(
            prefixes.discovered_embedded_ipv4(v6("2a00:1234::a00:1")),
            Some(v4("10.0.0.1"))
        );
    }

    #[test]
    fn refresh_follows_the_network_and_survives_lookup_failures() {
        static PRESENT: AtomicBool = AtomicBool::new(true);
        static FAILING: AtomicBool = AtomicBool::new(false);
        fn lookup() -> io::Result<Vec<IpAddr>> {
            if FAILING.load(Ordering::SeqCst) {
                return Err(io::Error::other("lookup failed"));
            }
            if PRESENT.load(Ordering::SeqCst) {
                return synthesized_in_2a00_1234("192.0.0.171");
            }
            Ok(vec![IpAddr::V4(v4("192.0.0.171"))])
        }
        let nat64 = v6("2a00:1234::a00:1");
        let prefixes = Nat64Prefixes::discover(lookup);
        assert!(prefixes.discovered_embedded_ipv4(nat64).is_some());
        FAILING.store(true, Ordering::SeqCst);
        prefixes.refresh();
        assert!(prefixes.discovered_embedded_ipv4(nat64).is_some());
        FAILING.store(false, Ordering::SeqCst);
        PRESENT.store(false, Ordering::SeqCst);
        prefixes.refresh();
        assert_eq!(prefixes.discovered_embedded_ipv4(nat64), None);
    }

    #[test]
    fn clones_share_the_discovered_prefixes() {
        static PRESENT: AtomicBool = AtomicBool::new(false);
        fn lookup() -> io::Result<Vec<IpAddr>> {
            if PRESENT.load(Ordering::SeqCst) {
                return synthesized_in_2a00_1234("192.0.0.170");
            }
            Ok(Vec::new())
        }
        let prefixes = Nat64Prefixes::discover(lookup);
        let shared = prefixes.clone();
        PRESENT.store(true, Ordering::SeqCst);
        prefixes.refresh();
        assert!(
            shared
                .discovered_embedded_ipv4(v6("2a00:1234::a00:1"))
                .is_some()
        );
    }
}
