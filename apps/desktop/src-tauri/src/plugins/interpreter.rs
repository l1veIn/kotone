//! 同传插件（ADR 021 / 038 / 071，走插件桥的内置插件，代码在 `plugins/interpreter/`；第 4 步 6a 搬上来）在外壳这边的那一点：
//! 启动时的升级（ADR 072）。
//!
//! - 设置：老插件表不照清单存（`settingsVersion` 0）。这里照插件的 [`upgrade::plan`] 换成清单 `[settings]` 第 1 版（听哪个程序
//!   照搬，译成的语言、怎么显示恢复默认，选过别的都记一笔）。只跑一次：迁完写上版本 1；同传首页存设置时（6b 起经插件
//!   `interpreter.home.save` → 桥的 `kotone/settings.update`，宿主照清单写版本；6b 以前旧 Svelte 页面自己写版本 1）也写版本 1，
//!   新装的玩家在页面上存的不会被当成老设置。
//! - 以前的推送开关 `plugins.interpreter.pushes.lines`（“这局的同传”）：推送第 4 步 6c 删了（ADR 071 第 3 期），译文由她用地基的
//!   输出 `card` 记进聊天里的“这局的同传”卡片（悬浮窗那一行照首页的“怎么显示”）。开关去掉；玩家关过的在“变了什么”里记一笔
//!   （插件的 `upgrade::PUSH_OFF_NOTES`，ADR 072：推送开关关过的记一笔）。去掉以后就没有了，所以只记一次。
//!
//! 第 4 步 9e-1：只属于这个插件的数据（以前的推送 id 和关过时记的那一笔）是插件 crate 给的（`upgrade` 模块），外壳照通用的
//! 搬法（[`super::old_data`]）。

