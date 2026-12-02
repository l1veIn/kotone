//! 插件带的自动化今天叫了伙伴几次（ADR 067“叫伙伴会花钱”）：每个插件每天有个上限（权限表那一行的
//! `kotone_core::permissions::PluginAutomations::ask_limit`，默认 20 次），到了上限当天不再叫，程序里 `ask()` 拿到
//! `false, "LIMIT_REACHED"`。原来“按游戏事件触发的每局 3 次”（[`crate::triggers::ASKS_PER_MATCH`]）照旧，两个都要满足。
//!
//! - **按本地日期计**：换了一天（本地时间过了零点）就从 0 数起。
//! - **存在** `<KOTONE_HOME>/plugin-asks.json`：`{"date": "2026-12-02", "counts": {"hello": 3}}`，只记今天的，跨重启还在。
//!   写不进去只记日志：次数照内存里的数（宁可当天多挡，不少挡——读不懂的文件当今天已经叫满了，马上把“今天叫满了”写回文件，
//!   重启以后当天照样挡着，见 [`DailyAsks::load`]）。
//! - **页面上点的、按热键的照样计数**（和外壳 `automation::grants` 一致，最保守，**待玩家定**）：页面里的点击 Kotone 核实不了，
//!   程序本身还是插件带的；第二档“叫她”没打开照样不能叫（权限表）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// 文件名。
pub const FILE: &str = "plugin-asks.json";

/// 存下来的样子。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// 本地日期 `YYYY-MM-DD`。
    #[serde(default)]
    pub date: String,
    /// 插件 id → 今天叫了几次。
    #[serde(default)]
    pub counts: BTreeMap<String, u32>,
}

impl Counts {
    /// 这一天这个插件叫了几次（不是今天的记录算 0）。
    pub fn of(&self, plugin: &str, today: &str) -> u32 {
        if self.date == today {
            self.counts.get(plugin).copied().unwrap_or(0)
        } else {
            0
        }
    }

    /// 记一次（换了一天先清零）。返回记完是第几次。
    fn add(&mut self, plugin: &str, today: &str) -> u32 {
        if self.date != today {
            self.date = today.to_string();
            self.counts.clear();
        }
        let n = self.counts.entry(plugin.to_string()).or_default();
        *n = n.saturating_add(1);
        *n
    }
}

/// 本地日期 `YYYY-MM-DD`（换日按本地时间）。
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 一个目录（`KOTONE_HOME`）的次数。同一个进程里同一个目录只有一份（[`for_dir`]）。
#[derive(Debug)]
pub struct DailyAsks {
    path: PathBuf,
    counts: Mutex<Counts>,
}

/// 这一次叫不叫得了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    /// 记上了，这是今天第几次。
    Taken(u32),
    /// 今天已经叫满了（叫了几次）。
    LimitReached(u32),
}

impl DailyAsks {
    /// 读这个目录的记录。读不懂（坏了、被改坏）：留一份 `.bad`，**当成今天每个插件都已经叫满了**——宁可多挡一天，不让坏文件
    /// 把次数清零（会花钱）。文件没有就是空的。
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let counts = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Counts>(&text) {
                Ok(counts) => counts,
                Err(e) => {
                    let bad = path.with_extension("json.bad");
                    let _ = std::fs::rename(&path, &bad);
                    kotone_core::log::log(&format!(
                        "plugin-asks: 叫她的次数读不懂（{e}），留在 {}；今天插件带的自动化先不叫她",
                        bad.display()
                    ));
                    let full = Counts {
                        date: today(),
                        counts: BTreeMap::from([(ALL.to_string(), u32::MAX)]),
                    };
                    // 马上写回去：重启以后当天照样挡着
                    write_to(&path, &full);
                    full
                }
            },
            Err(_) => Counts::default(),
        };
        Self {
            path,
            counts: Mutex::new(counts),
        }
    }

    /// `today` 是不是因为次数记录坏了才挡着（界面写“次数记录坏了，今天先不叫她”，不写叫了几次）。
    pub fn broken(&self, today: &str) -> bool {
        let counts = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        counts.of(ALL, today) > 0
    }

    /// 这个插件 `today` 叫了几次。
    pub fn count(&self, plugin: &str, today: &str) -> u32 {
        let counts = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        counts.of(plugin, today).max(counts.of(ALL, today))
    }

    /// 叫一次：`today` 已经到了 `limit` 次就不记、返回 [`Take::LimitReached`]；没到就记一次、写进文件。
    pub fn take(&self, plugin: &str, limit: u32, today: &str) -> Take {
        let mut counts = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        let used = counts.of(plugin, today).max(counts.of(ALL, today));
        if used >= limit {
            return Take::LimitReached(used);
        }
        let n = counts.add(plugin, today);
        self.write(&counts);
        Take::Taken(n)
    }

    /// 写进文件。
    fn write(&self, counts: &Counts) {
        write_to(&self.path, counts);
    }
}

