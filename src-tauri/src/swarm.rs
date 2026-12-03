//! Swarm distribution of one build to many room members (BitTorrent-style).
//!
//! When the owner hands a build out in a room, the content is split into fixed-size **pieces**
//! whose BLAKE3 hashes are part of the signed manifest. Every recipient downloads pieces from the
//! owner *and* from other recipients, and serves the pieces it already holds, so the owner's uplink
//! is not the bottleneck for 100 people.
//!
//! * **Rarest first** — a downloader asks for the pieces the fewest of its links have, which keeps
//!   the swarm diverse; pieces other members hold are fetched from them rather than the owner.
//! * **Implicit queue** — the owner splits its upload between recipients by their position in
//!   the order they accepted: the first ones get much more bandwidth, the tail trickles. As the
//!   front finishes, everybody moves up, and finished members keep seeding.
//! * **Trust** — every piece is checked against the signed hash before it is written, so a hostile
//!   member can waste bandwidth but never corrupt a build. Members can only connect to each other
//!   with a ticket signed by the owner.
//!
//! This module holds the pure logic (piece maths, file IO, piece picking, pacing); the networking
//! lives in `node.rs`.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rand::seq::SliceRandom;

use crate::proto::{ManifestFile, SwarmMeta};

/// ALPN of member-to-member connections (separate from the main `goget/1` sessions, so they never
/// show up as connection requests or count towards the peer limit).
pub const SWARM_ALPN: &[u8] = b"goget-swarm/1";
const TICKET_CONTEXT: &[u8] = b"goget-swarm-ticket-v1\0";

pub const MIN_PIECE: u64 = 256 * 1024;
pub const MAX_PIECE: u64 = 4 * 1024 * 1024;
/// Target upper bound for the number of pieces (keeps the manifest small).
const TARGET_PIECES: u64 = 4096;

/// Links a node keeps per swarm (incoming + outgoing).
pub const MAX_LINKS: usize = 8;
/// Outgoing links a member opens itself; the rest of the budget is for links others open to us.
pub const MAX_DIAL_LINKS: usize = 4;
/// Pieces requested at once from one member link / from the owner.
pub const INFLIGHT_PER_LINK: usize = 3;
pub const INFLIGHT_FROM_OWNER: usize = 2;
/// Pieces requested at once in total by one downloader.
pub const INFLIGHT_TOTAL: usize = 12;
/// A request that got no piece within this time is given up and asked elsewhere.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Concurrent piece uploads a member serves to others.
pub const MEMBER_UPLOADS: usize = 4;
/// Concurrent piece uploads the owner serves (bandwidth is split by the pacer).
pub const OWNER_UPLOADS: usize = 24;

pub fn piece_size_for(total: u64) -> u64 {
    let want = total.div_ceil(TARGET_PIECES).max(1);
    want.next_power_of_two().clamp(MIN_PIECE, MAX_PIECE)
}

pub fn piece_count(total: u64, piece_size: u64) -> usize {
    total.div_ceil(piece_size) as usize
}

pub fn piece_len(total: u64, piece_size: u64, i: usize) -> u64 {
    let start = i as u64 * piece_size;
    total.saturating_sub(start).min(piece_size)
}

/// Same for every recipient of one hand-out (their manifests differ only in the transfer id).
pub fn swarm_id(meta: &SwarmMeta, files: &[ManifestFile]) -> String {
    let mut h = blake3::Hasher::new_derive_key("goget 2026 swarm id v1");
    h.update(&meta.piece_size.to_le_bytes());
    for f in files {
        h.update(f.path.as_bytes());
        h.update(&[0]);
        h.update(&f.size.to_le_bytes());
        h.update(f.hash.as_bytes());
    }
    for p in &meta.pieces {
        h.update(p.as_bytes());
    }
    h.finalize().to_hex()[..32].to_string()
}

/// Bytes the owner signs to let `member` connect to other members of `swarm`.
pub fn ticket_bytes(swarm: &str, member: &str) -> Vec<u8> {
    let mut v = TICKET_CONTEXT.to_vec();
    v.extend_from_slice(swarm.as_bytes());
    v.push(0);
    v.extend_from_slice(member.as_bytes());
    v
}

