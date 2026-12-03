//! Property tests for everything that parses peer-controlled input or persists state.
//!     cargo test --test props
//! The wire format is also fuzzed with cargo-fuzz (src-tauri/fuzz, nightly CI).

use std::path::Component;

use goget_lib::diag::redact;
use goget_lib::files::{safe_relative, validate_manifest_files};
use goget_lib::proto::{
    self, BuildInfo, MAX_NOTES_LEN, MAX_VERSION_LEN, ManifestFile, Msg, Verdict, is_bidi_control,
    sanitize_text,
};
use goget_lib::store::Vault;
use proptest::prelude::*;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Display strings from peers: no control or bidi-override characters, bounded, stable.
    #[test]
    fn sanitize_is_safe_and_idempotent(s in any::<String>(), max in 0usize..200) {
        let out = sanitize_text(&s, max);
        prop_assert!(out.chars().count() <= max);
        prop_assert!(out.chars().all(|c| (!c.is_control() || c == '\n') && !is_bidi_control(c)));
        prop_assert_eq!(sanitize_text(&out, max), out.clone());
    }

    /// Whatever a manifest says, an accepted path stays inside the download folder.
    #[test]
    fn accepted_paths_never_escape(path in "[a-zA-Z0-9._/\\\\:~ \\-]{0,40}") {
        if let Ok(p) = safe_relative(&path) {
            prop_assert!(p.is_relative());
            prop_assert!(p.components().all(|c| matches!(c, Component::Normal(_))), "{:?}", p);
            prop_assert!(!p.to_string_lossy().contains(':'));
        }
    }

    #[test]
    fn traversal_is_always_rejected(prefix in "[a-z]{0,5}", suffix in "[a-z]{1,5}") {
        for bad in [format!("{prefix}/../{suffix}"), format!("../{suffix}"), format!("/{suffix}"), format!("C:/{suffix}")] {
            prop_assert!(safe_relative(&bad).is_err(), "{}", bad);
        }
    }

    /// Manifest sizes must add up exactly; a lie in the total is rejected.
    #[test]
    fn manifest_total_must_match(sizes in proptest::collection::vec(0u64..1_000_000, 1..20), lie in 1u64..1000) {
        let files: Vec<ManifestFile> = sizes.iter().enumerate().map(|(i, s)| ManifestFile {
            path: format!("build/f{i}.bin"), size: *s, hash: "00".repeat(32),
        }).collect();
        let total: u64 = sizes.iter().sum();
        prop_assert!(validate_manifest_files(&files, total).is_ok());
        prop_assert!(validate_manifest_files(&files, total + lie).is_err());
    }

    /// Any frame we write is read back identically.
    #[test]
    fn feedback_frame_roundtrip(text in any::<String>(), v in 0u8..3) {
        let verdict = [Verdict::Pass, Verdict::Fail, Verdict::Note][v as usize];
        let msg = Msg::Feedback { id: "t".into(), verdict, text: text.clone() };
        let back: Msg = rt().block_on(async {
            let mut buf = Vec::new();
            proto::write_frame(&mut buf, &msg).await.unwrap();
            let mut r = buf.as_slice();
            proto::read_frame(&mut r).await.unwrap().unwrap()
        });
        match back {
            Msg::Feedback { text: t, verdict: w, .. } => { prop_assert_eq!(t, text); prop_assert_eq!(w, verdict); }
            other => prop_assert!(false, "{:?}", other),
        }
    }

    /// Garbage on the wire is an error (or end of stream), never a panic or a hang.
    #[test]
    fn garbage_frames_do_not_panic(data in proptest::collection::vec(any::<u8>(), 0..512)) {
        rt().block_on(async {
            let mut r = data.as_slice();
            for _ in 0..64 {
                match proto::read_frame::<_, Msg>(&mut r).await {
                    Ok(Some(_)) => continue,
                    _ => break,
                }
            }
        });
    }

    #[test]
    fn build_info_is_bounded(version in any::<String>(), notes in any::<String>()) {
        if let Some(b) = (BuildInfo { version, notes }).clean() {
            prop_assert!(b.version.chars().count() <= MAX_VERSION_LEN);
            prop_assert!(b.notes.chars().count() <= MAX_NOTES_LEN);
            prop_assert!(!b.version.is_empty() || !b.notes.is_empty());
        }
    }

    /// Diagnostics never contain a full 64-hex id.
    #[test]
    fn redact_removes_full_ids(pre in "[ -~]{0,20}", id in "[0-9a-f]{64,80}", post in "[ -~]{0,20}") {
        let out = redact(&format!("{pre}{id}{post}"));
        prop_assert!(!out.contains(&id[..64]));
    }

    /// Encrypted storage round-trips any JSON-able value and never stores it in the clear.
    #[test]
    fn vault_roundtrip(names in proptest::collection::vec("[a-zA-Zа-я]{6,12}", 1..5)) {
        let dir = std::env::temp_dir().join(format!("goget-prop-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("contacts.json");
        let v = Vault::for_identity(&iroh::SecretKey::generate());
        v.save(&p, &names).unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        for n in &names { prop_assert!(!raw.contains(n.as_str())); }
        let back: Vec<String> = v.load(&p).unwrap();
        prop_assert_eq!(back, names);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
