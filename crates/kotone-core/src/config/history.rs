//! 配置的变更历史（ADR 073“历史记录与只存非默认”）：`<KOTONE_HOME>/config-history.jsonl`，一行一个键的一次改动。
//!
//! - 同一次修改（第 2 期的一次 `config.set`、一次 `config.revert`）的几行共用一个 `change_id`，带 [`Caller`]（谁改的）、
//!   `key`、`before`、`after`、`reason`、时间；
//! - 按条数轮转：只留最近 [`KEEP`] 条（行），按整次修改（`change_id`）删，不删半批（最新的一次本身超过条数也整批留着）；
//! - `secret` 字段只记“已修改”（`secret: true`，没有 `before` / `after`），不记值。是不是 `secret` 由 [`History::record`]
//!   自己查配置目录（[`super::registry`]），不信调用方给的：调用方标了的照样算，目录里是 `secret` 的也算。插件的设置、自动化的
//!   参数（ADR 073 第 3 期）照目录判：记的时候交进来的是现拼的整份目录（[`History::with_registry`]），查得到就照它的种类；
//!   查不到的 `plugin.*` / `automation.*` 键（插件卸载了、自动化没了，拿不准是什么）还是当它是，不记值。
//!
//! 谁来写：`config.set` / `config.revert`（[`super::ops`]，第 2 期起）。

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use std::sync::Arc;

use super::registry::{Namespace, Registry};
use crate::catalog::Caller;

/// 文件名（在 `KOTONE_HOME` 下）。
pub const FILE: &str = "config-history.jsonl";
/// 最多留几条。
pub const KEEP: usize = 500;
/// `secret` 字段的一行给人看的写法。
pub const SECRET_CHANGED: &str = "已修改";

/// 一个键的一次改动（文件里的一行）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// 同一次修改的几行共用。
    pub change_id: String,
    pub caller: Caller,
    /// 配置目录的完整键（`kotone.output.speech.merge_window_ms`）。
    pub key: String,
    /// 改之前（之前是默认 / 没有就是 None）。`secret` 不记。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    /// 改之后（恢复成默认 / 删掉就是 None）。`secret` 不记。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
    /// 是 `secret` 字段：只记“已修改”。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    pub reason: String,
    /// Unix 毫秒。
    pub at_ms: u64,
}

impl Change {
    /// 一行：`secret` 的值在这里就扔掉（不进文件、不进内存里的记录）。
    pub fn new(
        caller: Caller,
        key: impl Into<String>,
        before: Option<Value>,
        after: Option<Value>,
        secret: bool,
        reason: impl Into<String>,
    ) -> Self {
        let (before, after) = if secret {
            (None, None)
        } else {
            (before, after)
        };
        Self {
            change_id: String::new(),
            caller,
            key: key.into(),
            before,
            after,
            secret,
            reason: reason.into(),
            at_ms: 0,
        }
    }

    /// 给人看的“之前 → 之后”（`secret` 只说已修改）。
    pub fn summary(&self) -> String {
        if self.secret {
            return format!("{}：{SECRET_CHANGED}", self.key);
        }
        let show = |v: &Option<Value>| v.as_ref().map_or("默认".to_string(), Value::to_string);
        format!(
            "{}：{} → {}",
            self.key,
            show(&self.before),
            show(&self.after)
        )
    }
}

/// 一份历史文件。
#[derive(Debug, Clone)]
pub struct History {
    path: PathBuf,
    keep: usize,
    /// 查 `secret` 用的配置目录（None = 地基的 [`super::registry::kotone`]）。
    registry: Option<Arc<Registry>>,
}

impl History {
    /// `<KOTONE_HOME>/config-history.jsonl`。
    pub fn open() -> Self {
        Self::at(crate::settings::kotone_dir().join(FILE))
    }

