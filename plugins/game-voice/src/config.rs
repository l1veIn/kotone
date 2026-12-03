//! 游戏语音插件自己的设置（清单 `[settings]`，配置目录里的 `plugin.game-voice.*`，ADR 066 / 073）：混不混入玩家的麦克风、哪个麦克风、
//! 音量。开关就是插件开关（开着 = 转发开着）。以前存在 `plugins.game-voice.settings` 的 `includeMic` / `micDeviceId` / `micGain`
//! （更早是 config.json 的 `voiceChat` 段）升级时换成这三个字段（[`crate::upgrade`]）；记下的原来的默认麦克风不是设置，在插件数据
//! 目录里（[`crate::remembered`]）。

use serde_json::{Map, Value};

/// 真麦克风音量上限（百分比）。
pub const MAX_MIC_GAIN: u16 = 400;
/// 设置字段：混入我的麦克风。
pub const INCLUDE_MIC: &str = "include_mic";
/// 设置字段：我的麦克风（`default` 或设备名）。
pub const MIC_DEVICE: &str = "mic_device";
/// 设置字段：我的麦克风音量（百分比）。
pub const MIC_GAIN: &str = "mic_gain";
/// [`MIC_DEVICE`] 的默认值：跟随 Windows 默认录音设备。
pub const DEFAULT_MIC: &str = "default";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceChatConfig {
    /// 混入玩家自己的麦克风（关掉 = 虚拟麦克风里只有她的声音）。
    pub include_mic: bool,
    /// 真麦克风：设备名，`default` = 系统默认录音设备（但不能是 CABLE Output）。
    pub mic_device_id: String,
    /// 真麦克风音量，百分比 0–400。
    pub mic_gain: u16,
}

impl Default for VoiceChatConfig {
    fn default() -> Self {
        Self {
            include_mic: true,
            mic_device_id: DEFAULT_MIC.into(),
            mic_gain: 100,
        }
    }
}

impl VoiceChatConfig {
    /// 从插件设置读（宿主给的短名 → 值；没有的、读不懂的字段按默认，不让整份设置作废）。
    pub fn from_settings(values: &Map<String, Value>) -> Self {
        let mut config = Self::default();
        if let Some(on) = values.get(INCLUDE_MIC).and_then(Value::as_bool) {
            config.include_mic = on;
        }
        if let Some(device) = values
            .get(MIC_DEVICE)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            config.mic_device_id = device.to_string();
        }
        if let Some(gain) = values
            .get(MIC_GAIN)
            .and_then(Value::as_f64)
            .filter(|g| g.is_finite())
        {
            config.mic_gain = gain.round().clamp(0.0, f64::from(u16::MAX)) as u16;
        }
        config
    }

    /// 真麦克风音量（倍数）。
    pub fn mic_gain_factor(&self) -> f32 {
        f32::from(self.mic_gain.min(MAX_MIC_GAIN)) / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(v: Value) -> VoiceChatConfig {
        VoiceChatConfig::from_settings(v.as_object().unwrap())
    }

    /// 第 4 步 3b：设置从 `plugins.game-voice.settings` 的 camelCase 字段换成清单 `[settings]` 的短名（`include_mic` / `mic_device` /
    /// `mic_gain`），断言照旧：没存过的是默认（混入、跟随默认、100%），音量超了按上限算，读不懂的值不让整份设置作废。
    #[test]
    fn old_configs_get_the_off_defaults_and_unknown_gain_is_capped() {
        let c = read(json!({}));
        assert_eq!(c, VoiceChatConfig::default());
        assert!(c.include_mic);
        let c = read(json!({"mic_gain": 9000}));
        assert_eq!(c.mic_gain_factor(), 4.0);
        // 读不懂的值不让整份设置作废
        let c = read(json!({"mic_gain": "loud"}));
        assert_eq!(c, VoiceChatConfig::default());
        let c = read(json!({"include_mic": false, "x": 1}));
        assert!(!c.include_mic);
        assert_eq!(read(json!({"mic_device": "  "})).mic_device_id, DEFAULT_MIC);
    }
}
