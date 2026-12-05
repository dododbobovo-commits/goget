pub mod diag;
pub mod files;
mod keepalive;
pub mod net;
pub mod node;
mod platform;
pub mod proto;
mod sas;
pub mod store;
pub mod swarm;
pub mod update;

use std::sync::Arc;

use node::{AppStateView, IdentityView, Node, NodeConfig};
use store::Settings;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::OnceCell;

/// The node is started asynchronously after the window opens; commands wait for it.
#[derive(Default)]
struct AppNode(Arc<OnceCell<Result<Arc<Node>, String>>>);

impl AppNode {
    async fn get(&self) -> Result<Arc<Node>, String> {
        loop {
            if let Some(r) = self.0.get() {
                return r.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

type Res<T> = Result<T, String>;

#[cfg(target_os = "android")]
fn es(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[tauri::command]
async fn get_identity(n: State<'_, AppNode>) -> Res<IdentityView> {
    Ok(n.get().await?.identity())
}

/// QR code of our id as an SVG document (rendered in Rust: no JS QR library in the WebView).
#[tauri::command]
async fn get_id_qr(n: State<'_, AppNode>) -> Res<String> {
    let id = n.get().await?.identity().id;
    let code = qrcode::QrCode::with_error_correction_level(id.as_bytes(), qrcode::EcLevel::M)
        .map_err(|e| e.to_string())?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .quiet_zone(true)
        .build())
}

#[tauri::command]
async fn get_state(n: State<'_, AppNode>) -> Res<AppStateView> {
    Ok(n.get().await?.snapshot())
}

#[tauri::command]
async fn get_settings(n: State<'_, AppNode>) -> Res<Settings> {
    Ok(n.get().await?.settings())
}

#[tauri::command]
async fn save_settings(n: State<'_, AppNode>, settings: Settings) -> Res<()> {
    n.get().await?.save_settings(settings).map_err(err)
}

#[tauri::command]
async fn connect_peer(n: State<'_, AppNode>, peer_id: String) -> Res<()> {
    n.get().await?.connect(&peer_id).map_err(err)
}

#[tauri::command]
async fn disconnect_peer(n: State<'_, AppNode>, peer_id: String) -> Res<()> {
    n.get().await?.disconnect(&peer_id);
    Ok(())
}

#[tauri::command]
async fn respond_connection(n: State<'_, AppNode>, peer_id: String, accept: bool) -> Res<()> {
    n.get().await?.respond_connection(&peer_id, accept);
    Ok(())
}

#[tauri::command]
async fn verify_peer(n: State<'_, AppNode>, peer_id: String) -> Res<()> {
    n.get().await?.verify(&peer_id).map_err(err)
}

#[tauri::command]
async fn forget_peer(n: State<'_, AppNode>, peer_id: String) -> Res<()> {
    n.get().await?.forget(&peer_id);
    Ok(())
}

#[tauri::command]
async fn rename_peer(n: State<'_, AppNode>, peer_id: String, name: String) -> Res<()> {
    n.get().await?.rename(&peer_id, &name);
    Ok(())
}

#[tauri::command]
async fn send_paths(n: State<'_, AppNode>, peer_id: String, paths: Vec<String>) -> Res<String> {
    n.get().await?.send_paths(&peer_id, paths).map_err(err)
}

#[tauri::command]
async fn send_to_many(
    n: State<'_, AppNode>,
    peer_ids: Vec<String>,
    paths: Vec<String>,
    room: Option<String>,
    build: Option<proto::BuildInfo>,
) -> Res<Vec<String>> {
    let node = n.get().await?;
    match (room, build.and_then(|b| b.clean())) {
        (Some(room), build) => node.hand_out(peer_ids, paths, room, build),
        (None, _) => node.send_to_many(peer_ids, paths, None),
    }
    .map_err(err)
}

/// Answer a received build. Returns whether the answer already reached the sender.
#[tauri::command]
async fn send_feedback(
    n: State<'_, AppNode>,
    transfer_id: String,
    verdict: proto::Verdict,
    text: String,
    paths: Vec<String>,
) -> Res<bool> {
    n.get()
        .await?
        .send_feedback(&transfer_id, verdict, &text, paths)
        .map_err(err)
}

/// Available update (signed packages only). Source: the user's update URL, otherwise the
/// project's GitHub Releases baked in at build time.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInfo {
    version: String,
    notes: Option<String>,
}

async fn update_endpoint(n: &State<'_, AppNode>) -> Res<String> {
    update::endpoint(&n.get().await?.settings().update_url)
        .ok_or_else(|| "адрес обновлений не задан в настройках".to_string())
}

/// The proxy for update downloads, when the user ticked "use the proxy for updates".
async fn update_proxy(n: &State<'_, AppNode>) -> Res<Option<url::Url>> {
    let s = n.get().await?.settings();
    if !s.update_via_proxy {
        return Ok(None);
    }
    net::parse_proxy(&s.proxy_url).map_err(err)
}

/// Whether this build knows where to look for updates (built-in or user URL).
#[tauri::command]
async fn update_available_source(n: State<'_, AppNode>) -> Res<bool> {
    Ok(update_endpoint(&n).await.is_ok())
}

#[cfg(target_os = "android")]
async fn android_latest(
    app: &tauri::AppHandle,
    n: &State<'_, AppNode>,
) -> Res<Option<(update::Latest, update::PlatformFile)>> {
    let url = update_endpoint(n).await?;
    let proxy = update_proxy(n).await?;
    let a = app.clone();
    let path = tokio::task::spawn_blocking(move || {
        keepalive::download(&a, &url, "latest.json", proxy.as_ref())
    })
        .await
        .map_err(es)?
        .map_err(|e| format!("не удалось проверить обновления: {e}"))?;
    let bytes = std::fs::read(&path).map_err(es)?;
    let latest = update::Latest::parse(&bytes).map_err(es)?;
    if !update::newer(&latest.version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let Some(file) = latest.android().cloned() else {
        return Ok(None);
    };
    if !file.url.starts_with("https://") {
        return Err("адрес APK должен быть https".into());
    }
    Ok(Some((latest, file)))
}

#[cfg(target_os = "android")]
fn updater_pubkey(app: &tauri::AppHandle) -> Res<String> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .map(String::from)
        .ok_or_else(|| "в сборке нет ключа обновлений".to_string())
}

#[cfg(desktop)]
async fn find_update(
    app: &tauri::AppHandle,
    n: &State<'_, AppNode>,
) -> Res<Option<tauri_plugin_updater::Update>> {
    use tauri_plugin_updater::UpdaterExt;
    let url = update_endpoint(n).await?;
    let url = url
        .parse()
        .map_err(|_| "неверный адрес обновлений".to_string())?;
    let mut b = app
        .updater_builder()
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?;
    if let Some(p) = update_proxy(n).await? {
        b = b.proxy(p);
    }
    b.build()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| format!("не удалось проверить обновления: {e}"))
}

#[tauri::command]
async fn check_update(app: tauri::AppHandle, n: State<'_, AppNode>) -> Res<Option<UpdateInfo>> {
    #[cfg(desktop)]
    {
        Ok(find_update(&app, &n).await?.map(|u| UpdateInfo {
            version: u.version.clone(),
            notes: u.body.clone(),
        }))
    }
    #[cfg(target_os = "android")]
    {
        Ok(android_latest(&app, &n).await?.map(|(l, _)| UpdateInfo {
            version: l.version,
            notes: l.notes,
        }))
    }
    #[cfg(target_os = "ios")]
    {
        let _ = (app, n);
        Err("обновления на iOS не поддерживаются".into())
    }
}

/// Download, verify the signature, install and restart.
#[tauri::command]
async fn install_update(app: tauri::AppHandle, n: State<'_, AppNode>) -> Res<()> {
    #[cfg(desktop)]
    {
        let Some(u) = find_update(&app, &n).await? else {
            return Err("обновлений нет".into());
        };
        u.download_and_install(|_, _| {}, || {})
            .await
            .map_err(|e| format!("обновление не установлено: {e}"))?;
        if let Ok(node) = n.get().await {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), node.shutdown()).await;
        }
        app.restart();
    }
    #[cfg(target_os = "android")]
    {
        let Some((latest, file)) = android_latest(&app, &n).await? else {
            return Err("обновлений нет".into());
        };
        let key = updater_pubkey(&app)?;
        let name = format!("GoGet-{}.apk", update::safe_version(&latest.version));
        let a = app.clone();
        let url = file.url.clone();
        let n2 = name.clone();
        let proxy = update_proxy(&n).await?;
        let tmp = tokio::task::spawn_blocking(move || keepalive::download(&a, &url, &n2, proxy.as_ref()))
            .await
            .map_err(es)?
            .map_err(es)?;
        let data = std::fs::read(&tmp).map_err(es)?;
        let checked = update::verify(&key, &file.signature, &data);
        if checked.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        checked.map_err(err)?;
        // The verified APK stays in the app cache and goes to the system installer; Android
        // itself also refuses an APK signed by a different key than the installed app.
        let a = app.clone();
        let started = tokio::task::spawn_blocking(move || keepalive::install_apk(&a, &tmp))
            .await
            .map_err(es)?
            .map_err(err)?;
        if !started {
            return Err(
                "Разрешите GoGet устанавливать приложения (экран настроек открыт) и нажмите «Обновить» ещё раз"
                    .into(),
            );
        }
        Ok(())
    }
    #[cfg(target_os = "ios")]
    {
        let _ = (app, n);
        Err("обновления на iOS не поддерживаются".into())
    }
}