    /// 指定位置（测试用隔离目录）。
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            keep: KEEP,
            registry: None,
        }
    }

    /// 查 `secret` 用这份目录：外壳交进来现拼的整份（地基 + 插件的设置 + 自动化的参数，`registry::with_foundation`），测试交
    /// 自己的。没交的只认地基的。
    pub fn with_registry(mut self, registry: Arc<Registry>) -> Self {
        self.registry = Some(registry);
        self
    }

    /// 这个键记的时候算不算 `secret`：照目录（查得到就看它是不是 `secret`）；目录里查不到的 `plugin.*` / `automation.*` 键拿不准，
    /// 当它是（不记值）。
    fn is_secret(&self, key: &str) -> bool {
        let registry = self
            .registry
            .as_deref()
            .unwrap_or_else(|| super::registry::kotone());
        match registry.get(key) {
            Some(entry) => entry.spec.is_secret(),
            None => matches!(
                Namespace::of(key),
                Some(Namespace::Plugin | Namespace::Automation)
            ),
        }
    }

    /// 只留最近几条（测试用小数）。
    pub fn keep(mut self, keep: usize) -> Self {
        self.keep = keep.max(1);
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 记一次修改：几行共用一个新的 `change_id`、同一个时间，追加到文件末尾，超过条数就按整次修改删掉最早的。`secret` 自己查
    /// 目录定（[`History::is_secret`]；调用方标了的也算），是的只记“已修改”。返回 `change_id`。
    pub fn record(&self, changes: Vec<Change>) -> Result<String, String> {
        let _guard = lock();
        let at_ms = crate::clock::now_ms();
        let change_id = new_change_id(at_ms);
        if changes.is_empty() {
            return Ok(change_id);
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
        }
        let mut text = String::new();
        for mut change in changes {
            change.change_id = change_id.clone();
            change.at_ms = at_ms;
            change.secret |= self.is_secret(&change.key);
            if change.secret {
                change.before = None;
                change.after = None;
            }
            text.push_str(
                &serde_json::to_string(&change).map_err(|e| format!("序列化变更失败: {e}"))?,
            );
            text.push('\n');
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("写变更历史失败: {e}"))?;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("写变更历史失败: {e}"))?;
        drop(file);
        self.rotate()?;
        Ok(change_id)
    }

    /// 拿掉某一次修改的几行（先记了历史、设置却没存成时用）。读不懂的行原样留着。先写临时文件再换掉。
    pub fn remove(&self, change_id: &str) -> Result<(), String> {
        let _guard = lock();
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let kept: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter(|line| {
                serde_json::from_str::<Value>(line)
                    .ok()
                    .and_then(|v| {
                        v.get("changeId")
                            .and_then(Value::as_str)
                            .map(|id| id != change_id)
                    })
                    .unwrap_or(true)
            })
            .collect();
        let mut out = kept.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        let tmp = self.path.with_extension("jsonl.tmp");
        std::fs::write(&tmp, out).map_err(|e| format!("改变更历史失败: {e}"))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("改变更历史失败: {e}"))
    }

    /// 全部（旧的在前）。读不懂的行跳过。
    pub fn read(&self) -> Vec<Change> {
        let _guard = lock();
        self.read_unlocked()
    }

    /// 某一次修改的几行。
    pub fn find(&self, change_id: &str) -> Vec<Change> {
        self.read()
            .into_iter()
            .filter(|c| c.change_id == change_id)
            .collect()
    }

    /// 某个键最近的一次改动。
    pub fn last_for(&self, key: &str) -> Option<Change> {
        self.read().into_iter().rev().find(|c| c.key == key)
    }

    fn read_unlocked(&self) -> Vec<Change> {
        std::fs::read_to_string(&self.path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// 超过条数：按整次修改（连着的、`change_id` 一样的几行）从最早的删，直到不超过；不删半批，最新的一次本身超过条数也
    /// 整批留着。读不懂的行自己算一批（先删）。先写临时文件再换掉。
    fn rotate(&self) -> Result<(), String> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.len() <= self.keep {
            return Ok(());
        }
        let id_of = |line: &str| -> Option<String> {
            serde_json::from_str::<Value>(line)
                .ok()?
                .get("changeId")?
                .as_str()
                .map(str::to_string)
        };
        // 每一批从第几行开始
        let mut starts = Vec::new();
        let mut last: Option<Option<String>> = None;
        for (i, line) in lines.iter().enumerate() {
            let id = id_of(line);
            if id.is_none() || last.as_ref() != Some(&id) {
                starts.push(i);
            }
            last = Some(id);
        }
        // 从最早的一批删起：剩下的不超过条数为止，最后一批不删
        let mut from = 0;
        for &start in &starts[1..] {
            if lines.len() - from <= self.keep {
                break;
            }
            from = start;
        }
        let kept = lines[from..].join("\n") + "\n";
        let tmp = self.path.with_extension("jsonl.tmp");
        std::fs::write(&tmp, kept).map_err(|e| format!("轮转变更历史失败: {e}"))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("轮转变更历史失败: {e}"))
    }
}

