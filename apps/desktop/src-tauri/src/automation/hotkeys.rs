//! 热键碰到自动化的那两处（ADR 063），放在外壳的自动化这一块：地基（`foundation/hotkey_bind.rs`）不碰自动化的 crate
//! （`foundation::computer::tests` 锁着），只调这里露出的函数，和 [`super::saved_get`]、[`super::run_running`] 一样。
//!
//! - 运行一条自动化的热键现在能不能按（[`saved_hotkey_state`]）：照它的程序里调的工具算。
//! - 启动时以前的“调一个工具”“打开一个页面”热键变成自动化（[`hotkeys_to_automations_in`]）：改写、先存自动化、没收的热键换回原来的；
//!   热键表由地基存。
//!
//! ADR 067 第 1 期审查后从 `foundation/hotkey_bind.rs` 挪来（自动化库搬进 `kotone-script` 以后，地基不能再直接用它）。

use serde_json::Value;

use kotone_agent::catalog::Catalog;
use kotone_core::hotkey_bindings::{Binding, HotkeysConfig};
use kotone_core::hotkey_custom::CustomState;
use kotone_core::settings::Settings;
use kotone_core::upgrade::ToolInProgram;
use kotone_script::library::{tools_called, Automation};
use kotone_script::upgrade::two_kinds_of_hotkeys;

use super::{ToolRules, ToolState};

/// 插件只声明了事件入口：事件数据由宿主提供，手动绑定没有那些字段。
/// 同时声明热键或定时的程序本来就支持无事件运行。玩家自己的程序也仍可在多个入口复用。
pub(super) fn requires_event(automation: &Automation) -> bool {
    automation
        .instance
        .as_ref()
        .is_some_and(|i| i.hotkey.is_none())
        && automation.schedule.is_none()
        && automation
            .on
            .as_ref()
            .is_some_and(|on| on.as_event().is_some())
}

pub(crate) fn check_manual_binding(automation: &Automation) -> Result<(), String> {
    if requires_event(automation) {
        return Err(format!(
            "「{}」需要游戏事件才能运行。请选择支持手动触发的自动化。",
            automation.name
        ));
    }
    Ok(())
}

/// 关着的自动化仍然不抢热键。轮盘能显示具体原因，区分插件关闭和其中一条自动化关闭。
pub(crate) fn manual_off_reason(id: &str) -> Option<String> {
    super::saved_get(id).and_then(|a| super::instance_runs(&a).err())
}

/// 运行一条自动化（`id`）的热键能不能按（[`automation_state`]）；没有这条自动化为 None。
pub(crate) fn saved_hotkey_state(
    settings: &Settings,
    catalog: &Catalog,
    id: &str,
) -> Option<CustomState> {
    super::saved_get(id).map(|automation| automation_state(settings, catalog, &automation))
}

/// 运行一条自动化的热键：照它的程序里调的工具现在的样子（`automation::ToolRules`，和「自动化」页、运行前那一道是同一份）——
/// 插件关着的算 `Off`（不登记、不占键；插件带的自动化插件关着、跑不了、这一条关着的也是）；插件开着、它要的数据开关关着的和调不了的
/// 算 `Blocked`（不登记，写原因：要打开哪个）；要在「自动化」页允许、还没允许的算
/// `NeedsAllow`（不登记，键照常给游戏，写去「自动化」页允许）。都能调的 `Ready`。
fn automation_state(
    settings: &Settings,
    catalog: &Catalog,
    automation: &Automation,
) -> CustomState {
    // 插件带的自动化（实例）照那个插件的一行判（ADR 067 第 3 期审查后）
    let rules = ToolRules::from_parts(settings.clone(), catalog.clone()).for_automation(automation);
    automation_state_in(&rules, automation)
}

