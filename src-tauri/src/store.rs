//! Persistent local state: identity key, settings and contacts.
//!
//! Data lives in `%APPDATA%\GoGet` (Windows) or `~/.local/share/GoGet` (Linux). Set the
//! `GOGET_PROFILE` environment variable to run several independent instances on one machine
//! (handy for testing): each profile gets its own folder and its own identity.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use iroh::SecretKey;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub fn profile() -> Option<String> {
    std::env::var("GOGET_PROFILE")
        .ok()
        .map(|p| {
            p.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>()
        })
        .filter(|p| !p.is_empty())
}

pub fn data_dir() -> Result<PathBuf> {
    let base = dirs::data_dir().context("не найдена папка данных пользователя")?;
    let dir = match profile() {
        Some(p) => base.join(format!("GoGet-{p}")),
        None => base.join("GoGet"),
    };
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub name: String,
    pub download_dir: String,
    /// Empty = default public relays.
    #[serde(default)]
    pub relay_url: String,
    /// Never connect directly: traffic always goes through the relay, so peers do not learn
    /// our IP address. Slower; applied on restart.
    #[serde(default)]
    pub relay_only: bool,
}

impl Settings {
    /// `downloads` overrides the platform Downloads folder (needed on Android).
    pub fn default_for_user(downloads: Option<PathBuf>) -> Self {
        // Deliberately not the OS login name: that would leak to every peer we connect to.
        let user = match profile() {
            Some(p) => p,
            None => "Пользователь GoGet".into(),
        };
        let mut dl = downloads
            .or_else(dirs::download_dir)
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"));
        dl.push(match profile() {
            Some(p) => format!("GoGet-{p}"),
            None => "GoGet".into(),
        });
        Settings {
            name: user,
            download_dir: dl.to_string_lossy().into_owned(),
            relay_url: String::new(),
            relay_only: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub name: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub added: i64,
    /// Mutual favourite: both accepted a friend request. Only favourites can be met 1P21P or
    /// invited into rooms. (Older versions created non-favourite contacts on every session.)
    #[serde(default)]
    pub favorite: bool,
}

pub type Contacts = BTreeMap<String, Contact>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberStatus {
    Invited,
    Joined,
    Declined,
}

/// A room this node created (it is the owner).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedRoom {
    pub id: String,
    pub name: String,
    pub created: i64,
    /// Slots (invited + joined), chosen at creation, 1..=100.
    #[serde(default = "default_slots")]
    pub max_members: u32,
    pub members: BTreeMap<String, MemberStatus>,
}

fn default_slots() -> u32 {
    100
}

/// A room someone else owns and we accepted an invitation to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinedRoom {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub members: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rooms {
    #[serde(default)]
    pub owned: Vec<OwnedRoom>,
    #[serde(default)]
    pub joined: Vec<JoinedRoom>,
}

pub fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let s = fs::read_to_string(path).ok()?;
    serde_json::from_str(&s).ok()
}

/// Write via a temp file + rename so a crash never leaves a half-written file.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

const KEYRING_SERVICE: &str = "GoGet";

/// OS credential vault. On Android there is none reachable from Rust; the key then lives in the
/// app's private data directory, which other apps cannot read.
#[cfg(not(target_os = "android"))]
mod vault {
    pub struct Entry(keyring::Entry);
    impl Entry {
        pub fn new(service: &str, user: &str) -> Option<Self> {
            keyring::Entry::new(service, user).ok().map(Entry)
        }
        pub fn get(&self) -> Option<String> {
            self.0.get_password().ok()
        }
        pub fn set(&self, v: &str) -> bool {
            self.0.set_password(v).is_ok()
        }
    }
}

#[cfg(target_os = "android")]
mod vault {
    pub struct Entry;
    impl Entry {
        pub fn new(_: &str, _: &str) -> Option<Self> {
            None
        }
        pub fn get(&self) -> Option<String> {
            None
        }
        pub fn set(&self, _: &str) -> bool {
            false
        }
    }
}

fn keyring_user() -> String {
    match profile() {
        Some(p) => format!("identity-{p}"),
        None => "identity".into(),
    }
}

/// Load the node's long-term Ed25519 secret key, creating it on first start.
///
/// Preferred storage is the OS credential vault (Windows Credential Manager / Secret Service on
/// Linux). If that is unavailable we fall back to a file only readable by the current user.
pub fn load_or_create_identity(dir: &Path, use_keyring: bool) -> Result<(SecretKey, &'static str)> {
    let entry = if use_keyring {
        vault::Entry::new(KEYRING_SERVICE, &keyring_user())
    } else {
        None
    };
    if let Some(entry) = &entry
        && let Some(hexkey) = entry.get()
        && let Some(k) = parse_key(&hexkey)
    {
        return Ok((k, "keyring"));
    }
    let file = dir.join("identity.key");
    if let Ok(hexkey) = fs::read_to_string(&file)
        && let Some(k) = parse_key(hexkey.trim())
    {
        // Migrate into the vault when it becomes available.
        if let Some(entry) = &entry
            && entry.set(&hex::encode(k.to_bytes()))
        {
            let _ = fs::remove_file(&file);
            return Ok((k, "keyring"));
        }
        return Ok((k, "file"));
    }

    let bytes: [u8; 32] = rand::random();
    let key = SecretKey::from_bytes(&bytes);
    let hexkey = hex::encode(key.to_bytes());
    if let Some(entry) = &entry
        && entry.set(&hexkey)
        && entry.get().as_deref() == Some(hexkey.as_str())
    {
        return Ok((key, "keyring"));
    }
    write_private(&file, &hexkey)?;
    Ok((key, "file"))
}

fn parse_key(s: &str) -> Option<SecretKey> {
    let b = hex::decode(s).ok()?;
    let arr: [u8; 32] = b.try_into().ok()?;
    Some(SecretKey::from_bytes(&arr))
}

#[cfg(unix)]
fn write_private(path: &Path, content: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(content.as_bytes())?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, content: &str) -> Result<()> {
    // %APPDATA% is already restricted to the current user by default ACLs.
    fs::write(path, content)?;
    Ok(())
}
