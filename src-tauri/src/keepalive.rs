//! Android: keep the process alive while transfers run (foreground service + wake/Wi-Fi locks,
//! see `TransferService.kt`). Elsewhere a no-op: desktops do not freeze background apps.

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Runtime};

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("keepalive")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let h = _api.register_android_plugin("com.goget.desktop", "KeepAlivePlugin")?;
                _app.manage(android::Handle(h, Default::default()));
            }
            Ok(())
        })
        .build()
}

/// Report how many transfers are moving bytes; the service is started on 0 → n and stopped on
/// n → 0. Cheap to call on every state update.
pub fn report<R: Runtime>(_app: &AppHandle<R>, _busy: usize) {
    #[cfg(target_os = "android")]
    android::report(_app, _busy);
}

/// Android: fetch an HTTPS URL into the app cache through the system TLS stack (no extra TLS
/// code in the APK). Blocking; call from `spawn_blocking`.
#[cfg(target_os = "android")]
pub fn download<R: Runtime>(
    app: &AppHandle<R>,
    url: &str,
    name: &str,
    proxy: Option<&url::Url>,
) -> anyhow::Result<std::path::PathBuf> {
    use tauri::Manager;
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Args<'a> {
        url: &'a str,
        name: &'a str,
        proxy_host: Option<String>,
        proxy_port: Option<u16>,
        proxy_user: Option<String>,
        proxy_pass: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Out {
        path: String,
    }
    let h = app
        .try_state::<android::Handle<R>>()
        .ok_or_else(|| anyhow::anyhow!("плагин не загружен"))?;
    let out: Out = h
        .0
        .run_mobile_plugin(
            "download",
            Args {
                url,
                name,
                proxy_host: proxy.and_then(|p| p.host_str().map(String::from)),
                proxy_port: proxy.and_then(|p| p.port_or_known_default()),
                proxy_user: proxy
                    .filter(|p| !p.username().is_empty())
                    .map(|p| p.username().to_string()),
                proxy_pass: proxy.and_then(|p| p.password().map(String::from)),
            },
        )
        .map_err(|e| anyhow::anyhow!("загрузка не удалась: {e}"))?;
    Ok(out.path.into())
}

/// Android: hand a verified APK (in the app cache) to the system installer. Returns `false`
/// when Android first needs the "install unknown apps" permission (its settings screen is
/// opened instead).
#[cfg(target_os = "android")]
pub fn install_apk<R: Runtime>(app: &AppHandle<R>, path: &std::path::Path) -> anyhow::Result<bool> {
    use tauri::Manager;
    #[derive(serde::Serialize)]
    struct Args {
        path: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Out {
        needs_permission: bool,
    }
    let h = app
        .try_state::<android::Handle<R>>()
        .ok_or_else(|| anyhow::anyhow!("плагин не загружен"))?;
    let out: Out = h
        .0
        .run_mobile_plugin(
            "installApk",
            Args {
                path: path.to_string_lossy().into_owned(),
            },
        )
        .map_err(|e| anyhow::anyhow!("установщик не открылся: {e}"))?;
    Ok(!out.needs_permission)
}

#[cfg(target_os = "android")]
mod android {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tauri::plugin::PluginHandle;
    use tauri::{AppHandle, Manager, Runtime};

    pub struct Handle<R: Runtime>(pub PluginHandle<R>, pub AtomicBool);

    #[derive(serde::Serialize)]
    struct Args {
        active: bool,
        text: String,
    }

    pub fn report<R: Runtime>(app: &AppHandle<R>, busy: usize) {
        let Some(h) = app.try_state::<Handle<R>>() else {
            return;
        };
        let active = busy > 0;
        if h.1.swap(active, Ordering::SeqCst) == active {
            return;
        }
        let plugin = h.0.clone();
        let text = if busy == 1 {
            "Идёт передача файлов".to_string()
        } else {
            format!("Идут передачи: {busy}")
        };
        // The plugin call waits for the Kotlin side; never block the state pump on it.
        std::thread::spawn(move || {
            if let Err(e) = plugin.run_mobile_plugin::<()>("setActive", Args { active, text }) {
                tracing::warn!("keep-alive service: {e}");
            }
        });
    }
}
