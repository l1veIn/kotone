//! 升级到 0.2.0（ADR 072 搬迁表，ADR 068 第 4 步 6a）：以前存下的同传设置换成这个插件清单 `[settings]` 第 1 版。外壳启动时调
//! （`crates/` 不依赖插件）。
//!
//! 老插件表不照清单存，`plugins.interpreter.settings` 的 `settingsVersion` 是 0（第 3 步 2b 留给 068 的“版本 0 的迁格式”）。以前
//! 同传页面上存三样：`app`（听哪个程序）、`target`（译成什么）、`display`（气泡 / 弹幕）。[`plan`] 照 4a 网易云、5a 原神的先例
//! （ADR 072“插件设置恢复默认、在‘变了什么’里列出来”）：
//!
//! - **听哪个程序**（`app`）：**照搬**（不恢复默认：填过 Discord.exe 的玩家点“开始”就该听 Discord，恢复成“现在的游戏”她就去听
//!   游戏、队友在语音软件里说的一句都听不到——能用的突然不能用；待玩家定），记一笔。空的、读不懂的丢掉（按默认）。
//! - **译成什么**（`target`）、**怎么显示**（`display`）：恢复默认（中文、气泡）。选过别的记一笔，玩家照着在「设置」里改回去。
//! - 别的键（以前版本写的、程序不读的）去掉；Kotone 自己记的（`trusted` 这类保留名）不动。
//! - 以前的推送开关 `plugins.interpreter.pushes.lines` 不在这里（插件的设置之外）：第 4 步 6c 删推送时外壳去掉它、关过的记一笔
//!   （`apps/desktop/src-tauri/src/plugins/interpreter.rs`）。
//! - 版本写成清单的版本：只跑一次（再跑 `settingsVersion` 已经不是 0，什么都不改）。

use kotone_plugin::upgrade_note::{Kind, Said};
use serde_json::{Map, Value};

use crate::prefs::{Prefs, TARGETS};

/// 清单 `[settings] version`（和 plugin.toml 一样，测试锁住）。
pub const SETTINGS_VERSION: u32 = 1;
/// 清单里的字段（短名）。
pub const APP: &str = "app";
pub const TARGET: &str = "target";
pub const DISPLAY: &str = "display";

/// 删掉的事件（第 4 步 6c，ADR 071 第 3 期“删掉的”）：以前每翻好一句发的“同传翻好一句”。玩家写的自动化拿它当触发的，升级时
/// **不**改成每听到一句的 `interpreter.heard`（ADR 072 搬迁表：能一一对上才改名）——对不上：它的 `text` 是她翻好的译文，新事件的
/// `text` 是听到的原话，也没有 `heard`；它只在她当同传时发，新事件听麦克风的也发。触发不改，记一笔（[`RETIRED_EVENT_NOTE`]，外壳
/// `automation::rename_retired_events`，和游戏中心删掉的 `game.*` 同一次、只做一次）。
pub const RETIRED_EVENTS: &[&str] = &["interpreter.line"];
/// 上面那一笔里“为什么、现在用什么”的那半句。
/// 那一笔算哪一类：变化（同传重做了，要每句做点什么改用新事件；第 4 步 10b 审查纠正，以前照“不会再发生”猜成了“恢复默认”）。
pub const RETIRED_EVENT_KIND: Kind = Kind::Changed;
pub const RETIRED_EVENT_NOTE: &str = "同传重做了：译文由她用卡片显示，不再发“同传翻好一句”；要每听到一句就做点什么，改用“同传听到一句”（interpreter.heard，给的是听到的原话、不是译文）";

/// Kotone 自己记在插件设置里的（`kotone_plugin::naming::RESERVED_SETTING_IDS`）：不是插件的设置，升级不动。
const RESERVED: &[&str] = &["trusted"];

/// 以前的推送开关 `plugins.interpreter.pushes.lines`（“这局的同传”，推送第 4 步 6c 删了，ADR 071 第 3 期）→ 玩家关过时“变了什么”
/// 里记的一笔（ADR 072：推送开关关过的记一笔）。外壳照通用的搬法去掉开关、记这一笔（第 4 步 9e-1 从外壳挪来，一字没改）。
///
/// 要属实：她当同传时每一句都用 card 记进聊天里的“这局的同传”卡片（选了弹幕时 `floating = false`，悬浮窗不出那一行、只出弹幕，
/// 聊天里照样记），没有开关能让聊天里不记。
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

    /// 0.1 / rc 存的：听的程序照搬、记一笔；译成的语言、怎么显示恢复默认、选过别的记一笔；别的键去掉、保留名不动；版本写成 1。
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
