//! Wire protocol spoken between two GoGet nodes over an authenticated iroh (QUIC/TLS 1.3) connection.
//!
//! * One bidirectional **control stream** per connection carries length-prefixed JSON [`Msg`] frames.
//! * File bytes travel on a separate **unidirectional stream** per transfer, started with a
//!   [`DataHeader`] frame followed by the raw contents of every file in manifest order.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// ALPN identifies our protocol inside the QUIC handshake; peers speaking anything else are refused.
pub const ALPN: &[u8] = b"goget/1";
pub const PROTOCOL_VERSION: u32 = 1;

/// Upper bound for a single control frame. Offers carry the whole manifest, so this is generous,
/// but it still prevents a malicious peer from making us allocate unbounded memory.
pub const MAX_FRAME: usize = 32 * 1024 * 1024;
pub const MAX_CHAT_LEN: usize = 4000;
pub const MAX_NAME_LEN: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    /// First frame from the dialing side. `invite` is set when the dialer is inviting us into one
    /// of its rooms: the receiving user then sees a room invitation instead of a plain request.
    Hello {
        version: u32,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invite: Option<InviteInfo>,
        /// Why we are knocking. Missing (older clients) = a plain connection request.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        intent: Option<Intent>,
        /// App version of the dialer (e.g. "0.9.0"), for "please update" messages.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
    },
    /// Answer from the accepting side.
    Welcome {
        version: u32,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
    },
    /// Answer to a [`Intent::Friend`] knock: the other side added us to its favourites too.
    /// The connection is closed right after it.
    FriendAccepted {
        name: String,
    },
    /// The accepting user declined the connection.
    Reject {
        reason: String,
        /// Machine-readable cause: `not_friends` = we are not in their favourites (any more).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    Chat {
        text: String,
    },
    /// Signed manifest describing the files about to be sent.
    Offer {
        /// Exact JSON bytes of the [`Manifest`] that were signed (kept verbatim to verify).
        manifest: String,
        /// Ed25519 signature (hex) over `b"goget-manifest-v1\0" || manifest`.
        signature: String,
        /// Room the build is handed out in (display grouping only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        room: Option<String>,
        /// Attachments to a [`Msg::Feedback`]: id of the build (our incoming transfer) they answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
    },
    /// Recipient → sender: the answer to a build (test results). `id` = the sender's transfer id.
    /// May be sent again later (e.g. after a retest); the last one wins.
    Feedback {
        id: String,
        verdict: Verdict,
        text: String,
    },
    /// Receiver accepts; `offsets[i]` = bytes of file `i` already on disk (resume support).
    /// `swarm`: the receiver downloads piece by piece through the swarm protocol instead of one
    /// sequential stream (only when the offer carried [`SwarmMeta`]).
    Accept {
        id: String,
        offsets: Vec<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        swarm: bool,
    },
    Decline {
        id: String,
    },
    Cancel {
        id: String,
    },
    /// Receiver finished: hashes verified (`ok`) or not.
    Done {
        id: String,
        ok: bool,
        error: Option<String>,
    },
    /// Owner → peer: invitation into a room.
    RoomInvite {
        room: String,
        name: String,
        members: u32,
    },
    /// Peer → owner: answer to an invitation.
    RoomReply {
        room: String,
        accept: bool,
    },
    /// Owner → member: current room name and number of joined members.
    RoomUpdate {
        room: String,
        name: String,
        members: u32,
    },
    /// Owner → member: you were removed (`kicked`) or the room was deleted (`deleted`).
    RoomRemoved {
        room: String,
        reason: String,
    },
    /// Owner → member: your ticket for the swarm and members you may fetch pieces from.
    SwarmJoin {
        swarm: String,
        /// Owner's Ed25519 signature (hex) over [`crate::swarm::ticket_bytes`] for this member.
        ticket: String,
        peers: Vec<String>,
    },
    /// First frame on a member-to-member (`goget-swarm/1`) connection.
    SwarmHello {
        swarm: String,
        ticket: String,
    },
    SwarmWelcome {
        swarm: String,
    },
    /// Full bitfield of the pieces we hold (hex, LSB first).
    Have {
        swarm: String,
        bits: String,
    },
    HaveOne {
        swarm: String,
        piece: u32,
    },
    /// Ask for one piece; it arrives on a unidirectional stream with a [`DataHeader`].
    Request {
        swarm: String,
        piece: u32,
    },
    /// We cannot serve this piece right now — ask somebody else.
    Busy {
        swarm: String,
        piece: u32,
    },
    /// Any message type from a newer version — ignored instead of killing the session.
    #[serde(other)]
    Unknown,
}

