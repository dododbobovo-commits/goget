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
