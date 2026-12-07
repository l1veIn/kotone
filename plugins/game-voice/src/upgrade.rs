//! 升级到 0.2.0（ADR 072 搬迁表，ADR 068 第 4 步 3b）：以前的游戏语音设置换成这个插件的设置。以前本体读配置时做的那一段
//! （`kotone_core::settings` 的 `migrate_voice_chat_json`）挪到这里，外壳启动时调（`crates/` 不依赖插件）。
//!
//! 0.1.x 把游戏语音存在 config.json 顶层的 `voiceChat` 段（`enabled`、`includeMic`、`micDeviceId`、`micGain`、
//! `previousDefaultMic`、`previousCommunicationsMic`）；本体读配置时原样挪进 `plugins.game-voice.settings.voiceChat`
//! （`kotone_core::settings::park_retired_game_voice_json`，名字不变、程序不读）。0.2 rc 已经搬进插件：开关是
//! `plugins.game-voice.enabled`，其余是 `plugins.game-voice.settings` 下面的 camelCase 字段。[`plan`] 把这两种都换成：
//!
//! - **开关**：`voiceChat.enabled` → 插件开关（插件开关已经写了的不覆盖）。开着的照旧开着（插件开着 = 转发开着）。
//! - **混入我的麦克风、我的麦克风、音量**（`includeMic` / `micDeviceId` / `micGain`）→ `include_mic` / `mic_device` / `mic_gain`，
//!   **照搬**（不恢复默认：选好的麦克风、关掉的混入、调过的音量恢复默认会让已经能用的游戏语音突然不对——换了麦克风、把玩家
//!   关掉的自己的声音又送给队友、音量变了；待玩家定）。新字段已经有了的不覆盖；默认值不写。
//! - **记下的原来的默认麦克风**（`previousDefaultMic` / `previousCommunicationsMic`）不是设置，交给外壳写进插件数据目录
//!   （[`Plan::remembered`]，[`crate::remembered`]），“改回”照旧能用。
//! - 旧键都去掉（不留旧名，ADR 072），读不懂的值丢掉。只跑一次：换过以后没有旧键，再跑什么都不改（[`Plan::changed`] 是 false）。

use kotone_plugin::upgrade_note::Said;
use serde_json::{json, Map, Value};

use crate::config::{DEFAULT_MIC, INCLUDE_MIC, MAX_MIC_GAIN, MIC_DEVICE, MIC_GAIN};
use crate::remembered::Remembered;

/// 0.1.x 的 `voiceChat` 段（本体读配置时原样挪进插件设置的这个键下面）。
pub const OLD_SECTION: &str = "voiceChat";
/// 0.1 / rc 的字段（camelCase）。
pub const OLD_INCLUDE_MIC: &str = "includeMic";
pub const OLD_MIC_DEVICE: &str = "micDeviceId";
pub const OLD_MIC_GAIN: &str = "micGain";
pub const OLD_PREVIOUS_DEFAULT: &str = "previousDefaultMic";
pub const OLD_PREVIOUS_COMMUNICATIONS: &str = "previousCommunicationsMic";

/// 以前的推送开关 `plugins.game-voice.pushes.said`（“她对队友说了”）→ 玩家关过时“变了什么”里记的一笔。推送删了，成了自带的自动化
/// “替你说了一句以后留一张卡片”（默认开），开关本身不搬（自动化的实例这时还没记下来）。外壳照通用的搬法去掉开关、记这一笔（第 4 步
/// 9e-1 从外壳挪来，一字没改）。
pub const PUSH_OFF_NOTES: &[(&str, &str)] = &[(
    "said",
    "开黑语音的“她对队友说了”卡片成了自带的自动化“替你说了一句以后留一张卡片”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉",
)];

/// 升级这一次要做的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// 插件的开关或设置改了：要存盘。
    pub changed: bool,
    /// 给“0.2.0 变了什么”那一页的几笔。
    pub notes: Vec<Said>,
    /// 记下的原来的默认麦克风（外壳写进插件数据目录的 `default-mic.json`；已经有那个文件的不覆盖）。
    pub remembered: Remembered,
}