/// 进程里写历史一次只一个（几个 `History` 指向同一个文件也一样）。
fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn new_change_id(at_ms: u64) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("cfg-{at_ms:x}-{:x}-{n:x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(key: &str, before: i64, after: i64) -> Change {
        Change::new(
            Caller::companion(),
            key,
            Some(json!(before)),
            Some(json!(after)),
            false,
            "玩家说推送太频繁了",
        )
    }

    #[test]
    fn a_batch_shares_one_change_id_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::at(dir.path().join(FILE));
        let id = history
            .record(vec![
                change("kotone.output.speech.merge_window_ms", 300, 800),
                change("kotone.output.speech.merge_max_items", 3, 5),
            ])
            .unwrap();
        let other = history
            .record(vec![change("kotone.output.speech.queue_max_len", 8, 4)])
            .unwrap();
        assert_ne!(id, other);
        let all = history.read();
        assert_eq!(all.len(), 3);
        let batch = history.find(&id);
        assert_eq!(batch.len(), 2);
        assert!(batch
            .iter()
            .all(|c| c.at_ms > 0 && c.caller == Caller::companion()));
        assert_eq!(batch[0].before, Some(json!(300)));
        assert_eq!(batch[0].after, Some(json!(800)));
        assert_eq!(batch[0].reason, "玩家说推送太频繁了");
        assert_eq!(
            history
                .last_for("kotone.output.speech.queue_max_len")
                .unwrap()
                .change_id,
            other
        );
        // 文件就是一行一条的 JSON，带 changeId、caller、key、before、after、reason、时间
        let text = std::fs::read_to_string(history.path()).unwrap();
        let first: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        for field in [
            "changeId", "caller", "key", "before", "after", "reason", "atMs",
        ] {
            assert!(first.get(field).is_some(), "{field}: {first}");
        }
    }

    /// 按条数轮转：只留最近的几条。
    #[test]
    fn history_rotates_by_count() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::at(dir.path().join(FILE)).keep(5);
        for i in 0..8 {
            history
                .record(vec![change("kotone.output.speech.queue_max_len", i, i + 1)])
                .unwrap();
        }
        let all = history.read();
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].before, Some(json!(3)));
        assert_eq!(all[4].after, Some(json!(8)));
        // 一次记好几条：按整次修改删，不删半批——最新的一次本身就超过条数，整批留着，之前的都删掉
        let id = history
            .record((0..7).map(|i| change("kotone.x", 100 + i, 0)).collect())
            .unwrap();
        let all = history.read();
        assert_eq!(all.len(), 7);
        assert!(all.iter().all(|c| c.change_id == id));
        assert_eq!(all[0].before, Some(json!(100)));
        assert_eq!(all[6].before, Some(json!(106)));
        assert_eq!(KEEP, 500);
    }

    /// 轮转按整次修改（`change_id`）删：超过条数时从最早的一次整批删，剩下的不会有半批；读不懂的行自己算一批。
    #[test]
    fn rotation_never_keeps_half_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::at(dir.path().join(FILE)).keep(5);
        let batch = |n: i64, base: i64| -> Vec<Change> {
            (0..n).map(|i| change("kotone.x", base + i, 0)).collect()
        };
        let a = history.record(batch(3, 0)).unwrap();
        let b = history.record(batch(2, 10)).unwrap();
        assert_eq!(history.read().len(), 5, "正好 5 条：不删");
        // 再来 2 条：一共 7 条，删掉最早的一整次（3 条），剩 4 条，不是照行数留 5 条（那样会留下 a 的 1 条）
        let c = history.record(batch(2, 20)).unwrap();
        let all = history.read();
        assert_eq!(all.len(), 4);
        assert!(history.find(&a).is_empty());
        assert_eq!(history.find(&b).len(), 2);
        assert_eq!(history.find(&c).len(), 2);
        // 读不懂的行算一批：最早的先删
        let d = history.record(batch(1, 30)).unwrap();
        let mut text = std::fs::read_to_string(history.path()).unwrap();
        text.push_str("不是 JSON\n");
        std::fs::write(history.path(), text).unwrap();
        let e = history.record(batch(1, 40)).unwrap();
        // b(2) c(2) d(1) 坏行(1) e(1) = 7：删 b，剩 5 行
        let text = std::fs::read_to_string(history.path()).unwrap();
        assert_eq!(text.lines().count(), 5, "{text}");
        assert!(history.find(&b).is_empty());
        for (id, n) in [(&c, 2), (&d, 1), (&e, 1)] {
            assert_eq!(history.find(id).len(), n, "{id}");
        }
        // 每一次修改要么整批在、要么整批不在
        let all = history.read();
        for id in [&a, &b, &c, &d, &e] {
            let n = all.iter().filter(|r| &r.change_id == id).count();
            assert!(n == 0 || n == history.find(id).len());
        }
    }

    /// `record` 自己查目录定 `secret`：调用方没标（或者标错）的，目录里是 `secret` 照样只记“已修改”；目录里查不到的插件、
    /// 自动化的键拿不准，也不记值；地基里不是 `secret` 的照常记值。
    #[test]
    fn record_asks_the_registry_whether_a_key_is_secret() {
        use super::super::registry::{Entry, Registry, Store};
        use super::super::spec::{FieldKind, FieldSpec};
        let spec = |key: &str, kind: FieldKind| FieldSpec {
            key: key.into(),
            kind,
            label: "令牌".into(),
            description: "插件的令牌".into(),
            options: Vec::new(),
            default: None,
            required: false,
            min: None,
            max: None,
            show_if: None,
            group: None,
            common: true,
            tags: Vec::new(),
            effect: Default::default(),
        };
        let mut registry = Registry::new();
        for spec in [
            spec("plugin.farm.token", FieldKind::Secret),
            spec("plugin.farm.region", FieldKind::String),
        ] {
            registry
                .register(Entry {
                    spec,
                    store: Store::PluginSettings {
                        plugin: "farm".into(),
                    },
                    page: None,
                    except: Vec::new(),
                })
                .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let history = History::at(dir.path().join(FILE)).with_registry(Arc::new(registry));
        let lie = |key: &str, before: &str, after: &str| {
            // 调用方说不是 secret
            Change::new(
                Caller::companion(),
                key,
                Some(json!(before)),
                Some(json!(after)),
                false,
                "换了",
            )
        };
        let id = history
            .record(vec![
                lie("plugin.farm.token", "sk-旧的明文", "sk-新的明文"),
                lie("plugin.other.token", "没登记的明文", "没登记的新明文"),
                lie("automation.a-1.key", "自动化的明文", "自动化的新明文"),
                lie("plugin.farm.region", "east", "west"),
            ])
            .unwrap();
        let text = std::fs::read_to_string(history.path()).unwrap();
        assert!(!text.contains("明文"), "{text}");
        let rows = history.find(&id);
        assert!(rows[..3]
            .iter()
            .all(|r| r.secret && r.before.is_none() && r.after.is_none()));
        assert!(!rows[3].secret);
        assert_eq!(rows[3].after, Some(json!("west")));
        // 缺省查地基的目录：kotone.* 里不是 secret 的照常记值
        let history = History::at(dir.path().join("kotone.jsonl"));
        let id = history
            .record(vec![change(
                "kotone.output.speech.merge_window_ms",
                300,
                800,
            )])
            .unwrap();
        let row = &history.find(&id)[0];
        assert!(!row.secret);
        assert_eq!(row.after, Some(json!(800)));
    }

    /// `secret` 字段只记“已修改”，值不进文件。
    #[test]
    fn secrets_are_recorded_without_values() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::at(dir.path().join(FILE));
        let mut sneaky = Change::new(
            Caller::Player,
            "plugin.farm.token",
            Some(json!("sk-旧的明文")),
            Some(json!("sk-新的明文")),
            true,
            "换了令牌",
        );
        // 就算有人事后把值塞回来，写的时候也扔掉
        sneaky.after = Some(json!("sk-塞回来的明文"));
        let id = history.record(vec![sneaky]).unwrap();
        let text = std::fs::read_to_string(history.path()).unwrap();
        assert!(!text.contains("明文"), "{text}");
        let row = &history.find(&id)[0];
        assert!(row.secret && row.before.is_none() && row.after.is_none());
        assert_eq!(
            row.summary(),
            format!("plugin.farm.token：{SECRET_CHANGED}")
        );
        assert_eq!(change("kotone.a", 1, 2).summary(), "kotone.a：1 → 2");
    }

    #[test]
    fn missing_file_reads_empty_and_bad_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::at(dir.path().join(FILE));
        assert!(history.read().is_empty());
        history.record(vec![change("kotone.a", 1, 2)]).unwrap();
        let mut text = std::fs::read_to_string(history.path()).unwrap();
        text.push_str("不是 JSON\n");
        std::fs::write(history.path(), text).unwrap();
        assert_eq!(history.read().len(), 1);
    }
}
