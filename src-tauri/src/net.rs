//! Thin adapter over the iroh API, so the rest of the app does not depend on its exact shape.

use anyhow::{Context, Result};
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, Watcher};

use crate::proto::ALPN;
use crate::swarm::SWARM_ALPN;

fn alpns() -> Vec<Vec<u8>> {
    vec![ALPN.to_vec(), SWARM_ALPN.to_vec()]
}

/// Network settings that shape the endpoint (all applied on restart).
#[derive(Debug, Clone, Default)]
pub struct NetOpts {
    /// Empty = public relays; otherwise https URLs separated by commas.
    pub relay_url: String,
    /// No direct paths: peers see only the relay.
    pub relay_only: bool,
    /// Stealth: relay only, no mDNS, no plain-DNS lookups of peers (pkarr over HTTPS instead).
    pub stealth: bool,
    /// HTTP CONNECT proxy for everything iroh sends over HTTPS (relay, pkarr).
    pub proxy_url: String,
}

pub async fn bind(secret: SecretKey, o: &NetOpts) -> Result<Endpoint> {
    let mut builder = if o.stealth {
        // Like the N0 preset, but peers are looked up through pkarr over HTTPS only: a plain DNS
        // query `_iroh.<id>.dns.iroh.link` would tell the network whom we are looking for.
        use iroh::address_lookup::{PkarrPublisher, PkarrResolver};
        Endpoint::builder(presets::Minimal)
            .address_lookup(PkarrPublisher::n0_dns())
            .address_lookup(PkarrResolver::n0_dns())
            .relay_mode(iroh::endpoint::default_relay_mode())
    } else {
        // N0 preset: rustls crypto provider, DNS/pkarr address lookup and the public relays.
        Endpoint::builder(presets::N0)
    }
    .secret_key(secret)
    .alpns(alpns());
    if let Some(p) = parse_proxy(&o.proxy_url)? {
        // The relay (and pkarr) are reached through the proxy; with relay-only that is all the
        // traffic GoGet has. Proxy-side DNS: the relay host name is resolved by the proxy.
        builder = builder.proxy_url(p);
    }
    let relay_only = o.relay_only || o.stealth;
    let relays = parse_relays(&o.relay_url)?;
    if !relays.is_empty() {
        // Several relays = fallback: iroh picks the closest reachable one as home and still
        // reaches peers homed on any of the others.
        builder = builder.relay_mode(RelayMode::custom(relays));
    }
    if relay_only {
        // No UDP sockets: no hole punching and no direct paths, peers only ever see the relay.
        builder = builder.clear_ip_transports();
    }
    if !relay_only {
        // LAN discovery: two devices on the same Wi-Fi find each other even without internet.
        // Off in relay-only mode, where announcing our local address would defeat the point.
        builder = builder.address_lookup(
            iroh_mdns_address_lookup::MdnsAddressLookup::builder().service_name("goget"),
        );
    }
    Ok(builder.bind().await?)
}

/// The relay setting: empty = public relays, otherwise one or more https URLs separated by
/// commas, spaces or new lines.
pub fn parse_relays(s: &str) -> Result<Vec<RelayUrl>> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|u| !u.is_empty())
        .map(|u| {
            if !u.starts_with("https://") {
                anyhow::bail!("адрес релея должен начинаться с https://: {u}");
            }
            u.parse::<RelayUrl>()
                .with_context(|| format!("неверный адрес релея: {u}"))
        })
        .collect()
}

/// Proxy setting: empty = none, otherwise `http://[user:pass@]host:port` (HTTP CONNECT — what
/// iroh supports; Xray / sing-box / v2rayN have an HTTP inbound, Tor has `HTTPTunnelPort`).
pub fn parse_proxy(s: &str) -> Result<Option<url::Url>> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let u: url::Url = s.parse().with_context(|| format!("неверный адрес прокси: {s}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        anyhow::bail!("нужен HTTP-прокси (http://адрес:порт); SOCKS не поддерживается");
    }
    if u.host_str().is_none_or(str::is_empty) || u.port_or_known_default().is_none() {
        anyhow::bail!("в адресе прокси нужен хост и порт: {s}");
    }
    if u.path() != "/" || u.query().is_some() {
        anyhow::bail!("адрес прокси — только http://хост:порт");
    }
    Ok(Some(u))
}

/// Test mode: localhost only, no relays, peers resolved through a shared in-memory table.
pub async fn bind_local(secret: SecretKey, lookup: MemoryLookup) -> Result<Endpoint> {
    let ep = Endpoint::builder(presets::Minimal)
        .secret_key(secret)
        .alpns(alpns())
        .clear_ip_transports()
        .bind_addr((std::net::Ipv4Addr::LOCALHOST, 0))?
        .address_lookup(lookup.clone())
        .bind()
        .await?;
    let mut addr = EndpointAddr::new(ep.id());
    for s in ep.bound_sockets() {
        addr = addr.with_ip_addr(s);
    }
    lookup.add_endpoint_info(addr);
    Ok(ep)
}

/// URL of the relay we are currently connected to (our "home"), if any.
pub fn home_relay(ep: &Endpoint) -> Option<String> {
    let mut w = ep.home_relay_status();
    w.get()
        .into_iter()
        .find(|s| s.is_connected())
        .map(|s| s.url().to_string())
}

pub async fn dial(ep: &Endpoint, id: EndpointId) -> Result<Connection> {
    Ok(ep.connect(id, ALPN).await?)
}

/// Member-to-member swarm connection.
pub async fn dial_swarm(ep: &Endpoint, id: EndpointId) -> Result<Connection> {
    Ok(ep.connect(id, SWARM_ALPN).await?)
}

pub fn remote_id(conn: &Connection) -> Result<EndpointId> {
    Ok(conn.remote_id())
}

/// "direct" | "relay" | "unknown" — based on the currently selected network path.
pub fn path_kind(conn: &Connection) -> String {
    let paths = conn.paths();
    match paths.iter().find(|p| p.is_selected()) {
        Some(p) if p.is_ip() => "direct".into(),
        Some(p) if p.is_relay() => "relay".into(),
        _ => "unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_proxy, parse_relays};

    #[test]
    fn proxy_setting() {
        assert!(parse_proxy(" ").unwrap().is_none());
        let p = parse_proxy("http://127.0.0.1:10809").unwrap().unwrap();
        assert_eq!(p.port(), Some(10809));
        assert!(parse_proxy("http://user:pw@proxy.lan:3128").unwrap().is_some());
        assert!(parse_proxy("socks5://127.0.0.1:9050").is_err());
        assert!(parse_proxy("127.0.0.1:8080").is_err());
        assert!(parse_proxy("http://127.0.0.1:8080/path").is_err());
    }

    #[test]
    fn relay_list() {
        assert!(parse_relays("  ").unwrap().is_empty());
        let r =
            parse_relays("https://a.example.org/, https://b.example.org\nhttps://c.example.org")
                .unwrap();
        assert_eq!(r.len(), 3);
        assert!(parse_relays("http://plain.example.org").is_err());
        assert!(parse_relays("https://").is_err());
    }
}
