//! Filesystem side of transfers: building manifests, validating peer-supplied paths,
//! staging partial downloads and publishing the finished result safely.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::proto::{ManifestFile, is_bidi_control};

pub const MAX_FILES: usize = 200_000;
const MAX_COMPONENT_LEN: usize = 200;
const MAX_PATH_LEN: usize = 1024;

/// Collect every regular file under the given paths. Returns `(relative_path, absolute_path)`.
/// Symlinks are skipped deliberately so a transfer never leaks files outside the chosen tree.
pub fn collect(paths: &[PathBuf]) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let mut top_names = HashSet::new();
    for p in paths {
        let meta =
            fs::symlink_metadata(p).with_context(|| format!("нет доступа к {}", p.display()))?;
        let top = p
            .file_name()
            .and_then(|n| n.to_str())
            .context("путь без имени файла")?
            .to_string();
        if !top_names.insert(top.to_lowercase()) {
            bail!("два элемента с одинаковым именем «{top}»");
        }
        if meta.is_file() {
            out.push((top, p.clone()));
        } else if meta.is_dir() {
            for entry in walkdir::WalkDir::new(p)
                .follow_links(false)
                .sort_by_file_name()
            {
                let entry = entry?;
                if !entry.file_type().is_file() {
                    continue;
                }
                let rel = entry.path().strip_prefix(p)?;
                let mut s = top.clone();
                for c in rel.components() {
                    s.push('/');
                    s.push_str(c.as_os_str().to_str().context("имя файла не в UTF-8")?);
                }
                out.push((s, entry.into_path()));
                if out.len() > MAX_FILES {
                    bail!("слишком много файлов (больше {MAX_FILES})");
                }
            }
        }
    }
    if out.is_empty() {
        bail!("нечего отправлять: нет файлов");
    }
    Ok(out)
}

pub fn hash_file(path: &Path, mut on_progress: impl FnMut(u64)) -> Result<(u64, String)> {
    let mut f = fs::File::open(path)?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
        on_progress(n as u64);
    }
    Ok((total, h.finalize().to_hex().to_string()))
}

const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Validate one path component received from a peer. We are strict on all platforms so that a
/// manifest accepted on Linux is also safe on Windows and vice versa.
fn check_component(c: &str) -> Result<()> {
    if c.is_empty() || c == "." || c == ".." {
        bail!("недопустимый элемент пути «{c}»");
    }
    if c.len() > MAX_COMPONENT_LEN {
        bail!("слишком длинное имя файла");
    }
    if c.chars().any(|ch| {
        ch.is_control()
            || is_bidi_control(ch)
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        bail!("недопустимые символы в имени «{c}»");
    }
    if c.ends_with('.') || c.ends_with(' ') {
        bail!("имя не может заканчиваться точкой или пробелом: «{c}»");
    }
    let stem = c.split('.').next().unwrap_or("").to_ascii_lowercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        bail!("зарезервированное имя «{c}»");
    }
    Ok(())
}

/// Turn a peer-supplied `a/b/c` path into a safe relative [`PathBuf`] or fail.
pub fn safe_relative(path: &str) -> Result<PathBuf> {
    if path.len() > MAX_PATH_LEN {
        bail!("слишком длинный путь");
    }
    let mut out = PathBuf::new();
    for c in path.split('/') {
        check_component(c)?;
        out.push(c);
    }
    // Defence in depth: the result must consist only of normal components.
    if !out.components().all(|c| matches!(c, Component::Normal(_))) {
        bail!("недопустимый путь");
    }
    Ok(out)
}

/// Validate the file list of an incoming manifest: safe paths, no duplicates (case-insensitive,
/// as on Windows), no file that is also used as a directory, sizes adding up.
pub fn validate_manifest_files(files: &[ManifestFile], total: u64) -> Result<Vec<PathBuf>> {
    if files.is_empty() || files.len() > MAX_FILES {
        bail!("неверное число файлов");
    }
    let mut seen = HashSet::new();
    let mut dirs = HashSet::new();
    let mut sum = 0u64;
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        let p = safe_relative(&f.path)?;
        let lower = f.path.to_lowercase();
        if !seen.insert(lower.clone()) {
            bail!("файл встречается дважды: {}", f.path);
        }
        let mut acc = String::new();
        let parts: Vec<&str> = lower.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            dirs.insert(acc.clone());
        }
        if f.hash.len() != 64 || !f.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("неверный хеш");
        }
        sum = sum.checked_add(f.size).context("переполнение размера")?;
        out.push(p);
    }
    if seen.iter().any(|f| dirs.contains(f)) {
        bail!("имя используется и как файл, и как папка");
    }
    if sum != total {
        bail!("размеры файлов не сходятся с итогом");
    }
    Ok(out)
}

