use std::fmt;
use std::net::{IpAddr, SocketAddr};

const HTTPS: &str = "https://";
const TLS: &str = "tls://";
const DOH_PORT: u16 = 443;
const DOT_PORT: u16 = 853;
const PLAIN_PORT: u16 = 53;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Doh,
    Dot,
    Plain,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Address {
    Doh {
        host: String,
        port: u16,
        path: String,
    },
    Dot {
        host: String,
        port: u16,
    },
    Plain(SocketAddr),
}

enum Host {
    Ip(IpAddr),
    Name(String),
}

impl Address {
    pub fn parse(typed: &str) -> Option<Address> {
        let typed = typed.trim();
        if let Some(rest) = strip_scheme(typed, HTTPS) {
            return parse_doh(rest);
        }
        let Some(rest) = strip_scheme(typed, TLS) else {
            return parse_bare(typed);
        };
        let (host, port) = parse_authority(rest)?;
        Some(Address::Dot {
            host: host.into_string(),
            port: port.unwrap_or(DOT_PORT),
        })
    }

    pub fn kind(&self) -> Kind {
        match self {
            Address::Doh { .. } => Kind::Doh,
            Address::Dot { .. } => Kind::Dot,
            Address::Plain(_) => Kind::Plain,
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Address::Doh { host, port, path } => {
                formatter.write_str(HTTPS)?;
                write_authority(formatter, host, (*port != DOH_PORT).then_some(*port))?;
                formatter.write_str(path)
            }
            Address::Dot { host, port } => {
                if host.parse::<IpAddr>().is_ok() {
                    formatter.write_str(TLS)?;
                }
                if *port == DOT_PORT {
                    return formatter.write_str(host);
                }
                write_authority(formatter, host, Some(*port))
            }
            Address::Plain(server) if server.port() == PLAIN_PORT => {
                write!(formatter, "{}", server.ip())
            }
            Address::Plain(server) => write!(formatter, "{server}"),
        }
    }
}

impl Host {
    fn into_string(self) -> String {
        match self {
            Host::Ip(ip) => ip.to_string(),
            Host::Name(name) => name,
        }
    }
}

fn write_authority(formatter: &mut fmt::Formatter, host: &str, port: Option<u16>) -> fmt::Result {
    if host.contains(':') {
        write!(formatter, "[{host}]")?;
    } else {
        formatter.write_str(host)?;
    }
    match port {
        Some(port) => write!(formatter, ":{port}"),
        None => Ok(()),
    }
}

fn strip_scheme<'a>(typed: &'a str, scheme: &str) -> Option<&'a str> {
    let (start, rest) = typed.split_at_checked(scheme.len())?;
    start.eq_ignore_ascii_case(scheme).then_some(rest)
}

fn parse_doh(rest: &str) -> Option<Address> {
    let (authority, path) = rest.split_at(rest.find('/')?);
    let (host, port) = parse_authority(authority)?;
    Some(Address::Doh {
        host: host.into_string(),
        port: port.unwrap_or(DOH_PORT),
        path: path.to_owned(),
    })
}

fn parse_bare(typed: &str) -> Option<Address> {
    match parse_authority(typed)? {
        (Host::Ip(ip), port) => Some(Address::Plain(SocketAddr::new(
            ip,
            port.unwrap_or(PLAIN_PORT),
        ))),
        (Host::Name(host), port) => Some(Address::Dot {
            host,
            port: port.unwrap_or(DOT_PORT),
        }),
    }
}

fn parse_authority(authority: &str) -> Option<(Host, Option<u16>)> {
    let (host, port) = split_port(authority)?;
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = host.parse() {
        return Some((Host::Ip(ip), port));
    }
    let name = host.to_ascii_lowercase();
    is_host_name(&name).then_some((Host::Name(name), port))
}

fn split_port(authority: &str) -> Option<(&str, Option<u16>)> {
    let Some((host, port)) = authority.rsplit_once(':') else {
        return Some((authority, None));
    };
    let bracketed = host.starts_with('[') && host.ends_with(']');
    let is_port = !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
    if !is_port || (host.contains(':') && !bracketed) {
        return Some((authority, None));
    }
    let port = port.parse().ok().filter(|port| *port != 0)?;
    Some((host, Some(port)))
}

fn is_host_name(name: &str) -> bool {
    let Some((_, top)) = name.rsplit_once('.') else {
        return false;
    };
    name.len() <= 253
        && top.len() >= 2
        && top.starts_with(|first: char| first.is_ascii_lowercase())
        && name.split('.').all(is_label)
}

fn is_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}
