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
    /// Where to look for signed updates (latest.json). Empty = never check — no request leaves
    /// the device unless the user (or whoever distributes the build) sets it.
    #[serde(default)]
    pub update_url: String,
    /// Look for a new version at start (default on). Off = no request to the update server.
    #[serde(default = "yes")]
    pub check_updates: bool,
    /// Stealth mode: relay only, no LAN announcements, no plain-DNS lookups. Applied on restart.
    #[serde(default)]
    pub stealth: bool,
    /// HTTP proxy for the relay connection (`http://host:port`); empty = none.
    #[serde(default)]
    pub proxy_url: String,
    /// Download updates through `proxy_url` too.
    #[serde(default)]
    pub update_via_proxy: bool,
}

fn yes() -> bool {
    true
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
            update_url: String::new(),
            check_updates: true,
            stealth: false,
            proxy_url: String::new(),
            update_via_proxy: false,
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
    /// Someone who joins later automatically gets the room's most recent build.
    #[serde(default)]
    pub give_latest: bool,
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

/// Version of the on-disk format. Every file is written as
/// `{"schemaVersion": N, "data": …}` or, encrypted, `{"schemaVersion": N, "enc": "<hex>"}`.
/// Files from before versioning (a bare value) count as version 0.
pub const SCHEMA_VERSION: u32 = 1;

/// Plain (unencrypted) versioned file — settings and tests.
pub fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    Vault::plain().load(path)
}

/// Write via a temp file + rename so a crash never leaves a half-written file.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    Vault::plain().save(path, value)
}

/// Reads and writes the app's JSON files: schema version, migrations and (with a key)
/// ChaCha20-Poly1305 encryption. The key is derived from the identity key, which itself lives in
/// the OS credential vault on desktops — so a copied data folder or a backup does not reveal
/// names, rooms, chat-less history or answers without that vault.
pub struct Vault {
    key: Option<[u8; 32]>,
}

impl Vault {
    pub fn plain() -> Self {
        Vault { key: None }
    }

    pub fn for_identity(secret: &SecretKey) -> Self {
        Vault {
            key: Some(blake3::derive_key(
                "goget 2026-12 storage encryption v1",
                &secret.to_bytes(),
            )),
        }
    }

    pub fn load<T: DeserializeOwned>(&self, path: &Path) -> Option<T> {
        let raw = fs::read(path).ok()?;
        let v = match self.open(&raw) {
            Ok(v) => v,
            Err(e) => {
                // Keep the unreadable file for a manual look instead of overwriting it later.
                let bak = path.with_extension("unreadable");
                let _ = fs::copy(path, &bak);
                tracing::warn!("{}: {e:#}; kept as {}", path.display(), bak.display());
                return None;
            }
        };
        serde_json::from_value(v).ok()
    }

    /// Envelope → migrated plain value.
    fn open(&self, raw: &[u8]) -> Result<serde_json::Value> {
        let v: serde_json::Value = serde_json::from_slice(raw).context("не JSON")?;
        let (version, data) = match v.get("schemaVersion").and_then(|x| x.as_u64()) {
            Some(n) => {
                let n = n as u32;
                if let Some(enc) = v.get("enc").and_then(|e| e.as_str()) {
                    (n, self.decrypt(enc)?)
                } else {
                    (n, v.get("data").cloned().unwrap_or(serde_json::Value::Null))
                }
            }
            None => (0, v),
        };
        if version > SCHEMA_VERSION {
            // Written by a newer GoGet: read what we understand (unknown fields are ignored).
            tracing::warn!("data written by a newer GoGet (schema {version})");
        }
        Ok(migrate(version, data))
    }