/// Write a diagnostics report into the downloads folder; returns its path.
#[tauri::command]
async fn save_diagnostics(n: State<'_, AppNode>) -> Res<String> {
    n.get().await?.save_diagnostics().map_err(err)
}

/// Answers to a hand-out as a CSV or Markdown file in the downloads folder; returns its path.
#[tauri::command]
async fn export_answers(
    n: State<'_, AppNode>,
    transfer_ids: Vec<String>,
    format: String,
) -> Res<String> {
    n.get()
        .await?
        .export_answers(&transfer_ids, &format)
        .map_err(err)
}

/// App version, for the settings screen and diagnostics.
#[tauri::command]
fn app_version() -> &'static str {
    node::APP_VERSION
}

#[tauri::command]
async fn create_room(n: State<'_, AppNode>, name: String, max_members: u32) -> Res<String> {
    n.get().await?.create_room(&name, max_members).map_err(err)
}

#[tauri::command]
async fn set_room_slots(n: State<'_, AppNode>, room: String, max_members: u32) -> Res<()> {
    n.get()
        .await?
        .set_room_slots(&room, max_members)
        .map_err(err)
}

#[tauri::command]
async fn set_room_give_latest(n: State<'_, AppNode>, room: String, on: bool) -> Res<()> {
    n.get().await?.set_room_give_latest(&room, on).map_err(err)
}

