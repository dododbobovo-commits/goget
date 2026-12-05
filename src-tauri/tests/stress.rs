//! Liveness and protocol-logic tests with many nodes.
//!
//! Every node runs a real iroh endpoint, but in *local mode*: localhost only, no relays, peers are
//! found through a shared in-memory table. No internet needed, so the small scenarios run with a
//! plain `cargo test`. The 100-member scenarios are heavier and opt-in:
//!     cargo test --release --test stress -- --ignored --nocapture

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goget_lib::node::{MAX_PEERS, MAX_ROOM_MEMBERS, Node, NodeConfig};
use goget_lib::proto::{self, ALPN, BuildInfo, Msg, PROTOCOL_VERSION, Verdict};
use goget_lib::store::{Settings, save_json};
use iroh::address_lookup::MemoryLookup;
use serde_json::Value;

struct TNode {
    node: Arc<Node>,
    id: String,
    dl: PathBuf,
    root: PathBuf,
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("goget-stress-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

async fn start(lookup: &MemoryLookup, name: &str) -> TNode {
    start_at(lookup, name, tmp(name)).await
}

/// Start (or restart) a node whose data lives in `root`.
async fn start_at(lookup: &MemoryLookup, name: &str, root: PathBuf) -> TNode {
    let data = root.join("data");
    let dl = root.join("dl");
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
            local: Some(lookup.clone()),
            downloads: None,
        },
        Box::new(|_| {}),
    )
    .await
    .unwrap();
    let id = node.identity().id;
    TNode { node, id, dl, root }
}

fn state(n: &Node) -> Value {
    serde_json::to_value(n.snapshot()).unwrap()
}

fn peers(n: &Node) -> Vec<Value> {
    state(n)["peers"].as_array().unwrap().clone()
}

fn peer_state(n: &Node, id: &str) -> String {
    peers(n)
        .iter()
        .find(|p| p["id"] == id)
        .map(|p| p["state"].as_str().unwrap().to_string())
        .unwrap_or_default()
}

fn connected_ids(n: &Node) -> Vec<String> {
    peers(n)
        .iter()
        .filter(|p| p["state"] == "connected")
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect()
}