    pub fn save<T: Serialize>(&self, path: &Path, value: &T) -> Result<()> {
        let data = serde_json::to_value(value)?;
        let env = match &self.key {
            Some(_) => {
                serde_json::json!({ "schemaVersion": SCHEMA_VERSION, "enc": self.encrypt(&data)? })
            }
            None => serde_json::json!({ "schemaVersion": SCHEMA_VERSION, "data": data }),
        };
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&env)?)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    fn encrypt(&self, v: &serde_json::Value) -> Result<String> {
        use chacha20poly1305::aead::{Aead, KeyInit};
        let key = self.key.context("нет ключа")?;
        let cipher = chacha20poly1305::ChaCha20Poly1305::new((&key).into());
        let nonce: [u8; 12] = rand::random();
        let ct = cipher
            .encrypt((&nonce).into(), serde_json::to_vec(v)?.as_slice())
            .map_err(|_| anyhow::anyhow!("шифрование не удалось"))?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&ct);
        Ok(hex::encode(out))
    }

    fn decrypt(&self, enc: &str) -> Result<serde_json::Value> {
        use chacha20poly1305::aead::{Aead, KeyInit};
        let key = self.key.context("файл зашифрован, а ключа нет")?;
        let raw = hex::decode(enc).context("повреждён")?;
        anyhow::ensure!(raw.len() > 12, "повреждён");
        let cipher = chacha20poly1305::ChaCha20Poly1305::new((&key).into());
        let (nonce, ct) = raw.split_at(12);
        let pt = cipher
            .decrypt(nonce.into(), ct)
            .map_err(|_| anyhow::anyhow!("не расшифровывается этим ключом"))?;
        Ok(serde_json::from_slice(&pt)?)
    }
}

/// Upgrade a file's content step by step to [`SCHEMA_VERSION`]. Add a branch per new version;
/// never change an old one.
fn migrate(mut version: u32, mut v: serde_json::Value) -> serde_json::Value {
    while version < SCHEMA_VERSION {
        v = match version {
            // 0 → 1: only the envelope was added; content is unchanged.
            0 => v,
            _ => v,
        };
        version += 1;
    }
    v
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("goget-store-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_files_from_before_versioning() {
        let d = dir();
        let p = d.join("history.json");
        fs::write(&p, r#"[{"a":1},{"a":2}]"#).unwrap();
        let v: Vec<serde_json::Value> = load_json(&p).unwrap();
        assert_eq!(v.len(), 2);
        // Rewritten with an envelope, still readable.
        save_json(&p, &v).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        assert_eq!(raw["schemaVersion"], SCHEMA_VERSION);
        let again: Vec<serde_json::Value> = load_json(&p).unwrap();
        assert_eq!(again, v);
    }

    #[test]
    fn encrypted_roundtrip_and_wrong_key() {
        let d = dir();
        let p = d.join("contacts.json");
        let me = Vault::for_identity(&SecretKey::generate());
        let data = serde_json::json!({ "names": ["Аня", "Миша"] });
        me.save(&p, &data).unwrap();
        let text = fs::read_to_string(&p).unwrap();
        assert!(!text.contains("Аня"), "plaintext on disk");
        assert_eq!(me.load::<serde_json::Value>(&p).unwrap(), data);
        // Another key (or no key) cannot read it; the file is kept aside, not lost.
        let other = Vault::for_identity(&SecretKey::generate());
        assert!(other.load::<serde_json::Value>(&p).is_none());
        assert!(load_json::<serde_json::Value>(&p).is_none());
        assert!(p.with_extension("unreadable").exists());
        // An old plaintext file is still read by an encrypting vault (upgrade path).
        let q = d.join("rooms.json");
        fs::write(&q, r#"{"owned":[]}"#).unwrap();
        assert_eq!(
            me.load::<serde_json::Value>(&q).unwrap()["owned"],
            serde_json::json!([])
        );
    }

    #[test]
    fn newer_schema_is_read_tolerantly() {
        let d = dir();
        let p = d.join("settings.json");
        fs::write(
            &p,
            r#"{"schemaVersion": 99, "data": {"x": 1, "future": true}}"#,
        )
        .unwrap();
        let v: serde_json::Value = load_json(&p).unwrap();
        assert_eq!(v["x"], 1);
    }
}
