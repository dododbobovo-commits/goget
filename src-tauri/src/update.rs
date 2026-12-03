//! Updates from a signed `latest.json` (by default the latest GitHub Release of the project).
//! Desktop uses tauri-plugin-updater; Android downloads the APK through the system TLS stack
//! (KeepAlivePlugin.download), verifies the same minisign signature here and opens the installer.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde::Deserialize;

/// The project's releases. A fork's CI overrides it with `GOGET_UPDATE_URL` at build time.
pub const DEFAULT_URL: &str = "https://github.com/dododbobovo-commits/goget/releases/latest/download/latest.json";

pub const BUILTIN_URL: &str = match option_env!("GOGET_UPDATE_URL") {
    Some(u) => u,
    None => DEFAULT_URL,
};

/// The URL to check: the user's own setting wins, otherwise the one baked into the build.
pub fn endpoint(user_url: &str) -> Option<String> {
    let u = user_url.trim();
    if !u.is_empty() {
        return Some(u.to_string());
    }
    let u = BUILTIN_URL.trim();
    u.starts_with("https://").then(|| u.to_string())
}

#[derive(Deserialize)]
pub struct Latest {
    pub version: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub platforms: HashMap<String, PlatformFile>,
}

#[derive(Deserialize, Clone)]
pub struct PlatformFile {
    pub signature: String,
    pub url: String,
}

impl Latest {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        serde_json::from_slice(bytes).context("latest.json не читается")
    }

    /// Entry for this phone (arm64 builds only for now).
    pub fn android(&self) -> Option<&PlatformFile> {
        ["android-aarch64", "android-arm64", "android"]
            .iter()
            .find_map(|k| self.platforms.get(*k))
    }
}

/// `remote` is strictly newer than `local` (numeric x.y.z, optional leading `v`, pre-release
/// suffixes ignored).
pub fn newer(remote: &str, local: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.trim()
            .trim_start_matches('v')
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    }
    let (mut a, mut b) = (parts(remote), parts(local));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// File-name-safe form of a version string from the network.
pub fn safe_version(v: &str) -> String {
    v.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        .take(32)
        .collect()
}

/// Verify a Tauri updater signature (base64 of a minisign signature file) with the public key
/// from tauri.conf.json (base64 of a minisign public key file).
pub fn verify(pubkey_b64: &str, signature_b64: &str, data: &[u8]) -> Result<()> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let pk_text = String::from_utf8(b64.decode(pubkey_b64.trim()).context("ключ")?)?;
    let sig_text = String::from_utf8(b64.decode(signature_b64.trim()).context("подпись")?)?;
    let pk = minisign_verify::PublicKey::decode(&pk_text).map_err(|e| anyhow::anyhow!("ключ: {e}"))?;
    let sig = minisign_verify::Signature::decode(&sig_text).map_err(|e| anyhow::anyhow!("подпись: {e}"))?;
    if pk.verify(data, &sig, true).is_err() {
        bail!("подпись обновления не совпала — файл не установлен");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_prefers_user_url() {
        assert_eq!(endpoint(" https://my/latest.json ").as_deref(), Some("https://my/latest.json"));
        assert!(endpoint("").unwrap().starts_with("https://github.com/"));
    }

    #[test]
    fn versions() {
        assert!(newer("0.9.1", "0.9.0"));
        assert!(newer("v1.0.0", "0.9.9"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.9.0", "0.9.0"));
        assert!(!newer("0.8.9", "0.9.0"));
        assert!(!newer("0.9", "0.9.0"));
        assert!(newer("0.9.0.1", "0.9.0"));
    }

    #[test]
    fn latest_json() {
        let l = Latest::parse(
            br#"{"version":"0.9.1","notes":"x","pub_date":"2026-12-10T00:00:00Z",
                "platforms":{"android-aarch64":{"signature":"s","url":"https://e/a.apk"},
                             "windows-x86_64":{"signature":"s","url":"https://e/a.exe"}}}"#,
        )
        .unwrap();
        assert_eq!(l.android().unwrap().url, "https://e/a.apk");
    }

    #[test]
    fn rejects_bad_signature() {
        // A real key pair is exercised in CI on signed files; here: garbage is refused.
        assert!(verify("bm9wZQ==", "bm9wZQ==", b"data").is_err());
    }
}
