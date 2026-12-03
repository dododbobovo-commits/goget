pub mod files;
mod net;
pub mod node;
mod platform;
pub mod proto;
mod sas;
pub mod store;
pub mod swarm;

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
) -> Res<Vec<String>> {
    n.get()
        .await?
        .send_to_many(peer_ids, paths, room)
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
        .init();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(tauri_plugin_android_fs::init());
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());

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
                    let cfg = NodeConfig {
                        data_dir: platform::data_dir(&handle)?,
                        use_keyring: true,
                        local: None,
                        downloads: platform::downloads_dir(&handle),
                    };
                    platform::cleanup_cache(&handle);
                    let h2 = handle.clone();
                    let sink: node::StateSink = Box::new(move |s| {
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
            create_room,
            set_room_slots,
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