pub fn validate_meta(meta: &SwarmMeta, total: u64) -> Result<()> {
    let ps = meta.piece_size;
    if !ps.is_power_of_two() || !(64 * 1024..=16 * 1024 * 1024).contains(&ps) {
        bail!("неверный размер куска");
    }
    if meta.pieces.len() != piece_count(total, ps) {
        bail!("число кусков не сходится с размером");
    }
    if meta
        .pieces
        .iter()
        .any(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        bail!("неверный хеш куска");
    }
    Ok(())
}

/// Per-file (size, BLAKE3 hex) and the piece hashes.
pub type Hashes = (Vec<(u64, String)>, Vec<String>);

/// Hash every file and every piece of the concatenated content in one pass.
pub fn hash_with_pieces(
    sources: &[PathBuf],
    piece_size: u64,
    mut on_progress: impl FnMut(u64),
) -> Result<Hashes> {
    let mut per_file = Vec::with_capacity(sources.len());
    let mut pieces = Vec::new();
    let mut piece = blake3::Hasher::new();
    let mut in_piece = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    for src in sources {
        let mut f =
            fs::File::open(src).with_context(|| format!("не удалось открыть {}", src.display()))?;
        let mut h = blake3::Hasher::new();
        let mut size = 0u64;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            size += n as u64;
            let mut rest = &buf[..n];
            while !rest.is_empty() {
                let take = ((piece_size - in_piece) as usize).min(rest.len());
                piece.update(&rest[..take]);
                in_piece += take as u64;
                rest = &rest[take..];
                if in_piece == piece_size {
                    pieces.push(piece.finalize().to_hex().to_string());
                    piece = blake3::Hasher::new();
                    in_piece = 0;
                }
            }
            on_progress(n as u64);
        }
        per_file.push((size, h.finalize().to_hex().to_string()));
    }
    if in_piece > 0 {
        pieces.push(piece.finalize().to_hex().to_string());
    }
    Ok((per_file, pieces))
}

/// Where each file starts in the concatenated byte space.
#[derive(Clone, Debug)]
pub struct Layout {
    starts: Vec<u64>,
    sizes: Vec<u64>,
    pub total: u64,
}

impl Layout {
    pub fn new(files: &[ManifestFile]) -> Self {
        let mut starts = Vec::with_capacity(files.len());
        let mut at = 0u64;
        for f in files {
            starts.push(at);
            at += f.size;
        }
        Layout {
            starts,
            sizes: files.iter().map(|f| f.size).collect(),
            total: at,
        }
    }

    /// (file index, offset in file, length) covering `[start, start + len)`.
    pub fn segments(&self, start: u64, len: u64) -> Vec<(usize, u64, u64)> {
        let end = start + len;
        let mut out = Vec::new();
        // First file whose range ends after `start`.
        let mut i = self
            .starts
            .partition_point(|&s| s <= start)
            .saturating_sub(1);
        while i < self.starts.len() {
            let fs_ = self.starts[i];
            let fe = fs_ + self.sizes[i];
            if fs_ >= end {
                break;
            }
            let a = start.max(fs_);
            let b = end.min(fe);
            if b > a {
                out.push((i, a - fs_, b - a));
            }
            i += 1;
        }
        out
    }
}

pub fn read_piece(
    paths: &[PathBuf],
    layout: &Layout,
    piece_size: u64,
    i: usize,
) -> Result<Vec<u8>> {
    let len = piece_len(layout.total, piece_size, i);
    let mut out = vec![0u8; len as usize];
    let mut at = 0usize;
    for (fi, off, n) in layout.segments(i as u64 * piece_size, len) {
        let mut f = fs::File::open(&paths[fi])?;
        f.seek(SeekFrom::Start(off))?;
        f.read_exact(&mut out[at..at + n as usize])?;
        at += n as usize;
    }
    Ok(out)
}

pub fn write_piece(
    paths: &[PathBuf],
    layout: &Layout,
    piece_size: u64,
    i: usize,
    data: &[u8],
) -> Result<()> {
    let mut at = 0usize;
    for (fi, off, n) in layout.segments(i as u64 * piece_size, data.len() as u64) {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&paths[fi])?;
        f.seek(SeekFrom::Start(off))?;
        f.write_all(&data[at..at + n as usize])?;
        at += n as usize;
    }
    Ok(())
}

