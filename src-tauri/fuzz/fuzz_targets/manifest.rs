//! A peer-supplied file list must never yield a path that leaves the download folder.
#![no_main]
use goget_lib::files::validate_manifest_files;
use goget_lib::proto::ManifestFile;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(files) = serde_json::from_slice::<Vec<ManifestFile>>(data) else { return };
    let total = files.iter().fold(0u64, |a, f| a.saturating_add(f.size));
    if let Ok(paths) = validate_manifest_files(&files, total) {
        for p in paths {
            assert!(p.is_relative(), "{p:?}");
            for c in p.components() {
                assert!(matches!(c, std::path::Component::Normal(_)), "{p:?}");
            }
        }
    }
});
