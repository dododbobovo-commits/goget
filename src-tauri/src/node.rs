//! The GoGet node: owns the iroh endpoint, all peer sessions and transfers, and publishes a
//! snapshot of its state to the UI whenever something changes.
//!
//! Favourites: typing an id (or scanning a QR code) sends a *friend request*; once the other side
//! accepts, both have each other in favourites. From favourites a user starts a one-to-one
//! meeting (1P21P: chat and files) or invites the person into a room.
//!
//! Rooms: a node creates rooms with a name and a number of slots (up to [`MAX_ROOM_MEMBERS`]) and
//! invites favourites into them. Invitees accept or decline. The owner renames, deletes, invites and
//! removes members, and hands out builds to one, several or all members. Builds handed out in a room
//! travel through the swarm protocol (see [`crate::swarm`]): members fetch pieces from each other,
//! the owner splits its upload by queue position. At most [`MAX_PEERS`] sessions are open at once.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{Endpoint, EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};
use tracing::{info, warn};

use crate::files;
use crate::net;
use crate::proto::{
    self, BuildInfo, DataHeader, Intent, InviteInfo, MAX_CHAT_LEN, MAX_NAME_LEN, Manifest,
    ManifestFile, Msg, PROTOCOL_VERSION, SwarmMeta, Verdict,
};
use crate::sas;
use crate::store::{self, Contact, Contacts, JoinedRoom, MemberStatus, OwnedRoom, Rooms, Settings};
use crate::swarm::{self as sw, Pacer};

#[path = "node_swarm.rs"]
mod swarm_net;
use swarm_net::Swarm;

