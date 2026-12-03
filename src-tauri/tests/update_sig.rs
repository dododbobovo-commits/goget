//! The Android updater checks the same minisign signature the desktop updater does.
//! Fixtures: a throwaway key pair (private half deleted) and a file signed with
//! `tauri signer sign`.

use goget_lib::update::verify;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/update/");

fn read(name: &str) -> Vec<u8> {
    std::fs::read(format!("{DIR}{name}")).unwrap()
}

#[test]
fn accepts_a_real_signature_and_rejects_tampering() {
    let key = String::from_utf8(read("test.key.pub")).unwrap();
    let sig = String::from_utf8(read("payload.bin.sig")).unwrap();
    let data = read("payload.bin");
    verify(&key, &sig, &data).expect("genuine file must verify");

    let mut bad = data.clone();
    bad[0] ^= 1;
    assert!(verify(&key, &sig, &bad).is_err(), "tampered file must be refused");

    let app_key = {
        let conf: serde_json::Value =
            serde_json::from_slice(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json")).unwrap()).unwrap();
        conf["plugins"]["updater"]["pubkey"].as_str().unwrap().to_string()
    };
    assert!(verify(&app_key, &sig, &data).is_err(), "a file signed by another key must be refused");
}
