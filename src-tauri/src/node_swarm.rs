//! Swarm networking (see [`crate::swarm`] for the idea and the pure logic).
//!
//! * The room owner is the **seed and tracker**. When a member accepts a swarm offer, the owner
//!   registers it, sends it a ticket (owner signature over swarm id + member id) and a list of
//!   other recipients, and tells the others about the newcomer.
//! * Members connect to each other over the `goget-swarm/1` ALPN, presenting their ticket. Such
//!   links never appear in the UI and do not count towards the session limit. To avoid duplicate
//!   links, only the member with the smaller id dials.
//! * Every link exchanges bitfields (`Have` / `HaveOne`); downloaders send `Request`s chosen
//!   rarest-first; a piece arrives on a unidirectional stream and is checked against the signed
//!   hash before it is written.
//! * Finished members keep the swarm and serve pieces from the published files.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use iroh::EndpointId;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::sync::mpsc;
use tracing::{info, warn};

use super::{Inner, Node, Shared, TState, report_received, verify_and_publish};
use crate::files;
use crate::net;
use crate::proto::{self, DataHeader, ManifestFile, Msg, SwarmMeta};
use crate::swarm::{self as sw, Bitfield, Layout, LinkInfo};

/// Seeding swarms of finished downloads we keep serving (oldest are dropped).
const MAX_SEEDING: usize = 8;
/// Peers from the tracker list a member remembers per swarm.
const MAX_CANDIDATES: usize = 64;
/// Peers the owner hands out per announcement.
const ANNOUNCE_PEERS: usize = 40;
const BUSY_BACKOFF: Duration = Duration::from_secs(2);
/// Endgame (as in BitTorrent): once every missing piece is requested, a piece still not here
/// after this long is asked from a second member too; whichever copy comes first wins.
const ENDGAME_AFTER: Duration = Duration::from_secs(2);
const LINK_HANDSHAKE: Duration = Duration::from_secs(20);
const SEND_CHUNK: usize = 64 * 1024;

pub(super) struct Link {
    tx: mpsc::UnboundedSender<Msg>,
    conn: Connection,
    have: Bitfield,
    inflight: usize,
    /// The link to the room owner (the seed).
    is_owner: bool,
    /// Runs over the main session (owner ↔ member), not a swarm connection of its own.
    via_session: bool,
    busy_until: Instant,
    /// Distinguishes a link from a later one to the same peer.
    link_gen: u64,
}

pub(super) struct Swarm {
    id: String,
    owner: String,
    i_own: bool,
    meta: SwarmMeta,
    files: Vec<ManifestFile>,
    layout: Layout,
    /// Owner: source files. Member: staging files, after completion the published ones.
    paths: Vec<PathBuf>,
    have: Bitfield,
    /// Member: our incoming transfer.
    tid: Option<String>,
    /// Owner: recipients still downloading, in the order they accepted (= queue position).
    recipients: Vec<(String, String)>,
    /// Owner: everybody who ever joined (handed to newcomers as possible sources).
    joined: Vec<String>,
    links: HashMap<String, Link>,
    requested: HashMap<usize, (String, Instant)>,
    /// Endgame duplicates: second request for a piece, from another member.
    endgame: HashMap<usize, (String, Instant)>,
    /// Losing copies of endgame pieces that may still arrive (discarded unread).
    stale: HashSet<(usize, String)>,
    ticket: Option<String>,
    candidates: Vec<String>,
    dialing: HashSet<String>,
    staging: Option<PathBuf>,
    have_file: Option<PathBuf>,
    unsaved: usize,
    finishing: bool,
    seeding: bool,
    since: Instant,
    /// Member: bytes received from other members rather than the owner.
    from_members: u64,
}

impl Swarm {
    pub(super) fn member_links(&self) -> usize {
        self.links.values().filter(|l| !l.is_owner).count()
    }

    pub(super) fn bytes_from_members(&self) -> Option<u64> {
        (!self.i_own).then_some(self.from_members)
    }

    fn bytes_of(&self, have: &Bitfield) -> u64 {
        let ps = self.meta.piece_size;
        let n = have.len();
        if n == 0 {
            return 0;
        }
        // All pieces but the last are full-size.
        let last = sw::piece_len(self.layout.total, ps, n - 1);
        let full = have.count() as u64 - u64::from(have.get(n - 1));
        full * ps + if have.get(n - 1) { last } else { 0 }
    }

    fn downloading(&self) -> bool {
        !self.i_own && !self.seeding && !self.finishing
    }

    fn unrequest_from(&mut self, peer: &str) {
        self.requested.retain(|_, (p, _)| p != peer);
        self.endgame.retain(|_, (p, _)| p != peer);
        self.stale.retain(|(_, p)| p != peer);
    }

    /// `peer` was asked for `piece` (first request or endgame duplicate).
    fn asked(&self, piece: usize, peer: &str) -> bool {
        self.requested.get(&piece).is_some_and(|(p, _)| p == peer)
            || self.endgame.get(&piece).is_some_and(|(p, _)| p == peer)
    }
}

fn next_gen() -> u64 {
    use std::sync::atomic::AtomicU64;
    static G: AtomicU64 = AtomicU64::new(1);
    G.fetch_add(1, Ordering::Relaxed)
}

