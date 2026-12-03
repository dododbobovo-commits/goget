//! Load test: one owner hands a build to a full room over the in-memory network and reports
//! time, throughput and how much the swarm took off the owner. Opt-in (slow, needs RAM):
//!     cargo test --release --test load -- --ignored --nocapture
//! Size with GOGET_LOAD_MEMBERS (default 40) and GOGET_LOAD_MB (default 32).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goget_lib::node::{Node, NodeConfig};
use goget_lib::store::{Settings, save_json};
use iroh::address_lookup::MemoryLookup;
use serde_json::Value;

struct T {
    node: Arc<Node>,
    id: String,
}

fn env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

async fn start(lookup: &MemoryLookup, name: &str) -> T {
    let root = std::env::temp_dir().join(format!("goget-load-{name}-{}", uuid::Uuid::new_v4()));
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    save_json(
        &data.join("settings.json"),
        &Settings {
            name: name.into(),
            download_dir: root.join("dl").to_string_lossy().into(),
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
            local: Some(lookup.clone()),
            downloads: None,
        },
        Box::new(|_| {}),
    )
    .await
    .unwrap();
    let id = node.identity().id;
    T { node, id }
}

fn state(n: &Node) -> Value {
    serde_json::to_value(n.snapshot()).unwrap()
}

fn accept_all(n: &Arc<Node>) {
    let n = n.clone();
    tokio::spawn(async move {
        loop {
            let s = state(&n);
            for p in s["peers"].as_array().unwrap() {
                if p["state"] == "incoming" {
                    n.respond_connection(p["id"].as_str().unwrap(), true);
                }
                if p["friendRequest"] == true {
                    n.respond_friend(p["id"].as_str().unwrap(), true);
                }
            }
            for i in s["invites"].as_array().unwrap() {
                let _ = n.respond_invite(i["roomId"].as_str().unwrap(), true);
            }
            for t in s["transfers"].as_array().unwrap() {
                if t["state"] == "incoming" {
                    let _ = n.respond_offer(t["id"].as_str().unwrap(), true);
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

async fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore]
async fn room_hand_out_under_load() {
    let members = env("GOGET_LOAD_MEMBERS", 40);
    let mb = env("GOGET_LOAD_MB", 32);
    let lookup = MemoryLookup::new();
    let owner = start(&lookup, "owner").await;
    accept_all(&owner.node);
    let mut ms = Vec::new();
    for i in 0..members {
        let m = start(&lookup, &format!("m{i}")).await;
        accept_all(&m.node);
        ms.push(m);
    }
    for m in &ms {
        owner.node.friend_request(&m.id).unwrap();
    }
    wait("favourites", 120, || {
        let s = state(&owner.node);
        ms.iter().all(|m| {
            s["peers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == m.id.as_str() && p["favorite"] == true)
        })
    })
    .await;
    let room = owner.node.create_room("load", members as u32).unwrap();
    owner
        .node
        .invite_to_room(&room, ms.iter().map(|m| m.id.clone()).collect())
        .unwrap();
    wait("everyone joined", 120, || {
        state(&owner.node)["rooms"][0]["members"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["status"] == "joined")
            .count()
            == members
    })
    .await;

    let src: PathBuf =
        std::env::temp_dir().join(format!("goget-load-src-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&src).unwrap();
    let file = src.join("build.bin");
    let data: Vec<u8> = (0..mb * 1024 * 1024)
        .map(|i| (i as u32).wrapping_mul(2654435761) as u8)
        .collect();
    std::fs::write(&file, &data).unwrap();

    let t0 = Instant::now();
    owner
        .node
        .send_to_many(
            ms.iter().map(|m| m.id.clone()).collect(),
            vec![file.to_string_lossy().into()],
            Some(room),
        )
        .unwrap();
    wait("all delivered", 1800, || {
        ms.iter().all(|m| {
            state(&m.node)["transfers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["state"] == "done")
        })
    })
    .await;
    let secs = t0.elapsed().as_secs_f64();
    let from_peers: f64 = ms
        .iter()
        .map(|m| {
            state(&m.node)["transfers"][0]["fromPeers"]
                .as_f64()
                .unwrap_or(0.0)
        })
        .sum();
    let total = (mb * 1024 * 1024 * members) as f64;
    println!(
        "{members} members × {mb} MB in {secs:.1}s · {:.1} MB/s delivered · {:.0}% came from other members",
        total / secs / 1e6,
        from_peers / total * 100.0
    );
}