/// Ask a peer to add each other to favourites (the "+" next to the id field).
#[tauri::command]
async fn friend_request(n: State<'_, AppNode>, peer_id: String) -> Res<()> {
    n.get().await?.friend_request(&peer_id).map_err(err)
}

#[tauri::command]
async fn respond_friend(n: State<'_, AppNode>, peer_id: String, accept: bool) -> Res<()> {
    n.get().await?.respond_friend(&peer_id, accept);
    Ok(())
}

#[tauri::command]
async fn rename_room(n: State<'_, AppNode>, room: String, name: String) -> Res<()> {
    n.get().await?.rename_room(&room, &name).map_err(err)
}

#[tauri::command]
async fn delete_room(n: State<'_, AppNode>, room: String) -> Res<()> {
    n.get().await?.delete_room(&room).map_err(err)
}

#[tauri::command]
async fn invite_to_room(n: State<'_, AppNode>, room: String, invitees: Vec<String>) -> Res<()> {
    n.get().await?.invite_to_room(&room, invitees).map_err(err)
}

#[tauri::command]
async fn kick_member(n: State<'_, AppNode>, room: String, peer_id: String) -> Res<()> {
    n.get().await?.kick(&room, &peer_id).map_err(err)
}

#[tauri::command]
async fn respond_invite(n: State<'_, AppNode>, room: String, accept: bool) -> Res<()> {
    n.get().await?.respond_invite(&room, accept).map_err(err)
}

#[tauri::command]
async fn set_favorite(n: State<'_, AppNode>, peer_id: String, favorite: bool) -> Res<()> {
    n.get().await?.set_favorite(&peer_id, favorite).map_err(err)
}

#[tauri::command]
async fn respond_offer(n: State<'_, AppNode>, transfer_id: String, accept: bool) -> Res<()> {
    n.get()
        .await?
        .respond_offer(&transfer_id, accept)
        .map_err(err)
}

#[tauri::command]
async fn cancel_transfer(n: State<'_, AppNode>, transfer_id: String) -> Res<()> {
    n.get().await?.cancel_transfer(&transfer_id);
    Ok(())
}

