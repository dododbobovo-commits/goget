//! Platform differences: where data lives, picking files, opening received files.

use std::path::PathBuf;

use anyhow::Result;
use tauri::{AppHandle, Manager};

#[cfg(not(target_os = "android"))]
pub fn data_dir(_app: &AppHandle) -> Result<PathBuf> {
    crate::store::data_dir()
}

#[cfg(target_os = "android")]
pub fn data_dir(app: &AppHandle) -> Result<PathBuf> {
    // App-private storage: no other app can read the identity key stored here.
    let d = app.path().app_data_dir()?;
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

#[cfg(not(target_os = "android"))]
pub fn downloads_dir(_app: &AppHandle) -> Option<PathBuf> {
    None
}

/// Public "Download" folder (Download/GoGet). Android 11+ lets an app create its own files there
/// without any storage permission; if that fails we fall back to app-specific external storage.
#[cfg(target_os = "android")]
pub fn downloads_dir(app: &AppHandle) -> Option<PathBuf> {
    // Tauri's download_dir() on Android is the app-specific Android/data/... folder, which file
    // managers can no longer browse on Android 11+. Prefer the shared Download folder.
    let candidates = [
        Some(PathBuf::from("/storage/emulated/0/Download")),
        app.path().download_dir().ok(),
        app.path().app_local_data_dir().ok(),
    ];
    for base in candidates.into_iter().flatten() {
        let probe = base.join("GoGet").join(".goget-write-test");
        if std::fs::create_dir_all(&probe).is_ok() {
            let _ = std::fs::remove_dir(&probe);
            return Some(base);
        }
    }
    None
}

fn outgoing_cache(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|d| d.join("outgoing"))
}

/// Imported copies of picked files are only needed while sending; drop old ones on start.
pub fn cleanup_cache(app: &AppHandle) {
    if let Some(d) = outgoing_cache(app) {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[cfg(not(target_os = "android"))]
pub fn pick_files(_app: &AppHandle) -> Result<Vec<String>> {
    anyhow::bail!("используется системный диалог Tauri")
}

#[cfg(target_os = "android")]
pub fn pick_files(app: &AppHandle) -> Result<Vec<String>> {
    use tauri_plugin_android_fs::AndroidFsExt;
    let fs = app.android_fs();
    let uris = fs.picker().pick_files(None, &[], true)?;
    if uris.is_empty() {
        return Ok(vec![]);
    }
    let dir = outgoing_cache(app)
        .ok_or_else(|| anyhow::anyhow!("нет папки кэша"))?
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir)?;
    let mut out = Vec::new();
    for uri in uris {
        let raw = fs.get_name_or_last_path_segment(&uri);
        let name = crate::proto::sanitize_text(&raw, 180).replace(['/', '\\', ':'], "_");
        let name = if name.is_empty() {
            "file".to_string()
        } else {
            name
        };
        let target = crate::files::unique_target(&dir, &name);
        let mut src = fs.open_file_readable(&uri)?;
        let mut dst = std::fs::File::create(&target)?;
        std::io::copy(&mut src, &mut dst)?;
        out.push(target.to_string_lossy().into_owned());
    }
    Ok(out)
}

#[cfg(not(target_os = "android"))]
pub fn open_received(_app: &AppHandle, path: &str) -> Result<()> {
    tauri_plugin_opener::reveal_item_in_dir(path)?;
    Ok(())
}

#[cfg(target_os = "android")]
pub fn open_received(app: &AppHandle, path: &str) -> Result<()> {
    use tauri_plugin_android_fs::AndroidFsExt;
    let fs = app.android_fs();
    let p = std::path::Path::new(path);
    let mime = p
        .extension()
        .and_then(|e| e.to_str())
        .and_then(|e| fs.get_mime_type_from_extension(e).ok().flatten());
    let uri = fs.get_uri_for_file_path(p, mime.as_deref())?;
    if p.is_dir() {
        fs.opener().open_dir(&uri)?;
    } else {
        fs.opener().open_file(&uri)?;
    }
    Ok(())
}
