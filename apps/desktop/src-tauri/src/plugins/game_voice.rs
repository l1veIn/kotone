//! 游戏语音插件（ADR 020 / 068，走插件桥的内置插件，代码在 `plugins/game-voice/`）在外壳这边的那一点：启动时的升级（ADR 072），
//! 和旧页面“试说一句”的过渡命令（[`game_voice_try_say`]）。
//!
//! 0.1.x 的 `voiceChat` 段由本体读配置时原样挪进 `plugins.game-voice.settings.voiceChat`（`kotone_core::settings` 的
//! `park_retired_game_voice_json`）；0.2 rc 存的是 `plugins.game-voice.settings` 下面的 camelCase 字段。这里照插件的
//! [`upgrade::plan`] 换成插件的设置（开关照旧、混入 / 麦克风 / 音量照搬），再把记下的原来的默认麦克风写进插件的数据目录
//! （`<KOTONE_HOME>/plugins/game-voice/data/default-mic.json`，已经有了的不覆盖）。只跑一次：换过以后没有旧键。
//!
//! 以前的推送开关 `plugins.game-voice.pushes.said`（玩家关过“她对队友说了”）：推送删了，成了自带的自动化“替你说了一句以后留一张
//! 卡片”（默认开）。玩家关过的在“变了什么”里记一笔（[`PUSH_OFF_NOTE`]），开关本身不搬（自动化的实例这时还没记下来）。

use std::path::{Path, PathBuf};

use kotone_core::catalog::Caller;
use kotone_core::settings::Settings;
use kotone_plugin_game_voice::{remembered, upgrade, ID};
use serde_json::Value;
use tauri::AppHandle;

/// 游戏语音页面上的“试说一句”（第 4 步 3b 的过渡：旧页面 `plugins/game-voice/ui/` 还在，3c 搬成插件自己的 MCP App 时删）：经
/// 地基的入口 `game_voice.say` 说一句，调用方是玩家。插件的 `game-voice.say` 是入口的方法（`visible_to = []`），页面不能直接调。
#[tauri::command]
pub async fn game_voice_try_say(app: AppHandle, text: String) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("text 不能是空的".into());
    }
    crate::foundation::output::game_voice::say(&app, text, Caller::Player)
        .await
        .map(|reply| reply.content)
}

/// 以前那条推送的 id（老清单 `[[pushes]]`）。
const OLD_PUSH: &str = "said";

/// 玩家关过以前的推送“她对队友说了”时记的一笔。
pub(crate) const PUSH_OFF_NOTE: &str = "游戏语音的“她对队友说了”卡片成了自带的自动化“替你说了一句以后留一张卡片”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉";

/// 插件的数据目录（插件桥给插件的，`HostConfig::home`）。
pub(crate) fn data_dir(home: &Path) -> PathBuf {
    home.join("plugins").join(ID).join("data")
}

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(settings: &mut Settings, home: &Path) -> (bool, Vec<String>) {
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let plan = upgrade::plan(&mut entry.enabled, &mut entry.settings);
    let mut changed = plan.changed;
    let mut notes = plan.notes;
    if let Some(on) = entry.pushes.remove(OLD_PUSH) {
        changed = true;
        if !on {
            notes.push(PUSH_OFF_NOTE.into());
        }
    }
    if !plan.remembered.is_empty() {
        let data = data_dir(home);
        if remembered::path(&data).exists() {
            kotone_core::log::log(
                "升级（ADR 072）：游戏语音已经记着原来的默认麦克风，以前的那份不覆盖",
            );
        } else if let Err(error) = remembered::save(&data, &plan.remembered) {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：没能记下游戏语音改之前的默认麦克风：{error}"
            ));
        }
    }
    (changed, notes)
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
            (true, vec![PUSH_OFF_NOTE.to_string()])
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