/// 改写插件的开关（`plugins.game-voice.enabled`）和存下的设置（`plugins.game-voice.settings`），返回这一次要做的。没有旧键什么都
/// 不改。
pub fn plan(enabled: &mut Option<bool>, stored: &mut Map<String, Value>) -> Plan {
    let mut plan = Plan::default();
    // 0.1.x 的 `voiceChat` 段：开关给插件开关，其余字段并进来（已经有的不覆盖），下面和 rc 的一起换名字
    if let Some(old) = stored.remove(OLD_SECTION) {
        plan.changed = true;
        if let Value::Object(mut old) = old {
            if let Some(Value::Bool(on)) = old.remove("enabled") {
                enabled.get_or_insert(on);
            }
            for (key, value) in old {
                stored.entry(key).or_insert(value);
            }
        }
    }
    let mut carried = false;
    if let Some(old) = stored.remove(OLD_INCLUDE_MIC) {
        plan.changed = true;
        if let Some(on) = old.as_bool() {
            carried |= !on;
            if !on {
                stored.entry(INCLUDE_MIC).or_insert(json!(false));
            }
        }
    }
    if let Some(old) = stored.remove(OLD_MIC_DEVICE) {
        plan.changed = true;
        if let Some(device) = old
            .as_str()
            .map(str::trim)
            .filter(|d| !d.is_empty() && *d != DEFAULT_MIC)
        {
            carried = true;
            stored.entry(MIC_DEVICE).or_insert(json!(device));
        }
    }
    if let Some(old) = stored.remove(OLD_MIC_GAIN) {
        plan.changed = true;
        if let Some(gain) = old.as_f64().filter(|g| g.is_finite()) {
            let gain = gain.round().clamp(0.0, f64::from(MAX_MIC_GAIN)) as u64;
            if gain != 100 {
                carried = true;
                stored.entry(MIC_GAIN).or_insert(json!(gain));
            }
        }
    }
    let text = |v: Option<Value>| {
        v.and_then(|v| v.as_str().map(str::trim).map(str::to_string))
            .filter(|s| !s.is_empty())
    };
    let previous = stored.remove(OLD_PREVIOUS_DEFAULT);
    let communications = stored.remove(OLD_PREVIOUS_COMMUNICATIONS);
    if previous.is_some() || communications.is_some() {
        plan.changed = true;
        plan.remembered = Remembered {
            previous_default_mic: text(previous),
            previous_communications_mic: text(communications),
        };
    }
    if carried {
        plan.notes.push(Said::carried(
            "开黑语音的设置照旧（混入我的麦克风、我的麦克风、音量）：现在在「插件」→「开黑语音」→「设置」，也能在配置里搜 plugin.game-voice",
        ));
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(enabled: Option<bool>, stored: Value) -> (Option<bool>, Map<String, Value>, Plan) {
        let mut enabled = enabled;
        let mut stored = stored.as_object().unwrap().clone();
        let plan = plan(&mut enabled, &mut stored);
        (enabled, stored, plan)
    }

    /// 以前本体的 `old_voice_chat_moves_into_the_game_voice_plugin`（kotone-core，第 4 步 3b 搬来）：0.1.x 的 `voiceChat` 段（本体
    /// 读配置时原样挪进 `plugins.game-voice.settings.voiceChat`）升上来——开关给插件开关、混入 / 音量照搬（换成清单的字段名）、
    /// 记下的原来的默认麦克风交给数据目录；旧版里关着的插件也关着、没有别的字段；新字段已经有了旧字段不覆盖。断言和原来一一对应。
    #[test]
    fn old_voice_chat_moves_into_the_game_voice_plugin() {
        let (enabled, settings, plan) = run(
            None,
            json!({"voiceChat": {"enabled":true,"includeMic":false,"micGain":150,"previousDefaultMic":"{0.0.1}"}}),
        );
        assert_eq!(enabled, Some(true));
        assert_eq!(settings[INCLUDE_MIC], false);
        assert_eq!(settings[MIC_GAIN], 150);
        assert_eq!(
            plan.remembered.previous_default_mic.as_deref(),
            Some("{0.0.1}")
        );
        assert!(!settings.contains_key("enabled"));
        assert!(plan.changed);
        let text = serde_json::to_string(&settings).unwrap();
        assert!(!text.contains("voiceChat"), "{text}");
        assert!(!text.contains("previousDefaultMic"), "{text}");

        // 旧版里关着（默认）：插件也关着
        let (enabled, settings, plan) = run(None, json!({"voiceChat": {"enabled": false}}));
        assert_eq!(enabled, Some(false));
        assert!(settings.is_empty());
        assert!(plan.notes.is_empty(), "什么都没改过：不记“变了什么”");

        // 新字段已经有了：旧字段不覆盖
        let (enabled, settings, _) = run(
            Some(false),
            json!({"voiceChat": {"enabled": true, "micGain": 150}, "micGain": 80}),
        );
        assert_eq!(enabled, Some(false));
        assert_eq!(settings[MIC_GAIN], 80);

        // 没有旧字段：什么都不改
        let (enabled, settings, plan) = run(None, json!({}));
        assert_eq!((enabled, settings.is_empty()), (None, true));
        assert_eq!(plan, Plan::default());
    }

    /// 0.2 rc 存的 camelCase 字段：换成清单的字段名，照搬（选好的麦克风不恢复默认），默认值不写；记一笔“照旧”；再跑一次什么都
    /// 不改（只跑一次）。
    #[test]
    fn rc_settings_are_renamed_and_carried_over_once() {
        let (enabled, settings, plan) = run(
            Some(true),
            json!({"includeMic": true, "micDeviceId": "麦克风 (USB Audio)", "micGain": 100, "previousCommunicationsMic": "{0.0.2}"}),
        );
        assert_eq!(enabled, Some(true), "开着的照旧开着");
        assert_eq!(
            settings,
            json!({"mic_device": "麦克风 (USB Audio)"})
                .as_object()
                .unwrap()
                .clone()
        );
        assert_eq!(
            plan.remembered,
            Remembered {
                previous_default_mic: None,
                previous_communications_mic: Some("{0.0.2}".into()),
            }
        );
        assert_eq!(plan.notes.len(), 1);
        assert!(plan.changed);
        let mut again = settings.clone();
        let mut on = enabled;
        assert_eq!(super::plan(&mut on, &mut again), Plan::default());
        assert_eq!(again, settings);

        // 音量超了按上限、读不懂的丢掉、跟随默认的不写
        let (_, settings, _) = run(
            None,
            json!({"micGain": 9000, "includeMic": "x", "micDeviceId": "default"}),
        );
        assert_eq!(
            settings,
            json!({"mic_gain": 400}).as_object().unwrap().clone()
        );
    }
}
