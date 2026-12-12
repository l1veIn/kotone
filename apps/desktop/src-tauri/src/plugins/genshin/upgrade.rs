//! 升级到 0.2.0（ADR 072 搬迁表，ADR 068 第 4 步 5a）：以前存下的原神插件设置换成这个插件清单 `[settings]` 第 1 版。外壳启动时
//! 调（`crates/` 不依赖插件）。
//!
//! 老插件表不照清单存，`plugins.genshin.settings` 的 `settingsVersion` 是 0（第 3 步 2b 留给 068 的“版本 0 的迁格式”）。以前只有
//! 一个设置 `path`（BetterGI 的目录，空 = 自己找）。[`plan`] 照 4a 网易云的先例（ADR 072“插件设置恢复默认、在‘变了什么’里
//! 列出来”）：
//!
//! - **BetterGI 的目录**（`path`）：**照搬**（不恢复默认：填过目录的玩家多半是 BetterGI 不在常见位置，恢复成“自己找”就找不到了，
//!   插件整个用不了；待玩家定），记一笔。空的、读不懂的丢掉（按默认，自己找）。
//! - 别的键（以前版本写的、程序不读的）去掉；Kotone 自己记的（`trusted` 这类保留名）不动。
//! - 版本写成清单的版本：只跑一次（再跑 `settingsVersion` 已经不是 0，什么都不改）。

use kotone_plugin::upgrade_note::Said;
use serde_json::{Map, Value};

/// 清单 `[settings] version`（和 plugin.toml 一样，测试锁住）。
pub const SETTINGS_VERSION: u32 = 1;
/// 清单里的字段（短名）：BetterGI 的目录。
pub const PATH: &str = "path";
/// 目录最多几个字（Windows 路径的老上限；再长的当读不懂，按默认自己找）。
pub const PATH_MAX: usize = 260;

/// Kotone 自己记在插件设置里的（`kotone_plugin::naming::RESERVED_SETTING_IDS`）：不是插件的设置，升级不动。
const RESERVED: &[&str] = &["trusted"];

/// 以前的推送开关 `plugins.genshin.pushes.runs`（“BetterGI 的运行”）→ 玩家关过时“变了什么”里记的一笔。推送删了，成了自带的
/// 自动化“BetterGI 任务进度”（默认开），开关本身不搬（自动化的实例这时还没记下来）。外壳照通用的搬法去掉开关、记这一笔（第 4 步
/// 9e-1 从外壳挪来，一字没改）。
pub const PUSH_OFF_NOTES: &[(&str, &str)] = &[(
    "runs",
    "原神的“BetterGI 的运行”卡片成了自带的自动化“BetterGI 任务进度”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉",
)];

/// 老插件目录（`<KOTONE_HOME>/plugins/genshin/`）里照搬进数据目录的：接收端地址（`webhook.json`：端口和令牌，令牌不变，BetterGI
/// 里填好的通知地址照旧能用）、运行记录、改 BetterGI 配置前的备份（卸载时的 cleanup 也找得到）。外壳照通用的搬法复制（旧的
/// 不删；新的已经有了不覆盖）。
pub const CARRIED: &[&str] = &["webhook.json", "runs.json", "backups"];

/// 升级这一次要做的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// 存下的设置或版本改了：要存盘。
    pub changed: bool,
    /// 给“0.2.0 变了什么”那一页的几笔。
    pub notes: Vec<Said>,
}

/// 改写存下的设置（`plugins.genshin.settings`）和它的版本（`settingsVersion`），返回这一次要做的。版本已经不是 0 的什么都不改。
pub fn plan(version: &mut u32, stored: &mut Map<String, Value>) -> Plan {
    let mut plan = Plan::default();
    if *version != 0 {
        return plan;
    }
    let path = stored
        .get(PATH)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.chars().count() <= PATH_MAX && !p.contains(['\r', '\n']))
        .map(str::to_string);
    stored.retain(|key, _| RESERVED.contains(&key.as_str()));
    if let Some(path) = path {
        plan.notes.push(Said::carried(format!(
            "原神插件填的 BetterGI 目录照旧（{path}）：现在在「插件」→「原神」→「设置」，也能在配置里搜 plugin.{}", super::ID
        )));
        stored.insert(PATH.into(), Value::String(path));
    }
    // 没存过任何设置（只有开关、推送开关）也写上版本：以后照清单迁
    *version = SETTINGS_VERSION;
    plan.changed = true;
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(version: u32, stored: Value) -> (u32, Map<String, Value>, Plan) {
        let mut version = version;
        let mut stored = stored.as_object().unwrap().clone();
        let plan = plan(&mut version, &mut stored);
        (version, stored, plan)
    }

    /// 0.1 / rc 存的（版本 0）：目录照搬并记一笔，别的键去掉，Kotone 自己记的留着；版本写成 1；再跑一次什么都不改（只跑一次）。
    #[test]
    fn version_zero_carries_the_path_once() {
        let (version, settings, plan) = run(
            0,
            json!({"path": "  E:/Tools/BetterGI ", "old": 1, "trusted": true}),
        );
        assert_eq!(version, SETTINGS_VERSION);
        assert_eq!(
            Value::Object(settings.clone()),
            json!({"path": "E:/Tools/BetterGI", "trusted": true})
        );
        assert!(plan.changed);
        assert_eq!(plan.notes.len(), 1, "{:?}", plan.notes);
        assert!(plan.notes[0].contains("E:/Tools/BetterGI"));

        let mut again = settings.clone();
        let mut v = version;
        assert_eq!(super::plan(&mut v, &mut again), Plan::default());
        assert_eq!((v, again), (version, settings));
    }

    /// 空的、读不懂的目录丢掉（按默认，自己找）、不记；什么都没存过的只写版本。
    #[test]
    fn empty_or_unreadable_paths_leave_no_notes() {
        for stored in [
            json!({"path": ""}),
            json!({"path": 3}),
            json!({"path": "a\nb"}),
            json!({}),
        ] {
            let (version, settings, plan) = run(0, stored.clone());
            assert_eq!(version, 1, "{stored}");
            assert!(settings.is_empty(), "{stored}");
            assert!(plan.notes.is_empty(), "{stored}");
            assert!(plan.changed, "{stored}");
        }
    }
}
