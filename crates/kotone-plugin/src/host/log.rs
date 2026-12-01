//! 每个插件自己的日志：`<KOTONE_HOME>/plugins/<id>/logs/plugin.log`（ADR 065“日志、诊断”）。
//!
//! - 收两样：插件进程的 stderr（独立进程才有）和它发的 MCP 日志（`notifications/message`，默认只记 warning 以上）；
//!   宿主自己记的启动、崩溃也写在这里。
//! - 按大小轮转：写满 [`super::Limits::log_max_bytes`] 就把 `plugin.log` 改名成 `plugin.log.1`（旧的那份删掉），
//!   重新开一份。
//! - MCP 日志里的 JSON 先按清单 `redact` 脱敏；凭据宿主从来不写进来。

//! - 写盘不在调用方的线程上做：每行交给进程里唯一的一个写日志线程（有界的 channel，满了丢这一行、记个数），
//!   tokio 的工作线程不碰磁盘。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};

/// 一个插件的日志文件。
pub struct PluginLog {
    path: PathBuf,
    max_bytes: u64,
    /// stderr 一块一块来，没收完的半行先攒着。
    pending: Mutex<Vec<u8>>,
    /// 这次起插件时填进去的 Key（第三方 `mcp.json` 里的 `${input:名字}`）：写进日志前换成 `***`（[`scrub_secrets`]）。
    secrets: Mutex<Vec<String>>,
}

/// 一段话里出现的 Key 换成 `***`（太短的不换：会把正常的字换掉，也不像 Key）。地址、命令行、报错里都可能带着它。
pub fn scrub_secrets(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets.iter().filter(|s| s.trim().chars().count() >= 4) {
        out = out.replace(secret.as_str(), "***");
        let trimmed = secret.trim();
        if trimmed != secret {
            out = out.replace(trimmed, "***");
        }
    }
    out
}

/// 日志文件名。
pub const FILE: &str = "plugin.log";

/// 写日志线程的队列最多攒几行（满了丢新来的）。
const QUEUE: usize = 4096;

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

enum Job {
    Line {
        path: PathBuf,
        max_bytes: u64,
        line: String,
    },
    /// 前面排着的都写完了告诉我（测试、诊断导出前用）。
    Flush(mpsc::Sender<()>),
}

/// 队列满了丢掉的行数。
static DROPPED: AtomicU64 = AtomicU64::new(0);

fn writer() -> &'static SyncSender<Job> {
    static WRITER: OnceLock<SyncSender<Job>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Job>(QUEUE);
        let _ = std::thread::Builder::new()
            .name("kotone-plugin-logs".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Line {
                            path,
                            max_bytes,
                            line,
                        } => append(&path, max_bytes, &line),
                        Job::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });
        tx
    })
}

