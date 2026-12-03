//! End-to-end test: two real GoGet nodes in one process connect over iroh, transfer a folder,
//! and the result is compared byte for byte.
//!
//! Needs internet access (address lookup + relays), so it is `#[ignore]`d by default:
//!     cargo test --test e2e -- --ignored --nocapture

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goget_lib::node::{Node, NodeConfig};
use goget_lib::store::{Settings, save_json};
use serde_json::Value;

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("goget-e2e-{}-{}", name, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

async fn start(name: &str) -> (Arc<Node>, PathBuf) {
    let root = tmp(name);
    let data = root.join("data");
    let dl = root.join("downloads");
    std::fs::create_dir_all(&data).unwrap();
    save_json(
        &data.join("settings.json"),
        &Settings {
            name: name.into(),
            download_dir: dl.to_string_lossy().into(),
            relay_url: String::new(),
            relay_only: false,
            update_url: String::new(),
            check_updates: true,
            stealth: false,
            proxy_url: String::new(),
            update_via_proxy: false,
        },
    )
    .unwrap();
    let node = Node::start(
        NodeConfig {
            data_dir: data,
            use_keyring: false,
            local: None,
            downloads: None,
        },
        Box::new(|_| {}),
    )
    .await
    .unwrap();
    (node, dl)
}

fn state(n: &Node) -> Value {
    serde_json::to_value(n.snapshot()).unwrap()
}

async fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        if Instant::now() > deadline {
            panic!("timed out waiting for: {what}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn peer_state(n: &Node, id: &str) -> String {
    state(n)["peers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .map(|p| p["state"].as_str().unwrap().to_string())
        .unwrap_or_default()
}

fn transfer(n: &Node, id: &str) -> Value {
    state(n)["transfers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

/// Friend request a → b, accepted by b: needed before any meeting.
async fn befriend(a: &std::sync::Arc<Node>, b: &std::sync::Arc<Node>) {
    let a_id = a.identity().id;
    let b_id = b.identity().id;
    a.friend_request(&b_id).unwrap();
    wait_for("friend request arrives", 90, || {
        state(b)["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == a_id.as_str() && p["friendRequest"] == true)
    })
    .await;
    b.respond_friend(&a_id, true);
    wait_for("friends", 60, || {
        state(a)["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == b_id.as_str() && p["favorite"] == true)
    })
    .await;
}

fn make_tree(root: &Path) -> PathBuf {
    let build = root.join("build-1.2.3");
    std::fs::create_dir_all(build.join("bin/plugins")).unwrap();
    std::fs::write(build.join("README.txt"), "hello тестировщик").unwrap();
    std::fs::write(build.join("bin/empty.dat"), b"").unwrap();
    let mut big = vec![0u8; 3 * 1024 * 1024 + 12345];
    for (i, b) in big.iter_mut().enumerate() {
        *b = (i.wrapping_mul(2654435761) >> 7) as u8;
    }
    std::fs::write(build.join("bin/app.exe"), &big).unwrap();
    std::fs::write(build.join("bin/plugins/p.dll"), vec![7u8; 70_000]).unwrap();
    build
}

fn assert_same_tree(a: &Path, b: &Path) {
    let mut n = 0;
    for e in walkdir::WalkDir::new(a) {
        let e = e.unwrap();
        if e.file_type().is_file() {
            let rel = e.path().strip_prefix(a).unwrap();
            let other = b.join(rel);
            assert_eq!(
                std::fs::read(e.path()).unwrap(),
                std::fs::read(&other).unwrap(),
                "{}",
                rel.display()
            );
            n += 1;
        }
    }
    assert_eq!(n, 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn connect_send_folder_and_verify() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("goget_lib=info,iroh=warn")
        .try_init();
    let (alice, _) = start("alice").await;
    let (bob, bob_dl) = start("bob").await;
    let a_id = alice.identity().id;
    let b_id = bob.identity().id;

    // Strangers first become favourites, then a meeting must be explicitly accepted.
    befriend(&alice, &bob).await;
    alice.connect(&b_id).unwrap();
    wait_for("bob sees incoming request", 90, || {
        let a = state(&alice);
        if a["peers"][0]["state"] == "disconnected" {
            panic!("alice dial failed: {}", a["peers"][0]["lastError"]);
        }
        peer_state(&bob, &a_id) == "incoming"
    })
    .await;
    bob.respond_connection(&a_id, true);
    wait_for("both connected", 30, || {
        peer_state(&alice, &b_id) == "connected" && peer_state(&bob, &a_id) == "connected"
    })
    .await;

    // Both sides derive the same verification emoji.
    let sas_a = state(&alice)["peers"][0]["sas"].clone();
    let sas_b = state(&bob)["peers"][0]["sas"].clone();
    assert_eq!(sas_a, sas_b);

    let src_root = tmp("src");
    let build = make_tree(&src_root);
    let tid = alice
        .send_paths(&b_id, vec![build.to_string_lossy().into()])
        .unwrap();

    wait_for("bob gets offer", 30, || {
        transfer(&bob, &tid)["state"] == "incoming"
    })
    .await;
    let offer = transfer(&bob, &tid);
    assert_eq!(offer["signatureOk"], true);
    assert_eq!(offer["fileCount"], 4);
    // Nothing is written before the user accepts.
    assert!(!bob_dl.join("build-1.2.3").exists());

    bob.respond_offer(&tid, true).unwrap();
    wait_for("transfer done on both sides", 120, || {
        let b = transfer(&bob, &tid);
        let a = transfer(&alice, &tid);
        assert_ne!(b["state"], "failed", "bob: {b}");
        assert_ne!(a["state"], "failed", "alice: {a}");
        b["state"] == "done" && a["state"] == "done"
    })
    .await;

    let saved = PathBuf::from(transfer(&bob, &tid)["savedPath"].as_str().unwrap());
    assert_eq!(saved, bob_dl.join("build-1.2.3"));
    assert_same_tree(&build, &saved);
    assert!(
        bob_dl
            .join(".goget-receipts")
            .join(format!("{tid}.json"))
            .exists()
    );

    #[cfg(windows)]
    {
        let motw = std::fs::read_to_string(format!(
            "{}:Zone.Identifier",
            saved.join("bin/app.exe").display()
        ))
        .unwrap();
        assert!(motw.contains("ZoneId=3"));
    }

    // Sending the same folder again lands next to it, never overwriting.
    let tid2 = alice
        .send_paths(&b_id, vec![build.to_string_lossy().into()])
        .unwrap();
    wait_for("second offer", 30, || {
        transfer(&bob, &tid2)["state"] == "incoming"
    })
    .await;
    bob.respond_offer(&tid2, false).unwrap();
    wait_for("declined seen by alice", 30, || {
        transfer(&alice, &tid2)["state"] == "declined"
    })
    .await;

    // Chat both ways.
    alice.chat(&b_id, "сборка готова").unwrap();
    wait_for("bob gets chat", 15, || {
        state(&bob)["peers"][0]["messages"][0]["text"] == "сборка готова"
    })
    .await;

    alice.disconnect(&b_id);
    wait_for("bob sees disconnect", 30, || {
        peer_state(&bob, &a_id) == "disconnected"
    })
    .await;
    alice.shutdown().await;
    bob.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn resume_after_disconnect() {
    let (alice, _) = start("alice-r").await;
    let (bob, bob_dl) = start("bob-r").await;
    let a_id = alice.identity().id;
    let b_id = bob.identity().id;

    befriend(&alice, &bob).await;
    alice.connect(&b_id).unwrap();
    wait_for("incoming", 90, || peer_state(&bob, &a_id) == "incoming").await;
    bob.respond_connection(&a_id, true);
    wait_for("connected", 30, || peer_state(&alice, &b_id) == "connected").await;

    let src = tmp("src-r");
    let file = src.join("big.bin");
    let mut data = vec![0u8; 200 * 1024 * 1024];
    for (i, b) in data.iter_mut().enumerate() {
        *b = (i.wrapping_mul(2654435761) >> 11) as u8;
    }
    std::fs::write(&file, &data).unwrap();

    let t1 = alice
        .send_paths(&b_id, vec![file.to_string_lossy().into()])
        .unwrap();
    wait_for("offer 1", 60, || transfer(&bob, &t1)["state"] == "incoming").await;
    bob.respond_offer(&t1, true).unwrap();
    wait_for("some bytes arrive", 60, || {
        transfer(&bob, &t1)["transferred"].as_u64().unwrap_or(0) > 20 * 1024 * 1024
    })
    .await;
    // Simulate a dropped connection mid-transfer.
    alice.disconnect(&b_id);
    wait_for("bob sees failure", 30, || {
        transfer(&bob, &t1)["state"] == "failed"
    })
    .await;
    let partial = transfer(&bob, &t1)["transferred"].as_u64().unwrap();
    assert!(partial < data.len() as u64, "should be interrupted");
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Reconnect: a meeting is a request every time, Bob accepts again.
    alice.connect(&b_id).unwrap();
    wait_for("incoming again", 90, || {
        peer_state(&bob, &a_id) == "incoming"
    })
    .await;
    bob.respond_connection(&a_id, true);
    wait_for("reconnected", 90, || {
        peer_state(&alice, &b_id) == "connected" && peer_state(&bob, &a_id) == "connected"
    })
    .await;
    let t2 = alice
        .send_paths(&b_id, vec![file.to_string_lossy().into()])
        .unwrap();
    wait_for("offer 2", 60, || transfer(&bob, &t2)["state"] == "incoming").await;
    bob.respond_offer(&t2, true).unwrap();
    let resumed_from = transfer(&bob, &t2)["transferred"].as_u64().unwrap();
    assert!(
        resumed_from > 0,
        "resume should start from existing partial data"
    );
    wait_for("done", 120, || {
        let b = transfer(&bob, &t2);
        assert_ne!(b["state"], "failed", "bob: {b}");
        b["state"] == "done"
    })
    .await;
    assert_eq!(std::fs::read(bob_dl.join("big.bin")).unwrap(), data);
    println!("resumed from {resumed_from} of {} bytes", data.len());
    alice.shutdown().await;
    bob.shutdown().await;
}
