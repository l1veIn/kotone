//! 升级到 0.2.0（ADR 072 搬迁表，ADR 068 第 4 步 7a）：以前存下的 CS2 插件设置换成这个插件清单 `[settings]` 第 1 版。外壳启动时
//! 调（`crates/` 不依赖插件）。
//!
//! 老插件表不照清单存，`plugins.cs2.settings` 的 `settingsVersion` 是 0（第 3 步 2b 留给 068 的“版本 0 的迁格式”）。以前存了三样：
//! `writeCfg`（写入游戏的配置文件，缺省 true）、`port`（收数据的端口）、`token`（cfg 里的随机令牌）。[`plan`] 照 4a 网易云、5a 原神
//! 的先例（ADR 072“插件设置恢复默认、在‘变了什么’里列出来”）：
//!
//! - **写入游戏的配置文件**（`writeCfg` → 清单的 `write_cfg`，短名只能小写）：关过的**照搬**成关（不恢复默认：恢复成开就会往玩家
//!   的游戏目录里写一个玩家明确不要的文件；待玩家定），记一笔。开着的、没存过的按默认（开），不记。
//! - **端口、令牌**不是玩家的设置（清单里没有），插件第 4 步 7a 起记在自己的数据目录（`gsi.json`）：外壳照搬过去
//!   （[`gsi_file`]，令牌不变，游戏目录里已经写好的 cfg 照旧能用），这里从设置里去掉。
//! - 别的键去掉；Kotone 自己记的（`trusted` 这类保留名）不动。
//! - 版本写成清单的版本：只跑一次（再跑 `settingsVersion` 已经不是 0，什么都不改）。

use kotone_plugin::upgrade_note::{Kind, Said};
use serde_json::{json, Map, Value};

/// 清单 `[settings] version`（和 plugin.toml 一样，测试锁住）。
pub const SETTINGS_VERSION: u32 = 1;
/// 清单里的字段（短名）：写入游戏的配置文件。
pub const WRITE_CFG: &str = "write_cfg";
/// 以前存的键：写入游戏的配置文件。
pub const OLD_WRITE_CFG: &str = "writeCfg";
/// 插件数据目录里记端口和令牌的文件。
pub const GSI_FILE: &str = "gsi.json";

/// Kotone 自己记在插件设置里的（`kotone_plugin::naming::RESERVED_SETTING_IDS`）：不是插件的设置，升级不动。
const RESERVED: &[&str] = &["trusted"];

/// 关过“写入游戏的配置文件”时记的一笔。
/// [`write_cfg_off_note()`] 算哪一类：照搬（玩家关过的照旧关着；第 4 步 10b 审查纠正，以前照说法猜成了“恢复默认”）。
pub const WRITE_CFG_OFF_KIND: Kind = Kind::Carried;
pub fn write_cfg_off_note() -> String {
    format!("CS2 插件“写入游戏的配置文件”照旧关着（你以前关过）：Kotone 不往 CS2 的 cfg 目录写文件，收不到数据。要打开在「插件」→「CS2」→「设置」，也能在配置里搜 plugin.{}", super::ID)
}

/// 以前的五个推送（老清单 `[[pushes]]` 的 id，`plugins.cs2.pushes.*`）→ 玩家关过时“变了什么”里记的一笔。推送删了，成了自带的自动化
/// （默认开），开关本身不搬（自动化的实例这时还没记下来）。外壳照通用的搬法去掉开关、记这几笔（第 4 步 9e-1 从外壳挪来，一字没改）。
pub const PUSH_OFF_NOTES: &[(&str, &str)] = &[
    (
        "bomb",
        "CS2 的“下包倒数”卡片现在是自带的自动化“下包倒数”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉",
    ),
    (
        "bomb-ten",
        "CS2 的“炸弹还剩 10 秒”现在是自带的自动化“下包倒数”里的提醒（默认开）：你以前关过它，不想听的话在「自动化」页把“下包倒数”的“还剩几秒时提醒”调成 0",
    ),
    (
        "match-point",
        "CS2 的“赛点”现在是自带的自动化“赛点”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "halftime",
        "CS2 的“半场”现在是自带的自动化“半场”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "match-end",
        "CS2 的“比赛结束”卡片现在是自带的自动化“比赛结束”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉",
    ),
];

/// 老插件目录（`<KOTONE_HOME>/plugins/cs2/`）里照搬进数据目录的：以前写 cfg 前的备份（卸载时的 cleanup 也找得到以前的备份）。
/// 外壳照通用的搬法复制（旧的不删；新的已经有了不覆盖）。
pub const CARRIED: &[&str] = &["backups"];

