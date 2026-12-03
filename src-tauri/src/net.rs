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

pub async fn bind(secret: SecretKey, relay_url: &str, relay_only: bool) -> Result<Endpoint> {
    // N0 preset: rustls crypto provider, DNS/pkarr address lookup and the public relays.
    let mut builder = Endpoint::builder(presets::N0)
        .secret_key(secret)
        .alpns(alpns());
    if !relay_url.trim().is_empty() {
        let url: RelayUrl = relay_url.trim().parse().context("неверный адрес релея")?;
        builder = builder.relay_mode(RelayMode::custom([url]));
    }
    if relay_only {
        // No UDP sockets: no hole punching and no direct paths, peers only ever see the relay.
        builder = builder.clear_ip_transports();
    }
    Ok(builder.bind().await?)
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