/// Pick `name`, or `name (1)`, `name (2)`… so we never overwrite anything in `dir`.
pub fn unique_target(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 1.. {
        let p = dir.join(format!("{stem} ({n}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    unreachable!()
}

/// Move the verified staging tree into the download folder. Returns the path to show the user.
pub fn publish(
    staging: &Path,
    download_dir: &Path,
    files: &[ManifestFile],
    container_name: &str,
) -> Result<PathBuf> {
    publish_with_paths(staging, download_dir, files, container_name).map(|(shown, _)| shown)
}

/// [`publish`], also returning where every manifest file ended up (swarm members keep seeding
/// from there).
pub fn publish_with_paths(
    staging: &Path,
    download_dir: &Path,
    files: &[ManifestFile],
    container_name: &str,
) -> Result<(PathBuf, Vec<PathBuf>)> {
    let mut tops: Vec<String> = Vec::new();
    for f in files {
        let t = f.path.split('/').next().unwrap().to_string();
        if !tops.contains(&t) {
            tops.push(t);
        }
    }
    fs::create_dir_all(download_dir)?;
    let (dest_root, shown) = if tops.len() == 1 {
        (download_dir.to_path_buf(), None)
    } else {
        let c = unique_target(download_dir, container_name);
        fs::create_dir_all(&c)?;
        (c.clone(), Some(c))
    };
    let mut first = None;
    let mut moved = std::collections::HashMap::new();
    for t in &tops {
        let target = unique_target(&dest_root, t);
        fs::rename(staging.join(t), &target)
            .with_context(|| format!("не удалось переместить {t}"))?;
        mark_tree_from_internet(&target);
        moved.insert(t.clone(), target.clone());
        first.get_or_insert(target);
    }
    let finals = files
        .iter()
        .map(|f| {
            let (top, rest) = f.path.split_once('/').unwrap_or((&f.path, ""));
            let base = moved[top].clone();
            if rest.is_empty() {
                base
            } else {
                rest.split('/').fold(base, |p, c| p.join(c))
            }
        })
        .collect();
    let _ = fs::remove_dir_all(staging);
    // Remove the `.goget-partial` parent too if nothing else is pending (fails harmlessly otherwise).
    if let Some(parent) = staging.parent() {
        let _ = fs::remove_dir(parent);
    }
    Ok((shown.or(first).unwrap(), finals))
}

fn mark_tree_from_internet(path: &Path) {
    if path.is_file() {
        mark_from_internet(path);
    } else {
        for e in walkdir::WalkDir::new(path).into_iter().flatten() {
            if e.file_type().is_file() {
                mark_from_internet(e.path());
            }
        }
    }
}

/// Windows "Mark of the Web": SmartScreen and Office treat the file as downloaded from the internet,
/// so an executable from a peer is never run silently.
#[cfg(windows)]
pub fn mark_from_internet(path: &Path) {
    let mut ads = path.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let _ = fs::write(
        PathBuf::from(ads),
        "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=goget://peer\r\n",
    );
}

/// On Linux there is no equivalent; we strip the executable bit instead so nothing runs by accident.
#[cfg(not(windows))]
pub fn mark_from_internet(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(m) = fs::metadata(path) {
        let mut p = m.permissions();
        p.set_mode(p.mode() & !0o111);
        let _ = fs::set_permissions(path, p);
    }
}

/// Free bytes on the volume holding `dir` (None if the OS does not tell).
#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path; the out pointers are valid or null.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(unix)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `st` a valid out buffer.
    let r = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
    (r == 0).then(|| st.f_bavail as u64 * st.f_frsize as u64)
}

#[cfg(not(any(windows, unix)))]
pub fn free_space(_dir: &Path) -> Option<u64> {
    None
}

/// Fails with a clear message when `need` more bytes do not fit into `dir` (plus a safety margin).
pub fn ensure_space(dir: &Path, need: u64) -> Result<()> {
    const MARGIN: u64 = 64 * 1024 * 1024;
    let _ = std::fs::create_dir_all(dir);
    if let Some(free) = free_space(dir)
        && free < need.saturating_add(MARGIN)
    {
        let gb = |b: u64| b as f64 / (1024.0 * 1024.0 * 1024.0);
        bail!(
            "не хватает места на диске: нужно {:.2} ГБ, свободно {:.2} ГБ",
            gb(need),
            gb(free)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mf(path: &str, size: u64) -> ManifestFile {
        ManifestFile {
            path: path.into(),
            size,
            hash: "a".repeat(64),
        }
    }

    #[test]
    fn rejects_traversal_and_tricks() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "C:/Windows/x",
            "a\\b",
            "a//b",
            "",
            ".",
            "a/./b",
            "con.txt",
            "NUL",
            "x.",
            "x ",
            "a:stream",
            "evil\u{202e}txt.exe",
            "a\u{0}b",
        ] {
            assert!(safe_relative(bad).is_err(), "should reject {bad:?}");
        }
        assert!(safe_relative("build/bin/app.exe").is_ok());
        assert!(safe_relative("Сборка 1.2/readme.md").is_ok());
    }

    #[test]
    fn manifest_validation() {
        assert!(validate_manifest_files(&[mf("a/b", 1), mf("a/c", 2)], 3).is_ok());
        assert!(
            validate_manifest_files(&[mf("a/b", 1), mf("A/B", 1)], 2).is_err(),
            "case dup"
        );
        assert!(
            validate_manifest_files(&[mf("a", 1), mf("a/b", 1)], 2).is_err(),
            "file vs dir"
        );
        assert!(
            validate_manifest_files(&[mf("a", 1)], 5).is_err(),
            "bad total"
        );
        assert!(
            validate_manifest_files(&[mf("a", u64::MAX), mf("b", 2)], 1).is_err(),
            "overflow"
        );
    }

    #[test]
    fn unique_names() {
        let d = std::env::temp_dir().join(format!("goget-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.zip"), b"x").unwrap();
        assert_eq!(unique_target(&d, "a.zip"), d.join("a (1).zip"));
        assert_eq!(unique_target(&d, "b"), d.join("b"));
        fs::remove_dir_all(&d).unwrap();
    }
}