/// 升级这一次要做的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// 存下的设置或版本改了：要存盘。
    pub changed: bool,
    /// 给“0.2.0 变了什么”那一页的几笔。
    pub notes: Vec<Said>,
    /// 以前设置里的端口和令牌（写法对的才有）：外壳写进插件数据目录的 [`GSI_FILE`]（[`gsi_file`]）。
    pub gsi: Option<Value>,
}

/// 改写存下的设置（`plugins.cs2.settings`）和它的版本（`settingsVersion`），返回这一次要做的。版本已经不是 0 的什么都不改。
pub fn plan(version: &mut u32, stored: &mut Map<String, Value>) -> Plan {
    let mut plan = Plan::default();
    if *version != 0 {
        return plan;
    }
    let write_off = stored.get(OLD_WRITE_CFG).and_then(Value::as_bool) == Some(false)
        || stored.get(WRITE_CFG).and_then(Value::as_bool) == Some(false);
    plan.gsi = gsi_file(stored);
    stored.retain(|key, _| RESERVED.contains(&key.as_str()));
    if write_off {
        stored.insert(WRITE_CFG.into(), Value::Bool(false));
        plan.notes
            .push(Said::new(WRITE_CFG_OFF_KIND, write_cfg_off_note()));
    }
    // 没存过任何设置（只有开关、推送开关）也写上版本：以后照清单迁
    *version = SETTINGS_VERSION;
    plan.changed = true;
    plan
}

/// 以前设置里的端口和令牌 → 数据目录里 [`GSI_FILE`] 的内容（`{port, token}`）。端口不到 1024、令牌写法不对的不要（插件按默认
/// 端口、生成新令牌，cfg 跟着重写）。
pub fn gsi_file(stored: &Map<String, Value>) -> Option<Value> {
    let port = stored
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p >= 1024);
    let token = stored.get("token").and_then(Value::as_str).filter(|t| {
        t.len() == 32
            && t.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    });
    match (port, token) {
        (None, None) => None,
        (port, token) => {
            let mut v = json!({});
            if let Some(port) = port {
                v["port"] = json!(port);
            }
            if let Some(token) = token {
                v["token"] = json!(token);
            }
            Some(v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn run(version: u32, stored: Value) -> (u32, Map<String, Value>, Plan) {
        let mut version = version;
        let mut stored = stored.as_object().unwrap().clone();
        let plan = plan(&mut version, &mut stored);
        (version, stored, plan)
    }

    /// 0.1 / rc 存的（版本 0）：关过的“写入游戏的配置文件”照搬成关、记一笔；端口和令牌交给外壳搬进数据目录、从设置里去掉；
    /// 别的键去掉，Kotone 自己记的留着；版本写成 1；再跑一次什么都不改（只跑一次）。
    #[test]
    fn version_zero_carries_write_cfg_off_once() {
        let (version, settings, plan) = run(
            0,
            json!({"writeCfg": false, "port": 23731, "token": TOKEN, "old": 1, "trusted": true}),
        );
        assert_eq!(version, SETTINGS_VERSION);
        assert_eq!(
            Value::Object(settings.clone()),
            json!({"write_cfg": false, "trusted": true})
        );
        assert!(plan.changed);
        assert_eq!(plan.notes, [write_cfg_off_note()]);
        assert_eq!(plan.gsi, Some(json!({"port": 23731, "token": TOKEN})));

        let mut again = settings.clone();
        let mut v = version;
        assert_eq!(super::plan(&mut v, &mut again), Plan::default());
        assert_eq!((v, again), (version, settings));
    }

    /// 开着的、没存过的按默认（开）、不记；端口太小、令牌写法不对的不要；什么都没存过的只写版本。
    #[test]
    fn write_cfg_on_or_missing_leaves_no_notes() {
        for (stored, gsi) in [
            (json!({"writeCfg": true}), None),
            (json!({}), None),
            (json!({"port": 80, "token": "short"}), None),
            (json!({"port": 23735}), Some(json!({"port": 23735}))),
            (json!({"token": TOKEN}), Some(json!({"token": TOKEN}))),
        ] {
            let (version, settings, plan) = run(0, stored.clone());
            assert_eq!(version, 1, "{stored}");
            assert!(settings.is_empty(), "{stored}");
            assert!(plan.notes.is_empty(), "{stored}");
            assert!(plan.changed, "{stored}");
            assert_eq!(plan.gsi, gsi, "{stored}");
        }
    }
}