fn sign_ticket(node: &Node, swarm: &str, member: &str) -> String {
    hex::encode(
        node.secret
            .sign(&sw::ticket_bytes(swarm, member))
            .to_bytes(),
    )
}

fn ticket_ok(owner: &str, swarm: &str, member: &str, ticket: &str) -> bool {
    let Ok(owner) = owner.parse::<EndpointId>() else {
        return false;
    };
    let Ok(bytes) = hex::decode(ticket) else {
        return false;
    };
    let Ok(arr) = <[u8; 64]>::try_from(bytes.as_slice()) else {
        return false;
    };
    owner
        .verify(
            &sw::ticket_bytes(swarm, member),
            &iroh::Signature::from_bytes(&arr),
        )
        .is_ok()
}

// ---------------------------------------------------------------------------------------------
// Owner side
// ---------------------------------------------------------------------------------------------

/// Start seeding a build we are about to hand out to the transfers `tids`.
///
/// The transfers are tied to the swarm here, under the same lock: offers go out one by one
/// over the network, and until a transfer carries the swarm id the housekeeping tick would see
/// an owner swarm nobody needs and drop it — members accepting later got "раздача уже закрыта".
pub(super) fn host(
    node: &Shared,
    meta: &SwarmMeta,
    files: &[ManifestFile],
    sources: &[PathBuf],
    tids: &[&str],
) {
    let id = sw::swarm_id(meta, files);
    let mut inner = node.lock();
    for tid in tids {
        if let Some(t) = inner.transfers.get_mut(*tid)
            && !t.state.finished()
        {
            t.swarm = Some(id.clone());
        }
    }
    if inner.swarms.contains_key(&id) {
        return;
    }
    let layout = Layout::new(files);
    inner.swarms.insert(
        id.clone(),
        Swarm {
            id: id.clone(),
            owner: node.my_id.to_string(),
            i_own: true,
            have: Bitfield::full(meta.pieces.len()),
            meta: meta.clone(),
            files: files.to_vec(),
            layout,
            paths: sources.to_vec(),
            tid: None,
            recipients: Vec::new(),
            joined: Vec::new(),
            links: HashMap::new(),
            requested: HashMap::new(),
            endgame: HashMap::new(),
            stale: HashSet::new(),
            ticket: None,
            candidates: Vec::new(),
            dialing: HashSet::new(),
            staging: None,
            have_file: None,
            unsaved: 0,
            finishing: false,
            seeding: false,
            since: Instant::now(),
            from_members: 0,
        },
    );
    info!(swarm = %id, pieces = meta.pieces.len(), "hosting swarm");
}

/// A recipient accepted a swarm offer: register it, give it a ticket and sources.
pub(super) fn on_recipient(node: &Shared, peer: &str, tid: &str) {
    let mut inner = node.lock();
    let Some(sid) = inner.transfers.get(tid).and_then(|t| t.swarm.clone()) else {
        return;
    };
    let session = inner
        .peers
        .get(peer)
        .and_then(|p| p.session.as_ref())
        .map(|s| (s.tx.clone(), s.conn.clone()));
    let Some((tx, conn)) = session else {
        return;
    };
    if !inner.swarms.contains_key(&sid) {
        drop(inner);
        node.fail_transfer(tid, "раздача уже закрыта — выдайте сборку ещё раз".into());
        return;
    }
    if let Some(t) = inner.transfers.get_mut(tid) {
        t.state = TState::Active;
        t.transferred = 0;
        t.last_sample = (Instant::now(), 0);
    }
    let s = inner.swarms.get_mut(&sid).unwrap();
    s.recipients.retain(|(p, _)| p != peer);
    s.recipients.push((peer.to_string(), tid.to_string()));
    if !s.joined.iter().any(|p| p == peer) {
        s.joined.push(peer.to_string());
    }
    let n = s.meta.pieces.len();
    s.links.insert(
        peer.to_string(),
        Link {
            tx: tx.clone(),
            conn,
            have: Bitfield::new(n),
            inflight: 0,
            is_owner: false,
            via_session: true,
            busy_until: Instant::now(),
            link_gen: next_gen(),
        },
    );
    // Newest first: they are the ones who still need peers the most.
    let peers: Vec<String> = s
        .joined
        .iter()
        .rev()
        .filter(|p| *p != peer)
        .take(ANNOUNCE_PEERS)
        .cloned()
        .collect();
    let others: Vec<(String, mpsc::UnboundedSender<Msg>)> = s
        .links
        .iter()
        .filter(|(k, _)| *k != peer)
        .map(|(k, l)| (k.clone(), l.tx.clone()))
        .collect();
    let have = s.have.to_hex();
    drop(inner);
    let _ = tx.send(Msg::SwarmJoin {
        swarm: sid.clone(),
        ticket: sign_ticket(node, &sid, peer),
        peers,
    });
    let _ = tx.send(Msg::Have {
        swarm: sid.clone(),
        bits: have,
    });
    // Tell everybody else about the newcomer so the smaller id of each pair can dial.
    for (k, otx) in others {
        let _ = otx.send(Msg::SwarmJoin {
            swarm: sid.clone(),
            ticket: sign_ticket(node, &sid, &k),
            peers: vec![peer.to_string()],
        });
    }
    node.changed();
}