fn owned_room(n: &Node, room: &str) -> Value {
    state(n)["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room)
        .cloned()
        .unwrap_or(Value::Null)
}

fn member_status(n: &Node, room: &str, peer: &str) -> String {
    owned_room(n, room)["members"]
        .as_array()
        .map(|ms| {
            ms.iter()
                .find(|m| m["id"] == peer)
                .map(|m| m["status"].as_str().unwrap().to_string())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

fn joined_room(n: &Node, room: &str) -> Value {
    state(n)["joinedRooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room)
        .cloned()
        .unwrap_or(Value::Null)
}

fn connected_count(n: &Node) -> usize {
    peers(n)
        .iter()
        .filter(|p| p["state"] == "connected")
        .count()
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

async fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        if Instant::now() > deadline {
            panic!("timed out waiting for: {what}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Plays the user: accepts every connection request, room invitation and incoming file.
fn auto_accept(n: &Arc<Node>) -> tokio::task::JoinHandle<()> {
    auto_accept_opts(n, true)
}

/// Same, but leaves room invitations unanswered (`invites = false`).
fn auto_accept_opts(n: &Arc<Node>, invites: bool) -> tokio::task::JoinHandle<()> {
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
            if invites {
                for i in s["invites"].as_array().unwrap() {
                    let _ = n.respond_invite(i["roomId"].as_str().unwrap(), true);
                }
            }
            for t in s["transfers"].as_array().unwrap() {
                if t["state"] == "incoming" {
                    let _ = n.respond_offer(t["id"].as_str().unwrap(), true);
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
}

fn write_file(dir: &Path, name: &str, size: usize, seed: u8) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    let data: Vec<u8> = (0..size)
        .map(|i| (i as u32).wrapping_mul(2654435761).rotate_left(seed as u32) as u8)
        .collect();
    std::fs::write(&p, data).unwrap();
    p
}

fn is_favorite(n: &Node, id: &str) -> bool {
    peers(n)
        .iter()
        .any(|p| p["id"] == id && p["favorite"] == true)
}

/// Friend request a → b (b must auto-accept); both end up with each other in favourites.
async fn befriend(a: &TNode, b: &TNode) {
    if is_favorite(&a.node, &b.id) && is_favorite(&b.node, &a.id) {
        return;
    }
    a.node.friend_request(&b.id).unwrap();
    wait_for("mutual favourites", 60, || {
        is_favorite(&a.node, &b.id) && is_favorite(&b.node, &a.id)
    })
    .await;
}

/// Befriend, then open a 1P21P session.
async fn connect(a: &TNode, b: &TNode) {
    befriend(a, b).await;
    a.node.connect(&b.id).unwrap();
    wait_for("connected", 30, || {
        peer_state(&a.node, &b.id) == "connected" && peer_state(&b.node, &a.id) == "connected"
    })
    .await;
}

// ---------------------------------------------------------------------------------------------

/// Three nodes, every pair dials *both ways at the same moment*. The tie-break must leave exactly
/// one session per pair, nobody stuck in "connecting"/"incoming".
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn triangle_simultaneous_dials() {
    let lookup = MemoryLookup::new();
    let n = [
        start(&lookup, "a").await,
        start(&lookup, "b").await,
        start(&lookup, "c").await,
    ];
    let _acc: Vec<_> = n.iter().map(|x| auto_accept(&x.node)).collect();
    befriend(&n[0], &n[1]).await;
    befriend(&n[1], &n[2]).await;
    befriend(&n[2], &n[0]).await;
    // Friend requests leave no session behind.
    assert!(n.iter().all(|x| connected_count(&x.node) == 0));
    for i in 0..3 {
        for j in 0..3 {
            if i != j {
                n[i].node.connect(&n[j].id).unwrap();
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(40);
    while !n.iter().all(|x| connected_count(&x.node) == 2) {
        if Instant::now() > deadline {
            let dump: Vec<String> = n
                .iter()
                .map(|x| {
                    let ps: Vec<String> = peers(&x.node)
                        .iter()
                        .map(|p| {
                            format!(
                                "{}={} err={}",
                                &p["id"].as_str().unwrap()[..6],
                                p["state"],
                                p["lastError"]
                            )
                        })
                        .collect();
                    format!("{} [{}]", &x.id[..6], ps.join(", "))
                })
                .collect();
            panic!(
                "full mesh not reached:
{}",
                dump.join(
                    "
"
                )
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Let any duplicate connections settle and make sure the state stays stable.
    tokio::time::sleep(Duration::from_secs(2)).await;
    for x in &n {
        let ps = peers(&x.node);
        assert_eq!(ps.len(), 2, "{ps:?}");
        assert!(ps.iter().all(|p| p["state"] == "connected"), "{ps:?}");
    }
    // Chat crosses every edge exactly once.
    for i in 0..3 {
        for j in 0..3 {
            if i != j {
                n[i].node.chat(&n[j].id, &format!("{i}->{j}")).unwrap();
            }
        }
    }
    wait_for("chats", 10, || {
        n.iter().all(|x| {
            peers(&x.node)
                .iter()
                .all(|p| p["messages"].as_array().unwrap().len() == 2)
        })
    })
    .await;
}

/// The owner creates a room inviting three ids (nobody is connected yet), everyone accepts,
/// then gets a different build each plus one build for the whole room.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn room_owner_hands_out_different_builds() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let m: Vec<TNode> = futures_join(&lookup, &["m1", "m2", "m3"]).await;
    let _a: Vec<_> = std::iter::once(&host)
        .chain(m.iter())
        .map(|x| auto_accept(&x.node))
        .collect();
    for x in &m {
        befriend(&host, x).await;
    }
    let room = host.node.create_room("QA", 10).unwrap();
    host.node
        .invite_to_room(&room, m.iter().map(|x| x.id.clone()).collect())
        .unwrap();
    wait_for("all joined", 40, || {
        m.iter()
            .all(|x| member_status(&host.node, &room, &x.id) == "joined")
    })
    .await;
    // Every member sees the room, its name and the head count.
    wait_for("members see the room", 10, || {
        m.iter().all(|x| {
            let r = joined_room(&x.node, &room);
            r["name"] == "QA" && r["members"] == 3 && r["owner"] == host.id.as_str()
        })
    })
    .await;

    let src = tmp("src");
    let b1 = write_file(&src.join("v1"), "app-v1.bin", 300_000, 1);
    let b2 = write_file(&src.join("v2"), "app-v2.bin", 500_000, 2);
    let common = write_file(&src.join("all"), "assets.pak", 2_000_000, 3);

    let r = Some(room.clone());
    let t1 = host
        .node
        .send_to_many(vec![m[0].id.clone()], vec![s(&b1)], r.clone())
        .unwrap()[0]
        .clone();
    let t2 = host
        .node
        .send_to_many(vec![m[1].id.clone()], vec![s(&b2)], r.clone())
        .unwrap()[0]
        .clone();
    let everyone: Vec<String> = m.iter().map(|x| x.id.clone()).collect();
    let all = host
        .node
        .send_to_many(everyone, vec![s(&common)], r.clone())
        .unwrap();
    assert_eq!(all.len(), 3);
    // Sending inside a room to somebody who is not a member is refused.
    let outsider = start(&lookup, "outsider").await;
    let _oa = auto_accept(&outsider.node);
    connect(&outsider, &host).await;
    assert!(
        host.node
            .send_to_many(vec![outsider.id.clone()], vec![s(&b1)], r.clone())
            .is_err()
    );

    let mut ids = vec![t1, t2];
    ids.extend(all);
    wait_for("all transfers done", 60, || {
        ids.iter().all(|id| {
            let t = transfer(&host.node, id);
            assert_ne!(t["state"], "failed", "{t}");
            t["state"] == "done"
        })
    })
    .await;

    assert_eq!(read(&m[0].dl.join("app-v1.bin")), read(&b1));
    assert!(!m[0].dl.join("app-v2.bin").exists());
    assert_eq!(read(&m[1].dl.join("app-v2.bin")), read(&b2));
    assert!(!m[2].dl.join("app-v1.bin").exists() && !m[2].dl.join("app-v2.bin").exists());
    for x in &m {
        assert_eq!(read(&x.dl.join("assets.pak")), read(&common));
        // Received transfers are tagged with the room on the member side too.
        assert!(
            state(&x.node)["transfers"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["room"] == room.as_str())
        );
    }
}

/// Full room lifecycle: invite connected and unconnected peers, decline, rename, kick,
/// re-invite, delete; favourites.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn room_lifecycle() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let a = start(&lookup, "a").await;
    let b = start(&lookup, "b").await;
    let _ha = auto_accept(&host.node);
    let _aa = auto_accept(&a.node);
    let _ba = auto_accept(&b.node);
    connect(&a, &host).await;

    // No rooms until the user creates one; a room starts empty.
    assert!(state(&host.node)["rooms"].as_array().unwrap().is_empty());
    let room = host.node.create_room("Сборки 1.4", 10).unwrap();
    assert_eq!(owned_room(&host.node, &room)["maxMembers"], 10);
    assert_eq!(
        owned_room(&host.node, &room)["members"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(host.node.create_room("   ", 10).is_err());
    assert!(host.node.create_room("x", 0).is_err());
    assert!(host.node.create_room("x", 101).is_err());

    // Only favourites can be invited: B is a stranger until it accepts a friend request.
    assert!(host.node.invite_to_room(&room, vec![b.id.clone()]).is_err());
    befriend(&host, &b).await;
    _ba.abort();
    // Invite a connected peer (A) and an unconnected favourite (B).
    host.node
        .invite_to_room(&room, vec![a.id.clone(), b.id.clone()])
        .unwrap();
    // B sees the invitation as the connection request itself and declines it.
    wait_for("b gets the invitation", 30, || {
        peers(&b.node)
            .iter()
            .any(|p| p["state"] == "incoming" && p["invite"]["name"] == "Сборки 1.4")
    })
    .await;
    b.node.respond_connection(&host.id, false);
    wait_for("a joined", 20, || {
        member_status(&host.node, &room, &a.id) == "joined"
    })
    .await;
    assert_eq!(joined_room(&a.node, &room)["name"], "Сборки 1.4");
    assert!(joined_room(&b.node, &room).is_null());
    assert_eq!(member_status(&host.node, &room, &b.id), "invited");

    // Rename reaches the member.
    host.node.rename_room(&room, "Сборки 1.5").unwrap();
    wait_for("rename seen", 10, || {
        joined_room(&a.node, &room)["name"] == "Сборки 1.5"
    })
    .await;

    // Kick: the member loses the room, the owner's list drops it.
    host.node.kick(&room, &a.id).unwrap();
    wait_for("kicked", 10, || joined_room(&a.node, &room).is_null()).await;
    assert_eq!(member_status(&host.node, &room, &a.id), "");

    // Invite again — an invitation arrives, a declines this time.
    host.node.invite_to_room(&room, vec![a.id.clone()]).unwrap();
    _aa.abort();
    wait_for("invite pending", 10, || {
        state(&a.node)["invites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["roomId"] == room.as_str())
    })
    .await;
    a.node.respond_invite(&room, false).unwrap();
    wait_for("declined", 10, || {
        member_status(&host.node, &room, &a.id) == "declined"
    })
    .await;

    // Accept on a third invitation, then delete the room.
    host.node.invite_to_room(&room, vec![a.id.clone()]).unwrap();
    wait_for("invite pending again", 10, || {
        state(&a.node)["invites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["roomId"] == room.as_str())
    })
    .await;
    a.node.respond_invite(&room, true).unwrap();
    wait_for("joined again", 10, || {
        member_status(&host.node, &room, &a.id) == "joined"
    })
    .await;
    host.node.delete_room(&room).unwrap();
    assert!(owned_room(&host.node, &room).is_null());
    wait_for("room gone for member", 10, || {
        joined_room(&a.node, &room).is_null()
    })
    .await;

    // Slots: a one-slot room takes exactly one person.
    let small = host.node.create_room("Один", 1).unwrap();
    assert!(
        host.node
            .invite_to_room(&small, vec![a.id.clone(), b.id.clone()])
            .is_err()
    );
    host.node
        .invite_to_room(&small, vec![a.id.clone()])
        .unwrap();
    assert!(
        host.node
            .invite_to_room(&small, vec![b.id.clone()])
            .is_err()
    );
    assert!(host.node.set_room_slots(&small, 0).is_err());
    host.node.set_room_slots(&small, 2).unwrap();
    host.node
        .invite_to_room(&small, vec![b.id.clone()])
        .unwrap();

    // Removing someone from favourites: no more invitations or meetings for them.
    host.node.set_favorite(&a.id, false).unwrap();
    assert!(!is_favorite(&host.node, &a.id));
    let r2 = host.node.create_room("x", 5).unwrap();
    assert!(host.node.invite_to_room(&r2, vec![a.id.clone()]).is_err());
    // Inviting yourself or garbage is refused.
    assert!(
        host.node
            .invite_to_room(&r2, vec![host.id.clone()])
            .is_err()
    );
    assert!(
        host.node
            .invite_to_room(&r2, vec!["not-an-id".into()])
            .is_err()
    );
}

/// One member drops in the middle of a broadcast; everybody else must still finish.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn member_drop_during_broadcast() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let m: Vec<TNode> = futures_join(&lookup, &["m1", "m2", "m3", "m4"]).await;
    let _a: Vec<_> = std::iter::once(&host)
        .chain(m.iter())
        .map(|x| auto_accept(&x.node))
        .collect();
    for x in &m {
        connect(x, &host).await;
    }
    let src = tmp("src");
    let big = write_file(&src, "big.bin", 120 * 1024 * 1024, 7);
    let ids = host
        .node
        .send_to_many(connected_ids(&host.node), vec![s(&big)], None)
        .unwrap();
    let victim_tid = ids
        .iter()
        .find(|id| transfer(&host.node, id)["peerId"] == m[0].id.as_str())
        .unwrap()
        .clone();
    wait_for("victim receiving", 60, || {
        transfer(&host.node, &victim_tid)["transferred"]
            .as_u64()
            .unwrap_or(0)
            > 10 * 1024 * 1024
    })
    .await;
    m[0].node.disconnect(&host.id);

    wait_for("others finish", 120, || {
        ids.iter().filter(|id| **id != victim_tid).all(|id| {
            let t = transfer(&host.node, id);
            assert_ne!(t["state"], "failed", "{t}");
            t["state"] == "done"
        })
    })
    .await;
    assert_eq!(transfer(&host.node, &victim_tid)["state"], "failed");
    for x in &m[1..] {
        assert_eq!(
            std::fs::metadata(x.dl.join("big.bin")).unwrap().len(),
            120 * 1024 * 1024
        );
    }
    assert_eq!(connected_count(&host.node), 3);
}

/// A member connects and disconnects rapidly; the host must not leak half-open slots.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn reconnect_storm() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let m = start(&lookup, "flaky").await;
    let _a = [auto_accept(&host.node), auto_accept(&m.node)];
    for _ in 0..15 {
        connect(&m, &host).await;
        m.node.disconnect(&host.id);
        wait_for("host sees leave", 15, || {
            peer_state(&host.node, &m.id) == "disconnected"
        })
        .await;
    }
    connect(&m, &host).await;
    let s = state(&host.node);
    assert_eq!(s["activePeers"], 1);
    assert_eq!(connected_count(&host.node), 1);
}

/// A hostile client speaking our ALPN sends garbage and forged control messages. The host must
/// drop that session and keep serving honest members.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn hostile_peer_does_not_break_host() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let honest = start(&lookup, "honest").await;
    let _a = [
        auto_accept_opts(&host.node, false),
        auto_accept(&honest.node),
    ];
    connect(&honest, &host).await;

    let host_id: iroh::EndpointId = host.id.parse().unwrap();

    // 1) raw garbage instead of a frame
    let evil = raw_endpoint(&lookup).await;
    let conn = evil.connect(host_id, ALPN).await.unwrap();
    let (mut send, _recv) = conn.open_bi().await.unwrap();
    send.write_all(&[0xff; 64]).await.unwrap();
    let _ = send.finish();

    // 2) a proper hello, then forged accept/done/data for transfers that are not theirs
    let evil2 = raw_endpoint(&lookup).await;
    let conn2 = evil2.connect(host_id, ALPN).await.unwrap();
    let (mut send2, mut recv2) = conn2.open_bi().await.unwrap();
    proto::write_frame(
        &mut send2,
        &Msg::Hello {
            version: PROTOCOL_VERSION,
            name: "evil".into(),
            invite: None,
            intent: None,
            app: None,
        },
    )
    .await
    .unwrap();
    let welcome: Option<Msg> =
        tokio::time::timeout(Duration::from_secs(10), proto::read_frame(&mut recv2))
            .await
            .unwrap()
            .unwrap();
    assert!(matches!(welcome, Some(Msg::Welcome { .. })), "{welcome:?}");

    // The host owns a room with the honest peer in it.
    let room = host.node.create_room("QA", 10).unwrap();
    host.node
        .invite_to_room(&room, vec![honest.id.clone()])
        .unwrap();
    wait_for("honest joined", 20, || {
        member_status(&host.node, &room, &honest.id) == "joined"
    })
    .await;

    // Start a real transfer host -> honest, and let the evil peer try to hijack it.
    let src = tmp("src");
    let f = write_file(&src, "real.bin", 4 * 1024 * 1024, 9);
    let tid = host.node.send_paths(&honest.id, vec![s(&f)]).unwrap();
    for m in [
        Msg::Accept {
            id: tid.clone(),
            offsets: vec![0],
            swarm: false,
        },
        Msg::Done {
            id: tid.clone(),
            ok: true,
            error: None,
        },
        Msg::Cancel { id: tid.clone() },
        // Claim membership in a room we were never invited to.
        Msg::RoomReply {
            room: room.clone(),
            accept: true,
        },
    ] {
        proto::write_frame(&mut send2, &m).await.unwrap();
    }
    // Invitation flood with absurd names.
    for i in 0..200 {
        proto::write_frame(
            &mut send2,
            &Msg::RoomInvite {
                room: format!("r{i}"),
                name: "x".repeat(10_000),
                members: u32::MAX,
            },
        )
        .await
        .unwrap();
    }
    // A data stream for a transfer id that is not addressed to them.
    let mut uni = conn2.open_uni().await.unwrap();
    proto::write_frame(
        &mut uni,
        &proto::DataHeader {
            id: tid.clone(),
            swarm: None,
            piece: None,
        },
    )
    .await
    .unwrap();
    // The host may stop this stream before we finish writing: that is the expected refusal.
    let _ = uni.write_all(&[0u8; 1024]).await;
    let _ = uni.finish();

    wait_for("honest transfer completes untouched", 60, || {
        let t = transfer(&host.node, &tid);
        assert_ne!(t["state"], "failed", "{t}");
        assert_ne!(t["state"], "cancelled", "{t}");
        t["state"] == "done"
    })
    .await;
    assert_eq!(read(&honest.dl.join("real.bin")), read(&f));
    // Host is still healthy and talking to the honest member.
    assert_eq!(peer_state(&host.node, &honest.id), "connected");
    // The evil peer did not get into the room, the honest member is untouched.
    let evil_id = peers(&host.node)
        .into_iter()
        .find(|p| p["name"] == "evil")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(member_status(&host.node, &room, &evil_id), "");
    assert_eq!(member_status(&host.node, &room, &honest.id), "joined");
    // The invitation flood was capped and clamped.
    wait_for("flood processed", 10, || {
        !state(&host.node)["invites"].as_array().unwrap().is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let invites = state(&host.node)["invites"].as_array().unwrap().clone();
    assert!(invites.len() <= 50, "{}", invites.len());
    assert!(
        invites
            .iter()
            .all(|i| i["name"].as_str().unwrap().chars().count() <= 64
                && i["members"].as_u64().unwrap() <= MAX_ROOM_MEMBERS as u64)
    );
}

/// Exactly 100 members fit; the 101st is refused; after one leaves, a new one fits again;
/// a broadcast reaches all 100.
#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore]
async fn hundred_members_limit_and_broadcast() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let _ha = auto_accept(&host.node);
    let names: Vec<String> = (0..=MAX_PEERS).map(|i| format!("m{i:03}")).collect();
    let mut members = Vec::new();
    for n in &names {
        members.push(start(&lookup, n).await);
    }
    let _ma: Vec<_> = members.iter().map(|x| auto_accept(&x.node)).collect();
    befriend_all(&members, &host).await;

    let t0 = Instant::now();
    for x in &members[..MAX_PEERS] {
        x.node.connect(&host.id).unwrap();
    }
    wait_for("100 members connected", 120, || {
        connected_count(&host.node) == MAX_PEERS
    })
    .await;
    println!("100 members joined in {:?}", t0.elapsed());
    assert_eq!(state(&host.node)["activePeers"], MAX_PEERS);

    // The 101st must be refused with a clear reason.
    let extra = &members[MAX_PEERS];
    extra.node.connect(&host.id).unwrap();
    wait_for("101st refused", 60, || {
        let p = &peers(&extra.node)[0];
        p["state"] == "disconnected" && p["lastError"].as_str().unwrap_or("").contains("предел")
    })
    .await;
    assert_eq!(connected_count(&host.node), MAX_PEERS);
    // The host itself cannot dial out beyond the limit either.
    assert!(host.node.connect(&extra.id).is_err());

    // A room with all 100 connected members; a 101st invitation is refused.
    let all: Vec<String> = members[..MAX_PEERS].iter().map(|x| x.id.clone()).collect();
    let room = host
        .node
        .create_room("Все", MAX_ROOM_MEMBERS as u32)
        .unwrap();
    host.node.invite_to_room(&room, all.clone()).unwrap();
    wait_for("100 joined the room", 60, || {
        all.iter()
            .all(|id| member_status(&host.node, &room, id) == "joined")
    })
    .await;
    assert!(
        host.node
            .invite_to_room(&room, vec![extra.id.clone()])
            .is_err()
    );
    wait_for("head count everywhere", 30, || {
        members[..MAX_PEERS]
            .iter()
            .all(|x| joined_room(&x.node, &room)["members"] == MAX_ROOM_MEMBERS)
    })
    .await;

    // Broadcast one build to the whole room.
    let src = tmp("src");
    let build = write_file(&src, "build.zip", 3 * 1024 * 1024, 5);
    let t1 = Instant::now();
    let ids = host
        .node
        .send_to_many(all.clone(), vec![s(&build)], Some(room.clone()))
        .unwrap();
    assert_eq!(ids.len(), MAX_PEERS);
    wait_for("broadcast done", 300, || {
        ids.iter().all(|id| {
            let t = transfer(&host.node, id);
            assert_ne!(t["state"], "failed", "{t}");
            t["state"] == "done"
        })
    })
    .await;
    println!("3 MiB to 100 members in {:?}", t1.elapsed());
    let want = read(&build);
    for x in &members[..MAX_PEERS] {
        assert_eq!(read(&x.dl.join("build.zip")), want);
    }
    let shared: u64 = members[..MAX_PEERS]
        .iter()
        .flat_map(|x| state(&x.node)["transfers"].as_array().unwrap().clone())
        .map(|t| t["fromPeers"].as_u64().unwrap_or(0))
        .sum();
    println!(
        "members re-shared {:.0}% of the bytes",
        100.0 * shared as f64 / (want.len() * MAX_PEERS) as f64
    );
    assert!(shared > 0, "members must re-share pieces");

    // One leaves → the 101st can now join.
    members[0].node.disconnect(&host.id);
    wait_for("slot freed", 30, || {
        connected_count(&host.node) == MAX_PEERS - 1
    })
    .await;
    extra.node.connect(&host.id).unwrap();
    wait_for("101st joins after a leave", 60, || {
        peer_state(&host.node, &extra.id) == "connected"
    })
    .await;
    assert_eq!(connected_count(&host.node), MAX_PEERS);
}

/// 100 members all knock at the same instant while the host is busy accepting.
#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore]
async fn hundred_simultaneous_knocks_and_chat_flood() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let _ha = auto_accept(&host.node);
    let mut members = Vec::new();
    for i in 0..MAX_PEERS {
        members.push(start(&lookup, &format!("k{i:03}")).await);
    }
    let _ma: Vec<_> = members.iter().map(|x| auto_accept(&x.node)).collect();
    befriend_all(&members, &host).await;
    // Fire all connects concurrently.
    let mut handles = Vec::new();
    for x in &members {
        let n = x.node.clone();
        let h = host.id.clone();
        handles.push(tokio::spawn(async move { n.connect(&h).unwrap() }));
    }
    for h in handles {
        h.await.unwrap();
    }
    wait_for("all connected", 120, || {
        connected_count(&host.node) == MAX_PEERS
    })
    .await;
    // Every member sends 20 messages at once; host must get all 2000 and stay responsive.
    for x in &members {
        for k in 0..20 {
            x.node.chat(&host.id, &format!("msg {k}")).unwrap();
        }
    }
    wait_for("all chat delivered", 60, || {
        peers(&host.node)
            .iter()
            .map(|p| p["messages"].as_array().unwrap().len())
            .sum::<usize>()
            == MAX_PEERS * 20
    })
    .await;
    assert_eq!(state(&host.node)["activePeers"], MAX_PEERS);
}

/// Room hand-out to several members goes through the swarm: everyone gets an identical copy,
/// members fetch pieces from each other, and the owner's queue favours the first recipients.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn swarm_members_share_pieces() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let m: Vec<TNode> = futures_join(&lookup, &["s1", "s2", "s3", "s4", "s5", "s6"]).await;
    let _a: Vec<_> = std::iter::once(&host)
        .chain(m.iter())
        .map(|x| auto_accept(&x.node))
        .collect();
    for x in &m {
        connect(x, &host).await;
    }
    let room = host.node.create_room("Рой", 10).unwrap();
    let ids: Vec<String> = m.iter().map(|x| x.id.clone()).collect();
    host.node.invite_to_room(&room, ids.clone()).unwrap();
    wait_for("all joined", 30, || {
        ids.iter()
            .all(|id| member_status(&host.node, &room, id) == "joined")
    })
    .await;

    let src = tmp("src");
    let size = 40 * 1024 * 1024;
    let build = write_file(&src, "game.pak", size, 11);
    let tids = host
        .node
        .send_to_many(ids.clone(), vec![s(&build)], Some(room.clone()))
        .unwrap();
    let mut max_links = 0;
    wait_for("swarm done", 180, || {
        for x in &m {
            for t in state(&x.node)["transfers"].as_array().unwrap() {
                max_links = max_links.max(t["swarmLinks"].as_u64().unwrap_or(0));
            }
        }
        tids.iter().all(|id| {
            let t = transfer(&host.node, id);
            assert_ne!(t["state"], "failed", "{t}");
            t["state"] == "done"
        })
    })
    .await;
    let want = read(&build);
    let mut shared = 0;
    for x in &m {
        assert_eq!(read(&x.dl.join("game.pak")), want);
        let st = state(&x.node);
        let t = &st["transfers"].as_array().unwrap()[0];
        assert_eq!(t["state"], "done");
        shared += t["fromPeers"].as_u64().unwrap();
    }
    println!(
        "members re-shared {:.0}% of the bytes, up to {max_links} member links",
        100.0 * shared as f64 / (size * m.len()) as f64
    );
    assert!(max_links > 0, "members never linked up");
    assert!(shared > 0, "no piece came from another member");
    // No partial-download leftovers.
    for x in &m {
        assert!(!x.dl.join(".goget-partial").exists());
    }
}

/// A stranger cannot join a swarm without a ticket signed by the owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn swarm_link_needs_owner_ticket() {
    let lookup = MemoryLookup::new();
    let member = start(&lookup, "member").await;
    let evil = raw_endpoint(&lookup).await;
    let id: iroh::EndpointId = member.id.parse().unwrap();
    let conn = evil
        .connect(id, goget_lib::swarm::SWARM_ALPN)
        .await
        .unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    proto::write_frame(
        &mut send,
        &Msg::SwarmHello {
            swarm: "00".repeat(16),
            ticket: "11".repeat(64),
        },
    )
    .await
    .unwrap();
    let r: Result<Option<Msg>, _> =
        tokio::time::timeout(Duration::from_secs(10), proto::read_frame(&mut recv))
            .await
            .unwrap();
    assert!(!matches!(r, Ok(Some(Msg::SwarmWelcome { .. }))), "{r:?}");
}

/// Friend requests: declining keeps both sides apart, a crossed request is a yes, and only
/// favourites can start a 1P21P meeting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn friend_requests() {
    let lookup = MemoryLookup::new();
    let a = start(&lookup, "a").await;
    let b = start(&lookup, "b").await;
    // A stranger cannot be met directly.
    assert!(a.node.connect(&b.id).is_err());

    a.node.friend_request(&b.id).unwrap();
    wait_for("b sees the request", 20, || {
        peers(&b.node)
            .iter()
            .any(|p| p["id"] == a.id.as_str() && p["friendRequest"] == true)
    })
    .await;
    assert!(
        peers(&a.node)
            .iter()
            .any(|p| p["id"] == b.id.as_str() && p["friendPending"] == true)
    );
    b.node.respond_friend(&a.id, false);
    wait_for("a sees the refusal", 20, || {
        peers(&a.node).iter().any(|p| {
            p["id"] == b.id.as_str()
                && p["friendPending"] == false
                && p["lastError"].as_str().unwrap_or("").contains("не приняли")
        })
    })
    .await;
    assert!(!is_favorite(&a.node, &b.id) && !is_favorite(&b.node, &a.id));

    // B answers with its own request while A's one is pending: that is a yes.
    a.node.friend_request(&b.id).unwrap();
    wait_for("b sees the second request", 20, || {
        peers(&b.node)
            .iter()
            .any(|p| p["id"] == a.id.as_str() && p["friendRequest"] == true)
    })
    .await;
    b.node.friend_request(&a.id).unwrap();
    wait_for("friends", 20, || {
        is_favorite(&a.node, &b.id) && is_favorite(&b.node, &a.id)
    })
    .await;
    assert_eq!(connected_count(&a.node), 0);

    // Now a meeting is possible, and B is asked before it opens.
    a.node.connect(&b.id).unwrap();
    wait_for("b asked to meet", 20, || {
        peers(&b.node)
            .iter()
            .any(|p| p["state"] == "incoming" && p["knock"] == "meet")
    })
    .await;
    b.node.respond_connection(&a.id, true);
    wait_for("met", 20, || {
        peer_state(&a.node, &b.id) == "connected" && peer_state(&b.node, &a.id) == "connected"
    })
    .await;

    // B removes A from favourites (A is not told). A's next meeting request is refused, and A
    // mirrors it: B is no longer a favourite there either, so the UI offers a new request.
    b.node.disconnect(&a.id);
    b.node.set_favorite(&a.id, false).unwrap();
    wait_for("session gone", 20, || {
        peer_state(&a.node, &b.id) == "disconnected"
    })
    .await;
    a.node.connect(&b.id).unwrap();
    wait_for("a notices it was removed", 30, || {
        !is_favorite(&a.node, &b.id)
    })
    .await;
    assert!(peers(&a.node).iter().any(|p| {
        p["id"] == b.id.as_str()
            && p["lastError"]
                .as_str()
                .unwrap_or("")
                .contains("больше не в избранном")
    }));
    // A request from someone you still have in favourites is sent anyway (re-sync) and B, who
    // removed A, is asked again.
    a.node.friend_request(&b.id).unwrap();
    wait_for("b asked again", 20, || {
        peers(&b.node)
            .iter()
            .any(|p| p["id"] == a.id.as_str() && p["friendRequest"] == true)
    })
    .await;
    b.node.respond_friend(&a.id, true);
    wait_for("friends again", 20, || {
        is_favorite(&a.node, &b.id) && is_favorite(&b.node, &a.id)
    })
    .await;
}

// ---------------------------------------------------------------------------------------------

/// Everyone sends the host a friend request; the host auto-accepts. Requests go in batches below
/// the anti-flood limit (50 unanswered requests), which would refuse the rest.
async fn befriend_all(members: &[TNode], host: &TNode) {
    for batch in members.chunks(25) {
        for x in batch {
            x.node.friend_request(&host.id).unwrap();
        }
        wait_for("batch of favourites", 120, || {
            batch.iter().all(|x| is_favorite(&host.node, &x.id))
        })
        .await;
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn read(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

async fn futures_join(lookup: &MemoryLookup, names: &[&str]) -> Vec<TNode> {
    let mut v = Vec::new();
    for n in names {
        v.push(start(lookup, n).await);
    }
    v
}

async fn raw_endpoint(lookup: &MemoryLookup) -> iroh::Endpoint {
    use iroh::endpoint::presets;
    let ep = iroh::Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr((std::net::Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .address_lookup(lookup.clone())
        .bind()
        .await
        .unwrap();
    let mut addr = iroh::EndpointAddr::new(ep.id());
    for sock in ep.bound_sockets() {
        addr = addr.with_ip_addr(sock);
    }
    lookup.add_endpoint_info(addr);
    ep
}

/// A tester answers a room build (verdict, text, a log as attachment), changes the answer after a
/// retest, and the owner still sees all of it after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn tester_answers_build_and_history_survives_restart() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let m = start(&lookup, "tester").await;
    let _a = auto_accept(&host.node);
    let _b = auto_accept(&m.node);
    befriend(&host, &m).await;
    let room = host.node.create_room("QA", 5).unwrap();
    host.node.invite_to_room(&room, vec![m.id.clone()]).unwrap();
    wait_for("joined", 30, || {
        member_status(&host.node, &room, &m.id) == "joined"
    })
    .await;

    let src = tmp("src");
    let build = write_file(&src, "game.bin", 400_000, 4);
    let tid = host
        .node
        .send_to_many(vec![m.id.clone()], vec![s(&build)], Some(room.clone()))
        .unwrap()[0]
        .clone();
    wait_for("build delivered", 60, || {
        transfer(&host.node, &tid)["state"] == "done" && transfer(&m.node, &tid)["state"] == "done"
    })
    .await;

    // Only the recipient of a build can answer it.
    assert!(
        host.node
            .send_feedback(&tid, Verdict::Pass, "я сам", vec![])
            .is_err()
    );
    assert!(
        m.node
            .send_feedback(&tid, Verdict::Note, "  ", vec![])
            .is_err()
    );

    let log = write_file(&tmp("logs"), "crash.log", 20_000, 7);
    let delivered = m
        .node
        .send_feedback(&tid, Verdict::Fail, "падает на старте", vec![s(&log)])
        .unwrap();
    assert!(delivered);
    wait_for("owner sees the answer", 20, || {
        let f = &transfer(&host.node, &tid)["feedback"];
        f["verdict"] == "fail" && f["text"] == "падает на старте"
    })
    .await;
    wait_for("attachment arrives", 30, || {
        state(&host.node)["transfers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| {
                t["replyTo"] == tid.as_str() && t["state"] == "done" && t["room"] == room.as_str()
            })
    })
    .await;
    assert_eq!(read(&host.dl.join("crash.log")), read(&log));

    // Retest: the new answer replaces the old one.
    m.node
        .send_feedback(&tid, Verdict::Pass, "после ретеста всё ок", vec![])
        .unwrap();
    wait_for("updated answer", 20, || {
        transfer(&host.node, &tid)["feedback"]["verdict"] == "pass"
    })
    .await;

    // Restart the owner: the hand-out, its answer and the attachment are still there.
    let root = host.root.clone();
    host.node.shutdown().await;
    drop(host);
    let host = start_at(&lookup, "host", root).await;
    let t = transfer(&host.node, &tid);
    assert_eq!(t["state"], "done", "{t}");
    assert_eq!(t["room"], room.as_str());
    assert_eq!(t["feedback"]["text"], "после ретеста всё ок");
    assert!(
        state(&host.node)["transfers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["replyTo"] == tid.as_str())
    );
    // "Clear" empties the history for good.
    host.node.clear_finished();
    let root = host.root.clone();
    host.node.shutdown().await;
    drop(host);
    let host = start_at(&lookup, "host", root).await;
    assert!(transfer(&host.node, &tid).is_null());
}

/// The answer is written while the sender is offline and delivered on the next connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn answer_waits_for_sender_to_come_online() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "sender").await;
    let m = start(&lookup, "tester").await;
    let _a = auto_accept(&host.node);
    let _b = auto_accept(&m.node);
    connect(&host, &m).await;
    let file = write_file(&tmp("src"), "tool.bin", 100_000, 5);
    let tid = host.node.send_paths(&m.id, vec![s(&file)]).unwrap();
    wait_for("delivered", 30, || {
        transfer(&host.node, &tid)["state"] == "done" && transfer(&m.node, &tid)["state"] == "done"
    })
    .await;
    host.node.disconnect(&m.id);
    wait_for("apart", 20, || {
        peer_state(&host.node, &m.id) == "disconnected"
            && peer_state(&m.node, &host.id) == "disconnected"
    })
    .await;

    // Attachments need the sender online; the failed attempt must not touch the answer.
    assert!(
        m.node
            .send_feedback(&tid, Verdict::Fail, "x", vec![s(&file)])
            .is_err()
    );
    assert!(transfer(&m.node, &tid)["feedback"].is_null());
    let delivered = m
        .node
        .send_feedback(&tid, Verdict::Note, "иконка размыта", vec![])
        .unwrap();
    assert!(!delivered);
    assert_eq!(transfer(&m.node, &tid)["feedback"]["delivered"], false);

    m.node.connect(&host.id).unwrap();
    wait_for("answer delivered", 30, || {
        transfer(&host.node, &tid)["feedback"]["text"] == "иконка размыта"
            && transfer(&m.node, &tid)["feedback"]["delivered"] == true
    })
    .await;
}

/// A build handed out to a member who is offline waits (also across an owner restart) and
/// leaves on its own once the member is back: the member's app redials the room owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn offline_member_gets_build_when_back() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "owner").await;
    let m = start(&lookup, "tester").await;
    let _a = auto_accept(&host.node);
    let _b = auto_accept(&m.node);
    befriend(&host, &m).await;
    let room = host.node.create_room("QA", 5).unwrap();
    host.node.invite_to_room(&room, vec![m.id.clone()]).unwrap();
    wait_for("joined", 30, || {
        member_status(&host.node, &room, &m.id) == "joined"
    })
    .await;

    // The tester goes offline.
    let m_root = m.root.clone();
    m.node.shutdown().await;
    drop(m);
    drop(_b);
    wait_for("tester gone", 30, || {
        peer_state(&host.node, &state_peer_id(&host.node, "tester")) == "disconnected"
    })
    .await;
    let m_id = state_peer_id(&host.node, "tester");

    let file = write_file(&tmp("src"), "game-1.5.zip", 300_000, 11);
    let info = BuildInfo {
        version: "1.5.0".into(),
        notes: "Проверить сохранения".into(),
    };
    let tid = host
        .node
        .hand_out(vec![m_id.clone()], vec![s(&file)], room.clone(), Some(info))
        .unwrap()[0]
        .clone();
    assert_eq!(transfer(&host.node, &tid)["state"], "waiting");

    // The owner restarts too: the waiting hand-out survives.
    let h_root = host.root.clone();
    host.node.shutdown().await;
    drop(host);
    drop(_a);
    let host = start_at(&lookup, "owner", h_root).await;
    let _a = auto_accept(&host.node);
    assert_eq!(transfer(&host.node, &tid)["state"], "waiting");

    // The tester comes back; nobody presses "connect".
    let m = start_at(&lookup, "tester", m_root).await;
    let _b = auto_accept(&m.node);
    wait_for("build delivered after reconnect", 90, || {
        transfer(&host.node, &tid)["state"] == "done" && transfer(&m.node, &tid)["state"] == "done"
    })
    .await;
    let got = transfer(&m.node, &tid);
    assert_eq!(got["build"]["version"], "1.5.0", "{got}");
    assert_eq!(got["build"]["notes"], "Проверить сохранения");
    assert_eq!(got["room"], room.as_str());
    assert_eq!(read(&m.dl.join("game-1.5.zip")), read(&file));
}

/// A peer that speaks another protocol version gets a machine-readable "outdated" reject.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_protocol_version_is_rejected_as_outdated() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "host").await;
    let _a = auto_accept(&host.node);
    let host_id: iroh::EndpointId = host.id.parse().unwrap();
    let ep = raw_endpoint(&lookup).await;
    let conn = ep.connect(host_id, ALPN).await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    proto::write_frame(
        &mut send,
        &Msg::Hello {
            version: PROTOCOL_VERSION + 1,
            name: "future".into(),
            invite: None,
            intent: None,
            app: Some("9.9.9".into()),
        },
    )
    .await
    .unwrap();
    let reply: Option<Msg> =
        tokio::time::timeout(Duration::from_secs(10), proto::read_frame(&mut recv))
            .await
            .unwrap()
            .unwrap();
    match reply {
        Some(Msg::Reject { code, .. }) => assert_eq!(code.as_deref(), Some("outdated")),
        other => panic!("expected an outdated reject, got {other:?}"),
    }
}

fn state_peer_id(n: &Node, name: &str) -> String {
    peers(n)
        .iter()
        .find(|p| p["name"] == name)
        .and_then(|p| p["id"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// With "newcomers get the latest build" on, whoever joins later receives the newest hand-out
/// (with its notes) without the owner doing anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn newcomer_gets_latest_build() {
    let lookup = MemoryLookup::new();
    let host = start(&lookup, "owner").await;
    let early = start(&lookup, "early").await;
    let late = start(&lookup, "late").await;
    let _a = [
        auto_accept(&host.node),
        auto_accept(&early.node),
        auto_accept(&late.node),
    ];
    befriend(&host, &early).await;
    befriend(&host, &late).await;
    let room = host.node.create_room("QA", 5).unwrap();
    host.node.set_room_give_latest(&room, true).unwrap();
    host.node
        .invite_to_room(&room, vec![early.id.clone()])
        .unwrap();
    wait_for("early joined", 30, || {
        member_status(&host.node, &room, &early.id) == "joined"
    })
    .await;

    let src = tmp("src");
    let old = write_file(&src, "app-1.0.zip", 50_000, 1);
    let new = write_file(&src, "app-1.1.zip", 80_000, 2);
    host.node
        .hand_out(vec![early.id.clone()], vec![s(&old)], room.clone(), None)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let info = BuildInfo {
        version: "1.1".into(),
        notes: "новый экран входа".into(),
    };
    host.node
        .hand_out(
            vec![early.id.clone()],
            vec![s(&new)],
            room.clone(),
            Some(info),
        )
        .unwrap();

    host.node
        .invite_to_room(&room, vec![late.id.clone()])
        .unwrap();
    wait_for("late member gets 1.1", 60, || {
        state(&late.node)["transfers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| {
                t["name"] == "app-1.1.zip" && t["state"] == "done" && t["build"]["version"] == "1.1"
            })
    })
    .await;
    assert_eq!(read(&late.dl.join("app-1.1.zip")), read(&new));
    // Only the newest build, not the whole history.
    assert!(
        !state(&late.node)["transfers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "app-1.0.zip")
    );
}
