//! 同传插件（ADR 021 / 038 / 071，走插件桥的内置插件，代码在 `plugins/interpreter/`；第 4 步 6a 搬上来）在外壳这边的那一点：
//! 启动时的升级（ADR 072）。
//!
//! - 设置：老插件表不照清单存（`settingsVersion` 0）。这里照插件的 [`upgrade::plan`] 换成清单 `[settings]` 第 1 版（听哪个程序
//!   照搬，译成的语言、怎么显示恢复默认，选过别的都记一笔）。只跑一次：迁完写上版本 1；同传首页存设置时（6b 起经插件
//!   `interpreter.home.save` → 桥的 `kotone/settings.update`，宿主照清单写版本；6b 以前旧 Svelte 页面自己写版本 1）也写版本 1，
//!   新装的玩家在页面上存的不会被当成老设置。
//! - 推送开关 `plugins.interpreter.pushes.lines`（“这局的同传”）不动：推送这一期照旧（ADR 071 第 3 期删推送时再处理）。

use kotone_core::settings::Settings;
use kotone_plugin_interpreter::{upgrade, ID};

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(settings: &mut Settings) -> (bool, Vec<String>) {
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let plan = upgrade::plan(&mut entry.settings_version, &mut entry.settings);
    (plan.changed, plan.notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn settings_with(entry: Value) -> Settings {
        let mut settings = Settings::default();
        settings
            .plugins
            .insert(ID.into(), serde_json::from_value(entry).unwrap());
        settings
    }

    /// 0.1 / rc 存的同传设置（版本 0）：照插件的升级换成清单第 1 版（听的程序照搬、别的恢复默认，各记一笔），开关、推送开关
    /// 照旧；只跑一次。没有同传那一项什么都不改。
    #[test]
    fn old_interpreter_settings_become_version_one_once() {
        let mut settings = settings_with(json!({"enabled": false, "pushes": {"lines": false},
            "settings": {"app": "Discord.exe", "target": "英语", "display": "danmaku"}}));
        let (changed, notes) = upgrade(&mut settings);
        assert!(changed);
        assert_eq!(notes.len(), 3, "{notes:?}");
        let entry = &settings.plugins[ID];
        assert_eq!(entry.enabled, Some(false), "开关照旧");
        assert_eq!(entry.pushes.get("lines"), Some(&false), "推送开关照旧");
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