/// 写一行（写日志线程里）：写满了先轮转。
fn append(path: &Path, max_bytes: u64, line: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let size = std::fs::metadata(path).map_or(0, |m| m.len());
    if size > 0 && size + line.len() as u64 > max_bytes {
        let old = path.with_extension("log.1");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(path, &old);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

/// 一行日志开头的毫秒时间戳（`[1733030000123] …`）。
pub fn line_unix_ms(line: &str) -> Option<u64> {
    line.strip_prefix('[')?.split(']').next()?.parse().ok()
}

impl PluginLog {
    pub fn new(dir: &Path, max_bytes: u64) -> Self {
        Self {
            path: dir.join(FILE),
            max_bytes: max_bytes.max(1024),
            pending: Mutex::new(Vec::new()),
            secrets: Mutex::new(Vec::new()),
        }
    }

    /// 换上这次起插件时填进去的 Key（之后写的每一行都先把它们换成 `***`）。
    pub fn set_secrets(&self, secrets: Vec<String>) {
        *self.secrets.lock().unwrap_or_else(|p| p.into_inner()) = secrets;
    }

    /// 一段话里去掉这个插件的 Key（[`scrub_secrets`]）。
    pub fn scrub(&self, text: &str) -> String {
        scrub_secrets(
            text,
            &self.secrets.lock().unwrap_or_else(|p| p.into_inner()),
        )
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 写一行：`[毫秒时间戳] <来源>: <内容>`（内容里的换行换成空格）。交给写日志线程，不等它写完。
    pub fn line(&self, source: &str, text: &str) {
        let text = self.scrub(text).replace(['\r', '\n'], " ");
        let line = format!("[{}] {source}: {}\n", now_ms(), text.trim_end());
        let job = Job::Line {
            path: self.path.clone(),
            max_bytes: self.max_bytes,
            line,
        };
        if let Err(TrySendError::Full(_)) = writer().try_send(job) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 等前面排着的都写完（最多 2 秒）。
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if writer().send(Job::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }

    /// 队列满了丢掉的行数（所有插件一起算）。
    pub fn dropped() -> u64 {
        DROPPED.load(Ordering::Relaxed)
    }

    /// stderr 的一块：凑够整行才写。
    pub fn stderr(&self, bytes: &[u8]) {
        let lines: Vec<String> = {
            let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            pending.extend_from_slice(bytes);
            let mut out = Vec::new();
            while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                out.push(String::from_utf8_lossy(&line).trim_end().to_string());
            }
            // 一直不换行的输出也别无限攒
            if pending.len() > 8 * 1024 {
                out.push(String::from_utf8_lossy(&pending).to_string());
                pending.clear();
            }
            out
        };
        for line in lines.iter().filter(|l| !l.trim().is_empty()) {
            self.line("stderr", line);
        }
    }

    /// 最后 `max_lines` 行（诊断用；只读现在这一份）。
    pub fn tail(&self, max_lines: usize) -> Vec<String> {
        self.flush();
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(max_lines);
        lines[start..].iter().map(|l| l.to_string()).collect()
    }
}

/// 一行日志里的 `"<键>": <值>` / `<键>=<值>`，键是清单 `redact` 里的（不分大小写），值换成 `***`（诊断包用；stderr 不是
/// JSON，只能按字面找）。
pub fn redact_line(line: &str, keys: &[String]) -> String {
    let mut out = line.to_string();
    for key in keys.iter().filter(|k| !k.is_empty()) {
        out = redact_key(&out, key);
    }
    out
}

fn redact_key(line: &str, key: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let needle = key.to_ascii_lowercase();
    let mut out = String::with_capacity(line.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(found) = lower[from..].find(&needle) {
        let start = from + found;
        let mut i = start + needle.len();
        from = i;
        let bytes = line.as_bytes();
        // 键后面可能是引号
        if bytes.get(i) == Some(&b'"') {
            i += 1;
        }
        while bytes.get(i) == Some(&b' ') {
            i += 1;
        }
        if !matches!(bytes.get(i), Some(b':') | Some(b'=')) {
            continue;
        }
        i += 1;
        while bytes.get(i) == Some(&b' ') {
            i += 1;
        }
        let value_start = i;
        let value_end = if bytes.get(i) == Some(&b'"') {
            // 引号里的字符串（跳过转义）
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b'"' {
                if bytes[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            (j + 1).min(bytes.len())
        } else {
            let mut j = i;
            while j < bytes.len() && !matches!(bytes[j], b' ' | b',' | b'}' | b']' | b'&' | b';') {
                j += 1;
            }
            j
        };
        if value_end <= value_start {
            continue;
        }
        out.push_str(&line[copied..value_start]);
        out.push_str(if bytes.get(value_start) == Some(&b'"') {
            "\"***\""
        } else {
            "***"
        });
        copied = value_end;
        from = value_end;
    }
    out.push_str(&line[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_rotate_by_size() {
        let dir = tempfile::tempdir().unwrap();
        let log = PluginLog::new(dir.path(), 1024);
        for i in 0..100 {
            log.line("stderr", &format!("第 {i} 行，凑点长度凑点长度"));
        }
        log.flush();
        let size = std::fs::metadata(log.path()).unwrap().len();
        assert!(size <= 1024, "{size}");
        assert!(dir.path().join("plugin.log.1").is_file());
        assert!(log.tail(1)[0].contains("第 99 行"));
    }

    #[test]
    fn stderr_is_written_line_by_line() {
        let dir = tempfile::tempdir().unwrap();
        let log = PluginLog::new(dir.path(), 64 * 1024);
        log.stderr(b"half");
        log.stderr(b" line\nnext\n\n");
        let tail = log.tail(10);
        assert_eq!(tail.len(), 2);
        assert!(tail[0].ends_with("stderr: half line"));
        assert!(tail[1].ends_with("stderr: next"));
    }

    #[test]
    fn redact_line_hides_declared_keys() {
        let keys = vec!["token".to_string(), "save_key".to_string()];
        assert_eq!(
            redact_line(
                r#"got {"Token": "abc\"d", "ok": 1} save_key=xyz&a=1"#,
                &keys
            ),
            r#"got {"Token": "***", "ok": 1} save_key=***&a=1"#
        );
        assert_eq!(redact_line("tokens are fine", &keys), "tokens are fine");
    }
}