/// Create the staging files at their final size so pieces can land in any order.
pub fn preallocate(paths: &[PathBuf], files: &[ManifestFile]) -> Result<()> {
    for (p, f) in paths.iter().zip(files) {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(p)?;
        if file.metadata()?.len() != f.size {
            file.set_len(f.size)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitfield {
    bits: Vec<u8>,
    len: usize,
    ones: usize,
}

impl Bitfield {
    pub fn new(len: usize) -> Self {
        Bitfield {
            bits: vec![0; len.div_ceil(8)],
            len,
            ones: 0,
        }
    }
    pub fn full(len: usize) -> Self {
        let mut b = Self::new(len);
        for i in 0..len {
            b.set(i);
        }
        b
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn get(&self, i: usize) -> bool {
        i < self.len && self.bits[i / 8] & (1 << (i % 8)) != 0
    }
    pub fn set(&mut self, i: usize) {
        if i < self.len && !self.get(i) {
            self.bits[i / 8] |= 1 << (i % 8);
            self.ones += 1;
        }
    }
    pub fn count(&self) -> usize {
        self.ones
    }
    pub fn complete(&self) -> bool {
        self.ones == self.len
    }
    pub fn to_hex(&self) -> String {
        hex::encode(&self.bits)
    }
    /// Parse a peer-supplied bitfield; bits beyond `len` must be zero.
    pub fn from_hex(s: &str, len: usize) -> Option<Self> {
        let bits = hex::decode(s).ok()?;
        if bits.len() != len.div_ceil(8) {
            return None;
        }
        let mut b = Bitfield::new(len);
        for i in 0..len {
            if bits[i / 8] & (1 << (i % 8)) != 0 {
                b.set(i);
            }
        }
        (b.bits == bits).then_some(b)
    }
}

/// What the picker knows about one link.
pub struct LinkInfo<'a> {
    pub key: &'a str,
    pub have: &'a Bitfield,
    pub free: usize,
    pub is_owner: bool,
}

/// Choose which missing pieces to request from which link: rarest first (random among equally
/// rare), and from a member rather than the owner whenever a member has the piece.
pub fn pick(
    have: &Bitfield,
    requested: &dyn Fn(usize) -> bool,
    links: &mut [LinkInfo<'_>],
    budget: usize,
) -> Vec<(usize, String)> {
    if budget == 0 || links.iter().all(|l| l.free == 0) {
        return Vec::new();
    }
    let mut cand: Vec<(usize, usize)> = (0..have.len())
        .filter(|&i| !have.get(i) && !requested(i))
        .filter_map(|i| {
            let avail = links.iter().filter(|l| l.have.get(i)).count();
            (avail > 0).then_some((avail, i))
        })
        .collect();
    cand.shuffle(&mut rand::rng());
    cand.sort_by_key(|(avail, _)| *avail);
    let mut out = Vec::new();
    for (_, piece) in cand {
        if out.len() >= budget {
            break;
        }
        let best = links
            .iter_mut()
            .filter(|l| l.free > 0 && l.have.get(piece))
            .max_by_key(|l| (!l.is_owner, l.free));
        if let Some(l) = best {
            l.free -= 1;
            out.push((piece, l.key.to_string()));
        }
        if links.iter().all(|l| l.free == 0) {
            break;
        }
    }
    out
}

/// Owner bandwidth share by queue position: the front gets far more, the tail still trickles.
pub fn queue_weight(pos: usize) -> f64 {
    0.6f64.powi(pos.min(64) as i32).max(0.005)
}

/// Splits the owner's upload between recipients in proportion to their weights.
///
/// The link capacity is unknown, so the pacer probes: the allowed total is 1.5× the rate actually
/// achieved over the last two seconds. If the uplink has room, the total keeps growing; once
/// the network is saturated, the measured rate stops rising and the shares stay proportional.
pub struct Pacer {
    st: Mutex<PacerState>,
}

struct Bucket {
    weight: f64,
    tokens: f64,
    last: Instant,
    seen: Instant,
}

struct PacerState {
    peers: HashMap<String, Bucket>,
    window: VecDeque<(Instant, u64)>,
    window_bytes: u64,
}

const PACER_WINDOW: Duration = Duration::from_secs(2);
const PACER_FLOOR: f64 = 4.0 * 1024.0 * 1024.0;
const PACER_IDLE: Duration = Duration::from_secs(2);

impl Default for Pacer {
    fn default() -> Self {
        Self::new()
    }
}

impl Pacer {
    pub fn new() -> Self {
        Pacer {
            st: Mutex::new(PacerState {
                peers: HashMap::new(),
                window: VecDeque::new(),
                window_bytes: 0,
            }),
        }
    }

    /// Account `n` bytes about to go to `peer`; returns how long to wait before sending them.
    pub fn reserve(&self, peer: &str, weight: f64, n: u64) -> Duration {
        self.reserve_at(peer, weight, n, Instant::now())
    }

    fn reserve_at(&self, peer: &str, weight: f64, n: u64, now: Instant) -> Duration {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(&(t, b)) = st.window.front() {
            if now.duration_since(t) > PACER_WINDOW {
                st.window.pop_front();
                st.window_bytes -= b;
            } else {
                break;
            }
        }
        st.peers
            .retain(|k, b| k == peer || now.duration_since(b.seen) < PACER_IDLE);
        let measured = st.window_bytes as f64 / PACER_WINDOW.as_secs_f64();
        let cap = (measured * 1.5).max(PACER_FLOOR);
        let b = st.peers.entry(peer.to_string()).or_insert(Bucket {
            weight,
            tokens: 0.0,
            last: now,
            seen: now,
        });
        b.weight = weight.max(1e-6);
        b.seen = now;
        let total_w: f64 = st.peers.values().map(|b| b.weight).sum();
        let b = st.peers.get_mut(peer).unwrap();
        let rate = cap * b.weight / total_w;
        let dt = now.duration_since(b.last).as_secs_f64();
        b.last = now;
        // A small burst allowance so short idle gaps do not turn into a big spike.
        let burst = (rate * 0.25).max(n as f64);
        b.tokens = (b.tokens + rate * dt).min(burst) - n as f64;
        let wait = if b.tokens < 0.0 {
            Duration::from_secs_f64(-b.tokens / rate)
        } else {
            Duration::ZERO
        };
        st.window.push_back((now, n));
        st.window_bytes += n;
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mf(path: &str, size: u64) -> ManifestFile {
        ManifestFile {
            path: path.into(),
            size,
            hash: String::new(),
        }
    }

    #[test]
    fn piece_maths() {
        assert_eq!(piece_size_for(0), MIN_PIECE);
        assert_eq!(piece_size_for(10 << 20), MIN_PIECE);
        assert_eq!(piece_size_for(4 << 30), 1 << 20);
        assert_eq!(piece_size_for(1 << 40), MAX_PIECE);
        assert_eq!(piece_count(0, 8), 0);
        assert_eq!(piece_count(17, 8), 3);
        assert_eq!(piece_len(17, 8, 2), 1);
        assert_eq!(piece_len(16, 8, 1), 8);
    }

    #[test]
    fn layout_segments_span_files() {
        let l = Layout::new(&[mf("a", 5), mf("b", 0), mf("c", 10)]);
        assert_eq!(l.segments(0, 4), vec![(0, 0, 4)]);
        assert_eq!(l.segments(4, 4), vec![(0, 4, 1), (2, 0, 3)]);
        assert_eq!(l.segments(8, 7), vec![(2, 3, 7)]);
    }

    #[test]
    fn pieces_roundtrip_through_files() {
        let dir = std::env::temp_dir().join(format!("goget-swarm-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let data: Vec<u8> = (0..700_000u32).map(|i| (i * 7) as u8).collect();
        let a = dir.join("a");
        let b = dir.join("b");
        fs::write(&a, &data[..300_000]).unwrap();
        fs::write(&b, &data[300_000..]).unwrap();
        let ps = 256 * 1024;
        let (per_file, pieces) = hash_with_pieces(&[a.clone(), b.clone()], ps, |_| {}).unwrap();
        assert_eq!(per_file[0].0, 300_000);
        assert_eq!(
            per_file[0].1,
            blake3::hash(&data[..300_000]).to_hex().to_string()
        );
        assert_eq!(pieces.len(), 3);
        assert_eq!(
            pieces[1],
            blake3::hash(&data[ps as usize..2 * ps as usize])
                .to_hex()
                .to_string()
        );

        let files = vec![mf("a", 300_000), mf("b", 400_000)];
        let layout = Layout::new(&files);
        let src = vec![a, b];
        let out = vec![dir.join("x/a"), dir.join("x/b")];
        preallocate(&out, &files).unwrap();
        for i in [2usize, 0, 1] {
            let p = read_piece(&src, &layout, ps, i).unwrap();
            assert_eq!(blake3::hash(&p).to_hex().to_string(), pieces[i]);
            write_piece(&out, &layout, ps, i, &p).unwrap();
        }
        let mut joined = fs::read(&out[0]).unwrap();
        joined.extend(fs::read(&out[1]).unwrap());
        assert_eq!(joined, data);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bitfield_hex_rejects_garbage() {
        let mut b = Bitfield::new(10);
        b.set(0);
        b.set(9);
        b.set(9);
        assert_eq!(b.count(), 2);
        let back = Bitfield::from_hex(&b.to_hex(), 10).unwrap();
        assert_eq!(back, b);
        assert!(
            Bitfield::from_hex("ffff", 10).is_none(),
            "bits past the end"
        );
        assert!(Bitfield::from_hex("ff", 10).is_none(), "wrong length");
        assert!(Bitfield::full(3).complete());
    }

    #[test]
    fn picker_prefers_rare_pieces_and_members() {
        let have = Bitfield::new(4);
        let owner = Bitfield::full(4);
        let mut m = Bitfield::new(4);
        m.set(0);
        m.set(1);
        let mut links = [
            LinkInfo {
                key: "owner",
                have: &owner,
                free: 2,
                is_owner: true,
            },
            LinkInfo {
                key: "m",
                have: &m,
                free: 2,
                is_owner: false,
            },
        ];
        let picks = pick(&have, &|_| false, &mut links, 10);
        assert_eq!(picks.len(), 4);
        for (p, k) in &picks {
            // Pieces the member has come from the member; the rest only the owner has.
            assert_eq!(k, if *p < 2 { "m" } else { "owner" });
        }
        // Rarest (only on the owner) first.
        assert!(picks[0].0 >= 2 && picks[1].0 >= 2);
        // Already requested pieces are skipped; budget is respected.
        let mut links = [LinkInfo {
            key: "owner",
            have: &owner,
            free: 5,
            is_owner: true,
        }];
        let picks = pick(&have, &|i| i == 3, &mut links, 2);
        assert_eq!(picks.len(), 2);
        assert!(picks.iter().all(|(p, _)| *p != 3));
    }

    #[test]
    fn pacer_splits_by_weight() {
        let p = Pacer::new();
        let t0 = Instant::now();
        // Two recipients ask for data continuously for 10 simulated seconds.
        let mut wait = [Duration::ZERO; 2];
        let mut sent = [0u64; 2];
        let mut at = [t0; 2];
        let chunk = 64 * 1024;
        while at
            .iter()
            .any(|t| t.duration_since(t0) < Duration::from_secs(10))
        {
            let i = if at[0] <= at[1] { 0 } else { 1 };
            let w = queue_weight(i * 3); // positions 0 and 3
            at[i] += wait[i];
            wait[i] = p.reserve_at(if i == 0 { "a" } else { "b" }, w, chunk, at[i]);
            sent[i] += chunk;
        }
        let ratio = sent[0] as f64 / sent[1] as f64;
        let expect = queue_weight(0) / queue_weight(3);
        assert!(
            (ratio / expect - 1.0).abs() < 0.25,
            "ratio {ratio}, expected about {expect}"
        );
    }

    #[test]
    fn queue_weights_fall_off() {
        assert_eq!(queue_weight(0), 1.0);
        assert!(queue_weight(1) < 0.7);
        assert!(queue_weight(99) > 0.0);
        assert!(queue_weight(5) > queue_weight(6));
    }
}
