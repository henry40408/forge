use std::net::{IpAddr, SocketAddr};

const DEFAULT_ADDR: &str = "127.0.0.1:3000";
const DEFAULT_DATABASE_PATH: &str = "feed-reader.sqlite3";

#[derive(Debug, PartialEq)]
pub struct Config {
    pub addr: SocketAddr,
    pub database_path: String,
    pub trusted_proxies: Vec<IpAddr>,
}

pub fn from_env() -> Result<Config, String> {
    parse(
        std::env::var("FEED_READER_ADDR").ok(),
        std::env::var("FEED_READER_DATABASE").ok(),
        std::env::var("FEED_READER_TRUSTED_PROXIES").ok(),
    )
}

fn parse(
    addr: Option<String>,
    database_path: Option<String>,
    trusted_proxies: Option<String>,
) -> Result<Config, String> {
    Ok(Config {
        addr: parse_addr(addr)?,
        database_path: database_path.unwrap_or_else(|| DEFAULT_DATABASE_PATH.to_owned()),
        trusted_proxies: parse_trusted_proxies(trusted_proxies.as_deref().unwrap_or_default())?,
    })
}

fn parse_addr(value: Option<String>) -> Result<SocketAddr, String> {
    let value = value.unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    value
        .parse()
        .map_err(|_| format!("invalid FEED_READER_ADDR: {value}"))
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
        .map_err(|_| format!("invalid FEED_READER_TRUSTED_PROXIES entry: {entry}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn default_addr() -> SocketAddr {
        DEFAULT_ADDR.parse().unwrap()
    }

    #[test]
    fn defaults_when_all_unset() {
        let config = parse(None, None, None).unwrap();
        assert_eq!(
            config,
            Config {
                addr: default_addr(),
                database_path: "feed-reader.sqlite3".to_owned(),
                trusted_proxies: Vec::new(),
            }
        );
    }

    #[test]
    fn custom_addr_and_database_path() {
        let config = parse(
            Some("0.0.0.0:8080".to_owned()),
            Some("/var/lib/feed-reader.db".to_owned()),
            None,
        )
        .unwrap();
        assert_eq!(config.addr, "0.0.0.0:8080".parse().unwrap());
        assert_eq!(config.database_path, "/var/lib/feed-reader.db");
    }

    #[test]
    fn invalid_addr_is_rejected() {
        let error = parse(Some("not-an-address".to_owned()), None, None).unwrap_err();
        assert_eq!(error, "invalid FEED_READER_ADDR: not-an-address");
    }

    #[test]
    fn proxies_are_split_trimmed_and_empty_entries_skipped() {
        let config = parse(None, None, Some(" 10.0.0.1 , ,::1,".to_owned())).unwrap();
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
        let config = parse(None, None, Some("::ffff:10.0.0.1".to_owned())).unwrap();
        assert_eq!(
            config.trusted_proxies,
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))]
        );
    }

    #[test]
    fn invalid_proxy_entry_is_rejected() {
        let error = parse(None, None, Some("10.0.0.1,nope".to_owned())).unwrap_err();
        assert_eq!(error, "invalid FEED_READER_TRUSTED_PROXIES entry: nope");
    }
}
