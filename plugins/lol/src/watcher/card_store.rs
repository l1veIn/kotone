//! 四张大卡片的快照（第 4 步 8b-2 审查后，ADR 066“聊天里的卡片是那一刻的快照”）：插件报开局战绩、这局总结、今天的状态、选英雄
//! 那几件事时（自带的自动化照它们放卡片，卡片上只带 `{kind, key}`），把那一刻卡片的数据按 key 存进插件自己的目录
//! （`<KOTONE_HOME>/plugins/lol/cards/`，一张卡片一个文件）；`lol.card` 先读这里，没有再现算。重启 Kotone、内存里的那几局挤掉了、
//! 客户端没开、过了几天，老对话里的卡片照样是当时的样子。
//!
//! - 同一张卡片再存（选英雄每一轮、同一天再回到房间）换成新的：卡片原地更新，快照跟着是最后那一刻的。
//! - 留多久：最近 [`KEEP_DAYS`] 天、最多 [`KEEP_MAX`] 张（先到哪个算哪个，存的时候顺手删旧的）；更早的卡片打开时只剩卡片上那一行字。
//! - 内容没变不重写（选英雄每 2 秒算一次）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use kotone_core::log;
use serde_json::{json, Value};

/// 快照留最近几天。
pub(crate) const KEEP_DAYS: u64 = 30;
/// 快照最多留几张。
pub(crate) const KEEP_MAX: usize = 200;

/// 插件目录下的一个子目录，一张卡片一个文件 `<kind>-<key>.json`（`{kind, key, savedMs, data}`）。
#[derive(Debug)]
pub(crate) struct CardStore {
    dir: PathBuf,
    /// 最近写过的（文件名 → 内容）：一样就不再写。
    written: Mutex<HashMap<String, String>>,
}

/// 文件名：kind 和 key 里字母、数字、`-`、`_` 以外的换成 `_`（key 是对局编号、日期、`champ-select:<编号>`）。
fn file_name(kind: &str, key: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    format!("{}-{}.json", clean(kind), clean(key))
}

impl CardStore {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            written: Mutex::new(HashMap::new()),
        }
    }

    /// 存这张卡片那一刻的数据（同一张再存换成新的）。写不进去只记日志：卡片照样放，只是以后可能只剩一行字。
    pub(crate) fn save(&self, kind: &str, key: &str, data: &Value, now_ms: i64) {
        if key.is_empty() {
            return;
        }
        let name = file_name(kind, key);
        let body = json!({"kind": kind, "key": key, "savedMs": now_ms, "data": data}).to_string();
        {
            let written = self.written.lock().unwrap();
            // 内容（不算存的时刻）一样：不重写
            if written.get(&name).is_some_and(|old| same_data(old, data)) {
                return;
            }
        }
        if let Err(error) = self.write(&name, &body) {
            log::log(&format!("lol: 卡片的快照存不进去（{name}）：{error}"));
            return;
        }
        let mut written = self.written.lock().unwrap();
        if written.len() > 32 {
            written.clear();
        }
        written.insert(name, body);
        drop(written);
        self.prune(SystemTime::now());
    }

    fn write(&self, name: &str, body: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, self.dir.join(name))
    }

    /// 存过的这张卡片的数据（没有、读不出来时 None）。
    pub(crate) fn load(&self, kind: &str, key: &str) -> Option<Value> {
        if key.is_empty() {
            return None;
        }
        let text = std::fs::read_to_string(self.dir.join(file_name(kind, key))).ok()?;
        let saved: Value = serde_json::from_str(&text).ok()?;
        (saved["kind"] == kind && saved["key"] == key).then(|| saved["data"].clone())
    }

    /// 删掉 [`KEEP_DAYS`] 天以前的、[`KEEP_MAX`] 张以外的（按文件改动的时刻，新的留着）。
    fn prune(&self, now: SystemTime) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
            .collect();
        files.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let oldest = now - Duration::from_secs(KEEP_DAYS * 86_400);
        for (i, (at, path)) in files.iter().enumerate() {
            if i >= KEEP_MAX || *at < oldest {
                remove(path);
            }
        }
    }
}

fn same_data(old_body: &str, data: &Value) -> bool {
    serde_json::from_str::<Value>(old_body).is_ok_and(|old| old["data"] == *data)
}

fn remove(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        log::log(&format!(
            "lol: 旧的卡片快照删不掉（{}）：{error}",
            path.display()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kotone-lol-card-store-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// 存了读得回来（换一个新的 `CardStore`，像重启以后）；同一张再存换成新的；别的 kind、别的 key 读不到；key 里的冒号不进文件名。
    #[test]
    fn saved_cards_survive_a_restart_and_are_replaced_in_place() {
        let dir = dir("restart");
        let store = CardStore::new(dir.clone());
        store.save("champ_select", "champ-select:77", &json!({"n": 1}), 1);
        store.save("champ_select", "champ-select:77", &json!({"n": 2}), 2);
        store.save("summary", "42", &json!({"gameId": 42}), 3);
        let again = CardStore::new(dir.clone());
        assert_eq!(
            again.load("champ_select", "champ-select:77"),
            Some(json!({"n": 2}))
        );
        assert_eq!(again.load("summary", "42"), Some(json!({"gameId": 42})));
        assert_eq!(again.load("opening", "42"), None);
        assert_eq!(again.load("summary", "43"), None);
        assert_eq!(again.load("summary", ""), None);
        assert!(dir.join("champ_select-champ-select_77.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 最多留 [`KEEP_MAX`] 张：多出来的最旧的删掉；[`KEEP_DAYS`] 天以前的删掉。
    #[test]
    fn old_and_extra_cards_are_pruned() {
        let dir = dir("prune");
        let store = CardStore::new(dir.clone());
        for i in 0..KEEP_MAX + 3 {
            store.save("opening", &i.to_string(), &json!({"i": i}), i as i64);
            // 改动时刻要分得开（有的文件系统只到秒）：直接把前面的往前拨
            let path = dir.join(file_name("opening", &i.to_string()));
            let at = SystemTime::now() - Duration::from_secs(((KEEP_MAX + 3 - i) * 60) as u64);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(at)
                .unwrap();
        }
        store.prune(SystemTime::now());
        let left = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(left, KEEP_MAX);
        assert_eq!(store.load("opening", "0"), None, "最旧的删了");
        assert!(store.load("opening", &(KEEP_MAX + 2).to_string()).is_some());
        // 31 天以后：都过期了
        store.prune(SystemTime::now() + Duration::from_secs((KEEP_DAYS + 1) * 86_400));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
