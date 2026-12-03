//! "Only through the relay" and stealth modes over the real public relays (needs internet, opt-in):
//!     cargo test --release --test relay_only -- --ignored --nocapture

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goget_lib::node::{Node, NodeConfig};
use goget_lib::store::{Settings, save_json};
use serde_json::Value;

async fn start(name: &str, relay_only: bool, stealth: bool) -> (Arc<Node>, String, PathBuf) {
    let root = std::env::temp_dir().join(format!("goget-relay-{name}-{}", uuid::Uuid::new_v4()));
    let data = root.join("data");
    let dl = root.join("dl");
    std::fs::create_dir_all(&data).unwrap();
    save_json(
        &data.join("settings.json"),
        &Settings {
            name: name.into(),
            download_dir: dl.to_string_lossy().into(),
            relay_url: String::new(),
            relay_only,
            update_url: String::new(),
            check_updates: true,
            stealth,
            // Optional: route the stealth node through an HTTP proxy (GOGET_TEST_PROXY).
            proxy_url: if stealth {
                std::env::var("GOGET_TEST_PROXY").unwrap_or_default()
            } else {
                String::new()
            },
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
    let id = node.identity().id;
    (node, id, dl)
}

fn peer(n: &Node, id: &str) -> Value {
    serde_json::to_value(n.snapshot()).unwrap()["peers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

async fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn accept_all(n: &Arc<Node>) {
    let n = n.clone();
    tokio::spawn(async move {
        loop {
            let s = serde_json::to_value(n.snapshot()).unwrap();
            for p in s["peers"].as_array().unwrap() {
                if p["state"] == "incoming" {
                    n.respond_connection(p["id"].as_str().unwrap(), true);
                }
                if p["friendRequest"] == true {
                    n.respond_friend(p["id"].as_str().unwrap(), true);
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn relay_only_never_goes_direct() {
    let (a, a_id, _) = start("hidden", true, false).await;
    let (b, b_id, _) = start("normal", false, false).await;
    accept_all(&a);
    accept_all(&b);
    wait_for("both online", 30, || {
        serde_json::to_value(a.snapshot()).unwrap()["homeRelay"].is_string()
            && serde_json::to_value(b.snapshot()).unwrap()["homeRelay"].is_string()
    })
    .await;
    a.friend_request(&b_id).unwrap();
    wait_for("favourites", 60, || {
        peer(&a, &b_id)["favorite"] == true && peer(&b, &a_id)["favorite"] == true
    })
    .await;
    b.connect(&a_id).unwrap();
    wait_for("connected", 60, || peer(&b, &a_id)["state"] == "connected").await;
    // Give hole punching every chance to kick in — it must not.
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let path = peer(&b, &a_id)["path"].clone();
        assert_ne!(path, "direct", "relay-only peer was reached directly");
    }
    println!("path seen by the other side: {}", peer(&b, &a_id)["path"]);
}

/// Stealth: no plain DNS, so the stealth side must find the other one through pkarr over HTTPS,
/// and the path stays on the relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn stealth_finds_peers_without_dns_and_stays_on_relay() {
    let (a, a_id, _) = start("stealth", false, true).await;
    let (b, b_id, _) = start("normal", false, false).await;
    accept_all(&a);
    accept_all(&b);
    wait_for("both online", 30, || {
        serde_json::to_value(a.snapshot()).unwrap()["homeRelay"].is_string()
            && serde_json::to_value(b.snapshot()).unwrap()["homeRelay"].is_string()
    })
    .await;
    // The stealth node dials: it can only learn b's relay from pkarr over HTTPS.
    a.friend_request(&b_id).unwrap();
    wait_for("favourites", 90, || {
        peer(&a, &b_id)["favorite"] == true && peer(&b, &a_id)["favorite"] == true
    })
    .await;
    b.connect(&a_id).unwrap();
    wait_for("connected", 60, || peer(&b, &a_id)["state"] == "connected").await;
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_ne!(peer(&b, &a_id)["path"], "direct", "stealth peer was reached directly");
    }
}