/// Hard limit of simultaneously connected (or connecting / knocking) peers per node.
pub const MAX_PEERS: usize = 100;
/// Hard limit of members (invited + joined) per room.
pub const MAX_ROOM_MEMBERS: usize = 100;
/// Unanswered room invitations we keep (invite-flood protection).
const MAX_PENDING_INVITES: usize = 50;
/// Concurrent outgoing uploads; the rest wait in a queue so 100 recipients do not thrash the disk.
pub const UPLOAD_SLOTS: usize = 6;
/// Unanswered offers a single peer may have pending with us (offer-flood protection).
const MAX_PENDING_OFFERS_PER_PEER: usize = 20;
/// Unanswered friend requests we keep (request-flood protection).
const MAX_PENDING_FRIEND_REQUESTS: usize = 50;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const USER_DECISION_TIMEOUT: Duration = Duration::from_secs(120);
/// A friend request waits longer: the other person may not be looking at the screen.
const FRIEND_DECISION_TIMEOUT: Duration = Duration::from_secs(600);
const CHUNK: usize = 256 * 1024;
const MAX_MESSAGES: usize = 200;
/// App version announced in Hello/Welcome.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Auto-reconnect to room partners: first retry after this, doubling up to `RECONNECT_MAX`.
const RECONNECT_BASE: Duration = Duration::from_secs(10);
const RECONNECT_MAX: Duration = Duration::from_secs(300);
/// At most this many automatic dials start per tick (an owner of 100 members must not dial
/// them all at once).
const RECONNECT_BURST: usize = 8;
const OUTDATED: &str = "outdated";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Views sent to the UI (camelCase JSON)
// ---------------------------------------------------------------------------------------------

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ChatView {
    from_me: bool,
    text: String,
    ts: i64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InviteView {
    room_id: String,
    name: String,
    /// Peer who invited us (the room owner).
    from: String,
    members: u32,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MemberView {
    id: String,
    status: MemberStatus,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OwnedRoomView {
    id: String,
    name: String,
    created: i64,
    max_members: u32,
    members: Vec<MemberView>,
    give_latest: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PeerView {
    id: String,
    name: String,
    state: &'static str,
    sas: Vec<String>,
    verified: bool,
    is_contact: bool,
    path: String,
    messages: Vec<ChatView>,
    last_error: Option<String>,
    favorite: bool,
    /// Set while this peer is knocking with a room invitation.
    invite: Option<InviteInfo>,
    /// What an incoming knock asks for: "meet" | "room" | "connect" (older clients).
    knock: Option<&'static str>,
    /// This peer asks to be added to favourites.
    friend_request: bool,
    /// We sent this peer a friend request and wait for the answer.
    friend_pending: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct TransferView {
    id: String,
    peer_id: String,
    outgoing: bool,
    name: String,
    file_count: usize,
    total: u64,
    transferred: u64,
    bytes_per_sec: f64,
    state: TState,
    error: Option<String>,
    manifest_hash: Option<String>,
    signature_ok: Option<bool>,
    saved_path: Option<String>,
    created_at: i64,
    /// Transfers created by one "send to many" share a batch id.
    batch: Option<String>,
    room: Option<String>,
    /// Swarm transfers: how many other members this node exchanges pieces with right now.
    swarm_links: Option<usize>,
    /// Swarm downloads: bytes that came from other members instead of the owner.
    from_peers: Option<u64>,
    /// Answer to this build (test results): received (outgoing) or given by us (incoming).
    feedback: Option<FeedbackRec>,
    /// Attachments to an answer: id of the build they answer.
    reply_to: Option<String>,
    build: Option<BuildInfo>,
}

/// A tester's answer to a build.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackRec {
    verdict: Verdict,
    text: String,
    ts: i64,
    /// Our own answer reached the session (false = waits for the next connection).
    #[serde(default)]
    delivered: bool,
}

/// Finished transfer kept across restarts (`history.json`).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryRec {
    id: String,
    peer: String,
    outgoing: bool,
    name: String,
    file_count: usize,
    total: u64,
    state: TState,
    error: Option<String>,
    manifest_hash: Option<String>,
    saved_path: Option<String>,
    created_at: i64,
    batch: Option<String>,
    room: Option<String>,
    #[serde(default)]
    reply_to: Option<String>,
    #[serde(default)]
    feedback: Option<FeedbackRec>,
    #[serde(default)]
    build: Option<BuildInfo>,
    /// Outgoing room hand-outs: where the build came from, so a newcomer can get it later.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    src: Vec<String>,
}

/// Room hand-out waiting for an offline member (`pending.json`).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingRec {
    id: String,
    peer: String,
    name: String,
    paths: Vec<String>,
    room: Option<String>,
    batch: Option<String>,
    created_at: i64,
    #[serde(default)]
    build: Option<BuildInfo>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AppStateView {
    online: bool,
    home_relay: Option<String>,
    max_peers: usize,
    max_room_members: usize,
    active_peers: usize,
    peers: Vec<PeerView>,
    transfers: Vec<TransferView>,
    rooms: Vec<OwnedRoomView>,
    joined_rooms: Vec<JoinedRoom>,
    invites: Vec<InviteView>,
}

impl AppStateView {
    /// Bytes are moving (or about to): the phone must not doze off. Returns the number of
    /// such transfers.
    pub fn busy_transfers(&self) -> usize {
        self.transfers
            .iter()
            .filter(|t| {
                matches!(
                    t.state,
                    TState::Preparing | TState::Queued | TState::Active | TState::Verifying
                ) || (t.state == TState::Offered && t.transferred > 0)
            })
            .count()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityView {
    pub id: String,
    pub name: String,
    /// No settings saved yet: the UI asks for a display name instead of exposing the OS login.
    pub first_run: bool,
}

// ---------------------------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PState {
    Connecting,
    Incoming,
    Connected,
    Disconnected,
}

impl PState {
    fn as_str(self) -> &'static str {
        match self {
            PState::Connecting => "connecting",
            PState::Incoming => "incoming",
            PState::Connected => "connected",
            PState::Disconnected => "disconnected",
        }
    }
    /// Counts towards [`MAX_PEERS`].
    fn is_active(self) -> bool {
        !matches!(self, PState::Disconnected)
    }
}

struct Session {
    conn: Connection,
    tx: mpsc::UnboundedSender<Msg>,
    /// Whether the connection was dialed by the peer with the smaller id. When both peers dial
    /// each other at the same moment, both sides keep exactly this connection.
    preferred: bool,
}

struct Peer {
    id: EndpointId,
    name: String,
    state: PState,
    sas: Vec<String>,
    messages: VecDeque<ChatView>,
    last_error: Option<String>,
    session: Option<Session>,
    pending: Option<oneshot::Sender<bool>>,
    path: String,
    /// Incoming knock that carries a room invitation.
    invite: Option<InviteInfo>,
    /// Invitation to put into our Hello when we dial this peer.
    dial_invite: Option<InviteInfo>,
    /// Intent to put into our Hello when we dial this peer.
    dial_intent: Option<Intent>,
    /// Intent of the incoming knock waiting for the user.
    knock: Option<Intent>,
    /// Incoming friend request waiting for the user (independent of the session state).
    friend_req: Option<oneshot::Sender<bool>>,
    /// Our outgoing friend request is in flight.
    friend_out: bool,
    /// Bumped on every new session so stale tasks can tell they are outdated.
    epoch: u64,
    /// The current dial was started by the auto-reconnect loop: a failure is not shown.
    auto_dial: bool,
    /// App version the peer announced.
    app: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum TState {
    Preparing,
    /// Room hand-out to a member who is offline: offered automatically once they connect.
    Waiting,
    Offered,
    Incoming,
    /// Accepted by the receiver, waiting for a free upload slot.
    Queued,
    Active,
    Verifying,
    Done,
    Declined,
    Cancelled,
    Failed,
}

impl TState {
    fn finished(self) -> bool {
        matches!(
            self,
            TState::Done | TState::Declined | TState::Cancelled | TState::Failed
        )
    }
}

struct Transfer {
    id: String,
    peer: String,
    outgoing: bool,
    name: String,
    state: TState,
    files: Vec<ManifestFile>,
    total: u64,
    transferred: u64,
    error: Option<String>,
    manifest_hash: Option<String>,
    signature_ok: Option<bool>,
    saved_path: Option<String>,
    created_at: i64,
    batch: Option<String>,
    room: Option<String>,
    /// Outgoing: absolute source paths aligned with `files`.
    sources: Vec<PathBuf>,
    /// Incoming: raw signed manifest kept for the audit record.
    manifest_raw: Option<(String, String)>,
    /// Incoming: staging directory while the data stream is being received.
    staging: Option<PathBuf>,
    /// Incoming: a data stream is attached (a second one is a protocol violation).
    receiving: bool,
    /// Piece layout from the signed manifest (room hand-outs).
    swarm_meta: Option<SwarmMeta>,
    /// Swarm this transfer belongs to (set once it runs through the swarm protocol).
    swarm: Option<String>,
    feedback: Option<FeedbackRec>,
    reply_to: Option<String>,
    /// File count of a transfer restored from history (its file list is not kept).
    restored_files: usize,
    /// Outgoing: the paths the user picked (re-hashed when a waiting hand-out is delivered).
    src_paths: Vec<String>,
    /// Version / "what to test" notes of the build.
    build: Option<BuildInfo>,
    cancel: Arc<AtomicBool>,
    // speed estimation
    speed: f64,
    last_sample: (Instant, u64),
}

struct Inner {
    settings: Settings,
    contacts: Contacts,
    peers: HashMap<String, Peer>,
    transfers: HashMap<String, Transfer>,
    home_relay: Option<String>,
    rooms: Rooms,
    /// Invitations received over an open session, waiting for the user's answer (by room id).
    invites: HashMap<String, InviteView>,
    /// Rooms whose invitation the user already accepted in the connection prompt.
    preaccepted: HashSet<String>,
    /// Swarm hand-outs we serve or download, by swarm id.
    swarms: HashMap<String, Swarm>,
    /// Fingerprint of what `history.json` holds, to save only on change.
    history_fp: u64,
}

impl Inner {
    /// Sources and notes of the newest build handed out in `room` (not an answer attachment),
    /// unless `peer` already has it.
    fn latest_room_build(
        &self,
        room: &str,
        peer: &str,
    ) -> Option<(Vec<String>, Option<BuildInfo>)> {
        let t = self
            .transfers
            .values()
            .filter(|t| {
                t.outgoing
                    && t.room.as_deref() == Some(room)
                    && t.reply_to.is_none()
                    && !t.src_paths.is_empty()
            })
            .max_by_key(|t| t.created_at)?;
        let batch = t.batch.clone();
        let has_it = self
            .transfers
            .values()
            .any(|x| x.outgoing && x.peer == peer && x.batch.is_some() && x.batch == batch);
        (!has_it).then(|| (t.src_paths.clone(), t.build.clone()))
    }

    fn active_peers(&self) -> usize {
        self.peers.values().filter(|p| p.state.is_active()).count()
    }
    fn owned(&self, room: &str) -> Option<&OwnedRoom> {
        self.rooms.owned.iter().find(|r| r.id == room)
    }
    fn owned_mut(&mut self, room: &str) -> Option<&mut OwnedRoom> {
        self.rooms.owned.iter_mut().find(|r| r.id == room)
    }
    fn is_favorite(&self, peer: &str) -> bool {
        self.contacts.get(peer).is_some_and(|c| c.favorite)
    }
    /// The peer owns a room we joined, or is a joined member of a room we own.
    fn room_related(&self, peer: &str) -> bool {
        self.rooms.joined.iter().any(|r| r.owner == peer)
            || self
                .rooms
                .owned
                .iter()
                .any(|r| r.members.get(peer) == Some(&MemberStatus::Joined))
    }
    /// Add (or confirm) a mutual favourite.
    fn befriend(&mut self, peer: &str, name: &str) {
        let c = self
            .contacts
            .entry(peer.to_string())
            .or_insert_with(|| Contact {
                name: name.to_string(),
                verified: false,
                added: now_ms(),
                favorite: true,
            });
        c.favorite = true;
        if c.name.is_empty() {
            c.name = name.to_string();
        }
        if let Some(p) = self.peers.get_mut(peer) {
            if p.name.is_empty() {
                p.name = name.to_string();
            }
            // "You are no longer in their favourites" is stale once we are friends again.
            if p.state == PState::Disconnected {
                p.last_error = None;
            }
        }
    }
    fn send_to(&self, peer: &str, msg: Msg) -> bool {
        self.peers
            .get(peer)
            .and_then(|p| p.session.as_ref())
            .map(|s| s.tx.send(msg).is_ok())
            .unwrap_or(false)
    }
}

/// Slots in use: invited + joined.
fn occupied(r: &OwnedRoom) -> usize {
    r.members
        .values()
        .filter(|s| **s != MemberStatus::Declined)
        .count()
}

fn joined_count(r: &OwnedRoom) -> u32 {
    r.members
        .values()
        .filter(|s| **s == MemberStatus::Joined)
        .count() as u32
}

/// Receives a fresh state snapshot whenever something changed (the UI, or a test harness).
pub type StateSink = Box<dyn Fn(AppStateView) + Send + Sync>;

pub struct NodeConfig {
    pub data_dir: PathBuf,
    /// Store the identity key in the OS credential vault (false = file, used by tests).
    pub use_keyring: bool,
    /// Test mode: no relays, no public address lookup; peers are found through this shared
    /// in-memory table and talk over localhost only.
    pub local: Option<MemoryLookup>,
    /// Platform Downloads folder override (Android); `None` = desktop default.
    pub downloads: Option<PathBuf>,
}

pub struct Node {
    sink: StateSink,
    endpoint: Endpoint,
    secret: SecretKey,
    my_id: EndpointId,
    data_dir: PathBuf,
    /// Encrypted, versioned storage for contacts, rooms, history and pending hand-outs.
    vault: store::Vault,
    inner: Mutex<Inner>,
    dirty: Notify,
    first_run: AtomicBool,
    local: bool,
    upload_slots: Arc<Semaphore>,
    /// Splits the owner's swarm upload by queue position.
    pacer: Pacer,
    owner_uploads: Arc<Semaphore>,
    member_uploads: Arc<Semaphore>,
}

type Shared = Arc<Node>;

impl Node {
    pub async fn start(cfg: NodeConfig, sink: StateSink) -> Result<Shared> {
        let data_dir = cfg.data_dir;
        std::fs::create_dir_all(&data_dir)?;
        let saved: Option<Settings> = store::load_json(&data_dir.join("settings.json"));
        let first_run = saved.is_none();
        let mut settings =
            saved.unwrap_or_else(|| Settings::default_for_user(cfg.downloads.clone()));
        // Android: early builds defaulted to the hidden app-specific folder; move to the shared one.
        if let Some(base) = &cfg.downloads
            && settings.download_dir.contains("/Android/data/")
            && !base.to_string_lossy().contains("/Android/data/")
        {
            settings.download_dir = base.join("GoGet").to_string_lossy().into_owned();
            let _ = store::save_json(&data_dir.join("settings.json"), &settings);
        }
        let (secret, key_store) = store::load_or_create_identity(&data_dir, cfg.use_keyring)?;
        info!(key_store, "identity loaded");
        let vault = store::Vault::for_identity(&secret);
        let contacts: Contacts = vault
            .load(&data_dir.join("contacts.json"))
            .unwrap_or_default();
        let rooms: Rooms = vault.load(&data_dir.join("rooms.json")).unwrap_or_default();
        let mut transfers = load_history(&vault, &data_dir);
        load_pending(&vault, &data_dir, &mut transfers);

        let local = cfg.local.is_some();
        let endpoint = match cfg.local {
            Some(lookup) => net::bind_local(secret.clone(), lookup).await?,
            None => {
                net::bind(
                    secret.clone(),
                    &net::NetOpts {
                        relay_url: settings.relay_url.clone(),
                        relay_only: settings.relay_only,
                        stealth: settings.stealth,
                        proxy_url: settings.proxy_url.clone(),
                    },
                )
                .await?
            }
        };
        let my_id = endpoint.id();
        info!(%my_id, "endpoint bound");

        let mut peers = HashMap::new();
        for (id, c) in &contacts {
            if let Ok(pid) = id.parse::<EndpointId>() {
                peers.insert(id.clone(), Peer::new(pid, c.name.clone(), &my_id));
            }
        }
        // Room partners and recipients of waiting hand-outs need an entry to be dialed.
        let related = transfers
            .values()
            .filter(|t| t.state == TState::Waiting)
            .map(|t| t.peer.clone())
            .chain(rooms.joined.iter().map(|r| r.owner.clone()))
            .chain(rooms.owned.iter().flat_map(|r| {
                r.members
                    .iter()
                    .filter(|(_, s)| **s == MemberStatus::Joined)
                    .map(|(id, _)| id.clone())
            }))
            .collect::<Vec<_>>();
        for id in related {
            if let Ok(pid) = id.parse::<EndpointId>() {
                peers
                    .entry(id)
                    .or_insert_with(|| Peer::new(pid, String::new(), &my_id));
            }
        }

        let node = Arc::new(Node {
            sink,
            endpoint,
            secret,
            my_id,
            data_dir,
            inner: Mutex::new(Inner {
                settings,
                contacts,
                peers,
                transfers,
                home_relay: None,
                rooms,
                invites: HashMap::new(),
                preaccepted: HashSet::new(),
                swarms: HashMap::new(),
                history_fp: 0,
            }),
            dirty: Notify::new(),
            first_run: AtomicBool::new(first_run),
            vault,
            local,
            upload_slots: Arc::new(Semaphore::new(UPLOAD_SLOTS)),
            pacer: Pacer::new(),
            owner_uploads: Arc::new(Semaphore::new(sw::OWNER_UPLOADS)),
            member_uploads: Arc::new(Semaphore::new(sw::MEMBER_UPLOADS)),
        });

        tokio::spawn(accept_loop(node.clone()));
        tokio::spawn(emit_loop(node.clone()));
        tokio::spawn(monitor_loop(node.clone()));
        tokio::spawn(swarm_net::tick_loop(node.clone()));
        tokio::spawn(reconnect_loop(node.clone()));
        Ok(node)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        self.dirty.notify_one();
    }

    /// Close all connections gracefully so peers see us leave immediately.
    pub async fn shutdown(&self) {
        self.endpoint.close().await;
    }

    pub fn identity(&self) -> IdentityView {
        IdentityView {
            id: self.my_id.to_string(),
            name: self.lock().settings.name.clone(),
            first_run: self.first_run.load(Ordering::SeqCst),
        }
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    pub fn save_settings(&self, mut s: Settings) -> Result<()> {
        s.name = proto::sanitize_text(&s.name, MAX_NAME_LEN);
        if s.name.is_empty() {
            bail!("имя не может быть пустым");
        }
        let relays = net::parse_relays(&s.relay_url)?;
        if relays.len() > 8 {
            bail!("не больше 8 релеев");
        }
        s.relay_url = relays
            .iter()
            .map(|u| u.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        s.update_url = s.update_url.trim().to_string();
        s.proxy_url = net::parse_proxy(&s.proxy_url)?
            .map(|u| u.to_string().trim_end_matches('/').to_string())
            .unwrap_or_default();
        if s.proxy_url.is_empty() {
            s.update_via_proxy = false;
        }
        if !s.update_url.is_empty() && !s.update_url.starts_with("https://") {
            bail!("адрес обновлений должен начинаться с https://");
        }
        std::fs::create_dir_all(&s.download_dir).context("не удалось создать папку загрузок")?;
        store::save_json(&self.data_dir.join("settings.json"), &s)?;
        self.lock().settings = s;
        self.first_run.store(false, Ordering::SeqCst);
        self.changed();
        Ok(())
    }

    fn save_contacts(&self, inner: &Inner) {
        if let Err(e) = self
            .vault
            .save(&self.data_dir.join("contacts.json"), &inner.contacts)
        {
            warn!("saving contacts failed: {e:#}");
        }
    }

    pub fn snapshot(&self) -> AppStateView {
        let mut inner = self.lock();
        let now = Instant::now();
        for t in inner.transfers.values_mut() {
            let (at, bytes) = t.last_sample;
            let dt = now.duration_since(at).as_secs_f64();
            if dt >= 0.5 {
                let inst = (t.transferred.saturating_sub(bytes)) as f64 / dt;
                t.speed = if t.speed == 0.0 {
                    inst
                } else {
                    t.speed * 0.6 + inst * 0.4
                };
                t.last_sample = (now, t.transferred);
            }
            if t.state != TState::Active {
                t.speed = 0.0;
            }
        }
        let peers = inner
            .peers
            .values()
            .map(|p| {
                let contact = inner.contacts.get(&p.id.to_string());
                PeerView {
                    id: p.id.to_string(),
                    name: p.name.clone(),
                    state: p.state.as_str(),
                    sas: p.sas.clone(),
                    verified: contact.map(|c| c.verified).unwrap_or(false),
                    is_contact: contact.is_some(),
                    path: p.path.clone(),
                    messages: p.messages.iter().cloned().collect(),
                    last_error: p.last_error.clone(),
                    favorite: contact.map(|c| c.favorite).unwrap_or(false),
                    invite: if p.state == PState::Incoming {
                        p.invite.clone()
                    } else {
                        None
                    },
                    knock: (p.state == PState::Incoming).then_some(match p.knock {
                        Some(Intent::Room) => "room",
                        Some(Intent::Meet) => "meet",
                        _ => "connect",
                    }),
                    friend_request: p.friend_req.is_some(),
                    friend_pending: p.friend_out,
                }
            })
            .collect();
        let transfers = inner
            .transfers
            .values()
            .map(|t| TransferView {
                id: t.id.clone(),
                peer_id: t.peer.clone(),
                outgoing: t.outgoing,
                name: t.name.clone(),
                file_count: if t.files.is_empty() {
                    t.restored_files
                } else {
                    t.files.len()
                },
                total: t.total,
                transferred: t.transferred,
                bytes_per_sec: t.speed,
                state: t.state,
                error: t.error.clone(),
                manifest_hash: t.manifest_hash.clone(),
                signature_ok: t.signature_ok,
                saved_path: t.saved_path.clone(),
                created_at: t.created_at,
                batch: t.batch.clone(),
                room: t.room.clone(),
                swarm_links: t
                    .swarm
                    .as_ref()
                    .and_then(|s| inner.swarms.get(s))
                    .map(|s| s.member_links()),
                from_peers: t
                    .swarm
                    .as_ref()
                    .and_then(|s| inner.swarms.get(s))
                    .and_then(|s| s.bytes_from_members()),
                feedback: t.feedback.clone(),
                reply_to: t.reply_to.clone(),
                build: t.build.clone(),
            })
            .collect();
        let rooms = inner
            .rooms
            .owned
            .iter()
            .map(|r| OwnedRoomView {
                id: r.id.clone(),
                name: r.name.clone(),
                created: r.created,
                max_members: r.max_members,
                give_latest: r.give_latest,
                members: r
                    .members
                    .iter()
                    .map(|(id, status)| MemberView {
                        id: id.clone(),
                        status: *status,
                    })
                    .collect(),
            })
            .collect();
        AppStateView {
            online: inner.home_relay.is_some() || self.local,
            home_relay: inner.home_relay.clone(),
            max_peers: MAX_PEERS,
            max_room_members: MAX_ROOM_MEMBERS,
            active_peers: inner.active_peers(),
            peers,
            transfers,
            rooms,
            joined_rooms: inner.rooms.joined.clone(),
            invites: inner.invites.values().cloned().collect(),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Peer management
    // -----------------------------------------------------------------------------------------

    /// Open a session: a one-to-one meeting (1P21P) with a favourite, or — for room owners and
    /// members — reconnect to each other. Anyone else has to be added to favourites first.
    pub fn connect(self: &Arc<Self>, id_str: &str) -> Result<()> {
        let id = self.parse_peer(id_str)?;
        let intent = {
            let inner = self.lock();
            if inner.is_favorite(&id) {
                Intent::Meet
            } else if inner.room_related(&id) {
                Intent::Rejoin
            } else {
                bail!(
                    "Сначала добавьте человека в избранное: отправьте ему заявку и дождитесь ответа."
                );
            }
        };
        self.connect_with(&id, None, intent)
    }

    fn parse_peer(&self, id_str: &str) -> Result<String> {
        let id: EndpointId = id_str
            .trim()
            .parse()
            .map_err(|_| anyhow!("Неверный ID. Скопируйте его целиком."))?;
        if id == self.my_id {
            bail!("Это ваш собственный ID");
        }
        Ok(id.to_string())
    }

    /// Ask a peer to add each other to favourites. No session is opened: the request is a short
    /// knock that waits for the other person's answer and closes again.
    pub fn friend_request(self: &Arc<Self>, id_str: &str) -> Result<()> {
        let key = self.parse_peer(id_str)?;
        let id: EndpointId = key.parse()?;
        {
            let mut inner = self.lock();
            // Already a favourite here: send anyway. The other side may have removed us, and a
            // request between friends is answered automatically, so it just re-syncs both sides.
            let my_id = self.my_id;
            let peer = inner
                .peers
                .entry(key.clone())
                .or_insert_with(|| Peer::new(id, String::new(), &my_id));
            // They already asked us: answering with our own request means yes.
            if let Some(tx) = peer.friend_req.take() {
                let _ = tx.send(true);
                return Ok(());
            }
            if peer.friend_out {
                return Ok(());
            }
            peer.friend_out = true;
            peer.last_error = None;
        }
        self.changed();
        tokio::spawn(friend_task(self.clone(), id));
        Ok(())
    }

    pub fn respond_friend(&self, id: &str, accept: bool) {
        if let Some(tx) = self
            .lock()
            .peers
            .get_mut(id)
            .and_then(|p| p.friend_req.take())
        {
            let _ = tx.send(accept);
        }
        self.changed();
    }

    /// Dial a peer with the given intent; `invite` is carried in our Hello for room invitations.
    fn connect_with(
        self: &Arc<Self>,
        key: &str,
        invite: Option<InviteInfo>,
        intent: Intent,
    ) -> Result<()> {
        let id: EndpointId = key.parse()?;
        let key = id.to_string();
        {
            let mut inner = self.lock();
            let active = inner.active_peers();
            let my_id = self.my_id;
            let peer = inner
                .peers
                .entry(key.clone())
                .or_insert_with(|| Peer::new(id, String::new(), &my_id));
            match peer.state {
                PState::Connected | PState::Connecting => return Ok(()),
                PState::Incoming => {
                    // They are already knocking — treat our dial as acceptance.
                    if let Some(tx) = peer.pending.take() {
                        let _ = tx.send(true);
                    }
                    return Ok(());
                }
                PState::Disconnected => {}
            }
            if active >= MAX_PEERS {
                bail!("Достигнут предел: {MAX_PEERS} собеседников. Отключите кого-нибудь.");
            }
            peer.state = PState::Connecting;
            peer.last_error = None;
            peer.dial_invite = invite;
            peer.dial_intent = Some(intent);
        }
        self.changed();
        tokio::spawn(dial_task(self.clone(), id));
        Ok(())
    }

    pub fn disconnect(&self, id: &str) {
        let session = {
            let mut inner = self.lock();
            inner.peers.get_mut(id).and_then(|p| p.session.take())
        };
        if let Some(s) = session {
            s.conn.close(0u32.into(), b"bye");
        }
        self.on_session_end(id, None, None);
    }

    pub fn respond_connection(&self, id: &str, accept: bool) {
        let mut inner = self.lock();
        let mut invite = None;
        if let Some(p) = inner.peers.get_mut(id)
            && let Some(tx) = p.pending.take()
        {
            if accept {
                invite = p.invite.clone();
            }
            let _ = tx.send(accept);
        }
        // Accepting a knock that carried an invitation accepts the invitation too.
        if let Some(i) = invite {
            inner.preaccepted.insert(i.room);
        }
    }

    /// Favourites are mutual and made by request; this only removes someone from ours.
    pub fn set_favorite(self: &Arc<Self>, id: &str, favorite: bool) -> Result<()> {
        if favorite {
            return self.friend_request(id);
        }
        let mut inner = self.lock();
        let c = inner.contacts.get_mut(id).context("нет такого контакта")?;
        c.favorite = false;
        self.save_contacts(&inner);
        drop(inner);
        self.changed();
        Ok(())
    }

    pub fn verify(&self, id: &str) -> Result<()> {
        let mut inner = self.lock();
        let name = inner
            .peers
            .get(id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let c = inner
            .contacts
            .entry(id.to_string())
            .or_insert_with(|| Contact {
                name,
                verified: false,
                added: now_ms(),
                favorite: false,
            });
        c.verified = true;
        self.save_contacts(&inner);
        drop(inner);
        self.changed();
        Ok(())
    }

    pub fn forget(&self, id: &str) {
        self.disconnect(id);
        let mut inner = self.lock();
        inner.peers.remove(id);
        inner.contacts.remove(id);
        inner.transfers.retain(|_, t| t.peer != id);
        self.save_contacts(&inner);
        drop(inner);
        self.changed();
    }

    pub fn rename(&self, id: &str, name: &str) {
        let name = proto::sanitize_text(name, MAX_NAME_LEN);
        let mut inner = self.lock();
        if let Some(p) = inner.peers.get_mut(id) {
            p.name = name.clone();
        }
        if let Some(c) = inner.contacts.get_mut(id) {
            c.name = name;
        }
        self.save_contacts(&inner);
        drop(inner);
        self.changed();
    }

    pub fn chat(&self, id: &str, text: &str) -> Result<()> {
        let text = proto::sanitize_text(text, MAX_CHAT_LEN);
        if text.is_empty() {
            return Ok(());
        }
        let mut inner = self.lock();
        let p = inner.peers.get_mut(id).context("нет такого собеседника")?;
        let s = p.session.as_ref().context("нет соединения")?;
        s.tx.send(Msg::Chat { text: text.clone() })
            .map_err(|_| anyhow!("соединение закрыто"))?;
        p.push_message(ChatView {
            from_me: true,
            text,
            ts: now_ms(),
        });
        drop(inner);
        self.changed();
        Ok(())
    }

    fn send_ctrl(&self, peer: &str, msg: Msg) -> Result<()> {
        let inner = self.lock();
        let s = inner
            .peers
            .get(peer)
            .and_then(|p| p.session.as_ref())
            .context("нет соединения")?;
        s.tx.send(msg).map_err(|_| anyhow!("соединение закрыто"))
    }

    /// Called when a session ends (or a dial fails). Only acts if `epoch` still matches.
    fn on_session_end(&self, id: &str, epoch: Option<u64>, err: Option<String>) {
        let mut inner = self.lock();
        let Some(p) = inner.peers.get_mut(id) else {
            return;
        };
        if let Some(g) = epoch
            && p.epoch != g
        {
            return;
        }
        let was_connected = p.state == PState::Connected;
        if let Some(s) = p.session.take() {
            s.conn.close(0u32.into(), b"closed");
        }
        p.state = PState::Disconnected;
        p.path = String::new();
        p.pending = None;
        p.invite = None;
        p.knock = None;
        // A failed automatic reconnect is routine (the other side is simply offline).
        let p_auto_failed = p.auto_dial && !was_connected;
        p.auto_dial = false;
        if err.is_some() {
            p.last_error = err;
        }
        // Swarm downloads go on with the other members even if the owner went away.
        let keep = swarm_net::on_link_gone(&mut inner, id, true);
        for t in inner.transfers.values_mut() {
            if t.peer == id && !t.state.finished() && !keep.contains(&t.id) {
                t.cancel.store(true, Ordering::SeqCst);
                if t.outgoing && t.room.is_some() && !t.src_paths.is_empty() {
                    // Room hand-out: offered again (with resume) when the member is back.
                    t.state = TState::Waiting;
                    t.error = None;
                    t.speed = 0.0;
                } else if t.state != TState::Waiting {
                    t.state = TState::Failed;
                    t.error = Some(
                        "Соединение разорвано. Отправьте ещё раз — докачка продолжится с места обрыва."
                            .into(),
                    );
                }
            }
        }
        if p_auto_failed && let Some(p) = inner.peers.get_mut(id) {
            p.last_error = None;
        }
        swarm_net::drop_cancelled(&mut inner);
        self.forget_if_stranger(&mut inner, id);
        // Unanswered invitations from this peer cannot be answered any more; the owner re-sends
        // them when the session comes back.
        inner.invites.retain(|_, i| i.from != id);
        let _ = was_connected;
        drop(inner);
        self.changed();
    }

    /// Peers that are not contacts disappear from the list once nothing refers to them — unless
    /// something went wrong, then the entry stays so the user can read why.
    fn forget_if_stranger(&self, inner: &mut Inner, id: &str) {
        let Some(p) = inner.peers.get(id) else {
            return;
        };
        let busy = p.state != PState::Disconnected
            || p.last_error.is_some()
            || p.friend_req.is_some()
            || p.friend_out;
        if busy || inner.contacts.contains_key(id) {
            return;
        }
        if !inner.transfers.values().any(|t| t.peer == id) {
            inner.peers.remove(id);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Rooms (owner side)
    // -----------------------------------------------------------------------------------------

    fn save_rooms(&self, inner: &Inner) {
        if let Err(e) = self
            .vault
            .save(&self.data_dir.join("rooms.json"), &inner.rooms)
        {
            warn!("saving rooms failed: {e:#}");
        }
    }

    fn parse_ids(&self, ids: &[String]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for raw in ids {
            let id: EndpointId = raw
                .trim()
                .parse()
                .map_err(|_| anyhow!("неверный ID: {}", raw.trim()))?;
            if id == self.my_id {
                bail!("нельзя пригласить самого себя");
            }
            let id = id.to_string();
            if !out.contains(&id) {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// Create a room with `max_members` slots (1..=100). People are invited afterwards, from
    /// favourites.
    pub fn create_room(self: &Arc<Self>, name: &str, max_members: u32) -> Result<String> {
        let name = proto::sanitize_text(name, MAX_NAME_LEN);
        if name.is_empty() {
            bail!("введите название комнаты");
        }
        if max_members == 0 || max_members as usize > MAX_ROOM_MEMBERS {
            bail!("слотов в комнате может быть от 1 до {MAX_ROOM_MEMBERS}");
        }
        let id = uuid::Uuid::new_v4().to_string();
        {
            let mut inner = self.lock();
            inner.rooms.owned.push(OwnedRoom {
                id: id.clone(),
                name,
                created: now_ms(),
                max_members,
                members: Default::default(),
                give_latest: false,
            });
            self.save_rooms(&inner);
        }
        self.changed();
        Ok(id)
    }

    /// Change the number of slots; never below the people already in or invited.
    pub fn set_room_slots(&self, room: &str, max_members: u32) -> Result<()> {
        if max_members == 0 || max_members as usize > MAX_ROOM_MEMBERS {
            bail!("слотов в комнате может быть от 1 до {MAX_ROOM_MEMBERS}");
        }
        let mut inner = self.lock();
        let r = inner.owned_mut(room).context("нет такой комнаты")?;
        let taken = occupied(r);
        if (max_members as usize) < taken {
            bail!(
                "в комнате уже {taken} человек — уберите кого-нибудь, чтобы уменьшить число слотов"
            );
        }
        r.max_members = max_members;
        self.save_rooms(&inner);
        drop(inner);
        self.changed();
        Ok(())
    }

    /// Newcomers automatically get the room's latest build (as in "the build of the day").
    pub fn set_room_give_latest(&self, room: &str, on: bool) -> Result<()> {
        let mut inner = self.lock();
        inner
            .owned_mut(room)
            .context("нет такой комнаты")?
            .give_latest = on;
        self.save_rooms(&inner);
        drop(inner);
        self.changed();
        Ok(())
    }

    pub fn rename_room(&self, room: &str, name: &str) -> Result<()> {
        let name = proto::sanitize_text(name, MAX_NAME_LEN);
        if name.is_empty() {
            bail!("введите название комнаты");
        }
        let mut inner = self.lock();
        let r = inner.owned_mut(room).context("нет такой комнаты")?;
        r.name = name;
        let update = Msg::RoomUpdate {
            room: r.id.clone(),
            name: r.name.clone(),
            members: joined_count(r),
        };
        let invite = Msg::RoomInvite {
            room: r.id.clone(),
            name: r.name.clone(),
            members: joined_count(r),
        };
        let members: Vec<(String, MemberStatus)> =
            r.members.iter().map(|(k, v)| (k.clone(), *v)).collect();
        for (m, status) in members {
            match status {
                MemberStatus::Joined => {
                    inner.send_to(&m, update.clone());
                }
                MemberStatus::Invited => {
                    inner.send_to(&m, invite.clone());
                }
                MemberStatus::Declined => {}
            }
        }
        self.save_rooms(&inner);
        drop(inner);
        self.changed();
        Ok(())
    }

    pub fn delete_room(&self, room: &str) -> Result<()> {
        let mut inner = self.lock();
        let idx = inner
            .rooms
            .owned
            .iter()
            .position(|r| r.id == room)
            .context("нет такой комнаты")?;
        let r = inner.rooms.owned.remove(idx);
        for m in r.members.keys() {
            inner.send_to(
                m,
                Msg::RoomRemoved {
                    room: r.id.clone(),
                    reason: "deleted".into(),
                },
            );
        }
        self.save_rooms(&inner);
        drop(inner);
        self.changed();
        Ok(())
    }

    /// Invite favourites into one of our rooms. Connected peers get the invitation at once; the
    /// others are dialed with the invitation in our Hello, or receive it as soon as they connect.
    pub fn invite_to_room(self: &Arc<Self>, room: &str, invitees: Vec<String>) -> Result<()> {
        let ids = self.parse_ids(&invitees)?;
        let mut to_dial = Vec::new();
        let info;
        {
            let mut inner = self.lock();
            for id in &ids {
                if !inner.is_favorite(id) {
                    bail!("в комнату можно пригласить только человека из избранного");
                }
            }
            let r = inner.owned_mut(room).context("нет такой комнаты")?;
            let max = r.max_members as usize;
            let mut count = occupied(r);
            for id in &ids {
                let already = matches!(
                    r.members.get(id),
                    Some(MemberStatus::Invited | MemberStatus::Joined)
                );
                if !already {
                    if count >= max {
                        bail!(
                            "все слоты заняты ({max}/{max}) — добавьте слотов или уберите кого-нибудь"
                        );
                    }
                    count += 1;
                }
            }
            for id in &ids {
                if r.members.get(id) != Some(&MemberStatus::Joined) {
                    r.members.insert(id.clone(), MemberStatus::Invited);
                }
            }
            info = InviteInfo {
                room: r.id.clone(),
                name: r.name.clone(),
            };
            let msg = Msg::RoomInvite {
                room: r.id.clone(),
                name: r.name.clone(),
                members: joined_count(r),
            };
            let joined: Vec<String> = r
                .members
                .iter()
                .filter(|(_, s)| **s == MemberStatus::Joined)
                .map(|(k, _)| k.clone())
                .collect();
            for id in &ids {
                if joined.contains(id) {
                    continue;
                }
                let connected = inner
                    .peers
                    .get(id)
                    .map(|p| p.state == PState::Connected)
                    .unwrap_or(false);
                if connected {
                    inner.send_to(id, msg.clone());
                } else {
                    to_dial.push(id.clone());
                }
            }
            self.save_rooms(&inner);
        }
        self.changed();
        let mut errors = Vec::new();
        for id in to_dial {
            if let Err(e) = self.connect_with(&id, Some(info.clone()), Intent::Room) {
                errors.push(format!("{e:#}"));
            }
        }
        if let Some(e) = errors.into_iter().next() {
            bail!("часть приглашений не отправлена: {e}");
        }
        Ok(())
    }

    /// Remove a member (or withdraw an invitation).
    pub fn kick(&self, room: &str, peer: &str) -> Result<()> {
        let mut inner = self.lock();
        let r = inner.owned_mut(room).context("нет такой комнаты")?;
        if r.members.remove(peer).is_none() {
            bail!("такого участника нет");
        }
        let id = r.id.clone();
        let update = Msg::RoomUpdate {
            room: r.id.clone(),
            name: r.name.clone(),
            members: joined_count(r),
        };
        let others: Vec<String> = r
            .members
            .iter()
            .filter(|(_, s)| **s == MemberStatus::Joined)
            .map(|(k, _)| k.clone())
            .collect();
        inner.send_to(
            peer,
            Msg::RoomRemoved {
                room: id,
                reason: "kicked".into(),
            },
        );
        for m in others {
            inner.send_to(&m, update.clone());
        }
        self.save_rooms(&inner);
        drop(inner);
        self.changed();
        Ok(())
    }

    /// On every new session: re-send pending invitations and the current state of rooms the
    /// peer has joined (so names and member counts stay in sync after restarts).
    fn sync_rooms(&self, peer: &str) {
        let inner = self.lock();
        for r in &inner.rooms.owned {
            match r.members.get(peer) {
                Some(MemberStatus::Invited) => {
                    inner.send_to(
                        peer,
                        Msg::RoomInvite {
                            room: r.id.clone(),
                            name: r.name.clone(),
                            members: joined_count(r),
                        },
                    );
                }
                Some(MemberStatus::Joined) => {
                    inner.send_to(
                        peer,
                        Msg::RoomUpdate {
                            room: r.id.clone(),
                            name: r.name.clone(),
                            members: joined_count(r),
                        },
                    );
                }
                _ => {}
            }
        }
    }

    fn on_room_reply(self: &Arc<Self>, peer: &str, room: &str, accept: bool) {
        let mut inner = self.lock();
        let Some(r) = inner.owned_mut(room) else {
            return;
        };
        // Only someone we actually invited can answer.
        if !matches!(
            r.members.get(peer),
            Some(MemberStatus::Invited | MemberStatus::Joined)
        ) {
            return;
        }
        // The last slots may have been taken while this invitation was pending.
        let was_joined = r.members.get(peer) == Some(&MemberStatus::Joined);
        let full = joined_count(r) as usize >= r.max_members as usize;
        let accept = accept && (was_joined || !full);
        r.members.insert(
            peer.to_string(),
            if accept {
                MemberStatus::Joined
            } else {
                MemberStatus::Declined
            },
        );
        if !accept && full {
            let id = r.id.clone();
            inner.send_to(
                peer,
                Msg::RoomRemoved {
                    room: id,
                    reason: "full".into(),
                },
            );
        }
        let Some(r) = inner.owned_mut(room) else {
            return;
        };
        let give_latest = r.give_latest;
        let update = Msg::RoomUpdate {
            room: r.id.clone(),
            name: r.name.clone(),
            members: joined_count(r),
        };
        let joined: Vec<String> = r
            .members
            .iter()
            .filter(|(_, s)| **s == MemberStatus::Joined)
            .map(|(k, _)| k.clone())
            .collect();
        for m in joined {
            inner.send_to(&m, update.clone());
        }
        let latest = (accept && !was_joined && give_latest)
            .then(|| inner.latest_room_build(room, peer))
            .flatten();
        self.save_rooms(&inner);
        drop(inner);
        self.changed();
        if let Some((paths, build)) = latest
            && let Err(e) = self.send_inner(
                vec![peer.to_string()],
                paths,
                Some(room.to_string()),
                None,
                build,
            )
        {
            warn!("latest build for a newcomer: {e:#}");
        }
    }

    // -----------------------------------------------------------------------------------------
    // Rooms (member side)
    // -----------------------------------------------------------------------------------------

    fn on_room_invite(&self, peer: &str, room: String, name: String, members: u32) {
        let room = proto::sanitize_text(&room, 64);
        let name = proto::sanitize_text(&name, MAX_NAME_LEN);
        let members = members.min(MAX_ROOM_MEMBERS as u32);
        let mut inner = self.lock();
        let already = inner
            .rooms
            .joined
            .iter()
            .any(|r| r.id == room && r.owner == peer);
        // Re-sent invitation for a room we are already in (e.g. after a restart), or one the
        // user accepted in the connection prompt: answer yes without asking again.
        if already || inner.preaccepted.remove(&room) {
            if !already {
                inner.rooms.joined.push(JoinedRoom {
                    id: room.clone(),
                    name,
                    owner: peer.to_string(),
                    members,
                });
                self.save_rooms(&inner);
            }
            inner.send_to(peer, Msg::RoomReply { room, accept: true });
            drop(inner);
            self.changed();
            return;
        }
        if inner.invites.len() >= MAX_PENDING_INVITES && !inner.invites.contains_key(&room) {
            return;
        }
        inner.invites.insert(
            room.clone(),
            InviteView {
                room_id: room,
                name,
                from: peer.to_string(),
                members,
            },
        );
        drop(inner);
        self.changed();
    }

    pub fn respond_invite(&self, room: &str, accept: bool) -> Result<()> {
        let mut inner = self.lock();
        let inv = inner.invites.remove(room).context("приглашение устарело")?;
        if !inner.send_to(
            &inv.from,
            Msg::RoomReply {
                room: inv.room_id.clone(),
                accept,
            },
        ) {
            bail!("нет соединения с владельцем комнаты");
        }
        if accept {
            inner.rooms.joined.push(JoinedRoom {
                id: inv.room_id,
                name: inv.name,
                owner: inv.from,
                members: inv.members + 1,
            });
            self.save_rooms(&inner);
        }
        drop(inner);
        self.changed();
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Transfers
    // -----------------------------------------------------------------------------------------

    /// Send files/folders to one peer.
    pub fn send_paths(self: &Arc<Self>, peer: &str, paths: Vec<String>) -> Result<String> {
        Ok(self
            .send_to_many(vec![peer.to_string()], paths, None)?
            .into_iter()
            .next()
            .unwrap_or_default())
    }

    /// Send the same files/folders to several peers. Files are hashed once; every recipient
    /// gets its own signed manifest (own transfer id) so each can accept or decline separately.
    /// `room`: hand the build out inside one of our rooms — every recipient must be a joined
    /// member of it.
    pub fn send_to_many(
        self: &Arc<Self>,
        peers: Vec<String>,
        paths: Vec<String>,
        room: Option<String>,
    ) -> Result<Vec<String>> {
        self.send_inner(peers, paths, room, None, None)
    }

    /// Room hand-out with a version and "what to test" notes.
    pub fn hand_out(
        self: &Arc<Self>,
        peers: Vec<String>,
        paths: Vec<String>,
        room: String,
        build: Option<BuildInfo>,
    ) -> Result<Vec<String>> {
        self.send_inner(peers, paths, Some(room), None, build)
    }

    fn send_inner(
        self: &Arc<Self>,
        peers: Vec<String>,
        paths: Vec<String>,
        room: Option<String>,
        reply_to: Option<String>,
        build: Option<BuildInfo>,
    ) -> Result<Vec<String>> {
        let mut peers = peers;
        peers.sort();
        peers.dedup();
        if peers.is_empty() {
            bail!("не выбран ни один получатель");
        }
        {
            let inner = self.lock();
            if let Some(room) = &room {
                let r = inner.owned(room).context("нет такой комнаты")?;
                for p in &peers {
                    if r.members.get(p) != Some(&MemberStatus::Joined) {
                        bail!("получатель не участник этой комнаты");
                    }
                }
            }
            // Outside rooms both sides must be in the meeting; room members who are offline get
            // the build as soon as they connect (state "waiting").
            if room.is_none() {
                for p in &peers {
                    let peer = inner.peers.get(p).context("нет такого собеседника")?;
                    if peer.state != PState::Connected {
                        bail!("«{}» не в сети", peer.name);
                    }
                }
            }
        }
        let build = build.and_then(|b| b.clean());
        let src_paths = paths.clone();
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        for p in &paths {
            if !p.exists() {
                bail!("файл не найден: {}", p.display());
            }
        }
        let name = match paths.len() {
            0 => bail!("ничего не выбрано"),
            1 => display_name(&paths[0]),
            n => format!("{} и ещё {}", display_name(&paths[0]), n - 1),
        };
        let batch = (peers.len() > 1).then(|| uuid::Uuid::new_v4().to_string());
        let mut ids = Vec::with_capacity(peers.len());
        let mut online = Vec::new();
        {
            let mut inner = self.lock();
            let my_id = self.my_id;
            for p in &peers {
                let id = uuid::Uuid::new_v4().to_string();
                let pid: EndpointId = p.parse().context("неверный ID получателя")?;
                let connected = inner
                    .peers
                    .entry(p.clone())
                    .or_insert_with(|| Peer::new(pid, String::new(), &my_id))
                    .state
                    == PState::Connected;
                let st = if connected {
                    TState::Preparing
                } else {
                    TState::Waiting
                };
                let mut t = Transfer::new(id.clone(), p.clone(), true, name.clone(), st);
                t.batch = batch.clone();
                t.room = room.clone();
                t.reply_to = reply_to.clone();
                t.src_paths = src_paths.clone();
                t.build = build.clone();
                inner.transfers.insert(id.clone(), t);
                if connected {
                    online.push((p.clone(), id.clone()));
                }
                ids.push(id);
            }
            self.save_history(&mut inner);
        }
        self.changed();
        if !online.is_empty() {
            start_offers(self.clone(), online, paths, room, build);
        }
        Ok(ids)
    }

    /// A peer came online: offer every room hand-out that waited for it.
    fn deliver_waiting(self: &Arc<Self>, peer: &str) {
        #[allow(clippy::type_complexity)]
        let jobs: Vec<(String, Vec<String>, Option<String>, Option<BuildInfo>)> = {
            let mut inner = self.lock();
            let mut v = Vec::new();
            for t in inner.transfers.values_mut() {
                if t.outgoing && t.peer == peer && t.state == TState::Waiting {
                    t.state = TState::Preparing;
                    t.transferred = 0;
                    t.error = None;
                    // A fresh token: the one of the previous attempt stays cancelled.
                    t.cancel = Arc::new(AtomicBool::new(false));
                    v.push((
                        t.id.clone(),
                        t.src_paths.clone(),
                        t.room.clone(),
                        t.build.clone(),
                    ));
                }
            }
            v
        };
        for (tid, paths, room, build) in jobs {
            if paths.is_empty() {
                self.fail_transfer(
                    &tid,
                    "исходные файлы неизвестны — выдайте сборку заново".into(),
                );
                continue;
            }
            let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            if let Some(missing) = paths.iter().find(|p| !p.exists()) {
                self.fail_transfer(
                    &tid,
                    format!("исходный файл больше не существует: {}", missing.display()),
                );
                continue;
            }
            start_offers(
                self.clone(),
                vec![(peer.to_string(), tid)],
                paths,
                room,
                build,
            );
        }
        self.changed();
    }
}

/// Hash the files once and offer them to every `(peer, transfer id)` target.
fn start_offers(
    node: Shared,
    targets: Vec<(String, String)>,
    paths: Vec<PathBuf>,
    room: Option<String>,
    build: Option<BuildInfo>,
) {
    // Room hand-outs go through the swarm: members re-share pieces with each other.
    let use_swarm = room.is_some();
    tokio::spawn(async move {
        match prepare(&node, &targets, paths, use_swarm).await {
            Ok((mfiles, sources, meta)) => {
                if let Some(meta) = &meta {
                    let tids: Vec<&str> = targets.iter().map(|(_, t)| t.as_str()).collect();
                    swarm_net::host(&node, meta, &mfiles, &sources, &tids);
                }
                for (peer, tid) in &targets {
                    if let Err(e) = offer(
                        &node,
                        peer,
                        tid,
                        &mfiles,
                        &sources,
                        room.clone(),
                        meta.clone(),
                        build.clone(),
                    ) {
                        node.fail_transfer(tid, format!("{e:#}"));
                    }
                }
            }
            Err(e) => {
                for (_, tid) in &targets {
                    node.fail_transfer(tid, format!("{e:#}"));
                }
            }
        }
    });
}

impl Node {
    pub fn respond_offer(self: &Arc<Self>, tid: &str, accept: bool) -> Result<()> {
        let (peer, files, download_dir) = {
            let mut inner = self.lock();
            let dl = PathBuf::from(&inner.settings.download_dir);
            let t = inner.transfers.get(tid).context("передача не найдена")?;
            if t.state != TState::Incoming {
                bail!("передача уже обработана");
            }
            let peer = t.peer.clone();
            if !accept {
                inner.transfers.get_mut(tid).unwrap().state = TState::Declined;
                drop(inner);
                let _ = self.send_ctrl(
                    &peer,
                    Msg::Decline {
                        id: tid.to_string(),
                    },
                );
                self.changed();
                return Ok(());
            }
            let files = t.files.clone();
            // Two identical transfers from the same peer would share one staging folder.
            let staging = staging_dir(&dl, &peer, &files);
            let clash = inner.transfers.values().any(|o| {
                o.id != tid && !o.state.finished() && o.staging.as_ref() == Some(&staging)
            });
            if clash {
                bail!("точно такая же передача от этого собеседника уже идёт");
            }
            // Bytes already in the staging folder (resume) do not need space again.
            let on_disk: u64 = files
                .iter()
                .filter_map(|f| files::safe_relative(&f.path).ok())
                .filter_map(|p| std::fs::metadata(staging.join(p)).ok())
                .map(|m| m.len())
                .sum();
            files::ensure_space(&dl, t.total.saturating_sub(on_disk))?;
            let t = inner.transfers.get_mut(tid).unwrap();
            t.state = TState::Active;
            t.staging = Some(staging.clone());
            t.last_sample = (Instant::now(), 0);
            if let Some(meta) = t.swarm_meta.clone() {
                // Swarm download: pieces come from the owner and from other members.
                drop(inner);
                return swarm_net::join(self, tid, &peer, staging, files, meta);
            }
            (peer, files, dl)
        };
        // Resume: tell the sender how much of each file we already hold from an earlier attempt.
        let staging = staging_dir(&download_dir, &peer, &files);
        let mut offsets = Vec::with_capacity(files.len());
        let mut have = 0u64;
        for f in &files {
            let p = staging.join(files::safe_relative(&f.path)?);
            let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let off = if len <= f.size { len } else { 0 };
            have += off;
            offsets.push(off);
        }
        {
            let mut inner = self.lock();
            if let Some(t) = inner.transfers.get_mut(tid) {
                t.transferred = have;
                t.last_sample = (Instant::now(), have);
            }
        }
        self.send_ctrl(
            &peer,
            Msg::Accept {
                id: tid.to_string(),
                offsets,
                swarm: false,
            },
        )?;
        self.changed();
        Ok(())
    }

    pub fn cancel_transfer(&self, tid: &str) {
        let peer = {
            let mut inner = self.lock();
            let Some(t) = inner.transfers.get_mut(tid) else {
                return;
            };
            if t.state.finished() {
                return;
            }
            t.cancel.store(true, Ordering::SeqCst);
            t.state = TState::Cancelled;
            t.peer.clone()
        };
        swarm_net::drop_cancelled(&mut self.lock());
        let _ = self.send_ctrl(
            &peer,
            Msg::Cancel {
                id: tid.to_string(),
            },
        );
        self.changed();
    }

    /// A plain-text report for bug reports: versions, network mode, counters and the recent log.
    /// No keys, no names, no file contents; peer ids are shortened.
    pub fn save_diagnostics(&self) -> Result<String> {
        use std::fmt::Write as _;
        let inner = self.lock();
        let mut r = String::new();
        let _ = writeln!(r, "GoGet {APP_VERSION} · протокол {PROTOCOL_VERSION}");
        let _ = writeln!(r, "ОС: {} {}", std::env::consts::OS, std::env::consts::ARCH);
        let _ = writeln!(r, "Время: {}", now_ms());
        let st = &inner.settings;
        let _ = writeln!(
            r,
            "Сеть: {} · релеи: {} · только через релей: {} · скрытный режим: {} · прокси: {}",
            if self.local {
                "тестовая"
            } else {
                "интернет"
            },
            if st.relay_url.is_empty() {
                "публичные".to_string()
            } else {
                format!("свои ({})", st.relay_url.split(',').count())
            },
            st.relay_only,
            st.stealth,
            // Only whether one is set: the address may name the user's own server.
            if st.proxy_url.is_empty() { "нет" } else { "задан" }
        );
        let _ = writeln!(
            r,
            "Домашний релей: {}",
            net::home_relay(&self.endpoint).unwrap_or_else(|| "нет".into())
        );
        let mut by_state: BTreeMap<String, usize> = BTreeMap::new();
        for p in inner.peers.values() {
            *by_state.entry(format!("{:?}", p.state)).or_default() += 1;
        }
        let _ = writeln!(r, "Собеседники: {by_state:?}");
        let mut tr: BTreeMap<String, usize> = BTreeMap::new();
        for t in inner.transfers.values() {
            let k = serde_json::to_value(t.state)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default();
            *tr.entry(format!("{}{}", if t.outgoing { "↑" } else { "↓" }, k))
                .or_default() += 1;
        }
        let _ = writeln!(r, "Передачи: {tr:?}");
        let _ = writeln!(
            r,
            "Комнаты: свои {}, участник {}",
            inner.rooms.owned.len(),
            inner.rooms.joined.len()
        );
        let _ = writeln!(
            r,
            "Отброшено рукопожатий без аутентификации: {}",
            PRE_AUTH_FAILURES.load(Ordering::Relaxed)
        );
        for t in inner
            .transfers
            .values()
            .filter(|t| t.error.is_some())
            .take(20)
        {
            let _ = writeln!(
                r,
                "Ошибка передачи: {}",
                crate::diag::redact(t.error.as_deref().unwrap_or(""))
            );
        }
        let dir = PathBuf::from(&st.download_dir);
        drop(inner);
        let _ = writeln!(r, "\n--- журнал (последние строки) ---");
        for l in crate::diag::tail(800) {
            let _ = writeln!(r, "{l}");
        }
        std::fs::create_dir_all(&dir).context("нет папки загрузок")?;
        let path = dir.join(format!("GoGet-диагностика-{}.txt", now_ms() / 1000));
        std::fs::write(&path, r).context("не удалось сохранить диагностику")?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Answers to the given hand-outs (one row per recipient) as `csv` or `md`, saved in the
    /// downloads folder.
    pub fn export_answers(&self, ids: &[String], format: &str) -> Result<String> {
        let inner = self.lock();
        let mut rows: Vec<&Transfer> = ids
            .iter()
            .filter_map(|id| inner.transfers.get(id))
            .filter(|t| t.outgoing)
            .collect();
        if rows.is_empty() {
            bail!("нечего выгружать");
        }
        rows.sort_by_key(|t| {
            (
                t.feedback.as_ref().map(|f| f.verdict != Verdict::Fail),
                t.peer.clone(),
            )
        });
        let who = |t: &Transfer| {
            inner
                .peers
                .get(&t.peer)
                .map(|p| p.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| t.peer.chars().take(8).collect())
        };
        let verdict = |t: &Transfer| match t.feedback.as_ref().map(|f| f.verdict) {
            Some(Verdict::Pass) => "работает",
            Some(Verdict::Fail) => "есть проблемы",
            Some(Verdict::Note) => "заметка",
            None => "нет ответа",
        };
        let first = rows[0];
        let version = first
            .build
            .as_ref()
            .map(|b| b.version.clone())
            .unwrap_or_default();
        let mut out = String::new();
        let ext = match format {
            "csv" => {
                // BOM so Excel opens Cyrillic correctly.
                out.push('\u{feff}');
                out.push_str(
                    "Участник;ID;Сборка;Версия;Статус передачи;Результат;Ответ;Время ответа\r\n",
                );
                let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
                for t in &rows {
                    let st = serde_json::to_value(t.state)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "{};{};{};{};{};{};{};{}\r\n",
                        q(&who(t)),
                        q(&t.peer),
                        q(&t.name),
                        q(t.build.as_ref().map(|b| b.version.as_str()).unwrap_or("")),
                        q(&st),
                        q(verdict(t)),
                        q(t.feedback.as_ref().map(|f| f.text.as_str()).unwrap_or("")),
                        t.feedback
                            .as_ref()
                            .map(|f| f.ts.to_string())
                            .unwrap_or_default(),
                    ));
                }
                "csv"
            }
            "md" => {
                let pass = rows.iter().filter(|t| verdict(t) == "работает").count();
                let fail = rows
                    .iter()
                    .filter(|t| verdict(t) == "есть проблемы")
                    .count();
                let none = rows.iter().filter(|t| t.feedback.is_none()).count();
                out.push_str(&format!(
                    "# Ответы: {}{}\n\n",
                    first.name,
                    if version.is_empty() {
                        String::new()
                    } else {
                        format!(" ({version})")
                    }
                ));
                out.push_str(&format!(
                    "✓ {pass} · ✗ {fail} · без ответа {none} · всего {}\n\n",
                    rows.len()
                ));
                for t in &rows {
                    out.push_str(&format!(
                        "## {} — {}\n\n",
                        who(t).replace('#', ""),
                        verdict(t)
                    ));
                    if let Some(f) = &t.feedback
                        && !f.text.is_empty()
                    {
                        for l in f.text.lines() {
                            out.push_str(&format!("> {l}\n"));
                        }
                        out.push('\n');
                    }
                }
                "md"
            }
            _ => bail!("формат должен быть csv или md"),
        };
        let dir = PathBuf::from(&inner.settings.download_dir);
        let stem: String = first
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(60)
            .collect();
        drop(inner);
        std::fs::create_dir_all(&dir).context("нет папки загрузок")?;
        let path = dir.join(format!("GoGet-ответы-{stem}-{}.{ext}", now_ms() / 1000));
        std::fs::write(&path, out).context("не удалось сохранить файл")?;
        Ok(path.to_string_lossy().into_owned())
    }

    pub fn clear_finished(&self) {
        let mut inner = self.lock();
        inner.transfers.retain(|_, t| !t.state.finished());
        self.save_history(&mut inner);
        drop(inner);
        self.changed();
    }

    /// Write finished transfers to `history.json` if anything changed since the last save.
    fn save_history(&self, inner: &mut Inner) {
        let fp = history_fingerprint(inner);
        if fp == inner.history_fp {
            return;
        }
        inner.history_fp = fp;
        let mut recs: Vec<HistoryRec> = inner
            .transfers
            .values()
            .filter(|t| t.state.finished())
            .map(|t| HistoryRec {
                id: t.id.clone(),
                peer: t.peer.clone(),
                outgoing: t.outgoing,
                name: t.name.clone(),
                file_count: if t.files.is_empty() {
                    t.restored_files
                } else {
                    t.files.len()
                },
                total: t.total,
                state: t.state,
                error: t.error.clone(),
                manifest_hash: t.manifest_hash.clone(),
                saved_path: t.saved_path.clone(),
                created_at: t.created_at,
                batch: t.batch.clone(),
                room: t.room.clone(),
                reply_to: t.reply_to.clone(),
                feedback: t.feedback.clone(),
                build: t.build.clone(),
                src: if t.outgoing && t.room.is_some() {
                    t.src_paths.clone()
                } else {
                    Vec::new()
                },
            })
            .collect();
        recs.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        recs.truncate(MAX_HISTORY);
        if let Err(e) = self.vault.save(&self.data_dir.join("history.json"), &recs) {
            warn!("history save failed: {e:#}");
        }
        let pending: Vec<PendingRec> = inner
            .transfers
            .values()
            .filter(|t| t.outgoing && !t.state.finished() && t.room.is_some())
            .map(|t| PendingRec {
                id: t.id.clone(),
                peer: t.peer.clone(),
                name: t.name.clone(),
                paths: t.src_paths.clone(),
                room: t.room.clone(),
                batch: t.batch.clone(),
                created_at: t.created_at,
                build: t.build.clone(),
            })
            .collect();
        if let Err(e) = self
            .vault
            .save(&self.data_dir.join("pending.json"), &pending)
        {
            warn!("pending save failed: {e:#}");
        }
    }

    // -----------------------------------------------------------------------------------------
    // Answers to builds (test results)
    // -----------------------------------------------------------------------------------------

    /// Answer a received build: verdict, text and optional attachments (logs, screenshots).
    /// Without a connection the answer is kept and delivered on the next one; attachments need
    /// the sender online.
    pub fn send_feedback(
        self: &Arc<Self>,
        tid: &str,
        verdict: Verdict,
        text: &str,
        paths: Vec<String>,
    ) -> Result<bool> {
        let text = proto::sanitize_text(text, proto::MAX_FEEDBACK_LEN);
        let peer = {
            let mut inner = self.lock();
            let t = inner
                .transfers
                .get_mut(tid)
                .context("передача не найдена")?;
            if t.outgoing || t.state != TState::Done {
                bail!("ответить можно только на полученную сборку");
            }
            if text.is_empty() && paths.is_empty() && verdict == Verdict::Note {
                bail!("ответ пустой");
            }
            let peer = t.peer.clone();
            let online = inner
                .peers
                .get(&peer)
                .is_some_and(|p| p.state == PState::Connected);
            if !paths.is_empty() && !online {
                bail!("отправитель не в сети — вложения можно передать, когда он подключится");
            }
            if let Some(t) = inner.transfers.get_mut(tid) {
                t.feedback = Some(FeedbackRec {
                    verdict,
                    text: text.clone(),
                    ts: now_ms(),
                    delivered: false,
                });
            }
            self.save_history(&mut inner);
            peer
        };
        self.flush_feedback(&peer);
        if !paths.is_empty() {
            self.send_inner(vec![peer.clone()], paths, None, Some(tid.to_string()), None)?;
        }
        self.changed();
        Ok(self
            .lock()
            .transfers
            .get(tid)
            .and_then(|t| t.feedback.as_ref())
            .is_some_and(|f| f.delivered))
    }

    /// Send every answer to `peer` that did not reach it yet.
    fn flush_feedback(&self, peer: &str) {
        let mut inner = self.lock();
        let pending: Vec<(String, Verdict, String)> = inner
            .transfers
            .values()
            .filter(|t| !t.outgoing && t.peer == peer)
            .filter_map(|t| {
                t.feedback
                    .as_ref()
                    .filter(|f| !f.delivered)
                    .map(|f| (t.id.clone(), f.verdict, f.text.clone()))
            })
            .collect();
        let mut any = false;
        for (id, verdict, text) in pending {
            if inner.send_to(
                peer,
                Msg::Feedback {
                    id: id.clone(),
                    verdict,
                    text,
                },
            ) && let Some(f) = inner
                .transfers
                .get_mut(&id)
                .and_then(|t| t.feedback.as_mut())
            {
                f.delivered = true;
                any = true;
            }
        }
        if any {
            self.save_history(&mut inner);
            drop(inner);
            self.changed();
        }
    }

    fn on_feedback(&self, peer: &str, id: &str, verdict: Verdict, text: &str) {
        let mut inner = self.lock();
        let Some(t) = inner.transfers.get_mut(id) else {
            return;
        };
        if !t.outgoing || t.peer != peer {
            return;
        }
        t.feedback = Some(FeedbackRec {
            verdict,
            text: proto::sanitize_text(text, proto::MAX_FEEDBACK_LEN),
            ts: now_ms(),
            delivered: true,
        });
        self.save_history(&mut inner);
        drop(inner);
        self.changed();
    }

    fn fail_transfer(&self, tid: &str, err: String) {
        warn!(tid, "transfer failed: {err}");
        let mut inner = self.lock();
        if let Some(t) = inner.transfers.get_mut(tid)
            && !t.state.finished()
            && t.state != TState::Waiting
        {
            t.state = TState::Failed;
            t.error = Some(err);
        }
        drop(inner);
        self.changed();
    }

    fn set_tstate(&self, tid: &str, st: TState) {
        if let Some(t) = self.lock().transfers.get_mut(tid)
            && !t.state.finished()
        {
            t.state = st;
        }
        self.changed();
    }

    fn add_progress(&self, tid: &str, n: u64) {
        if let Some(t) = self.lock().transfers.get_mut(tid) {
            t.transferred += n;
        }
        self.changed();
    }

    fn is_cancelled(&self, tid: &str) -> bool {
        self.lock()
            .transfers
            .get(tid)
            .map(|t| t.cancel.load(Ordering::SeqCst))
            .unwrap_or(true)
    }

    /// Handle one control message from a connected peer.
    fn handle_msg(self: &Arc<Self>, peer: &str, msg: Msg) -> Result<()> {
        match msg {
            Msg::Chat { text } => {
                let text = proto::sanitize_text(&text, MAX_CHAT_LEN);
                if let Some(p) = self.lock().peers.get_mut(peer) {
                    p.push_message(ChatView {
                        from_me: false,
                        text,
                        ts: now_ms(),
                    });
                }
                self.changed();
            }
            Msg::RoomInvite {
                room,
                name,
                members,
            } => self.on_room_invite(peer, room, name, members),
            Msg::RoomReply { room, accept } => self.on_room_reply(peer, &room, accept),
            Msg::RoomUpdate {
                room,
                name,
                members,
            } => {
                let mut inner = self.lock();
                if let Some(r) = inner
                    .rooms
                    .joined
                    .iter_mut()
                    .find(|r| r.id == room && r.owner == peer)
                {
                    r.name = proto::sanitize_text(&name, MAX_NAME_LEN);
                    r.members = members.min(MAX_ROOM_MEMBERS as u32);
                    self.save_rooms(&inner);
                }
                drop(inner);
                self.changed();
            }
            Msg::RoomRemoved { room, .. } => {
                // Only the owner of a room can take us out of it.
                let mut inner = self.lock();
                let before = inner.rooms.joined.len();
                inner
                    .rooms
                    .joined
                    .retain(|r| !(r.id == room && r.owner == peer));
                inner
                    .invites
                    .retain(|id, i| !(*id == room && i.from == peer));
                if inner.rooms.joined.len() != before {
                    self.save_rooms(&inner);
                }
                drop(inner);
                self.changed();
            }
            Msg::Offer {
                manifest,
                signature,
                room,
                reply_to,
            } => self.on_offer(peer, manifest, signature, room, reply_to)?,
            Msg::Feedback { id, verdict, text } => self.on_feedback(peer, &id, verdict, &text),
            Msg::Accept { id, offsets, swarm } => {
                let ok = {
                    let mut inner = self.lock();
                    match inner.transfers.get_mut(&id) {
                        Some(t) if t.outgoing && t.peer == peer && t.state == TState::Offered => {
                            if offsets.len() != t.files.len()
                                || offsets.iter().zip(&t.files).any(|(o, f)| *o > f.size)
                            {
                                bail!("неверный ответ на предложение");
                            }
                            if swarm && t.swarm_meta.is_some() {
                                drop(inner);
                                swarm_net::on_recipient(self, peer, &id);
                                return Ok(());
                            }
                            t.state = TState::Queued;
                            t.transferred = offsets.iter().sum();
                            t.last_sample = (Instant::now(), t.transferred);
                            true
                        }
                        // Accept for an unknown / foreign / already handled transfer: ignore.
                        _ => false,
                    }
                };
                if ok {
                    self.changed();
                    let node = self.clone();
                    let peer = peer.to_string();
                    tokio::spawn(async move {
                        if let Err(e) = send_data(&node, &peer, &id, offsets).await
                            && !node.is_cancelled(&id)
                        {
                            node.fail_transfer(&id, format!("{e:#}"));
                        }
                    });
                }
            }
            Msg::Decline { id } => self.finish_remote(peer, &id, TState::Declined, None),
            Msg::Cancel { id } => {
                {
                    let inner = self.lock();
                    if let Some(t) = inner.transfers.get(&id)
                        && t.peer == peer
                    {
                        t.cancel.store(true, Ordering::SeqCst);
                    }
                }
                self.finish_remote(
                    peer,
                    &id,
                    TState::Cancelled,
                    Some("Собеседник отменил передачу".into()),
                );
                swarm_net::drop_cancelled(&mut self.lock());
            }
            m @ (Msg::SwarmJoin { .. }
            | Msg::Have { .. }
            | Msg::HaveOne { .. }
            | Msg::Request { .. }
            | Msg::Busy { .. }) => swarm_net::on_msg(self, peer, m)?,
            Msg::Done { id, ok, error } => {
                // Only the receiver of an outgoing transfer may report it done.
                let outgoing = self
                    .lock()
                    .transfers
                    .get(&id)
                    .map(|t| t.outgoing)
                    .unwrap_or(false);
                if !outgoing {
                    return Ok(());
                }
                if ok {
                    self.finish_remote(peer, &id, TState::Done, None);
                } else {
                    self.finish_remote(
                        peer,
                        &id,
                        TState::Failed,
                        error.map(|e| proto::sanitize_text(&e, 300)),
                    );
                }
            }
            Msg::Unknown => {}
            Msg::Hello { .. }
            | Msg::Welcome { .. }
            | Msg::Reject { .. }
            | Msg::FriendAccepted { .. }
            | Msg::SwarmHello { .. }
            | Msg::SwarmWelcome { .. } => {
                bail!("неожиданное сообщение")
            }
        }
        Ok(())
    }

    fn finish_remote(&self, peer: &str, id: &str, st: TState, err: Option<String>) {
        let mut inner = self.lock();
        if let Some(t) = inner.transfers.get_mut(id)
            && t.peer == peer
            && !t.state.finished()
        {
            t.state = st;
            t.error = err;
            if st == TState::Done {
                t.transferred = t.total;
                t.signature_ok = Some(true);
            }
        }
        if st.finished() {
            swarm_net::recipient_finished(&mut inner, peer, id);
        }
        drop(inner);
        self.changed();
    }

    fn on_offer(
        self: &Arc<Self>,
        peer: &str,
        manifest_raw: String,
        signature: String,
        room: Option<String>,
        reply_to: Option<String>,
    ) -> Result<()> {
        let peer_id: EndpointId = peer.parse()?;
        let sig_ok = verify_signature(&peer_id, &manifest_raw, &signature);
        let m: Manifest = serde_json::from_str(&manifest_raw).context("неверный манифест")?;
        let mut t = Transfer::new(
            m.id.clone(),
            peer.to_string(),
            false,
            proto::sanitize_text(&m.name, 200),
            TState::Incoming,
        );
        t.manifest_hash = Some(
            blake3::hash(&proto::signing_bytes(&manifest_raw))
                .to_hex()
                .to_string(),
        );
        t.total = m.total;
        // Keep the room tag only if we really are in that room and the sender owns it.
        t.room = room.filter(|r| {
            self.lock()
                .rooms
                .joined
                .iter()
                .any(|j| j.id == *r && j.owner == peer)
        });
        // Attachments to an answer: only for a build we sent to this very peer.
        if let Some(parent) = reply_to {
            let inner = self.lock();
            if let Some(b) = inner.transfers.get(&parent)
                && b.outgoing
                && b.peer == peer
            {
                t.reply_to = Some(parent);
                t.room = b.room.clone();
            }
        }

        let pending_from_peer = {
            let inner = self.lock();
            inner
                .transfers
                .values()
                .filter(|o| o.peer == peer && o.state == TState::Incoming)
                .count()
        };
        let check = (|| -> Result<()> {
            if !sig_ok {
                bail!("подпись манифеста неверна — передача отклонена");
            }
            if m.v != 1 || m.sender != peer {
                bail!("манифест подписан не этим собеседником");
            }
            uuid::Uuid::parse_str(&m.id).context("неверный id передачи")?;
            files::validate_manifest_files(&m.files, m.total)?;
            if let Some(meta) = &m.swarm {
                sw::validate_meta(meta, m.total)?;
            }
            if pending_from_peer >= MAX_PENDING_OFFERS_PER_PEER {
                bail!("слишком много неотвеченных предложений от этого собеседника");
            }
            Ok(())
        })();

        let mut inner = self.lock();
        // The same hand-out offered again after a broken connection.
        let mut resume = false;
        if let Some(old) = inner.transfers.get(&m.id) {
            if old.outgoing || old.peer != peer {
                bail!("повторный id передачи");
            }
            match old.state {
                TState::Done => {
                    drop(inner);
                    let _ = self.send_ctrl(
                        peer,
                        Msg::Done {
                            id: m.id.clone(),
                            ok: true,
                            error: None,
                        },
                    );
                    return Ok(());
                }
                TState::Declined => {
                    drop(inner);
                    let _ = self.send_ctrl(peer, Msg::Decline { id: m.id.clone() });
                    return Ok(());
                }
                // Already asked / still downloading (swarm goes on without the owner): keep it.
                TState::Incoming | TState::Active | TState::Verifying => return Ok(()),
                // Broken earlier: the user had accepted it, so continue without asking again.
                TState::Failed | TState::Cancelled if old.staging.is_some() && check.is_ok() => {
                    resume = old.state == TState::Failed;
                    let feedback = old.feedback.clone();
                    t.feedback = feedback;
                    inner.transfers.remove(&m.id);
                }
                _ => {
                    inner.transfers.remove(&m.id);
                }
            }
        }
        match check {
            Ok(()) => {
                t.build = m.build.as_ref().and_then(|b| b.clean());
                t.files = m.files;
                t.swarm_meta = m.swarm;
                t.signature_ok = Some(true);
                t.manifest_raw = Some((manifest_raw, signature));
                let id = t.id.clone();
                inner.transfers.insert(id.clone(), t);
                if resume {
                    drop(inner);
                    self.changed();
                    if let Err(e) = self.respond_offer(&id, true) {
                        self.fail_transfer(&id, format!("{e:#}"));
                    }
                    return Ok(());
                }
            }
            Err(e) => {
                t.state = TState::Failed;
                t.signature_ok = Some(sig_ok);
                t.error = Some(format!("{e:#}"));
                let id = t.id.clone();
                inner.transfers.insert(id.clone(), t);
                drop(inner);
                let _ = self.send_ctrl(peer, Msg::Decline { id });
                self.changed();
                return Ok(());
            }
        }
        drop(inner);
        self.changed();
        Ok(())
    }
}

impl Peer {
    fn new(id: EndpointId, name: String, my_id: &EndpointId) -> Self {
        Peer {
            id,
            name,
            state: PState::Disconnected,
            sas: sas::sas(id.as_bytes(), my_id.as_bytes()),
            messages: VecDeque::new(),
            last_error: None,
            session: None,
            pending: None,
            path: String::new(),
            invite: None,
            dial_invite: None,
            dial_intent: None,
            knock: None,
            friend_req: None,
            friend_out: false,
            epoch: 0,
            auto_dial: false,
            app: None,
        }
    }

    fn push_message(&mut self, m: ChatView) {
        self.messages.push_back(m);
        while self.messages.len() > MAX_MESSAGES {
            self.messages.pop_front();
        }
    }
}

impl Transfer {
    fn new(id: String, peer: String, outgoing: bool, name: String, state: TState) -> Self {
        Transfer {
            id,
            peer,
            outgoing,
            name,
            state,
            files: Vec::new(),
            total: 0,
            transferred: 0,
            error: None,
            manifest_hash: None,
            signature_ok: None,
            saved_path: None,
            created_at: now_ms(),
            batch: None,
            room: None,
            sources: Vec::new(),
            manifest_raw: None,
            staging: None,
            receiving: false,
            swarm_meta: None,
            swarm: None,
            feedback: None,
            reply_to: None,
            restored_files: 0,
            src_paths: Vec::new(),
            build: None,
            cancel: Arc::new(AtomicBool::new(false)),
            speed: 0.0,
            last_sample: (Instant::now(), 0),
        }
    }
}

const MAX_HISTORY: usize = 500;

fn history_fingerprint(inner: &Inner) -> u64 {
    let mut h = blake3::Hasher::new();
    let mut ids: Vec<(&String, TState, i64)> = inner
        .transfers
        .values()
        .filter(|t| t.state.finished() || (t.outgoing && t.room.is_some()))
        .map(|t| {
            (
                &t.id,
                t.state,
                t.feedback
                    .as_ref()
                    .map(|f| f.ts + f.delivered as i64)
                    .unwrap_or(0),
            )
        })
        .collect();
    ids.sort_by(|a, b| a.0.cmp(b.0));
    for (id, st, fb) in ids {
        h.update(id.as_bytes());
        h.update(st.as_str_hist().as_bytes());
        h.update(&fb.to_le_bytes());
    }
    // 0 is reserved for "nothing saved yet".
    u64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().unwrap_or([0; 8])) | 1
}

impl TState {
    fn as_str_hist(self) -> &'static str {
        match self {
            TState::Done => "d",
            TState::Declined => "x",
            TState::Cancelled => "c",
            TState::Failed => "f",
            TState::Waiting => "w",
            _ => "-",
        }
    }
}

fn load_history(vault: &store::Vault, dir: &std::path::Path) -> HashMap<String, Transfer> {
    let recs: Vec<HistoryRec> = vault.load(&dir.join("history.json")).unwrap_or_default();
    recs.into_iter()
        .filter(|r| r.state.finished())
        .take(MAX_HISTORY)
        .map(|r| {
            let mut t = Transfer::new(r.id.clone(), r.peer, r.outgoing, r.name, r.state);
            t.restored_files = r.file_count;
            t.total = r.total;
            t.transferred = if r.state == TState::Done { r.total } else { 0 };
            t.error = r.error;
            t.manifest_hash = r.manifest_hash;
            t.signature_ok = (r.state == TState::Done).then_some(true);
            t.saved_path = r.saved_path;
            t.created_at = r.created_at;
            t.batch = r.batch;
            t.room = r.room;
            t.reply_to = r.reply_to;
            t.feedback = r.feedback;
            t.build = r.build;
            t.src_paths = r.src;
            (r.id, t)
        })
        .collect()
}

/// Room hand-outs that did not reach their recipient before the app was closed.
fn load_pending(vault: &store::Vault, dir: &std::path::Path, into: &mut HashMap<String, Transfer>) {
    let recs: Vec<PendingRec> = vault.load(&dir.join("pending.json")).unwrap_or_default();
    for r in recs {
        if into.contains_key(&r.id) || r.paths.is_empty() {
            continue;
        }
        let mut t = Transfer::new(r.id.clone(), r.peer, true, r.name, TState::Waiting);
        t.src_paths = r.paths;
        t.room = r.room;
        t.batch = r.batch;
        t.created_at = r.created_at;
        t.build = r.build;
        into.insert(r.id, t);
    }
}

fn display_name(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn verify_signature(peer: &EndpointId, manifest: &str, sig_hex: &str) -> bool {
    let Ok(bytes) = hex::decode(sig_hex) else {
        return false;
    };
    let Ok(arr) = <[u8; 64]>::try_from(bytes.as_slice()) else {
        return false;
    };
    let sig = iroh::Signature::from_bytes(&arr);
    peer.verify(&proto::signing_bytes(manifest), &sig).is_ok()
}

/// Partial downloads are kept per (sender, content) so re-sending the same build resumes.
fn staging_dir(download_dir: &std::path::Path, peer: &str, files: &[ManifestFile]) -> PathBuf {
    let mut h = blake3::Hasher::new_derive_key("goget 2026 staging v1");
    h.update(peer.as_bytes());
    for f in files {
        h.update(f.path.as_bytes());
        h.update(&f.size.to_le_bytes());
        h.update(f.hash.as_bytes());
    }
    download_dir
        .join(".goget-partial")
        .join(&h.finalize().to_hex()[..24])
}

// ---------------------------------------------------------------------------------------------
// Background loops
// ---------------------------------------------------------------------------------------------

async fn emit_loop(node: Shared) {
    loop {
        node.dirty.notified().await;
        // Coalesce bursts (progress updates) into at most ~8 UI updates per second.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let snap = node.snapshot();
        (node.sink)(snap);
    }
}

async fn monitor_loop(node: Shared) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    loop {
        tick.tick().await;
        let relay = net::home_relay(&node.endpoint);
        let mut changed = false;
        {
            let mut inner = node.lock();
            if inner.home_relay != relay {
                inner.home_relay = relay;
                changed = true;
            }
            for p in inner.peers.values_mut() {
                if let Some(s) = &p.session {
                    let k = net::path_kind(&s.conn);
                    if k != p.path {
                        p.path = k;
                        changed = true;
                    }
                }
            }
            // keep speed estimates fresh while transfers are running
            if inner.transfers.values().any(|t| t.state == TState::Active) {
                changed = true;
            }
            node.save_history(&mut inner);
        }
        if changed {
            node.changed();
        }
    }
}

/// Keeps room partners connected without anybody pressing "Connect": members dial the owners of
/// their rooms, owners dial members with waiting hand-outs, and everybody dials whoever still has
/// to receive an answer from us. Retries back off exponentially per peer.
async fn reconnect_loop(node: Shared) {
    let mut backoff: HashMap<String, (Instant, Duration)> = HashMap::new();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut tick = tokio::time::interval(Duration::from_secs(3));
    loop {
        tick.tick().await;
        let now = Instant::now();
        let targets: Vec<String> = {
            let inner = node.lock();
            let mut want: HashSet<String> =
                inner.rooms.joined.iter().map(|r| r.owner.clone()).collect();
            for t in inner.transfers.values() {
                let waiting = t.outgoing && t.state == TState::Waiting;
                let answer = !t.outgoing && t.feedback.as_ref().is_some_and(|f| !f.delivered);
                if (waiting || answer) && inner.room_related(&t.peer) {
                    want.insert(t.peer.clone());
                }
            }
            // Connected peers reset their backoff.
            backoff.retain(|k, _| {
                inner
                    .peers
                    .get(k)
                    .is_none_or(|p| p.state != PState::Connected)
            });
            let mut v: Vec<String> = want
                .into_iter()
                .filter(|k| inner.room_related(k))
                .filter(|k| {
                    inner
                        .peers
                        .get(k)
                        .is_none_or(|p| p.state == PState::Disconnected)
                })
                .filter(|k| backoff.get(k).is_none_or(|(at, _)| *at <= now))
                .collect();
            v.sort();
            v.truncate(RECONNECT_BURST);
            v
        };
        for k in targets {
            let delay = backoff
                .get(&k)
                .map(|(_, d)| (*d * 2).min(RECONNECT_MAX))
                .unwrap_or(RECONNECT_BASE);
            // Jitter so two sides restarted together do not dial in lockstep forever.
            let jitter = Duration::from_millis(rand::random::<u64>() % 3000);
            backoff.insert(k.clone(), (now + delay + jitter, delay));
            if node.connect_with(&k, None, Intent::Rejoin).is_ok()
                && let Some(p) = node.lock().peers.get_mut(&k)
                && p.state == PState::Connecting
            {
                p.auto_dial = true;
            }
        }
    }
}

async fn accept_loop(node: Shared) {
    while let Some(incoming) = node.endpoint.accept().await {
        let node = node.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_incoming(node, incoming).await {
                if let Some(p) = e.downcast_ref::<PreAuth>() {
                    PRE_AUTH_FAILURES.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!("unauthenticated handshake dropped: {}", p.0);
                } else {
                    info!("incoming connection ended: {e:#}");
                }
            }
        });
    }
}

async fn reject(send: SendStream, conn: &Connection, reason: &str) {
    reject_with(send, conn, reason, None).await
}

/// We are not (or no longer) in the other side's favourites.
const NOT_FRIENDS: &str = "not_friends";

async fn reject_with(mut send: SendStream, conn: &Connection, reason: &str, code: Option<&str>) {
    let _ = proto::write_frame(
        &mut send,
        &Msg::Reject {
            reason: reason.into(),
            code: code.map(Into::into),
        },
    )
    .await;
    let _ = send.finish();
    // Give the frame a moment to leave before closing.
    tokio::time::sleep(Duration::from_millis(300)).await;
    conn.close(2u32.into(), b"rejected");
}

/// A connection attempt that failed before the TLS handshake finished.
#[derive(Debug)]
struct PreAuth(String);
impl std::fmt::Display for PreAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PreAuth {}

/// Unauthenticated handshakes dropped since start (diagnostics).
pub static PRE_AUTH_FAILURES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

async fn handle_incoming(node: Shared, incoming: iroh::endpoint::Incoming) -> Result<()> {
    let conn = match tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming).await {
        Ok(Ok(c)) => c,
        // The TLS handshake failed before the other side proved any identity: port scanners,
        // dialers that gave up half-way (we raced them with our own dial), or an address from a
        // stale lookup that now belongs to someone else ("authentication failed"). Nothing to
        // act on — counted for diagnostics, logged at debug level only.
        Ok(Err(e)) => return Err(anyhow::Error::new(PreAuth(e.to_string()))),
        Err(_) => return Err(anyhow::Error::new(PreAuth("handshake timeout".into()))),
    };
    if conn.alpn() == sw::SWARM_ALPN {
        return swarm_net::handle_swarm_incoming(node, conn).await;
    }
    let remote = net::remote_id(&conn)?;
    let key = remote.to_string();
    let (send, mut recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.accept_bi())
        .await
        .context("timeout")??;
    let hello: Msg = tokio::time::timeout(HANDSHAKE_TIMEOUT, proto::read_frame(&mut recv))
        .await
        .context("timeout")??
        .context("closed")?;
    let Msg::Hello {
        version,
        name,
        invite,
        intent,
        app,
    } = hello
    else {
        bail!("expected hello")
    };
    let invite = invite.map(|i| InviteInfo {
        room: proto::sanitize_text(&i.room, 64),
        name: proto::sanitize_text(&i.name, MAX_NAME_LEN),
    });
    if version != PROTOCOL_VERSION {
        reject_with(
            send,
            &conn,
            &format!("несовместимая версия GoGet (у меня {APP_VERSION})"),
            Some(OUTDATED),
        )
        .await;
        bail!("version mismatch");
    }
    let peer_app = app.map(|a| proto::sanitize_text(&a, 32));
    let name = proto::sanitize_text(&name, MAX_NAME_LEN);

    if intent == Some(Intent::Friend) {
        return handle_friend_knock(node, remote, name, conn, send).await;
    }

    enum Decision {
        Auto,
        Ask(oneshot::Receiver<bool>),
        Drop(&'static str),
        Refuse(&'static str),
        Full,
    }
    // Decide whether we need to ask the user.
    let decision = {
        let mut inner = node.lock();
        let is_contact = inner.contacts.contains_key(&key);
        let favorite = inner.is_favorite(&key);
        let related = inner.room_related(&key);
        let active = inner.active_peers();
        let my_id = node.my_id;
        let known = inner.peers.contains_key(&key);
        let state = inner.peers.get(&key).map(|p| p.state);
        // Who may knock at all: meetings and room invitations come only from favourites,
        // reconnects only between a room owner and its members.
        let refuse = match intent {
            Some(Intent::Meet) if !favorite => Some("сначала добавьтесь друг к другу в избранное"),
            Some(Intent::Room) if !favorite || invite.is_none() => {
                Some("в комнату приглашают только из избранного")
            }
            Some(Intent::Rejoin) if !related && !favorite => Some("вы не в общей комнате"),
            _ => None,
        };
        // Reconnects in a room and dials from favourites we are already talking to need no prompt.
        let auto = match intent {
            Some(Intent::Rejoin) => related,
            None => is_contact && known,
            _ => false,
        };
        match state {
            // Both sides dialed at the same moment: the smaller id's outgoing connection wins.
            Some(PState::Connecting) if node.my_id.as_bytes() < remote.as_bytes() => {
                Decision::Drop("duplicate")
            }
            Some(PState::Incoming) => Decision::Drop("busy"),
            Some(PState::Connecting) | Some(PState::Connected) => Decision::Auto,
            _ if refuse.is_some() => Decision::Refuse(refuse.unwrap()),
            _ if active >= MAX_PEERS => Decision::Full,
            _ => {
                let peer = inner
                    .peers
                    .entry(key.clone())
                    .or_insert_with(|| Peer::new(remote, name.clone(), &my_id));
                if peer.name.is_empty() {
                    peer.name = name.clone();
                }
                if auto {
                    // Reserve the slot while the handshake finishes.
                    peer.state = PState::Connecting;
                    Decision::Auto
                } else {
                    let (tx, rx) = oneshot::channel();
                    peer.pending = Some(tx);
                    peer.state = PState::Incoming;
                    peer.knock = intent;
                    peer.invite = if intent.is_none() || intent == Some(Intent::Room) {
                        invite.clone()
                    } else {
                        None
                    };
                    Decision::Ask(rx)
                }
            }
        }
    };

    let accepted = match decision {
        Decision::Drop(reason) => {
            conn.close(1u32.into(), reason.as_bytes());
            return Ok(());
        }
        Decision::Refuse(reason) => {
            let code = (intent != Some(Intent::Rejoin)).then_some(NOT_FRIENDS);
            reject_with(send, &conn, reason, code).await;
            return Ok(());
        }
        Decision::Full => {
            reject(
                send,
                &conn,
                &format!("достигнут предел подключений ({MAX_PEERS}/{MAX_PEERS})"),
            )
            .await;
            return Ok(());
        }
        Decision::Auto => true,
        Decision::Ask(rx) => {
            node.changed();
            tokio::select! {
                r = tokio::time::timeout(USER_DECISION_TIMEOUT, rx) => matches!(r, Ok(Ok(true))),
                _ = conn.closed() => false,
            }
        }
    };

    if !accepted {
        reject(send, &conn, "пользователь отклонил подключение").await;
        let mut inner = node.lock();
        if let Some(p) = inner.peers.get_mut(&key)
            && p.state == PState::Incoming
        {
            p.state = PState::Disconnected;
            p.pending = None;
            p.knock = None;
            p.invite = None;
        }
        node.forget_if_stranger(&mut inner, &key);
        drop(inner);
        node.changed();
        return Ok(());
    }

    let my_name = node.lock().settings.name.clone();
    let mut send = send;
    if let Some(p) = node.lock().peers.get_mut(&key) {
        p.app = peer_app;
    }
    let welcome = Msg::Welcome {
        version: PROTOCOL_VERSION,
        name: my_name,
        app: Some(APP_VERSION.into()),
    };
    if let Err(e) = proto::write_frame(&mut send, &welcome).await {
        // Release the slot we reserved; leave an already running session alone.
        let mut inner = node.lock();
        if let Some(p) = inner.peers.get_mut(&key)
            && p.state != PState::Connected
        {
            p.state = PState::Disconnected;
        }
        drop(inner);
        node.changed();
        return Err(e);
    }
    run_session(node, remote, name, conn, send, recv, false).await;
    Ok(())
}

/// The peer's address record may take a few seconds to appear after it comes online, and the
/// first hole-punching attempt can fail on difficult NATs — so retry for up to ~45 s.
async fn dial_with_retry(node: &Shared, id: EndpointId) -> Result<Connection> {
    let key = id.to_string();
    dial_with_retry_while(node, id, || {
        node.lock()
            .peers
            .get(&key)
            .map(|p| p.state == PState::Connecting)
            .unwrap_or(false)
    })
    .await
}

async fn dial_with_retry_while(
    node: &Shared,
    id: EndpointId,
    still_wanted: impl Fn() -> bool,
) -> Result<Connection> {
    if !node.local {
        let _ = tokio::time::timeout(Duration::from_secs(10), node.endpoint.online()).await;
    }
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut last_err = anyhow!("нет ответа");
    loop {
        match tokio::time::timeout(Duration::from_secs(15), net::dial(&node.endpoint, id)).await {
            Ok(Ok(c)) => return Ok(c),
            Ok(Err(e)) => last_err = e,
            Err(_) => last_err = anyhow!("таймаут"),
        }
        if !still_wanted() || Instant::now() > deadline {
            break;
        }
        warn!("dial {id} failed, retrying: {last_err:#}");
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(anyhow!(
        "Не удалось достучаться до собеседника: он не в сети или ID неверный ({last_err:#})"
    ))
}

async fn dial_task(node: Shared, id: EndpointId) {
    let key = id.to_string();
    let gen_before = node.lock().peers.get(&key).map(|p| p.epoch).unwrap_or(0);
    let res: Result<(Connection, SendStream, RecvStream, String)> = async {
        let conn = dial_with_retry(&node, id).await?;
        let (mut send, mut recv) = conn.open_bi().await?;
        let (my_name, invite, intent) = {
            let inner = node.lock();
            let p = inner.peers.get(&key);
            let invite = p.and_then(|p| p.dial_invite.clone());
            let intent = p.and_then(|p| p.dial_intent);
            (inner.settings.name.clone(), invite, intent)
        };
        proto::write_frame(
            &mut send,
            &Msg::Hello {
                version: PROTOCOL_VERSION,
                name: my_name,
                invite,
                intent,
                app: Some(APP_VERSION.into()),
            },
        )
        .await?;
        let reply: Option<Msg> = tokio::time::timeout(
            USER_DECISION_TIMEOUT + HANDSHAKE_TIMEOUT,
            proto::read_frame(&mut recv),
        )
        .await
        .map_err(|_| anyhow!("Собеседник не ответил на запрос"))?
        .unwrap_or(None);
        match reply {
            Some(Msg::Welcome { version, name, app }) if version == PROTOCOL_VERSION => {
                if let Some(p) = node.lock().peers.get_mut(&key) {
                    p.app = app.map(|a| proto::sanitize_text(&a, 32));
                }
                Ok((conn, send, recv, proto::sanitize_text(&name, MAX_NAME_LEN)))
            }
            Some(Msg::Welcome { .. }) => Err(anyhow!(
                "Несовместимые версии GoGet — обновите приложение у обоих (у вас {APP_VERSION})"
            )),
            Some(Msg::Reject { code, .. }) if code.as_deref() == Some(OUTDATED) => Err(anyhow!(
                "У собеседника другая версия протокола GoGet — обновите приложение у обоих (у вас {APP_VERSION})"
            )),
            Some(Msg::Reject { reason, code }) => {
                if code.as_deref() == Some(NOT_FRIENDS) {
                    // They removed us from favourites: mirror it, so the UI offers a new request
                    // instead of a meeting that can never be accepted.
                    let mut inner = node.lock();
                    if let Some(c) = inner.contacts.get_mut(&key)
                        && c.favorite
                    {
                        c.favorite = false;
                        node.save_contacts(&inner);
                    }
                    return Err(anyhow!(
                        "Вы больше не в избранном у этого человека — отправьте заявку заново"
                    ));
                }
                Err(anyhow!(
                    "Собеседник отклонил подключение: {}",
                    proto::sanitize_text(&reason, 200)
                ))
            }
            _ => Err(anyhow!("Собеседник закрыл соединение")),
        }
    }
    .await;

    match res {
        Ok((conn, send, recv, name)) => {
            // If a parallel incoming session exists, run_session keeps the preferred one.
            run_session(node, id, name, conn, send, recv, true).await
        }
        Err(e) => {
            // If a parallel incoming connection already took over, stay quiet.
            let superseded = {
                let inner = node.lock();
                inner
                    .peers
                    .get(&key)
                    .map(|p| p.epoch != gen_before || p.state != PState::Connecting)
                    .unwrap_or(true)
            };
            if !superseded {
                node.on_session_end(&key, Some(gen_before), Some(format!("{e:#}")));
            }
        }
    }
}

/// Main loop for an established connection (same for both sides).
async fn run_session(
    node: Shared,
    id: EndpointId,
    announced_name: String,
    conn: Connection,
    send: SendStream,
    mut recv: RecvStream,
    dialed_by_me: bool,
) {
    let key = id.to_string();
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    // Deterministic tie-break, identical on both sides: the connection dialed by the smaller id wins.
    let i_am_smaller = node.my_id.as_bytes() < id.as_bytes();
    let preferred = dialed_by_me == i_am_smaller;
    let epoch = {
        let mut inner = node.lock();
        let my_id = node.my_id;
        let peer = inner
            .peers
            .entry(key.clone())
            .or_insert_with(|| Peer::new(id, String::new(), &my_id));
        let keep_old = peer
            .session
            .as_ref()
            .is_some_and(|old| old.preferred && !preferred && old.conn.close_reason().is_none());
        if keep_old {
            None
        } else {
            if let Some(old) = peer.session.take() {
                old.conn.close(3u32.into(), b"replaced");
            }
            Some(peer)
        }
        .map(|peer| {
            peer.epoch += 1;
            let epoch = peer.epoch;
            peer.state = PState::Connected;
            peer.last_error = None;
            peer.pending = None;
            peer.session = Some(Session {
                conn: conn.clone(),
                tx,
                preferred,
            });
            epoch
        })
    };
    let Some(epoch) = epoch else {
        // The other (preferred) connection already carries this session.
        conn.close(1u32.into(), b"duplicate");
        return;
    };
    {
        let mut inner = node.lock();
        let Some(peer) = inner.peers.get_mut(&key) else {
            return;
        };
        let name = if peer.name.is_empty() {
            announced_name.clone()
        } else {
            peer.name.clone()
        };
        // Contacts are made only by an accepted friend request, not by every session.
        peer.name = name;
    }
    node.sync_rooms(&key);
    node.flush_feedback(&key);
    node.deliver_waiting(&key);
    node.changed();
    info!(%id, "session established");

    // Writer: serialises all control messages onto the one stream.
    let writer = tokio::spawn(async move {
        let mut send = send;
        while let Some(m) = rx.recv().await {
            if proto::write_frame(&mut send, &m).await.is_err() {
                break;
            }
        }
        let _ = send.finish();
    });

    // Data streams opened by the peer.
    let uni = {
        let node = node.clone();
        let conn = conn.clone();
        let key = key.clone();
        tokio::spawn(async move {
            while let Ok(stream) = conn.accept_uni().await {
                let node = node.clone();
                let key = key.clone();
                tokio::spawn(async move {
                    if let Err(e) = receive_stream(&node, &key, stream).await {
                        warn!("receive failed: {e:#}");
                    }
                });
            }
        })
    };

    let reason: Option<String> = loop {
        match proto::read_frame::<_, Msg>(&mut recv).await {
            Ok(Some(m)) => {
                if let Err(e) = node.handle_msg(&key, m) {
                    warn!("protocol error from {key}: {e:#}");
                    break Some(format!("Ошибка протокола: {e:#}"));
                }
            }
            Ok(None) => break None,
            Err(e) => break Some(format!("Соединение потеряно: {e:#}")),
        }
    };
    writer.abort();
    uni.abort();
    conn.close(0u32.into(), b"done");
    node.on_session_end(&key, Some(epoch), reason);
}

// ---------------------------------------------------------------------------------------------
// Data plane
// ---------------------------------------------------------------------------------------------

/// Collect and hash the files once for all `targets` (peer, transfer id). With `pieces`, also
/// split the content into swarm pieces and hash each of them (same single pass over the data).
async fn prepare(
    node: &Shared,
    targets: &[(String, String)],
    paths: Vec<PathBuf>,
    pieces: bool,
) -> Result<(Vec<ManifestFile>, Vec<PathBuf>, Option<SwarmMeta>)> {
    let collected = tokio::task::spawn_blocking(move || files::collect(&paths)).await??;
    let total_guess: u64 = collected
        .iter()
        .map(|(_, p)| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum();
    {
        let mut inner = node.lock();
        for (_, tid) in targets {
            if let Some(t) = inner.transfers.get_mut(tid) {
                t.total = total_guess;
            }
        }
    }
    node.changed();

    let all_cancelled = || targets.iter().all(|(_, tid)| node.is_cancelled(tid));
    if pieces {
        let piece_size = sw::piece_size_for(total_guess);
        let n2 = node.clone();
        let tids: Vec<String> = targets.iter().map(|(_, t)| t.clone()).collect();
        let (rels, sources): (Vec<String>, Vec<PathBuf>) = collected.into_iter().unzip();
        let srcs = sources.clone();
        let (per_file, hashes) = tokio::task::spawn_blocking(move || {
            sw::hash_with_pieces(&srcs, piece_size, |n| {
                for t in &tids {
                    n2.add_progress(t, n)
                }
            })
        })
        .await??;
        if all_cancelled() {
            bail!("отменено");
        }
        let mfiles = rels
            .into_iter()
            .zip(per_file)
            .map(|(path, (size, hash))| ManifestFile { path, size, hash })
            .collect();
        let meta = SwarmMeta {
            piece_size,
            pieces: hashes,
        };
        return Ok((mfiles, sources, Some(meta)));
    }
    // Hash every file (BLAKE3) — this is what the receivers will check against.
    let mut mfiles = Vec::with_capacity(collected.len());
    let mut sources = Vec::with_capacity(collected.len());
    for (rel, abs) in collected {
        if all_cancelled() {
            bail!("отменено");
        }
        let n2 = node.clone();
        let tids: Vec<String> = targets.iter().map(|(_, t)| t.clone()).collect();
        let abs2 = abs.clone();
        let (size, hash) = tokio::task::spawn_blocking(move || {
            files::hash_file(&abs2, |n| {
                for t in &tids {
                    n2.add_progress(t, n)
                }
            })
        })
        .await??;
        mfiles.push(ManifestFile {
            path: rel,
            size,
            hash,
        });
        sources.push(abs);
    }
    Ok((mfiles, sources, None))
}

/// Build, sign and send the manifest for one recipient.
#[allow(clippy::too_many_arguments)]
fn offer(
    node: &Shared,
    peer: &str,
    tid: &str,
    mfiles: &[ManifestFile],
    sources: &[PathBuf],
    room: Option<String>,
    swarm: Option<SwarmMeta>,
    build: Option<BuildInfo>,
) -> Result<()> {
    let total = mfiles.iter().map(|f| f.size).sum();
    let (name, reply_to) = node
        .lock()
        .transfers
        .get(tid)
        .map(|t| (t.name.clone(), t.reply_to.clone()))
        .unwrap_or_default();
    let manifest = Manifest {
        v: 1,
        id: tid.to_string(),
        sender: node.my_id.to_string(),
        name,
        created: now_ms(),
        files: mfiles.to_vec(),
        total,
        swarm: swarm.clone(),
        build,
    };
    let raw = serde_json::to_string(&manifest)?;
    if raw.len() > proto::MAX_FRAME - 1024 {
        bail!("слишком много файлов для одной передачи — упакуйте в архив");
    }
    let sig = node.secret.sign(&proto::signing_bytes(&raw));
    let sig_hex = hex::encode(sig.to_bytes());
    {
        let mut inner = node.lock();
        let Some(t) = inner.transfers.get_mut(tid) else {
            return Ok(());
        };
        if t.state != TState::Preparing {
            return Ok(());
        }
        t.files = mfiles.to_vec();
        t.sources = sources.to_vec();
        t.total = total;
        t.transferred = 0;
        t.state = TState::Offered;
        t.swarm = swarm.as_ref().map(|m| sw::swarm_id(m, mfiles));
        t.swarm_meta = swarm;
        t.manifest_hash = Some(
            blake3::hash(&proto::signing_bytes(&raw))
                .to_hex()
                .to_string(),
        );
    }
    node.changed();
    node.send_ctrl(
        peer,
        Msg::Offer {
            manifest: raw,
            signature: sig_hex,
            room,
            reply_to,
        },
    )?;
    Ok(())
}

async fn send_data(node: &Shared, peer: &str, tid: &str, offsets: Vec<u64>) -> Result<()> {
    // Wait for an upload slot (state stays "queued" meanwhile).
    let _permit = node.upload_slots.clone().acquire_owned().await?;
    if node.is_cancelled(tid) {
        return Ok(());
    }
    node.set_tstate(tid, TState::Active);
    let (conn, files, sources) = {
        let inner = node.lock();
        let p = inner.peers.get(peer).context("нет собеседника")?;
        let s = p.session.as_ref().context("нет соединения")?;
        let t = inner.transfers.get(tid).context("нет передачи")?;
        (s.conn.clone(), t.files.clone(), t.sources.clone())
    };
    let mut stream = conn.open_uni().await?;
    proto::write_frame(
        &mut stream,
        &DataHeader {
            id: tid.to_string(),
            swarm: None,
            piece: None,
        },
    )
    .await?;
    let mut buf = vec![0u8; CHUNK];
    for ((f, src), off) in files.iter().zip(&sources).zip(&offsets) {
        let mut file = tokio::fs::File::open(src)
            .await
            .with_context(|| format!("не удалось открыть {}", src.display()))?;
        let len = file.metadata().await?.len();
        if len != f.size {
            bail!("файл {} изменился после начала отправки", f.path);
        }
        file.seek(std::io::SeekFrom::Start(*off)).await?;
        let mut left = f.size - off;
        while left > 0 {
            if node.is_cancelled(tid) {
                let _ = stream.reset(0u32.into());
                return Ok(());
            }
            let want = (left as usize).min(CHUNK);
            file.read_exact(&mut buf[..want]).await?;
            stream.write_all(&buf[..want]).await?;
            left -= want as u64;
            node.add_progress(tid, want as u64);
        }
    }
    stream.finish()?;
    // Wait until the receiver acknowledges (Done) — state is updated by the control loop.
    node.set_tstate(tid, TState::Verifying);
    Ok(())
}

/// A unidirectional stream from a peer: a swarm piece or a whole sequential transfer.
async fn receive_stream(node: &Shared, peer: &str, mut stream: RecvStream) -> Result<()> {
    let header: DataHeader = proto::read_frame(&mut stream)
        .await?
        .context("пустой поток")?;
    if let (Some(swarm), Some(piece)) = (&header.swarm, header.piece) {
        return swarm_net::receive_piece(node, peer, swarm, piece, stream).await;
    }
    receive_data(node, peer, header.id, stream).await
}

async fn receive_data(
    node: &Shared,
    peer: &str,
    tid: String,
    mut stream: RecvStream,
) -> Result<()> {
    let (files, download_dir, raw, staging) = {
        let mut inner = node.lock();
        let dl = PathBuf::from(&inner.settings.download_dir);
        let t = inner
            .transfers
            .get_mut(&tid)
            .context("неизвестная передача")?;
        if t.outgoing || t.peer != peer || t.state != TState::Active {
            bail!("поток для неактивной передачи");
        }
        if t.receiving {
            bail!("второй поток данных для одной передачи");
        }
        t.receiving = true;
        let staging = t.staging.clone().context("нет папки приёма")?;
        (t.files.clone(), dl, t.manifest_raw.clone(), staging)
    };

    let result: Result<PathBuf> = async {
        let mut buf = vec![0u8; CHUNK];
        for f in &files {
            let rel = files::safe_relative(&f.path)?;
            let path = staging.join(&rel);
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let existing = tokio::fs::metadata(&path)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            let off = if existing <= f.size { existing } else { 0 };
            let mut out = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&path)
                .await?;
            out.set_len(off).await?;
            out.seek(std::io::SeekFrom::Start(off)).await?;
            let mut left = f.size - off;
            while left > 0 {
                if node.is_cancelled(&tid) {
                    bail!("отменено");
                }
                let want = (left as usize).min(CHUNK);
                let n = stream
                    .read(&mut buf[..want])
                    .await?
                    .context("поток оборвался")?;
                if n == 0 {
                    bail!("поток оборвался");
                }
                out.write_all(&buf[..n]).await?;
                left -= n as u64;
                node.add_progress(&tid, n as u64);
            }
            out.flush().await?;
            out.sync_all().await?;
        }
        // Nothing beyond the announced bytes is allowed.
        let mut extra = [0u8; 1];
        if stream.read(&mut extra).await?.unwrap_or(0) != 0 {
            bail!("собеседник прислал лишние данные");
        }
        verify_and_publish(node, &tid, &files, &staging, &download_dir, raw)
            .await
            .map(|(saved, _)| saved)
    }
    .await;

    {
        let mut inner = node.lock();
        if let Some(t) = inner.transfers.get_mut(&tid) {
            t.receiving = false;
        }
    }
    report_received(node, peer, &tid, result.map(|s| (s, Vec::new()))).await;
    Ok(())
}

/// Check every file against its signed hash, move the tree into the download folder and keep
/// the receipt. Returns the path to show and the final path of every file.
async fn verify_and_publish(
    node: &Shared,
    tid: &str,
    files: &[ManifestFile],
    staging: &std::path::Path,
    download_dir: &std::path::Path,
    raw: Option<(String, String)>,
) -> Result<(PathBuf, Vec<PathBuf>)> {
    node.set_tstate(tid, TState::Verifying);
    let staging2 = staging.to_path_buf();
    let files2 = files.to_vec();
    tokio::task::spawn_blocking(move || -> Result<()> {
        for f in &files2 {
            let p = staging2.join(files::safe_relative(&f.path)?);
            let (size, hash) = files::hash_file(&p, |_| {})?;
            if size != f.size || hash != f.hash {
                let _ = std::fs::remove_file(&p);
                bail!(
                    "хеш файла {} не совпал — файл повреждён или подменён",
                    f.path
                );
            }
        }
        Ok(())
    })
    .await??;

    let container = {
        let name = node
            .lock()
            .transfers
            .get(tid)
            .map(|t| t.name.clone())
            .unwrap_or_default();
        let n = proto::sanitize_text(&name, 120);
        if files::safe_relative(&n).is_ok() {
            n
        } else {
            "GoGet-передача".to_string()
        }
    };
    let dl = download_dir.to_path_buf();
    let staging3 = staging.to_path_buf();
    let files3 = files.to_vec();
    let (saved, finals) = tokio::task::spawn_blocking(move || {
        files::publish_with_paths(&staging3, &dl, &files3, &container)
    })
    .await??;

    // Keep the signed manifest as a verifiable receipt of what was received and from whom.
    if let Some((m, s)) = raw {
        let dir = download_dir.join(".goget-receipts");
        let _ = std::fs::create_dir_all(&dir);
        let receipt = serde_json::json!({ "manifest": m, "signature": s, "savedTo": saved.to_string_lossy() });
        let _ = std::fs::write(
            dir.join(format!("{tid}.json")),
            serde_json::to_vec_pretty(&receipt).unwrap_or_default(),
        );
    }
    Ok((saved, finals))
}

/// Mark the incoming transfer done (or failed) and tell the sender.
async fn report_received(
    node: &Shared,
    peer: &str,
    tid: &str,
    result: Result<(PathBuf, Vec<PathBuf>)>,
) {
    let tid = tid.to_string();
    match result {
        Ok((saved, _)) => {
            {
                let mut inner = node.lock();
                if let Some(t) = inner.transfers.get_mut(&tid) {
                    t.state = TState::Done;
                    t.transferred = t.total;
                    t.saved_path = Some(saved.to_string_lossy().into_owned());
                    t.staging = None;
                }
            }
            node.changed();
            let _ = node.send_ctrl(
                peer,
                Msg::Done {
                    id: tid,
                    ok: true,
                    error: None,
                },
            );
        }
        Err(e) => {
            if node.is_cancelled(&tid) {
                return;
            }
            let msg = format!("{e:#}");
            node.fail_transfer(&tid, msg.clone());
            let _ = node.send_ctrl(
                peer,
                Msg::Done {
                    id: tid,
                    ok: false,
                    error: Some(msg),
                },
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Friend requests
// ---------------------------------------------------------------------------------------------

/// Someone asks to add each other to favourites. Accepting makes both favourites; the
/// connection is closed right after the answer either way.
async fn handle_friend_knock(
    node: Shared,
    remote: EndpointId,
    name: String,
    conn: Connection,
    mut send: SendStream,
) -> Result<()> {
    let key = remote.to_string();
    enum Knock {
        Yes,
        Flood,
        Ask(oneshot::Receiver<bool>),
    }
    let knock = {
        let mut inner = node.lock();
        let my_id = node.my_id;
        let pending = inner
            .peers
            .values()
            .filter(|p| p.friend_req.is_some())
            .count();
        let already = inner.is_favorite(&key);
        let crossed = inner.peers.get(&key).is_some_and(|p| p.friend_out);
        if already || crossed {
            // Already friends, or both sent a request at the same moment: that is a yes.
            inner.befriend(&key, &name);
            node.save_contacts(&inner);
            Knock::Yes
        } else if pending >= MAX_PENDING_FRIEND_REQUESTS
            || inner
                .peers
                .get(&key)
                .is_some_and(|p| p.friend_req.is_some())
        {
            Knock::Flood
        } else {
            let peer = inner
                .peers
                .entry(key.clone())
                .or_insert_with(|| Peer::new(remote, name.clone(), &my_id));
            if peer.name.is_empty() {
                peer.name = name.clone();
            }
            let (tx, rx) = oneshot::channel();
            peer.friend_req = Some(tx);
            Knock::Ask(rx)
        }
    };
    node.changed();
    let accepted = match knock {
        Knock::Yes => true,
        Knock::Flood => {
            reject(send, &conn, "слишком много неотвеченных заявок").await;
            return Ok(());
        }
        Knock::Ask(rx) => {
            let r = tokio::select! {
                r = tokio::time::timeout(FRIEND_DECISION_TIMEOUT, rx) => matches!(r, Ok(Ok(true))),
                _ = conn.closed() => false,
            };
            let mut inner = node.lock();
            if let Some(p) = inner.peers.get_mut(&key) {
                p.friend_req = None;
            }
            if r {
                inner.befriend(&key, &name);
                node.save_contacts(&inner);
            } else {
                node.forget_if_stranger(&mut inner, &key);
            }
            drop(inner);
            node.changed();
            r
        }
    };
    if !accepted {
        reject(send, &conn, "заявка в избранное отклонена").await;
        return Ok(());
    }
    let my_name = node.lock().settings.name.clone();
    let _ = proto::write_frame(&mut send, &Msg::FriendAccepted { name: my_name }).await;
    let _ = send.finish();
    tokio::time::sleep(Duration::from_millis(300)).await;
    conn.close(0u32.into(), b"friends");
    Ok(())
}

async fn friend_task(node: Shared, id: EndpointId) {
    let key = id.to_string();
    let res: Result<String> = async {
        let conn = dial_with_retry_while(&node, id, || {
            node.lock().peers.get(&key).is_some_and(|p| p.friend_out)
        })
        .await?;
        let (mut send, mut recv) = conn.open_bi().await?;
        let my_name = node.lock().settings.name.clone();
        proto::write_frame(
            &mut send,
            &Msg::Hello {
                version: PROTOCOL_VERSION,
                name: my_name,
                invite: None,
                intent: Some(Intent::Friend),
                app: Some(APP_VERSION.into()),
            },
        )
        .await?;
        let reply: Option<Msg> = tokio::time::timeout(
            FRIEND_DECISION_TIMEOUT + HANDSHAKE_TIMEOUT,
            proto::read_frame(&mut recv),
        )
        .await
        .map_err(|_| anyhow!("Заявка осталась без ответа"))?
        .unwrap_or(None);
        conn.close(0u32.into(), b"done");
        match reply {
            Some(Msg::FriendAccepted { name }) => Ok(proto::sanitize_text(&name, MAX_NAME_LEN)),
            Some(Msg::Reject { reason, .. }) => Err(anyhow!(
                "Заявку не приняли: {}",
                proto::sanitize_text(&reason, 200)
            )),
            _ => Err(anyhow!("Собеседник закрыл соединение")),
        }
    }
    .await;
    let mut inner = node.lock();
    if let Some(p) = inner.peers.get_mut(&key) {
        p.friend_out = false;
        if let Err(e) = &res {
            p.last_error = Some(format!("{e:#}"));
        }
    }
    if let Ok(name) = res {
        inner.befriend(&key, &name);
        node.save_contacts(&inner);
    }
    drop(inner);
    node.changed();
}
