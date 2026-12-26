use std::net::{IpAddr, Ipv6Addr};
use url::Url;

const MAX_LENGTH: usize = 200;

pub fn parse_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.chars().count() > MAX_LENGTH {
        return None;
    }
    let (scheme, rest) = typed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    host_name(rest.strip_suffix('/').unwrap_or(rest))?;
    let address = typed.strip_suffix('/').unwrap_or(typed);
    Url::parse(address).ok()?;
    Some(address.to_owned())
}

pub fn address_from_host(host: &str) -> Option<String> {
    let name = host_name(host)?;
    let is_plain = name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok();
    let scheme = if is_plain { "http" } else { "https" };
    Some(format!("{scheme}://{host}"))
}

pub fn same_server(first: &str, second: &str) -> bool {
    match (Url::parse(first), Url::parse(second)) {
        (Ok(first), Ok(second)) => first.origin() == second.origin(),
        _ => false,
    }
}

fn host_name(host: &str) -> Option<&str> {
    if let Some(bracketed) = host.strip_prefix('[') {
        let (name, rest) = bracketed.split_once(']')?;
        name.parse::<Ipv6Addr>().ok()?;
        let is_port_valid = rest.is_empty() || rest.strip_prefix(':').is_some_and(is_port);
        return is_port_valid.then_some(name);
    }
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    if port.is_some_and(|port| !is_port(port)) {
        return None;
    }
    let labels = name.strip_suffix('.').unwrap_or(name);
    labels.split('.').all(is_label).then_some(name)
}

fn is_label(label: &str) -> bool {
    !label.is_empty()
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn is_port(port: &str) -> bool {
    port.bytes().all(|byte| byte.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0)
}
