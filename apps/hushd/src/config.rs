use std::net::{IpAddr, SocketAddr};

const DEFAULT_ADDR: &str = "127.0.0.1:8080";
const DEFAULT_DATABASE_PATH: &str = "hushd.sqlite3";
const DEFAULT_DNS_ADDR: &str = "127.0.0.1:5300";

#[derive(Debug, PartialEq)]
pub struct Config {
    pub addr: SocketAddr,
    pub database_path: String,
    pub dns_addresses: Vec<SocketAddr>,
    pub trusted_proxies: Vec<IpAddr>,
}

pub fn from_env() -> Result<Config, String> {
    parse(
        std::env::var("HUSHD_ADDR").ok(),
        std::env::var("HUSHD_DATABASE").ok(),
        std::env::var("HUSHD_DNS_ADDR").ok(),
        std::env::var("HUSHD_TRUSTED_PROXIES").ok(),
    )
}

fn parse(
    addr: Option<String>,
    database_path: Option<String>,
    dns_addresses: Option<String>,
    trusted_proxies: Option<String>,
) -> Result<Config, String> {
    Ok(Config {
        addr: parse_addr(addr)?,
        database_path: database_path.unwrap_or_else(|| DEFAULT_DATABASE_PATH.to_owned()),
        dns_addresses: parse_dns_addresses(dns_addresses.as_deref().unwrap_or(DEFAULT_DNS_ADDR))?,
        trusted_proxies: parse_trusted_proxies(trusted_proxies.as_deref().unwrap_or_default())?,
    })
}

fn parse_addr(value: Option<String>) -> Result<SocketAddr, String> {
    let value = value.unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    value
        .parse()
        .map_err(|_| format!("invalid HUSHD_ADDR: {value}"))
}

fn parse_dns_addresses(value: &str) -> Result<Vec<SocketAddr>, String> {
    value
        .split(',')
        .map(str::trim)
        .map(|entry| {
            entry
                .parse()
                .map_err(|_| format!("invalid HUSHD_DNS_ADDR: {value}"))
        })
        .collect()
}

fn parse_trusted_proxies(value: &str) -> Result<Vec<IpAddr>, String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(parse_trusted_proxy)
        .collect()
}

fn parse_trusted_proxy(entry: &str) -> Result<IpAddr, String> {
    entry
        .parse::<IpAddr>()
        .map(|ip| ip.to_canonical())
        .map_err(|_| format!("invalid HUSHD_TRUSTED_PROXIES entry: {entry}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn defaults_when_all_unset() {
        let config = parse(None, None, None, None).unwrap();
        assert_eq!(
            config,
            Config {
                addr: "127.0.0.1:8080".parse().unwrap(),
                database_path: "hushd.sqlite3".to_owned(),
                dns_addresses: vec!["127.0.0.1:5300".parse().unwrap()],
                trusted_proxies: Vec::new(),
            }
        );
    }

    #[test]
    fn custom_addr_and_database_path() {
        let config = parse(
            Some("0.0.0.0:8080".to_owned()),
            Some("/var/lib/hushd.db".to_owned()),
            Some("0.0.0.0:53, [::1]:5353".to_owned()),
            None,
        )
        .unwrap();
        assert_eq!(config.addr, "0.0.0.0:8080".parse().unwrap());
        assert_eq!(config.database_path, "/var/lib/hushd.db");
        assert_eq!(
            config.dns_addresses,
            vec!["0.0.0.0:53".parse().unwrap(), "[::1]:5353".parse().unwrap(),]
        );
    }

    #[test]
    fn invalid_addr_is_rejected() {
        let error = parse(Some("not-an-address".to_owned()), None, None, None).unwrap_err();
        assert_eq!(error, "invalid HUSHD_ADDR: not-an-address");
    }

    #[test]
    fn proxies_are_split_trimmed_and_empty_entries_skipped() {
        let config = parse(None, None, None, Some(" 10.0.0.1 , ,::1,".to_owned())).unwrap();
        assert_eq!(
            config.trusted_proxies,
            vec![
                IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
                "::1".parse::<IpAddr>().unwrap(),
            ]
        );
    }

    #[test]
    fn ipv4_mapped_ipv6_proxy_is_canonicalized() {
        let config = parse(None, None, None, Some("::ffff:10.0.0.1".to_owned())).unwrap();
        assert_eq!(
            config.trusted_proxies,
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))]
        );
    }

    #[test]
    fn invalid_proxy_entry_is_rejected() {
        let error = parse(None, None, None, Some("10.0.0.1,nope".to_owned())).unwrap_err();
        assert_eq!(error, "invalid HUSHD_TRUSTED_PROXIES entry: nope");
    }
}
