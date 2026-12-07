//! 游戏语音插件（ADR 020 / 068，走插件桥的内置插件，代码在 `plugins/game-voice/`）在外壳这边的那一点：启动时的升级（ADR 072）。
//! （首页上的“说一句”经地基的入口 `game_voice.say`，见 `plugins::call_from_page`；3b 的过渡命令 3c 删了。）
//!
//! 0.1.x 的 `voiceChat` 段由本体读配置时原样挪进 `plugins.game-voice.settings.voiceChat`（`kotone_core::settings` 的
//! `park_retired_game_voice_json`）；0.2 rc 存的是 `plugins.game-voice.settings` 下面的 camelCase 字段。这里照插件的
//! [`upgrade::plan`] 换成插件的设置（开关照旧、混入 / 麦克风 / 音量照搬），再把记下的原来的默认麦克风写进插件的数据目录
//! （`<KOTONE_HOME>/plugins/game-voice/data/default-mic.json`，已经有了的不覆盖）。只跑一次：换过以后没有旧键。
//!
//! 以前的推送开关 `plugins.game-voice.pushes.said`（玩家关过“她对队友说了”）：推送删了，成了自带的自动化“替你说了一句以后留一张
//! 卡片”（默认开）。玩家关过的在“变了什么”里记一笔（插件的 `upgrade::PUSH_OFF_NOTES`），开关本身不搬（自动化的实例这时还没记下来）。
//!
//! 第 4 步 9e-1：只属于这个插件的数据（以前的推送 id 和关过时记的那一笔）是插件 crate 给的（`upgrade` 模块），外壳照通用的
//! 搬法（[`super::old_data`]）。

use std::path::{Path, PathBuf};

use kotone_core::settings::Settings;
use kotone_plugin_game_voice::{remembered, upgrade, ID};

/// 插件的数据目录（插件桥给插件的，`HostConfig::home`）。
pub(crate) fn data_dir(home: &Path) -> PathBuf {
    super::old_data::data_dir(home, ID)
}

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(
    settings: &mut Settings,
    home: &Path,
) -> (bool, Vec<kotone_core::upgrade::notes::Said>) {
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let plan = upgrade::plan(&mut entry.enabled, &mut entry.settings);
    let mut notes = crate::startup::upgrade::from_plugin_all(plan.notes);
    let pushes = super::old_data::drop_old_pushes(&mut entry.pushes, upgrade::PUSH_OFF_NOTES);
    notes.extend(pushes.notes);
    let changed = plan.changed || pushes.changed;
    if !plan.remembered.is_empty() {
        let data = data_dir(home);
        if remembered::path(&data).exists() {
            kotone_core::log::log(
                "升级（ADR 072）：开黑语音已经记着原来的默认麦克风，以前的那份不覆盖",
            );
        } else if let Err(error) = remembered::save(&data, &plan.remembered) {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：没能记下开黑语音改之前的默认麦克风：{error}"
            ));
        }
    }
    (changed, notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 以前那条推送关过时记的一笔（插件 crate 给的，第 4 步 9e-1 从外壳挪过去）。
    const PUSH_OFF_NOTE: &str = kotone_plugin_game_voice::upgrade::PUSH_OFF_NOTES[0].1;
    use serde_json::{json, Value};

    fn settings_with(entry: Value) -> Settings {
        let mut settings = Settings::default();
        settings
            .plugins
            .insert(ID.into(), serde_json::from_value(entry).unwrap());
        settings
    }

    /// ADR 072：0.1.x 的 `voiceChat`（本体读配置时停在插件设置里）升上来——开着的照旧开着、混入 / 音量照搬、记下的原来的默认
    /// 麦克风写进插件的数据目录（“改回”照旧能用）；只跑一次。
    #[test]
    fn old_voice_chat_lands_in_the_plugin_once() {
        let home = tempfile::tempdir().unwrap();
        let mut settings = settings_with(json!({"settings": {"voiceChat": {
            "enabled": true, "includeMic": false, "micGain": 150, "micDeviceId": "Headset",
            "previousDefaultMic": "{0.0.1}", "previousCommunicationsMic": "{0.0.2}"
        }}}));
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed);
        assert_eq!(notes.len(), 1, "{notes:?}");
        let entry = &settings.plugins[ID];
        assert_eq!(entry.enabled, Some(true));
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"include_mic": false, "mic_device": "Headset", "mic_gain": 150})
        );
        let kept = remembered::load(&data_dir(home.path()));
        assert_eq!(kept.previous_default_mic.as_deref(), Some("{0.0.1}"));
        assert_eq!(kept.previous_communications_mic.as_deref(), Some("{0.0.2}"));
        // 再跑一次：什么都不改，记下的不覆盖
        remembered::save(
            &data_dir(home.path()),
            &remembered::Remembered {
                previous_default_mic: Some("{changed}".into()),
                previous_communications_mic: None,
            },
        )
        .unwrap();
        let before = settings.plugins[ID].clone();
        assert_eq!(upgrade(&mut settings, home.path()), (false, Vec::new()));
        assert_eq!(settings.plugins[ID], before);
        assert_eq!(
            remembered::load(&data_dir(home.path()))
                .previous_default_mic
                .as_deref(),
            Some("{changed}")
        );
    }

    /// 以前关过“她对队友说了”的推送：开关去掉、记一笔（成了自带的自动化）；开着的只去掉、不记。没有游戏语音那一项什么都不改。
    #[test]
    fn the_old_push_switch_leaves_a_note_when_it_was_off() {
        let home = tempfile::tempdir().unwrap();
        let mut off = settings_with(json!({"pushes": {"said": false}}));
        assert_eq!(
            upgrade(&mut off, home.path()),
            (
                true,
                vec![kotone_core::upgrade::notes::Said::reset(PUSH_OFF_NOTE)]
            )
        );
        assert!(off.plugins[ID].pushes.is_empty());
        let mut on = settings_with(json!({"enabled": true, "pushes": {"said": true}}));
        assert_eq!(upgrade(&mut on, home.path()), (true, Vec::new()));
        assert_eq!(on.plugins[ID].enabled, Some(true));
        let mut fresh = Settings::default();
        assert_eq!(upgrade(&mut fresh, home.path()), (false, Vec::new()));
        assert!(!data_dir(home.path()).exists());
    }
}