#[tauri::command]
async fn clear_finished(n: State<'_, AppNode>) -> Res<()> {
    n.get().await?.clear_finished();
    Ok(())
}

#[tauri::command]
async fn send_chat(n: State<'_, AppNode>, peer_id: String, text: String) -> Res<()> {
    n.get().await?.chat(&peer_id, &text).map_err(err)
}

/// Android: open the system file picker and import the chosen files into the app cache,
/// returning local paths that `send_paths` / `send_to_many` accept.
#[tauri::command]
async fn pick_files_native(app: AppHandle) -> Res<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || platform::pick_files(&app))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)
}

/// Open a received file with the system's default app (Android) / reveal it (desktop).
#[tauri::command]
async fn open_received(app: AppHandle, path: String) -> Res<()> {
    platform::open_received(&app, &path).map_err(err)
}

/// One running copy per profile: two copies share the identity key, and two endpoints with the
/// same id knock each other off the relay ("Another endpoint connected with the same endpoint
/// id") and fight over contacts.json. The lock is held for the life of the process.
#[cfg(not(mobile))]
fn single_instance() -> bool {
    static LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
    let Ok(dir) = store::data_dir() else {
        return true;
    };
    let Ok(f) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"))
    else {
        return true;
    };
    match f.try_lock() {
        Ok(()) => {
            let _ = LOCK.set(f);
            true
        }
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(_) => true,
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "goget_lib=info,iroh=warn".into()),
        )
        .with_ansi(false)
        .with_writer(diag::Writer)
        .init();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(tauri_plugin_android_fs::init());
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    let builder = builder.plugin(keepalive::init());
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());

    builder
        .manage(AppNode::default())
        .setup(|app| {
            #[cfg(not(mobile))]
            if !single_instance() {
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
                let h = app.handle().clone();
                app.dialog()
                    .message("GoGet с этим профилем уже запущен — проверьте панель задач и трей.")
                    .title("GoGet")
                    .kind(MessageDialogKind::Info)
                    .show(move |_| h.exit(0));
                return Ok(());
            }
            if let Some(p) = store::profile()
                && let Some(w) = app.get_webview_window("main")
            {
                let _ = w.set_title(&format!("GoGet \u{2014} {p}"));
            }
            let handle = app.handle().clone();
            let cell = app.state::<AppNode>().0.clone();
            tauri::async_runtime::spawn(async move {
                let r = async {
                    let data_dir = platform::data_dir(&handle)?;
                    diag::init(&data_dir);
                    tracing::info!(
                        "GoGet {} starting on {}",
                        node::APP_VERSION,
                        std::env::consts::OS
                    );
                    let cfg = NodeConfig {
                        data_dir,
                        use_keyring: true,
                        local: None,
                        downloads: platform::downloads_dir(&handle),
                    };
                    platform::cleanup_cache(&handle);
                    let h2 = handle.clone();
                    let sink: node::StateSink = Box::new(move |s| {
                        keepalive::report(&h2, s.busy_transfers());
                        let _ = h2.emit("state", s);
                    });
                    Node::start(cfg, sink).await
                }
                .await
                .map_err(err);
                if let Err(e) = &r {
                    tracing::error!("node failed to start: {e}");
                }
                let _ = cell.set(r);
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_identity,
            get_id_qr,
            get_state,
            get_settings,
            save_settings,
            connect_peer,
            disconnect_peer,
            respond_connection,
            verify_peer,
            forget_peer,
            rename_peer,
            send_paths,
            send_to_many,
            send_feedback,
            check_update,
            install_update,
            update_available_source,
            app_version,
            save_diagnostics,
            export_answers,
            create_room,
            set_room_slots,
            set_room_give_latest,
            friend_request,
            respond_friend,
            rename_room,
            delete_room,
            invite_to_room,
            kick_member,
            respond_invite,
            set_favorite,
            respond_offer,
            cancel_transfer,
            clear_finished,
            send_chat,
            pick_files_native,
            open_received,
        ])
        .build(tauri::generate_context!())
        .expect("error while building GoGet")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event
                && let Some(Ok(node)) = app.state::<AppNode>().0.get().cloned()
            {
                // Tell peers we are leaving instead of letting connections time out.
                tauri::async_runtime::block_on(async {
                    let _ =
                        tokio::time::timeout(std::time::Duration::from_secs(2), node.shutdown())
                            .await;
                });
            }
        });
}
