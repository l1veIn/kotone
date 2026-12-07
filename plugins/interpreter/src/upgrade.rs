//! 升级到 0.2.0（ADR 072）：将旧版同传设置迁移为插件清单 `[settings]` 第 1 版，并提供已下线事件与旧卡片开关的升级说明。
//!
//! 迁移规则：
//! - `app`（听哪个程序）：保留有效值（避免恢复默认导致玩家原本配置的语音软件失效），无效值丢弃并按默认处理。
//! - `target`（译成什么）、`display`（怎么显示）：恢复默认（中文、气泡），若原选过其他值则记录一条升级说明。
//! - 其余未在清单声明的旧键移除；保留字段（`trusted`）不动。
//! - 将 `settingsVersion` 写为 [`SETTINGS_VERSION`]，保证只迁移一次。

use kotone_plugin::upgrade_note::{Kind, Said};
use serde_json::{Map, Value};

use crate::prefs::{Prefs, TARGETS};

/// 清单 `[settings] version`（和 plugin.toml 一样，测试锁住）。
pub const SETTINGS_VERSION: u32 = 1;
/// 清单里的字段（短名）。
pub const APP: &str = "app";
pub const TARGET: &str = "target";
pub const DISPLAY: &str = "display";

/// 已下线事件（ADR 071）：旧版每翻好一句发出的 `interpreter.line`。
/// 其 `text` 为译文且仅在同传模式触发，与按原话触发的 `interpreter.heard` 无法一一对应，
/// 因此升级时不自动改写自动化触发器，仅记录一条说明（[`RETIRED_EVENT_NOTE`]）。
pub const RETIRED_EVENTS: &[&str] = &["interpreter.line"];
/// 已下线事件在升级说明中的分类（事件结构已重做，归类为 `Changed`）。
pub const RETIRED_EVENT_KIND: Kind = Kind::Changed;
pub const RETIRED_EVENT_NOTE: &str = "同传重做了：译文由她用卡片显示，不再发“同传翻好一句”；要每听到一句就做点什么，改用“同传听到一句”（interpreter.heard，给的是听到的原话、不是译文）";

/// Kotone 保留在插件设置中的字段名，升级时保持原样。
const RESERVED: &[&str] = &["trusted"];

/// 旧版“这局的同传”卡片开关（`plugins.interpreter.pushes.lines`）关闭时的升级说明。
/// 聊天中的卡片记录现由她统一写入（即使选择弹幕显示也会记录，弹幕仅控制悬浮窗显示），由外壳在清理旧开关时记录。
pub const PUSH_OFF_NOTES: &[(&str, &str)] = &[(
    "lines",
    "同传以前自己放的“这局的同传”卡片没有了，它的开关也去掉了：聊天里的“这局的同传”卡片现在由她记，同传时一直会记。你以前关过这张卡片，悬浮窗里只想出弹幕的话，在「插件」→「同传」→「设置」把“怎么显示”改成弹幕",
)];

/// 升级这一次要做的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// 存下的设置或版本改了：要存盘。
    pub changed: bool,
    /// 给“0.2.0 变了什么”那一页的几笔。
    pub notes: Vec<Said>,
}

/// 改写存下的设置（`plugins.interpreter.settings`）和它的版本（`settingsVersion`），返回这一次要做的。版本已经不是 0 的什么都
/// 不改。
pub fn plan(version: &mut u32, stored: &mut Map<String, Value>) -> Plan {
    let mut plan = Plan::default();
    if *version != 0 {
        return plan;
    }
    let old = Prefs::from_settings(&Value::Object(stored.clone()));
    let had_target = stored
        .get(TARGET)
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|t| TARGETS.contains(&t) && t != TARGETS[0]);
    let had_danmaku = !old.bubble;
    stored.retain(|key, _| RESERVED.contains(&key.as_str()));
    if !old.app.is_empty() && !old.app.contains(['\r', '\n']) {
        plan.notes.push(Said::carried(format!(
            "同传听的程序照旧（{}）：现在在「插件」→「同传」→「设置」，也能在配置里搜 plugin.interpreter",
            old.app
        )));
        stored.insert(APP.into(), Value::String(old.app.clone()));
    }
    if had_target {
        plan.notes.push(Said::reset(format!(
            "同传译成的语言恢复成默认的“{}”（以前选的是“{}”）：要改回去在同传页面或「插件」→「同传」→「设置」",
            TARGETS[0], old.target
        )));
    }
    if had_danmaku {
        plan.notes.push(Said::reset(
            "同传的译文恢复成默认用气泡显示（以前选的是弹幕）：要改回去在同传页面或「插件」→「同传」→「设置」",
        ));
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

    /// 保留有效的 `app`，其余重置为默认并记录说明；移除未声明旧键，保留字段不动，写入版本号 1。
    #[test]
    fn old_settings_keep_the_program_and_reset_the_rest() {
        let (version, stored, plan) = run(
            0,
            json!({"app": " Discord.exe ", "target": "日语", "display": "danmaku", "old": 1, "trusted": true}),
        );
        assert_eq!(version, SETTINGS_VERSION);
        assert!(plan.changed);
        assert_eq!(
            Value::Object(stored),
            json!({"app": "Discord.exe", "trusted": true})
        );
        assert_eq!(plan.notes.len(), 3, "{:?}", plan.notes);
        assert!(plan.notes[0].contains("Discord.exe"));
        assert!(plan.notes[1].contains("日语") && plan.notes[1].contains("中文"));
        assert!(plan.notes[2].contains("弹幕"));
    }

    /// 没选过别的（默认的中文、气泡、没填程序）：不记；读不懂的语言当没选过。只跑一次。
    #[test]
    fn defaults_leave_no_notes_and_it_runs_once() {
        let (version, stored, plan) =
            run(0, json!({"app": "", "target": "中文", "display": "bubble"}));
        assert_eq!(version, SETTINGS_VERSION);
        assert!(plan.changed && plan.notes.is_empty(), "{:?}", plan.notes);
        assert!(stored.is_empty());
        let (_, _, plan) = run(0, json!({"target": "火星文"}));
        assert!(plan.notes.is_empty());
        let (_, _, plan) = run(0, json!({}));
        assert!(plan.changed && plan.notes.is_empty());
        let (version, stored, plan) = run(1, json!({"app": "KOOK.exe", "display": "danmaku"}));
        assert_eq!(version, 1);
        assert_eq!(plan, Plan::default());
        assert_eq!(
            Value::Object(stored),
            json!({"app": "KOOK.exe", "display": "danmaku"})
        );
    }
}