/// 写进文件（先写临时文件再改名）。写不进去只记日志。
fn write_to(path: &Path, counts: &Counts) {
    let result = (|| -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(counts).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if let Err(e) = result {
        kotone_core::log::log(&format!("plugin-asks: 写不进 {}：{e}", path.display()));
    }
}

/// 读不懂的文件当今天“所有插件都叫满了”的那个键（插件 id 不会是它：插件 id 只有小写字母、数字、`-`）。
const ALL: &str = "*";

/// 这个目录的那一份（第一次用时读文件）。
pub fn for_dir(dir: &Path) -> &'static DailyAsks {
    static ALL_DIRS: Mutex<BTreeMap<PathBuf, &'static DailyAsks>> = Mutex::new(BTreeMap::new());
    let mut all = ALL_DIRS.lock().unwrap_or_else(|p| p.into_inner());
    all.entry(dir.to_path_buf())
        .or_insert_with(|| Box::leak(Box::new(DailyAsks::load(dir))))
}

/// `KOTONE_HOME` 的那一份。
pub fn current() -> &'static DailyAsks {
    for_dir(&kotone_core::settings::kotone_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR 067：每个插件各数各的；到了上限不记、返回 LimitReached（第 21 次）；换了一天清零；跨重启（重新读文件）还在。
    #[test]
    fn counts_per_plugin_per_local_day_and_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let asks = DailyAsks::load(dir.path());
        for n in 1..=20 {
            assert_eq!(asks.take("hello", 20, "2026-12-02"), Take::Taken(n));
        }
        assert_eq!(
            asks.take("hello", 20, "2026-12-02"),
            Take::LimitReached(20),
            "第 21 次"
        );
        assert_eq!(asks.count("hello", "2026-12-02"), 20, "到了上限不再记");
        assert_eq!(
            asks.take("steam", 20, "2026-12-02"),
            Take::Taken(1),
            "各数各的"
        );
        // 重启：重新读文件
        let again = DailyAsks::load(dir.path());
        assert_eq!(again.count("hello", "2026-12-02"), 20);
        assert_eq!(
            again.take("hello", 20, "2026-12-02"),
            Take::LimitReached(20)
        );
        // 玩家把上限调高：能接着叫
        assert_eq!(again.take("hello", 21, "2026-12-02"), Take::Taken(21));
        // 换了一天：清零
        assert_eq!(again.count("hello", "2026-12-03"), 0);
        assert_eq!(again.take("hello", 20, "2026-12-03"), Take::Taken(1));
        assert_eq!(again.count("steam", "2026-12-03"), 0);
        let stored: Counts =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(FILE)).unwrap()).unwrap();
        assert_eq!(stored.date, "2026-12-03");
        assert_eq!(stored.counts, BTreeMap::from([("hello".to_string(), 1)]));
    }

    /// 文件坏了：留一份 `.bad`，今天当所有插件都叫满了（不让坏文件把次数清零）；明天照常。
    #[test]
    fn an_unreadable_file_blocks_asks_for_today_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "{坏的").unwrap();
        let asks = DailyAsks::load(dir.path());
        assert!(dir.path().join("plugin-asks.json.bad").exists());
        let today = today();
        assert!(matches!(
            asks.take("hello", 20, &today),
            Take::LimitReached(_)
        ));
        assert!(asks.broken(&today));
        // 重启（重新读文件）：当天照样挡着，不是又从 0 数起
        let again = DailyAsks::load(dir.path());
        assert!(again.broken(&today));
        assert!(matches!(
            again.take("hello", 20, &today),
            Take::LimitReached(_)
        ));
        assert!(!again.broken("2999-01-01"));
        assert_eq!(asks.take("hello", 20, "2999-01-01"), Take::Taken(1));
    }

    #[test]
    fn today_is_a_local_date() {
        let day = today();
        assert_eq!(day.len(), 10);
        assert!(chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d").is_ok());
    }
}