/// A recipient finished (or gave up): it leaves the queue, everybody behind moves up.
pub(super) fn recipient_finished(inner: &mut Inner, peer: &str, tid: &str) {
    for s in inner.swarms.values_mut() {
        if s.i_own {
            s.recipients.retain(|(p, t)| !(p == peer && t == tid));
        }
    }
}

/// Bandwidth weight of `peer` in our swarms: by its position in the queue.
fn owner_weight(s: &Swarm, peer: &str) -> f64 {
    match s.recipients.iter().position(|(p, _)| p == peer) {
        Some(pos) => sw::queue_weight(pos),
        // Finished members asking for a piece they lost get the lowest priority.
        None => sw::queue_weight(usize::MAX),
    }
}

// ---------------------------------------------------------------------------------------------
// Member side
// ---------------------------------------------------------------------------------------------

/// Accepting a swarm offer: set up the staging files and the link to the owner.
pub(super) fn join(
    node: &Shared,
    tid: &str,
    owner: &str,
    staging: PathBuf,
    files: Vec<ManifestFile>,
    meta: SwarmMeta,
) -> Result<()> {
    let sid = sw::swarm_id(&meta, &files);
    let mut paths = Vec::with_capacity(files.len());
    for f in &files {
        paths.push(staging.join(files::safe_relative(&f.path)?));
    }
    let res = sw::preallocate(&paths, &files);
    if let Err(e) = res {
        node.fail_transfer(tid, format!("не удалось подготовить место: {e:#}"));
        return Err(e);
    }
    let n = meta.pieces.len();
    let have_file = staging.with_extension("have");
    let have = std::fs::read_to_string(&have_file)
        .ok()
        .and_then(|s| Bitfield::from_hex(s.trim(), n))
        .unwrap_or_else(|| Bitfield::new(n));

    let mut inner = node.lock();
    let session = inner
        .peers
        .get(owner)
        .and_then(|p| p.session.as_ref())
        .map(|s| (s.tx.clone(), s.conn.clone()))
        .context("нет соединения с владельцем")?;
    // A previous attempt at the same build (e.g. sent again after an error) is replaced.
    if let Some(old) = inner.swarms.remove(&sid) {
        close_links(&old);
    }
    let layout = Layout::new(&files);
    let mut s = Swarm {
        id: sid.clone(),
        owner: owner.to_string(),
        i_own: false,
        meta,
        files,
        layout,
        paths,
        have,
        tid: Some(tid.to_string()),
        recipients: Vec::new(),
        joined: Vec::new(),
        links: HashMap::new(),
        requested: HashMap::new(),
        endgame: HashMap::new(),
        stale: HashSet::new(),
        ticket: None,
        candidates: Vec::new(),
        dialing: HashSet::new(),
        staging: Some(staging),
        have_file: Some(have_file),
        unsaved: 0,
        finishing: false,
        seeding: false,
        since: Instant::now(),
        from_members: 0,
    };
    s.links.insert(
        owner.to_string(),
        Link {
            tx: session.0.clone(),
            conn: session.1,
            have: Bitfield::new(n),
            inflight: 0,
            is_owner: true,
            via_session: true,
            busy_until: Instant::now(),
            link_gen: next_gen(),
        },
    );
    let bytes = s.bytes_of(&s.have);
    let bits = s.have.to_hex();
    let offsets = vec![0; s.files.len()];
    inner.swarms.insert(sid.clone(), s);
    if let Some(t) = inner.transfers.get_mut(tid) {
        t.swarm = Some(sid.clone());
        t.transferred = bytes;
        t.last_sample = (Instant::now(), bytes);
    }
    drop(inner);
    session
        .0
        .send(Msg::Accept {
            id: tid.to_string(),
            offsets,
            swarm: true,
        })
        .map_err(|_| anyhow!("соединение закрыто"))?;
    let _ = session.0.send(Msg::Have {
        swarm: sid.clone(),
        bits,
    });
    node.changed();
    // A resumed download may already be complete.
    check_complete(node, &sid);
    Ok(())
}