/// [`automation_state`]，照给的规矩（测试给插件那一行的表）。要在插件页确认的（`PluginConfirm`）也算 `NeedsAllow`，写去插件页确认。
pub(super) fn automation_state_in(rules: &ToolRules, automation: &Automation) -> CustomState {
    // 插件带的自动化：插件关着、跑不了（`blocked`）或者这一条关着，热键不登记、不占键（ADR 070 第 2 期：语音输入关了，CapsLock
    // 照常给游戏和系统）
    if let Some(instance) = &automation.instance {
        if !instance.enabled || instance.blocked.is_some() {
            return CustomState::Off;
        }
    }
    if let Err(reason) = check_manual_binding(automation) {
        return CustomState::Blocked(reason);
    }
    let Ok(tools) = tools_called(automation.action.source()) else {
        return CustomState::Ready;
    };
    let states: Vec<(String, ToolState)> = tools
        .into_iter()
        .map(|tool| {
            let state = rules.state(&tool, Some(&automation.confirmed));
            (tool, state)
        })
        .collect();
    // 插件关着：不登记、不占键（插件打开就回来）。插件开着、只是它要的数据开关关着（例如英雄联盟的“读客户端数据”）：不登记，
    // 写要打开哪个（和以前的调工具热键一样，`hotkey_bind::state`；8b-3 审查）
    let off: Vec<(&String, &String)> = states
        .iter()
        .filter_map(|(tool, s)| match s {
            ToolState::Off(reason) => Some((tool, reason)),
            _ => None,
        })
        .collect();
    if let Some((tool, reason)) = off.first() {
        if off.iter().all(|(tool, _)| {
            crate::foundation::hotkey_bind::sources_off(&rules.settings, tool).is_some()
        }) {
            return CustomState::Blocked(format!(
                "自动化「{}」调用 {tool} 调不了：{reason}",
                automation.name
            ));
        }
        return CustomState::Off;
    }
    if let Some((tool, ToolState::Blocked(reason))) = states
        .iter()
        .find(|(_, s)| matches!(s, ToolState::Blocked(_)))
    {
        return CustomState::Blocked(format!(
            "自动化「{}」调用 {tool} 调不了：{reason}",
            automation.name
        ));
    }
    if let Some((tool, ToolState::PluginConfirm(reason))) = states
        .iter()
        .find(|(_, s)| matches!(s, ToolState::PluginConfirm(_)))
    {
        return CustomState::NeedsAllow(format!(
            "自动化「{}」调用 {tool} 要先去插件页（或「设置 → 权限」）确认（{reason}）",
            automation.name
        ));
    }
    if let Some((tool, ToolState::Confirm(reason))) = states
        .iter()
        .find(|(_, s)| matches!(s, ToolState::Confirm(_)))
    {
        return CustomState::NeedsAllow(format!(
            "自动化「{}」调用 {tool} 要先在「自动化」页点“允许”（{reason}）",
            automation.name
        ));
    }
    CustomState::Ready
}

/// 改好的热键表和记的几笔（[`hotkeys_to_automations_in`]）。
pub(crate) type Upgraded = (Vec<Binding>, Vec<kotone_core::upgrade::notes::Said>);

