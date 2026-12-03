//! Diagnostics: a small rotating log file next to the app data, and the "save diagnostics"
//! report (no keys, no file contents, peer ids shortened).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_LOG: u64 = 2 * 1024 * 1024;

struct LogFile {
    path: PathBuf,
    file: File,
    size: u64,
}

static LOG: Mutex<Option<LogFile>> = Mutex::new(None);

/// Start writing the log to `<data>/logs/goget.log` (one rotated copy, 2 MB each).
pub fn init(data_dir: &Path) {
    let dir = data_dir.join("logs");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("goget.log");
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(LogFile { path, file, size });
    }
}

fn rotated(p: &Path) -> PathBuf {
    p.with_file_name("goget.1.log")
}

/// `tracing` writer: stderr always, plus the log file once [`init`] ran.
pub struct Writer;

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        let mut g = LOG.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = g.as_mut() {
            if l.size + buf.len() as u64 > MAX_LOG {
                let _ = std::fs::rename(&l.path, rotated(&l.path));
                if let Ok(f) = File::create(&l.path) {
                    l.file = f;
                    l.size = 0;
                }
            }
            if l.file.write_all(buf).is_ok() {
                l.size += buf.len() as u64;
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Writer {
    type Writer = Writer;
    fn make_writer(&'a self) -> Writer {
        Writer
    }
}

/// The last `n` log lines (older file first), with peer ids shortened.
pub fn tail(n: usize) -> Vec<String> {
    let path = match LOG.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(l) => l.path.clone(),
        None => return Vec::new(),
    };
    let mut lines: Vec<String> = Vec::new();
    for p in [rotated(&path), path] {
        if let Ok(s) = std::fs::read_to_string(&p) {
            lines.extend(s.lines().map(redact));
        }
    }
    let skip = lines.len().saturating_sub(n);
    lines.split_off(skip)
}

/// Shorten 64-hex ids (peer keys) to their first 8 characters, keep everything else.
pub fn redact(line: &str) -> String {
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < b.len() {
        let run = b[i..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
        if run >= 64 {
            out.push_str(&line[i..i + 8]);
            out.push('…');
            i += run;
        } else if run > 0 {
            out.push_str(&line[i..i + run]);
            i += run;
        } else {
            let ch = line[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn redacts_ids() {
        let id = "ab".repeat(32);
        assert_eq!(
            super::redact(&format!("peer {id} gone")),
            "peer abababab… gone"
        );
        assert_eq!(super::redact("короткий ff00 текст"), "короткий ff00 текст");
    }
}