/// Request pieces: rarest first, from members before the owner.
fn schedule(node: &Shared, sid: &str) {
    let mut inner = node.lock();
    let Some(s) = inner.swarms.get_mut(sid) else {
        return;
    };
    if !s.downloading() {
        return;
    }
    let now = Instant::now();
    // Give up on requests that never arrived.
    let expired: Vec<(usize, String)> = s
        .requested
        .iter()
        .filter(|(_, (_, at))| now.duration_since(*at) > sw::REQUEST_TIMEOUT)
        .map(|(i, (p, _))| (*i, p.clone()))
        .collect();
    for (i, p) in expired {
        s.requested.remove(&i);
        if let Some(l) = s.links.get_mut(&p) {
            l.inflight = l.inflight.saturating_sub(1);
            l.busy_until = now + BUSY_BACKOFF;
        }
    }
    let expired: Vec<(usize, String)> = s
        .endgame
        .iter()
        .filter(|(_, (_, at))| now.duration_since(*at) > sw::REQUEST_TIMEOUT)
        .map(|(i, (p, _))| (*i, p.clone()))
        .collect();
    for (i, p) in expired {
        s.endgame.remove(&i);
        if let Some(l) = s.links.get_mut(&p) {
            l.inflight = l.inflight.saturating_sub(1);
            l.busy_until = now + BUSY_BACKOFF;
        }
    }
    let budget = sw::INFLIGHT_TOTAL.saturating_sub(s.requested.len());
    let picks = {
        let mut infos: Vec<LinkInfo<'_>> = s
            .links
            .iter()
            .map(|(k, l)| {
                let cap = if l.is_owner {
                    sw::INFLIGHT_FROM_OWNER
                } else {
                    sw::INFLIGHT_PER_LINK
                };
                LinkInfo {
                    key: k,
                    have: &l.have,
                    free: if l.busy_until > now {
                        0
                    } else {
                        cap.saturating_sub(l.inflight)
                    },
                    is_owner: l.is_owner,
                }
            })
            .collect();
        let requested = &s.requested;
        let endgame = &s.endgame;
        sw::pick(
            &s.have,
            &|i| requested.contains_key(&i) || endgame.contains_key(&i),
            &mut infos,
            budget,
        )
    };
    let endgame_on =
        picks.is_empty() && s.have.len() - s.have.count() <= s.requested.len() + s.endgame.len();
    for (piece, key) in picks {
        if let Some(l) = s.links.get_mut(&key)
            && l.tx
                .send(Msg::Request {
                    swarm: sid.to_string(),
                    piece: piece as u32,
                })
                .is_ok()
        {
            l.inflight += 1;
            s.requested.insert(piece, (key, now));
        }
    }
    if endgame_on {
        let slow: Vec<(usize, String)> = s
            .requested
            .iter()
            .filter(|(i, (_, at))| {
                now.duration_since(*at) > ENDGAME_AFTER && !s.endgame.contains_key(i)
            })
            .map(|(i, (p, _))| (*i, p.clone()))
            .collect();
        for (piece, first) in slow {
            let second = s
                .links
                .iter()
                .filter(|(k, l)| {
                    **k != first
                        && l.have.get(piece)
                        && l.busy_until <= now
                        && l.inflight
                            < if l.is_owner {
                                sw::INFLIGHT_FROM_OWNER
                            } else {
                                sw::INFLIGHT_PER_LINK
                            }
                })
                .min_by_key(|(_, l)| (l.is_owner, l.inflight))
                .map(|(k, _)| k.clone());
            let Some(key) = second else { continue };
            if let Some(l) = s.links.get_mut(&key)
                && l.tx
                    .send(Msg::Request {
                        swarm: sid.to_string(),
                        piece: piece as u32,
                    })
                    .is_ok()
            {
                l.inflight += 1;
                s.endgame.insert(piece, (key, now));
            }
        }
    }
}

/// Open links to members from the tracker list (we dial only peers with a larger id).
fn dial_more(node: &Shared, sid: &str) {
    let targets: Vec<String> = {
        let mut inner = node.lock();
        let Some(s) = inner.swarms.get_mut(sid) else {
            return;
        };
        if s.i_own || s.ticket.is_none() {
            return;
        }
        let outgoing = s.dialing.len()
            + s.links
                .iter()
                .filter(|(k, l)| !l.via_session && node.my_id.to_string() < **k)
                .count();
        let room = sw::MAX_DIAL_LINKS
            .saturating_sub(outgoing)
            .min(sw::MAX_LINKS.saturating_sub(s.links.len() + s.dialing.len()));
        let me = node.my_id.to_string();
        let mut pool: Vec<String> = s
            .candidates
            .iter()
            .filter(|c| **c > me && !s.links.contains_key(*c) && !s.dialing.contains(*c))
            .cloned()
            .collect();
        use rand::seq::SliceRandom;
        pool.shuffle(&mut rand::rng());
        pool.truncate(room);
        for p in &pool {
            s.dialing.insert(p.clone());
        }
        pool
    };
    for peer in targets {
        tokio::spawn(dial_link(node.clone(), sid.to_string(), peer));
    }
}

async fn dial_link(node: Shared, sid: String, peer: String) {
    let res: Result<(Connection, SendStream, RecvStream)> = async {
        let id: EndpointId = peer.parse()?;
        let ticket = node
            .lock()
            .swarms
            .get(&sid)
            .and_then(|s| s.ticket.clone())
            .context("нет билета")?;
        let conn = tokio::time::timeout(LINK_HANDSHAKE, net::dial_swarm(&node.endpoint, id))
            .await
            .map_err(|_| anyhow!("таймаут"))??;
        let (mut send, mut recv) = conn.open_bi().await?;
        proto::write_frame(
            &mut send,
            &Msg::SwarmHello {
                swarm: sid.clone(),
                ticket,
            },
        )
        .await?;
        let reply: Option<Msg> = tokio::time::timeout(LINK_HANDSHAKE, proto::read_frame(&mut recv))
            .await
            .map_err(|_| anyhow!("таймаут"))??;
        match reply {
            Some(Msg::SwarmWelcome { swarm }) if swarm == sid => Ok((conn, send, recv)),
            _ => {
                conn.close(1u32.into(), b"refused");
                bail!("участник не принял соединение")
            }
        }
    }
    .await;
    if let Some(s) = node.lock().swarms.get_mut(&sid) {
        s.dialing.remove(&peer);
        if res.is_err() {
            // Do not hammer a member that is unreachable; the owner re-announces newcomers.
            s.candidates.retain(|c| *c != peer);
        }
    }
    match res {
        Ok((conn, send, recv)) => run_link(node, sid, peer, conn, send, recv).await,
        Err(e) => info!("swarm dial {peer} failed: {e:#}"),
    }
}

