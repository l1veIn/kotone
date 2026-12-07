//! 游戏语音插件自己的设置（清单 `[settings]`，配置目录里的 `plugin.game-voice.*`，ADR 066 / 073）：混不混入玩家的麦克风、哪个麦克风、
//! 音量、变声预设 / 音高微调 / 本地耳返试听。开关就是插件开关（开着 = 转发开着）。以前存在 `plugins.game-voice.settings` 的
//! `includeMic` / `micDeviceId` / `micGain`（更早是 config.json 的 `voiceChat` 段）升级时换成前三个字段（[`crate::upgrade`]）；记下的
//! 原来的默认麦克风和变声器运行时持久化（`data/changer.json`）在插件数据目录里（[`crate::remembered`]）。

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::changer::{ChangerConfig, ChangerPreset, MAX_PITCH_SEMITONES, MIN_PITCH_SEMITONES};
use crate::rvc::ChangerMode;

/// 真麦克风音量上限（百分比）。
pub const MAX_MIC_GAIN: u16 = 400;
/// 设置字段：混入我的麦克风。
pub const INCLUDE_MIC: &str = "include_mic";
/// 设置字段：我的麦克风（`default` 或设备名）。
pub const MIC_DEVICE: &str = "mic_device";
/// 设置字段：我的麦克风音量（百分比）。
pub const MIC_GAIN: &str = "mic_gain";
/// 设置字段：变声模式（`off` / `dsp` / `rvc`）。
pub const CHANGER_MODE: &str = "changer_mode";
/// 设置字段：变声预设。
pub const CHANGER_PRESET: &str = "changer_preset";
/// 设置字段：音高微调（半音）。
pub const CHANGER_PITCH: &str = "changer_pitch";
/// 设置字段：本地耳返试听。
pub const CHANGER_MONITOR: &str = "changer_monitor";
/// [`MIC_DEVICE`] 的默认值：跟随 Windows 默认录音设备。
pub const DEFAULT_MIC: &str = "default";
/// 数据目录中持久化变声器状态的文件名。
pub const CHANGER_FILE: &str = "changer.json";

#[derive(Debug, Clone, PartialEq)]
pub struct VoiceChatConfig {
    /// 混入玩家自己的麦克风（关掉 = 虚拟麦克风里只有她的声音）。
    pub include_mic: bool,
    /// 真麦克风：设备名，`default` = 系统默认录音设备（但不能是 CABLE Output）。
    pub mic_device_id: String,
    /// 真麦克风音量，百分比 0–400。
    pub mic_gain: u16,
    /// 实时变声器设置（预设、音高微调、本地耳返）。
    pub changer: ChangerConfig,
}

impl Default for VoiceChatConfig {
    fn default() -> Self {
        Self {
            include_mic: true,
            mic_device_id: DEFAULT_MIC.into(),
            mic_gain: 100,
            changer: ChangerConfig::default(),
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
        if let Some(mode) = values
            .get(CHANGER_MODE)
            .and_then(Value::as_str)
            .and_then(ChangerMode::from_id)
        {
            config.changer.mode = mode;
        }
        if let Some(preset) = values
            .get(CHANGER_PRESET)
            .and_then(Value::as_str)
            .and_then(ChangerPreset::from_id)
        {
            config.changer.preset = preset;
        }
        if let Some(pitch) = values
            .get(CHANGER_PITCH)
            .and_then(Value::as_f64)
            .filter(|p| p.is_finite())
        {
            let clamped = (pitch as f32).clamp(MIN_PITCH_SEMITONES, MAX_PITCH_SEMITONES);
            config.changer.pitch_semitones = if clamped == 0.0 { 0.0 } else { clamped };
        }
        if let Some(monitor) = values.get(CHANGER_MONITOR).and_then(Value::as_bool) {
            config.changer.monitor = monitor;
        }
        config
    }

    /// 设置表里是否显式包含变声器字段。
    pub fn has_changer_settings(values: &Map<String, Value>) -> bool {
        values.contains_key(CHANGER_MODE)
            || values.contains_key(CHANGER_PRESET)
            || values.contains_key(CHANGER_PITCH)
            || values.contains_key(CHANGER_MONITOR)
    }

    /// 真麦克风音量（倍数）。
    pub fn mic_gain_factor(&self) -> f32 {
        f32::from(self.mic_gain.min(MAX_MIC_GAIN)) / 100.0
    }
}

pub fn changer_path(data: &Path) -> PathBuf {
    data.join(CHANGER_FILE)
}

/// 从插件数据目录读取 `data/changer.json`（没有或损坏时返回 `None`）。
pub fn load_changer(data: &Path) -> Option<ChangerConfig> {
    let text = std::fs::read_to_string(changer_path(data)).ok()?;
    let mut cfg: ChangerConfig = serde_json::from_str(&text).ok()?;
    cfg.pitch_semitones = cfg.sanitized_pitch();
    cfg.rvc = cfg.rvc.sanitized();
    Some(cfg)
}

/// 将变声器状态写入 `data/changer.json`。
pub fn save_changer(data: &Path, config: &ChangerConfig) -> Result<(), String> {
    std::fs::create_dir_all(data).map_err(|e| format!("建不了 {}：{e}", data.display()))?;
    let clean = ChangerConfig {
        mode: config.mode,
        preset: config.preset,
        pitch_semitones: config.sanitized_pitch(),
        monitor: config.monitor,
        rvc: config.rvc.sanitized(),
    };
    let text = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
    std::fs::write(changer_path(data), text).map_err(|e| format!("写不进 changer.json：{e}"))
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

    #[test]
    fn changer_settings_parse_and_persist_cleanly() {
        let c = read(json!({
            "changer_preset": "loli",
            "changer_pitch": 2.5,
            "changer_monitor": true
        }));
        assert_eq!(c.changer.preset, ChangerPreset::Loli);
        assert_eq!(c.changer.pitch_semitones, 2.5);
        assert!(c.changer.monitor);

        // 越界钳位、未知预设回退默认
        let c2 = read(json!({
            "changer_preset": "unknown",
            "changer_pitch": 50.0,
            "changer_monitor": "yes"
        }));
        assert_eq!(c2.changer.preset, ChangerPreset::Off);
        assert_eq!(c2.changer.pitch_semitones, 12.0);
        assert!(!c2.changer.monitor);

        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_changer(dir.path()), None);
        save_changer(dir.path(), &c.changer).unwrap();
        assert_eq!(load_changer(dir.path()), Some(c.changer));
    }
}