use kotone_core::settings::Settings;
use kotone_plugin_interpreter::{upgrade, ID};

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(settings: &mut Settings) -> (bool, Vec<kotone_core::upgrade::notes::Said>) {
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let plan = upgrade::plan(&mut entry.settings_version, &mut entry.settings);
    let mut notes = crate::startup::upgrade::from_plugin_all(plan.notes);
    let pushes = super::old_data::drop_old_pushes(&mut entry.pushes, upgrade::PUSH_OFF_NOTES);
    notes.extend(pushes.notes);
    let changed = plan.changed || pushes.changed;
    (changed, notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 以前那条推送关过时记的一笔（插件 crate 给的，第 4 步 9e-1 从外壳挪过去）。
    const PUSH_OFF_NOTE: &str = kotone_plugin_interpreter::upgrade::PUSH_OFF_NOTES[0].1;
    use serde_json::{json, Value};

    fn settings_with(entry: Value) -> Settings {
        let mut settings = Settings::default();
        settings
            .plugins
            .insert(ID.into(), serde_json::from_value(entry).unwrap());
        settings
    }

    /// 0.1 / rc 存的同传设置（版本 0）：照插件的升级换成清单第 1 版（听的程序照搬、别的恢复默认，各记一笔），开关照旧；只跑
    /// 一次。没有同传那一项什么都不改。6c 以前这里锁“推送开关照旧”（推送那时还在）；6c 删了推送（ADR 071 第 3 期），开关去掉、
    /// 关过的多记一笔（ADR 072），改锁这个。
    #[test]
    fn old_interpreter_settings_become_version_one_once() {
        let mut settings = settings_with(json!({"enabled": false, "pushes": {"lines": false},
            "settings": {"app": "Discord.exe", "target": "英语", "display": "danmaku"}}));
        let (changed, notes) = upgrade(&mut settings);
        assert!(changed);
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert_eq!(notes[3], PUSH_OFF_NOTE);
        let entry = &settings.plugins[ID];
        assert_eq!(entry.enabled, Some(false), "开关照旧");
        assert!(entry.pushes.is_empty(), "推送开关去掉");
        assert_eq!(entry.settings_version, upgrade::SETTINGS_VERSION);
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"app": "Discord.exe"})
        );
        let before = settings.plugins[ID].clone();
        assert_eq!(upgrade(&mut settings), (false, Vec::new()));
        assert_eq!(settings.plugins[ID], before);
        let mut fresh = Settings::default();
        assert_eq!(upgrade(&mut fresh), (false, Vec::new()));
        assert!(fresh.plugins.is_empty());
    }

    /// 6c：以前的推送开关“这局的同传”（ADR 072）——关过的去掉、记一笔“现在由她的卡片显示”；开着的去掉、不记；已经迁过设置的
    /// （6a / 6b 的开发版本：版本 1、推送开关还在）也去掉。去掉以后再启动什么都不做（只跑一次）。
    #[test]
    fn the_old_push_switch_goes_and_a_switched_off_one_gets_a_note_once() {
        let mut off = settings_with(json!({"settingsVersion": 1, "pushes": {"lines": false}}));
        assert_eq!(
            upgrade(&mut off),
            (
                true,
                vec![kotone_core::upgrade::notes::Said::reset(PUSH_OFF_NOTE)]
            )
        );
        assert!(off.plugins[ID].pushes.is_empty());
        assert!(PUSH_OFF_NOTE.contains("这局的同传") && PUSH_OFF_NOTE.contains("卡片"));
        // 属实：聊天里一直会记（选了弹幕也记），弹幕只管悬浮窗那一头；不说“由她的卡片显示译文”这种好像能替代推送开关的话
        assert!(PUSH_OFF_NOTE.contains("一直会记") && PUSH_OFF_NOTE.contains("悬浮窗里只想出弹幕"));
        assert_eq!(upgrade(&mut off), (false, Vec::new()), "只记一次");
        let mut on = settings_with(json!({"settingsVersion": 1, "pushes": {"lines": true}}));
        assert_eq!(upgrade(&mut on), (true, Vec::new()));
        assert!(on.plugins[ID].pushes.is_empty());
        assert_eq!(upgrade(&mut on), (false, Vec::new()));
    }

    /// 同传首页存设置（第 4 步 6b：MCP App 首页调 `interpreter.home.save`，插件经桥 `kotone/settings.update` 存；以前是旧 Svelte 页面
    /// `saveInterpreter` 连同 `settingsVersion: SETTINGS_VERSION` 存）：宿主存的时候写的版本照 [`kotone_plugin::bridge::settings_update_version`]
    /// （没存过的照清单的、已经是现在的照清单的），清单声明的版本和升级的一样（读清单对一下），照界面的通用保存那样并进设置
    /// （`settings::merge_json`）。
    fn page_saves(settings: &mut Settings, patch: Value) {
        let manifest =
            kotone_plugin::Manifest::from_toml(kotone_plugin_interpreter::MANIFEST).unwrap();
        let declared = manifest.settings.as_ref().unwrap().version;
        assert_eq!(
            declared,
            upgrade::SETTINGS_VERSION,
            "清单写的版本和升级的一样"
        );
        let stored = settings.plugins.get(ID).map_or(0, |e| e.settings_version);
        let version = kotone_plugin::bridge::settings_update_version(stored, declared);
        let mut merged = serde_json::to_value(&*settings).unwrap();
        kotone_core::settings::merge_json(
            &mut merged,
            &json!({"plugins": {ID: {"settings": patch, "settingsVersion": version}}}),
        );
        *settings = serde_json::from_value(merged).unwrap();
    }

    /// 审查 4：先升级、再用页面存（6b 起是首页经插件存，[`page_saves`]）、再启动——存的值不变、不再记说明；新装的玩家（没有同传那一项）第一次在页面上存的，下次启动
    /// 也不被当成老设置恢复默认。
    #[test]
    fn what_the_old_page_saves_after_the_upgrade_survives_the_next_start() {
        let mut settings = settings_with(
            json!({"settings": {"app": "Discord.exe", "target": "英语", "display": "danmaku"}}),
        );
        let (changed, notes) = upgrade(&mut settings);
        assert!(changed && !notes.is_empty());
        page_saves(
            &mut settings,
            json!({"target": "日语", "display": "danmaku"}),
        );
        let saved = settings.plugins[ID].clone();
        assert_eq!(
            upgrade(&mut settings),
            (false, Vec::new()),
            "不再迁、不再记"
        );
        assert_eq!(settings.plugins[ID], saved);
        assert_eq!(
            Value::Object(settings.plugins[ID].settings.clone()),
            json!({"app": "Discord.exe", "target": "日语", "display": "danmaku"})
        );

        let mut fresh = Settings::default();
        page_saves(&mut fresh, json!({"app": "KOOK.exe", "target": "韩语"}));
        assert_eq!(upgrade(&mut fresh), (false, Vec::new()));
        assert_eq!(
            Value::Object(fresh.plugins[ID].settings.clone()),
            json!({"app": "KOOK.exe", "target": "韩语"})
        );
    }
}