/// Another member connects to us with its ticket.
pub(super) async fn handle_swarm_incoming(node: Shared, conn: Connection) -> Result<()> {
    let peer = conn.remote_id().to_string();
    let (mut send, mut recv) = tokio::time::timeout(LINK_HANDSHAKE, conn.accept_bi())
        .await
        .context("timeout")??;
    let hello: Option<Msg> = tokio::time::timeout(LINK_HANDSHAKE, proto::read_frame(&mut recv))
        .await
        .context("timeout")??;
    let Some(Msg::SwarmHello { swarm, ticket }) = hello else {
        conn.close(1u32.into(), b"expected hello");
        bail!("expected swarm hello");
    };
    let ok = {
        let inner = node.lock();
        match inner.swarms.get(&swarm) {
            Some(s) => {
                !s.i_own
                    && s.links.len() < sw::MAX_LINKS
                    && !s.links.contains_key(&peer)
                    && peer != s.owner
                    && ticket_ok(&s.owner, &swarm, &peer, &ticket)
            }
            None => false,
        }
    };
    if !ok {
        conn.close(1u32.into(), b"refused");
        return Ok(());
    }
    proto::write_frame(
        &mut send,
        &Msg::SwarmWelcome {
            swarm: swarm.clone(),
        },
    )
    .await?;
    run_link(node, swarm, peer, conn, send, recv).await;
    Ok(())
}

/// One member-to-member link: bitfields, requests and pieces in both directions.
async fn run_link(
    node: Shared,
    sid: String,
    peer: String,
    conn: Connection,
    send: SendStream,
    mut recv: RecvStream,
) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let link_gen = next_gen();
    {
        let mut inner = node.lock();
        let Some(s) = inner.swarms.get_mut(&sid) else {
            conn.close(0u32.into(), b"gone");
            return;
        };
        if s.links.contains_key(&peer) || s.links.len() >= sw::MAX_LINKS {
            conn.close(1u32.into(), b"duplicate");
            return;
        }
        let n = s.meta.pieces.len();
        let _ = tx.send(Msg::Have {
            swarm: sid.clone(),
            bits: s.have.to_hex(),
        });
        s.links.insert(
            peer.clone(),
            Link {
                tx,
                conn: conn.clone(),
                have: Bitfield::new(n),
                inflight: 0,
                is_owner: false,
                via_session: false,
                busy_until: Instant::now(),
                link_gen,
            },
        );
    }
    node.changed();
    let writer = tokio::spawn(async move {
        let mut send = send;
        while let Some(m) = rx.recv().await {
            if proto::write_frame(&mut send, &m).await.is_err() {
                break;
            }
        }
        let _ = send.finish();
    });
    let uni = {
        let node = node.clone();
        let conn = conn.clone();
        let peer = peer.clone();
        let sid = sid.clone();
        tokio::spawn(async move {
            while let Ok(mut stream) = conn.accept_uni().await {
                let node = node.clone();
                let peer = peer.clone();
                let sid = sid.clone();
                tokio::spawn(async move {
                    let header: Result<Option<DataHeader>> = proto::read_frame(&mut stream).await;
                    match header {
                        Ok(Some(DataHeader {
                            swarm: Some(s),
                            piece: Some(p),
                            ..
                        })) if s == sid => {
                            if let Err(e) = receive_piece(&node, &peer, &s, p, stream).await {
                                warn!("swarm piece from {peer}: {e:#}");
                            }
                        }
                        _ => {}
                    }
                });
            }
        })
    };
    while let Ok(Some(m)) = proto::read_frame::<_, Msg>(&mut recv).await {
        // Over a swarm link only swarm messages about this very swarm are allowed.
        let same = match &m {
            Msg::Have { swarm, .. }
            | Msg::HaveOne { swarm, .. }
            | Msg::Request { swarm, .. }
            | Msg::Busy { swarm, .. } => *swarm == sid,
            _ => false,
        };
        if !same || handle(&node, &peer, m, false).is_err() {
            break;
        }
    }
    writer.abort();
    uni.abort();
    conn.close(0u32.into(), b"done");
    {
        let mut inner = node.lock();
        if let Some(s) = inner.swarms.get_mut(&sid)
            && s.links.get(&peer).is_some_and(|l| l.link_gen == link_gen)
        {
            s.links.remove(&peer);
            s.unrequest_from(&peer);
        }
    }
    node.changed();
    schedule(&node, &sid);
}