/// 启动时以前的“调一个工具”“打开一个页面”热键变成自动化（ADR 063 第 2 期，规矩在 `kotone_script::upgrade::two_kinds_of_hotkeys`）：
/// 改写、先存自动化（存进 `library`），自动化库没收的那几条热键换回原来的、记一笔（下次启动再搬）。返回改好的热键表和记的几笔；没什么
/// 要改的是 `Ok(None)`；生成的自动化整个没存上是 `Err`（热键表不动，下次启动再搬）。热键表由调的那一层存
/// （`startup::upgrade::hotkeys`，启动时和升级链测试同一份）。
pub(crate) fn hotkeys_to_automations_in(
    library: &kotone_script::library::AutomationLibrary,
    hotkeys: &HotkeysConfig,
    program: &dyn Fn(&str) -> ToolInProgram,
) -> Result<Option<Upgraded>, String> {
    let exists = |id: &str| library.get(id).is_some();
    let Some(mut upgrade) =
        two_kinds_of_hotkeys(hotkeys, program, &exists, kotone_core::clock::now_ms())
    else {
        return Ok(None);
    };
    let (_, skipped) = library
        .adopt_upgraded(upgrade.automations.clone())
        .map_err(|error| format!("生成的自动化没存上：{error}"))?;
    for (id, why) in &skipped {
        // 这一条没收进去：热键换回原来的样子，下次启动再搬
        if let Some((_, original)) = upgrade.originals.iter().find(|(a, _)| a == id) {
            for binding in &mut upgrade.bindings {
                if binding
                    .0
                    .get(kotone_core::hotkey_custom::AUTOMATION_FIELD)
                    .and_then(Value::as_str)
                    == Some(id.as_str())
                {
                    *binding = original.clone();
                }
            }
        }
        upgrade
            .notes
            .push(kotone_core::upgrade::notes::Said::error(format!(
                "自动化 {id} 没建成（{why}）：那个热键照旧留着，下次启动再搬"
            )));
    }
    Ok(Some((upgrade.bindings, upgrade.notes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::hotkey_bind::catalog;

    /// 审查后补：运行一条自动化的热键照它的程序里调的工具算能不能按——都能调的能按；插件关着的不登记、不占键（`Off`）；要在
    /// 「自动化」页允许、还没允许的不登记、键照常给游戏（`NeedsAllow`，说去「自动化」页允许）；允许以后能按；调不了的写原因。
    #[test]
    fn an_automation_hotkey_follows_the_tools_its_program_calls() {
        use kotone_script::library::{AutomationBody, CreatedBy, ProgramBody};
        let automation = |source: &str| Automation {
            id: "a".into(),
            name: "试试".into(),
            description: String::new(),
            params: Vec::new(),
            action: AutomationBody::Program(ProgramBody {
                source: source.into(),
            }),
            created_by: CreatedBy::User,
            created_at_ms: 0,
            updated_at_ms: 0,
            schedule: None,
            on: None,
            confirmed: Default::default(),
            renamed_in: None,
            forked_from: None,
            instance: None,
        };
        let mut settings = Settings::default();
        let catalog = catalog(&settings);
        let state = |s: &Settings, a: &Automation| automation_state(s, &catalog, a);
        assert_eq!(
            state(&settings, &automation(r#"say("好")"#)),
            CustomState::Ready
        );
        assert_eq!(
            state(
                &settings,
                &automation(r#"tool("ui.open", {page = "ui://kotone/settings/models"})"#)
            ),
            CustomState::Ready
        );
        // 要允许、还没允许
        let update = automation(r#"tool("settings.update", {patch = {language = "en"}})"#);
        let CustomState::NeedsAllow(why) = state(&settings, &update) else {
            panic!("要先允许")
        };
        assert!(
            why.contains("「自动化」页") && why.contains("settings.update"),
            "{why}"
        );
        // 允许以后能按
        let mut allowed = update.clone();
        allowed.confirmed.insert(
            "settings.update".into(),
            catalog.get("settings.update").unwrap().side_effects.clone(),
        );
        assert_eq!(state(&settings, &allowed), CustomState::Ready);
        // 调不了
        assert!(matches!(
            state(&settings, &automation(r#"tool("game_chat.send", {text = "gg"})"#)),
            CustomState::Blocked(r) if r.contains("game_chat.send")
        ));
        // 插件关着：不登记、不占键（网易云音乐第 4 步 4a 搬上了插件桥，工具改叫 music.player：内置插件两种一起找）
        let Some(plugin) = crate::plugins::plugins::builtins().find(|p| p.id == "music") else {
            return;
        };
        settings
            .plugins
            .entry(plugin.id.clone())
            .or_default()
            .enabled = Some(false);
        let off_catalog = crate::foundation::hotkey_bind::catalog(&settings);
        assert_eq!(
            automation_state(
                &settings,
                &off_catalog,
                &automation(r#"tool("music.player", {action = "next"})"#)
            ),
            CustomState::Off
        );
    }

    /// 第 4 步 3b（ADR 068，审查 1）：绑了开黑语音以前的 `voice_chat.say` 的热键是改名、不是删掉：读配置时改成 `game-voice.say`
    /// （`kotone_core::upgrade::settings`），启动时照别的调工具热键变成一条玩家写的自动化 `tool("game-voice.say", {text = …})`，参数
    /// 原样；它会用麦克风对队友说话，要在「自动化」页允许一次（不继承热键上的确认，和别的调工具热键一样），允许以后能按。
    #[test]
    fn a_voice_chat_say_hotkey_becomes_a_game_voice_automation() {
        let mut settings = Settings::default();
        settings
            .plugins
            .entry(kotone_plugin_game_voice::ID.into())
            .or_default()
            .enabled = Some(true);
        settings.hotkeys.bindings = vec![Binding(serde_json::json!({
            "key": "F6", "id": "v1", "tool": "voice_chat.say", "args": {"text": "集合"}, "confirmed": ["speaks-to-teammates"]
        }))];
        kotone_core::upgrade::settings(&mut settings);
        assert_eq!(settings.hotkeys.bindings[0].0["tool"], "game-voice.say");
        assert!(
            kotone_core::upgrade::removed_tool_hotkey_notes(&settings.hotkeys.bindings).is_empty()
        );
        let catalog = catalog(&settings);
        let program =
            |tool: &str| crate::foundation::hotkey_bind::program_kind(&settings, &catalog, tool);
        assert_eq!(program("game-voice.say"), ToolInProgram::NeedsAllow);
        let up = two_kinds_of_hotkeys(&settings.hotkeys, &program, &|_| false, 1).unwrap();
        let [automation] = up.automations.as_slice() else {
            panic!("{:?}", up.automations)
        };
        assert_eq!(automation.id, "hotkey-v1");
        assert_eq!(
            automation.action.source(),
            r#"tool("game-voice.say", {text = "集合"})"#
        );
        assert_eq!(
            up.bindings[0].0,
            serde_json::json!({"key": "F6", "id": "v1", "automation": "hotkey-v1"})
        );
        let CustomState::NeedsAllow(why) = automation_state(&settings, &catalog, automation) else {
            panic!("要先在「自动化」页允许")
        };
        assert!(why.contains("game-voice.say"), "{why}");
        let mut allowed = automation.clone();
        allowed.confirmed.insert(
            "game-voice.say".into(),
            catalog.get("game-voice.say").unwrap().side_effects.clone(),
        );
        assert_eq!(
            automation_state(&settings, &catalog, &allowed),
            CustomState::Ready
        );
    }
}