/// Verdict of a tester about a build.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Works.
    Pass,
    /// Has problems.
    Fail,
    /// Just a comment.
    Note,
}

pub const MAX_FEEDBACK_LEN: usize = 8000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    /// Request to add each other to favourites (no session is kept).
    Friend,
    /// A one-to-one meeting (1P21P): chat and files with this person.
    Meet,
    /// Invitation into a room (`invite` is set).
    Room,
    /// Reconnect between a room owner and a member: accepted without asking.
    Rejoin,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InviteInfo {
    pub room: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataHeader {
    /// Transfer id (sequential transfers); empty for swarm pieces.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<u32>,
}

/// Piece layout of a swarm hand-out; part of the signed manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SwarmMeta {
    pub piece_size: u64,
    /// BLAKE3 (hex) of every piece of the concatenated file contents, in manifest order.
    pub pieces: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestFile {
    /// Relative path using `/` separators; first component is the top-level item name.
    pub path: String,
    pub size: u64,
    /// BLAKE3 hash, hex.
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub v: u32,
    pub id: String,
    /// Sender endpoint id (public key) — must equal the authenticated peer.
    pub sender: String,
    /// Human readable title of the transfer.
    pub name: String,
    pub created: i64,
    pub files: Vec<ManifestFile>,
    pub total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm: Option<SwarmMeta>,
    /// Version and "what to test" notes for a build (signed together with the files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildInfo>,
}

/// Optional release information attached to a hand-out.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuildInfo {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub notes: String,
}

pub const MAX_VERSION_LEN: usize = 64;
pub const MAX_NOTES_LEN: usize = 4000;

impl BuildInfo {
    pub fn clean(&self) -> Option<BuildInfo> {
        let b = BuildInfo {
            version: sanitize_text(self.version.trim(), MAX_VERSION_LEN),
            notes: sanitize_text(self.notes.trim(), MAX_NOTES_LEN),
        };
        (!b.version.is_empty() || !b.notes.is_empty()).then_some(b)
    }
}

pub const SIGN_CONTEXT: &[u8] = b"goget-manifest-v1\0";

pub fn signing_bytes(manifest_json: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(SIGN_CONTEXT.len() + manifest_json.len());
    v.extend_from_slice(SIGN_CONTEXT);
    v.extend_from_slice(manifest_json.as_bytes());
    v
}

pub async fn write_frame<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        bail!("frame too large");
    }
    w.write_all(&(bytes.len() as u32).to_be_bytes()).await?;
    w.write_all(&bytes).await?;
    Ok(())
}

/// Returns `Ok(None)` on a clean end of stream before a new frame starts.
pub async fn read_frame<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut R) -> Result<Option<T>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        bail!("peer sent oversized frame ({len} bytes)");
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.context("truncated frame")?;
    Ok(Some(
        serde_json::from_slice(&buf).context("malformed frame")?,
    ))
}

/// Bidirectional-override characters let an attacker display `evil\u{202e}txt.exe` as `evilexe.txt`.
pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Strip control / bidi-override characters and clamp length of a peer-supplied display string.
pub fn sanitize_text(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| (!c.is_control() || *c == '\n') && !is_bidi_control(*c))
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frame_roundtrip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        write_frame(
            &mut a,
            &Msg::Chat {
                text: "привет".into(),
            },
        )
        .await
        .unwrap();
        drop(a);
        let m: Msg = read_frame(&mut b).await.unwrap().unwrap();
        assert!(matches!(m, Msg::Chat { text } if text == "привет"));
        let end: Option<Msg> = read_frame(&mut b).await.unwrap();
        assert!(end.is_none());
    }

    #[tokio::test]
    async fn rejects_oversized_frame() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(&(u32::MAX).to_be_bytes()).await.unwrap();
        let r: Result<Option<Msg>> = read_frame(&mut b).await;
        assert!(r.is_err());
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_text("  a\u{0}b\u{202e}c  ", 10), "abc");
        assert_eq!(sanitize_text("abcdef", 3), "abc");
    }
}