/// Swarm messages arriving over the main session (owner ↔ member).
pub(super) fn on_msg(node: &Shared, peer: &str, msg: Msg) -> Result<()> {
    handle(node, peer, msg, true)
}

fn handle(node: &Shared, peer: &str, msg: Msg, via_session: bool) -> Result<()> {
    match msg {
        Msg::SwarmJoin {
            swarm,
            ticket,
            peers,
        } => {
            if !via_session {
                bail!("билет не от владельца");
            }
            {
                let mut inner = node.lock();
                let me = node.my_id.to_string();
                let Some(s) = inner.swarms.get_mut(&swarm) else {
                    return Ok(());
                };
                if s.i_own || s.owner != peer || !ticket_ok(&s.owner, &swarm, &me, &ticket) {
                    return Ok(());
                }
                s.ticket = Some(ticket);
                for p in peers.into_iter().take(ANNOUNCE_PEERS) {
                    let valid = p.parse::<EndpointId>().is_ok() && p != me && p != s.owner;
                    if valid && !s.candidates.contains(&p) {
                        s.candidates.push(p);
                    }
                }
                let extra = s.candidates.len().saturating_sub(MAX_CANDIDATES);
                s.candidates.drain(..extra);
            }
            dial_more(node, &swarm);
        }
        Msg::Have { swarm, bits } => {
            let progress = {
                let mut inner = node.lock();
                let Some(s) = inner.swarms.get_mut(&swarm) else {
                    return Ok(());
                };
                let n = s.meta.pieces.len();
                let Some(b) = Bitfield::from_hex(&bits, n) else {
                    bail!("неверный список кусков");
                };
                let Some(l) = s.links.get_mut(peer) else {
                    return Ok(());
                };
                if via_session != l.via_session {
                    return Ok(());
                }
                l.have = b;
                owner_progress(s, peer)
            };
            apply_progress(node, progress);
            schedule(node, &swarm);
        }
        Msg::HaveOne { swarm, piece } => {
            let progress = {
                let mut inner = node.lock();
                let Some(s) = inner.swarms.get_mut(&swarm) else {
                    return Ok(());
                };
                let Some(l) = s.links.get_mut(peer) else {
                    return Ok(());
                };
                if via_session != l.via_session {
                    return Ok(());
                }
                l.have.set(piece as usize);
                owner_progress(s, peer)
            };
            apply_progress(node, progress);
            schedule(node, &swarm);
        }
        Msg::Request { swarm, piece } => serve(node, peer, &swarm, piece as usize, via_session),
        Msg::Busy { swarm, piece } => {
            {
                let mut inner = node.lock();
                let Some(s) = inner.swarms.get_mut(&swarm) else {
                    return Ok(());
                };
                let piece = piece as usize;
                if s.asked(piece, peer) {
                    if s.requested.get(&piece).is_some_and(|(p, _)| p == peer) {
                        s.requested.remove(&piece);
                    } else {
                        s.endgame.remove(&piece);
                    }
                    if let Some(l) = s.links.get_mut(peer) {
                        l.inflight = l.inflight.saturating_sub(1);
                        l.busy_until = Instant::now() + BUSY_BACKOFF;
                    }
                }
            }
            schedule(node, &swarm);
        }
        _ => {}
    }
    Ok(())
}

/// Owner: a recipient's bitfield changed → show its real progress (from anybody, not just us).
fn owner_progress(s: &Swarm, peer: &str) -> Option<(String, u64)> {
    if !s.i_own {
        return None;
    }
    let tid = s.recipients.iter().find(|(p, _)| p == peer)?.1.clone();
    Some((tid, s.bytes_of(&s.links.get(peer)?.have)))
}

fn apply_progress(node: &Shared, p: Option<(String, u64)>) {
    if let Some((tid, bytes)) = p {
        if let Some(t) = node.lock().transfers.get_mut(&tid)
            && !t.state.finished()
        {
            t.transferred = bytes;
        }
        node.changed();
    }
}

/// Send a piece we hold to `peer`, or say we are busy.
fn serve(node: &Shared, peer: &str, sid: &str, piece: usize, via_session: bool) {
    let job = {
        let inner = node.lock();
        let Some(s) = inner.swarms.get(sid) else {
            return;
        };
        let Some(l) = s.links.get(peer) else {
            return;
        };
        if l.via_session != via_session {
            return;
        }
        let busy = |tx: &mpsc::UnboundedSender<Msg>| {
            let _ = tx.send(Msg::Busy {
                swarm: sid.to_string(),
                piece: piece as u32,
            });
        };
        if !s.have.get(piece) || s.finishing {
            busy(&l.tx);
            return;
        }
        let slots = if s.i_own {
            &node.owner_uploads
        } else {
            &node.member_uploads
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            busy(&l.tx);
            return;
        };
        let weight = s.i_own.then(|| owner_weight(s, peer));
        (
            permit,
            l.conn.clone(),
            l.tx.clone(),
            s.paths.clone(),
            s.layout.clone(),
            s.meta.piece_size,
            weight,
        )
    };
    let (permit, conn, tx, paths, layout, ps, weight) = job;
    let node = node.clone();
    let peer = peer.to_string();
    let sid = sid.to_string();
    tokio::spawn(async move {
        let _permit = permit;
        let res: Result<()> = async {
            let data =
                tokio::task::spawn_blocking(move || sw::read_piece(&paths, &layout, ps, piece))
                    .await??;
            let mut stream = conn.open_uni().await?;
            proto::write_frame(
                &mut stream,
                &DataHeader {
                    id: String::new(),
                    swarm: Some(sid.clone()),
                    piece: Some(piece as u32),
                },
            )
            .await?;
            for chunk in data.chunks(SEND_CHUNK) {
                if let Some(w) = weight {
                    let wait = node.pacer.reserve(&peer, w, chunk.len() as u64);
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                }
                stream.write_all(chunk).await?;
            }
            stream.finish()?;
            Ok(())
        }
        .await;
        if let Err(e) = res {
            info!("serving piece {piece} to {peer} failed: {e:#}");
            let _ = tx.send(Msg::Busy {
                swarm: sid,
                piece: piece as u32,
            });
        }
    });
}

/// A piece arrives (over the session from the owner or over a swarm link).
pub(super) async fn receive_piece(
    node: &Shared,
    peer: &str,
    sid: &str,
    piece: u32,
    mut stream: RecvStream,
) -> Result<()> {
    let piece = piece as usize;
    let (len, expect, paths, layout, ps) = {
        let mut inner = node.lock();
        let s = inner.swarms.get_mut(sid).context("неизвестная раздача")?;
        // A losing endgame copy: the piece already came from someone else.
        if s.stale.remove(&(piece, peer.to_string())) {
            drop(inner);
            let _ = stream.stop(0u32.into());
            return Ok(());
        }
        if !s.downloading() || !s.asked(piece, peer) {
            bail!("кусок {piece} не запрашивался у этого участника");
        }
        (
            sw::piece_len(s.layout.total, s.meta.piece_size, piece) as usize,
            s.meta.pieces[piece].clone(),
            s.paths.clone(),
            s.layout.clone(),
            s.meta.piece_size,
        )
    };
    let res: Result<()> = async {
        let mut data = vec![0u8; len];
        stream
            .read_exact(&mut data)
            .await
            .context("кусок оборвался")?;
        let mut extra = [0u8; 1];
        if stream.read(&mut extra).await?.unwrap_or(0) != 0 {
            bail!("лишние данные после куска");
        }
        tokio::task::spawn_blocking(move || -> Result<()> {
            if blake3::hash(&data).to_hex().as_str() != expect {
                bail!("хеш куска {piece} не совпал");
            }
            sw::write_piece(&paths, &layout, ps, piece, &data)
        })
        .await??;
        Ok(())
    }
    .await;

    let (announce, save) = {
        let mut inner = node.lock();
        let Some(s) = inner.swarms.get_mut(sid) else {
            return Ok(());
        };
        if res.is_ok() && s.have.get(piece) {
            // Both endgame copies were in flight; the other one won and already freed our slot.
            s.stale.remove(&(piece, peer.to_string()));
            return Ok(());
        }
        if res.is_ok() {
            // The other copy (endgame) is no longer needed: free its slot now, drop it on arrival.
            for e in [s.requested.remove(&piece), s.endgame.remove(&piece)]
                .into_iter()
                .flatten()
            {
                if e.0 != peer {
                    if let Some(l) = s.links.get_mut(&e.0) {
                        l.inflight = l.inflight.saturating_sub(1);
                    }
                    s.stale.insert((piece, e.0));
                }
            }
        } else if s.requested.get(&piece).is_some_and(|(p, _)| p == peer) {
            s.requested.remove(&piece);
        } else if s.endgame.get(&piece).is_some_and(|(p, _)| p == peer) {
            s.endgame.remove(&piece);
        }
        if let Some(l) = s.links.get_mut(peer) {
            l.inflight = l.inflight.saturating_sub(1);
            if res.is_err() {
                l.busy_until = Instant::now() + BUSY_BACKOFF * 5;
            }
        }
        if res.is_ok() {
            s.have.set(piece);
            s.unsaved += 1;
            if s.links.get(peer).is_some_and(|l| !l.is_owner) {
                s.from_members += len as u64;
            }
        }
        let announce: Vec<mpsc::UnboundedSender<Msg>> = if res.is_ok() {
            s.links.values().map(|l| l.tx.clone()).collect()
        } else {
            Vec::new()
        };
        let save = (s.unsaved >= 16 || s.have.complete())
            .then(|| {
                s.unsaved = 0;
                s.have_file.clone().map(|f| (f, s.have.to_hex()))
            })
            .flatten();
        let bytes = s.bytes_of(&s.have);
        if let Some(tid) = s.tid.clone()
            && let Some(t) = inner.transfers.get_mut(&tid)
            && !t.state.finished()
        {
            t.transferred = bytes;
        }
        (announce, save)
    };
    for tx in announce {
        let _ = tx.send(Msg::HaveOne {
            swarm: sid.to_string(),
            piece: piece as u32,
        });
    }
    if let Some((f, bits)) = save {
        let _ = std::fs::write(f, bits);
    }
    node.changed();
    if let Err(e) = res {
        warn!("piece {piece} from {peer} rejected: {e:#}");
    }
    check_complete(node, sid);
    schedule(node, sid);
    Ok(())
}

/// All pieces are here: verify the files, publish them and keep seeding from there.
fn check_complete(node: &Shared, sid: &str) {
    let job = {
        let mut inner = node.lock();
        let Some(s) = inner.swarms.get_mut(sid) else {
            return;
        };
        if !s.downloading() || !s.have.complete() {
            return;
        }
        s.finishing = true;
        let tid = s.tid.clone().unwrap_or_default();
        let owner = s.owner.clone();
        let files = s.files.clone();
        let staging = s.staging.clone();
        let have_file = s.have_file.clone();
        let dl = PathBuf::from(&inner.settings.download_dir);
        let raw = inner
            .transfers
            .get(&tid)
            .and_then(|t| t.manifest_raw.clone());
        (tid, owner, files, staging, have_file, dl, raw)
    };
    let (tid, owner, files, staging, have_file, dl, raw) = job;
    let node = node.clone();
    let sid = sid.to_string();
    tokio::spawn(async move {
        let Some(staging) = staging else {
            return;
        };
        let res = verify_and_publish(&node, &tid, &files, &staging, &dl, raw).await;
        if let Some(f) = &have_file {
            let _ = std::fs::remove_file(f);
        }
        if let Some(parent) = staging.parent() {
            let _ = std::fs::remove_dir(parent);
        }
        {
            let mut inner = node.lock();
            if let Some(s) = inner.swarms.get_mut(&sid) {
                s.finishing = false;
                match &res {
                    Ok((_, finals)) => {
                        s.paths = finals.clone();
                        s.seeding = true;
                        s.staging = None;
                        s.have_file = None;
                        s.since = Instant::now();
                    }
                    Err(_) => {
                        // A file did not match its signed hash: the swarm data is bad, start over.
                        if let Some(old) = inner.swarms.remove(&sid) {
                            close_links(&old);
                        }
                    }
                }
            }
            if let Some(t) = inner.transfers.get_mut(&tid) {
                t.receiving = false;
            }
        }
        report_received(&node, &owner, &tid, res).await;
        trim_seeding(&node);
    });
}

fn trim_seeding(node: &Shared) {
    let mut inner = node.lock();
    let mut seeding: Vec<(Instant, String)> = inner
        .swarms
        .values()
        .filter(|s| s.seeding)
        .map(|s| (s.since, s.id.clone()))
        .collect();
    if seeding.len() <= MAX_SEEDING {
        return;
    }
    seeding.sort();
    let extra = seeding.len() - MAX_SEEDING;
    for (_, id) in seeding.into_iter().take(extra) {
        if let Some(s) = inner.swarms.remove(&id) {
            close_links(&s);
        }
    }
}

fn close_links(s: &Swarm) {
    for l in s.links.values() {
        if !l.via_session {
            l.conn.close(0u32.into(), b"closed");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Housekeeping
// ---------------------------------------------------------------------------------------------

/// A session with `peer` ended: drop its session links. Returns member transfers that keep
/// running because other members can still supply the pieces.
pub(super) fn on_link_gone(inner: &mut Inner, peer: &str, session: bool) -> HashSet<String> {
    let mut keep = HashSet::new();
    for s in inner.swarms.values_mut() {
        if s.links.get(peer).is_some_and(|l| l.via_session == session) {
            s.links.remove(peer);
            s.unrequest_from(peer);
        }
        if s.i_own {
            s.recipients.retain(|(p, _)| p != peer);
        } else if s.owner == peer
            && let Some(tid) = &s.tid
            && (s.seeding || s.finishing || s.links.values().any(|l| !l.is_owner))
        {
            keep.insert(tid.clone());
        }
    }
    keep
}

/// Remove swarms whose transfer was cancelled or failed, and owner swarms nobody needs any more.
pub(super) fn drop_cancelled(inner: &mut Inner) {
    let mut gone = Vec::new();
    for (id, s) in &inner.swarms {
        let dead = if s.i_own {
            let pending = inner
                .transfers
                .values()
                .any(|t| t.swarm.as_deref() == Some(id.as_str()) && !t.state.finished());
            !pending && s.recipients.is_empty()
        } else if s.seeding || s.finishing {
            false
        } else {
            match s.tid.as_ref().and_then(|t| inner.transfers.get(t)) {
                Some(t) => t.state.finished() || t.cancel.load(Ordering::SeqCst),
                None => true,
            }
        };
        if dead {
            gone.push(id.clone());
        }
    }
    for id in gone {
        if let Some(s) = inner.swarms.remove(&id) {
            close_links(&s);
        }
    }
}

/// Once a second: retry timed-out requests, open more member links, drop dead swarms.
pub(super) async fn tick_loop(node: Shared) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tick.tick().await;
        let ids: Vec<String> = {
            let mut inner = node.lock();
            drop_cancelled(&mut inner);
            inner.swarms.keys().cloned().collect()
        };
        for id in ids {
            schedule(&node, &id);
            dial_more(&node, &id);
        }
    }
}

#[allow(dead_code)]
fn _assert_send(node: Arc<Node>) {
    fn is_send<T: Send>(_: T) {}
    is_send(tick_loop(node));
}
