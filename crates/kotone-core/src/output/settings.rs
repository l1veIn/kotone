//! 输出的设置（ADR 061 第 5 期，`config.json` 的 `output.*`）：回答方式（语音 / 弹幕）、弹幕的样子、悬浮窗（气泡、小窗）、
//! 覆盖层的避让区（ADR 074，`output.overlay`，[`crate::overlay::OverlayConfig`]）。
//! 以前挂在伙伴的设置下（`assistant.defaultDelivery`、`assistant.danmaku*`、`assistant.bubble`）；读旧配置时照旧位置的值
//! 迁过来（`crate::upgrade::move_output_settings`，玩家看到的不变）。界面位置照旧在角色页「交互」。
//!
//! 声音（语音引擎、声音、音量、语速）不在这里：用当前会话的角色的声音（锚点“当前会话”），引擎和音量语速照旧在
//! `assistant.*`。

use crate::overlay::OverlayConfig;
use crate::reminders::DeliveryKind;

/// `output.*`。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutputConfig {
    /// 提醒和她的回答没说用语音还是弹幕时用的方式（界面上叫“回答方式”）。
    pub default_delivery: Vec<DeliveryKind>,
    /// 弹幕的样子。
    pub danmaku: DanmakuConfig,
    /// 悬浮窗（字段名是只有对话气泡时起的）。
    pub bubble: BubbleConfig,
    /// 覆盖层（ADR 074）：避让区（全局的、按游戏的）。默认没有；空的不写进 `config.json`。界面待玩家定。读的时候宽容
    /// （写坏的丢掉、记日志，`crate::overlay::model::lenient`）；存的时候这次改到了才严格查（`crate::overlay::model::check_patch`），
    /// 所以不在 [`OutputConfig::validate`] 里。
    #[serde(
        skip_serializing_if = "OverlayConfig::is_empty",
        deserialize_with = "crate::overlay::model::lenient"
    )]
    pub overlay: OverlayConfig,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            default_delivery: vec![DeliveryKind::Voice, DeliveryKind::Danmaku],
            danmaku: DanmakuConfig::default(),
            bubble: BubbleConfig::default(),
            overlay: OverlayConfig::default(),
        }
    }
}

/// 弹幕的样子（`output.danmaku`）：从右往左飘，按距离和速度算时间。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DanmakuConfig {
    pub speed_px_per_sec: u32,
    pub font_size: u32,
    /// 离屏幕上边多远（逻辑像素，CSS px）。
    pub top_offset_px: u32,
    /// `#RRGGBB`。
    pub color: String,
    /// 带不带她的表情（[`DANMAKU_EMOTES`]）。
    pub emote: String,
}

impl Default for DanmakuConfig {
    fn default() -> Self {
        Self {
            speed_px_per_sec: 160,
            font_size: 32,
            top_offset_px: 120,
            color: "#FFFFFF".into(),
            emote: "none".into(),
        }
    }
}

/// 弹幕能带的表情。
pub const DANMAKU_EMOTES: &[&str] = &["none", "hello", "cheering", "pointing", "amazed"];

/// 对话气泡放在屏幕哪个角。不认识的值按右下角处理。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BubbleCorner {
    BottomLeft,
    TopRight,
    TopLeft,
    #[default]
    #[serde(other)]
    BottomRight,
}

/// 悬浮窗（ADR 043 D6）：她在听、在想、在说，插件推送的一行（气泡），推送的卡片（小窗）。设置在 `output.bubble`（ADR 061
/// 第 5 期从 `assistant.bubble` 挪过来）；字段名是只有对话气泡时起的，不改：`enabled` = 显示悬浮窗；`corner` / `offset_y` = 没拖过时摆在哪个角、离边多远；
/// 玩家拖过就用 `position`。回答默认不再走弹幕。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BubbleConfig {
    pub enabled: bool,
    pub corner: BubbleCorner,
    /// 离屏幕上下边缘再挪开多少逻辑像素（避开小地图等）。
    pub offset_y: u32,
    /// 回答同时用弹幕显示。
    pub also_danmaku: bool,
    /// 玩家把悬浮窗拖到的地方（新字段，缺省 null = 没拖过，摆在 `corner` 上）。“位置还原”就是把它改回 null。
    pub position: Option<FloatingPosition>,
    /// 气泡停留多久（秒，从最后一次变化算；鼠标停在上面、她在听 / 在想 / 在说时不走）。新字段，缺省 3（rc.14 试玩：
    /// “气泡类消息 3 秒就可以了”）。
    pub bubble_seconds: u32,
    /// 聊天小窗停留多久（秒，同上）。新字段，缺省 5（“默认小窗显示 5 秒”）。
    pub mini_seconds: u32,
    /// 聊天小窗多宽（逻辑像素，不算头像）。新字段，缺省 360（原来固定的宽度）。2026-11-28 玩家：“可以允许用户设置小窗口的尺寸”。
    pub mini_width: u32,
    /// 聊天小窗最高占游戏所在那块屏工作区（去掉任务栏）高度的百分之几。新字段，缺省 75（rc.16 的上限）。不管设多少，
    /// 连同头像、边距都不超出工作区（`floating/mod.rs` 再夹一次）。
    pub mini_max_height_percent: u32,
}

/// 悬浮窗拖到的地方，按屏幕工作区（去掉任务栏）记，换一块屏幕、换分辨率照样用：窗口的哪个角（`corner`，拖完时窗口在
/// 工作区的哪一块就是哪个角）贴在工作区里的哪一点（`x` / `y`，从工作区左上角量，单位是工作区宽 / 高的万分之一）。
/// 窗口从这个角往另外三边长：气泡和小窗大小不同，这个角不动。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FloatingPosition {
    pub corner: BubbleCorner,
    pub x: u32,
    pub y: u32,
}

impl FloatingPosition {
    /// 万分之一（`x` / `y` 的单位）。
    pub const SCALE: u32 = 10_000;
}

pub const BUBBLE_OFFSET_RANGE: std::ops::RangeInclusive<u32> = 0..=800;
/// 气泡停留的缺省秒数。
pub const DEFAULT_BUBBLE_SECONDS: u32 = 3;
/// 聊天小窗停留的缺省秒数。
pub const DEFAULT_MINI_SECONDS: u32 = 5;
/// 气泡、聊天小窗停留的秒数范围（设置页给 2–15 / 3–30 几档，她照玩家的话改也在这个范围里）。
pub const FLOATING_STAY_RANGE_SECONDS: std::ops::RangeInclusive<u32> = 1..=60;
/// 聊天小窗缺省多宽（逻辑像素）。
pub const DEFAULT_MINI_WIDTH: u32 = 360;
/// 聊天小窗宽度的范围（设置页给 320–540 几档，她照玩家的话改也在这个范围里）。
pub const MINI_WIDTH_RANGE: std::ops::RangeInclusive<u32> = 280..=640;
/// 聊天小窗缺省最高占工作区高度的百分之几。
pub const DEFAULT_MINI_MAX_HEIGHT_PERCENT: u32 = 75;
/// 聊天小窗最高的百分比范围（设置页给 40 / 55 / 75 / 90 几档）。
pub const MINI_MAX_HEIGHT_PERCENT_RANGE: std::ops::RangeInclusive<u32> = 30..=95;

impl Default for BubbleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            corner: BubbleCorner::default(),
            offset_y: 0,
            also_danmaku: false,
            position: None,
            bubble_seconds: DEFAULT_BUBBLE_SECONDS,
            mini_seconds: DEFAULT_MINI_SECONDS,
            mini_width: DEFAULT_MINI_WIDTH,
            mini_max_height_percent: DEFAULT_MINI_MAX_HEIGHT_PERCENT,
        }
    }
}

impl OutputConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.default_delivery.is_empty() || self.default_delivery.len() > 2 {
            return Err("默认回答方式需选择语音、弹幕或两者".into());
        }
        if self.default_delivery.len() == 2 && self.default_delivery[0] == self.default_delivery[1]
        {
            return Err("默认回答方式不能重复".into());
        }
        self.danmaku.validate()?;
        self.bubble.validate()
    }
}

impl DanmakuConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(40..=600).contains(&self.speed_px_per_sec) {
            return Err("弹幕速度必须在 40 到 600 像素/秒之间".into());
        }
        if !(16..=72).contains(&self.font_size) {
            return Err("弹幕字号必须在 16 到 72 之间".into());
        }
        if self.top_offset_px > 2_160 {
            return Err("弹幕距顶部必须在 0 到 2160 像素之间".into());
        }
        if self.color.len() != 7
            || !self.color.starts_with('#')
            || !self.color[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("弹幕颜色必须为 #RRGGBB 格式".into());
        }
        if !DANMAKU_EMOTES.contains(&self.emote.as_str()) {
            return Err("请选择内置琴音表情".into());
        }
        Ok(())
    }
}

impl BubbleConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !BUBBLE_OFFSET_RANGE.contains(&self.offset_y) {
            return Err("悬浮窗离边缘的距离必须在 0 到 800 之间".into());
        }
        if self
            .position
            .is_some_and(|p| p.x > FloatingPosition::SCALE || p.y > FloatingPosition::SCALE)
        {
            return Err("悬浮窗拖到的位置 x / y 必须在 0 到 10000 之间（工作区的万分之一）".into());
        }
        if !FLOATING_STAY_RANGE_SECONDS.contains(&self.bubble_seconds) {
            return Err("悬浮窗气泡停留的时间必须在 1 到 60 秒之间".into());
        }
        if !FLOATING_STAY_RANGE_SECONDS.contains(&self.mini_seconds) {
            return Err("悬浮窗聊天小窗停留的时间必须在 1 到 60 秒之间".into());
        }
        if !MINI_WIDTH_RANGE.contains(&self.mini_width) {
            return Err("悬浮窗聊天小窗的宽度必须在 280 到 640 之间（逻辑像素）".into());
        }
        if !MINI_MAX_HEIGHT_PERCENT_RANGE.contains(&self.mini_max_height_percent) {
            return Err("悬浮窗聊天小窗最高占屏幕高度的百分比必须在 30 到 95 之间".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(json: serde_json::Value) -> OutputConfig {
        serde_json::from_value(json).unwrap()
    }

    /// 以前在 `assistant.rs`（`config_defaults_and_bounds` 里回答方式那一条、`older_settings_keep_voice_preferences_and_gain_scrolling_defaults`
    /// 里滚动的默认值），跟着设置挪过来。
    #[test]
    fn defaults_and_delivery_bounds() {
        let config = output(serde_json::json!({}));
        assert_eq!(config, OutputConfig::default());
        assert_eq!(
            config.default_delivery,
            vec![DeliveryKind::Voice, DeliveryKind::Danmaku]
        );
        config.validate().unwrap();
        // 没写弹幕滚动那几项的旧配置：拿到滚动的默认值
        let older = output(serde_json::json!({"danmaku": {"color": "#FFFFFF"}}));
        assert_eq!(older.danmaku.speed_px_per_sec, 160);
        assert_eq!(older.danmaku.top_offset_px, 120);
        assert_eq!(older.danmaku.color, "#FFFFFF");
        older.validate().unwrap();
        for bad in [
            serde_json::json!([]),
            serde_json::json!(["voice", "voice"]),
            serde_json::json!(["voice", "danmaku", "voice"]),
        ] {
            assert!(output(serde_json::json!({"defaultDelivery": bad}))
                .validate()
                .is_err());
        }
        output(serde_json::json!({"defaultDelivery": ["danmaku"]}))
            .validate()
            .unwrap();
    }

    #[test]
    fn invalid_danmaku_appearance_cannot_be_saved() {
        for patch in [
            serde_json::json!({"speedPxPerSec":0}),
            serde_json::json!({"speedPxPerSec":601}),
            serde_json::json!({"fontSize":15}),
            serde_json::json!({"fontSize":73}),
            serde_json::json!({"topOffsetPx":2161}),
            serde_json::json!({"color":"#FFFFFG"}),
            serde_json::json!({"color":"颜色"}),
            serde_json::json!({"color":"red; background: black"}),
            serde_json::json!({"emote":"../../file"}),
        ] {
            assert!(output(serde_json::json!({ "danmaku": patch }))
                .validate()
                .is_err());
        }
    }

    #[test]
    fn danmaku_top_offset_preserves_exact_values_and_rejects_invalid_pixels() {
        for offset in [0, 1, 120, 2_160] {
            let config = output(serde_json::json!({"danmaku": {"topOffsetPx": offset}}));
            config.validate().unwrap();
            assert_eq!(config.danmaku.top_offset_px, offset);
            assert_eq!(
                serde_json::to_value(config).unwrap()["danmaku"]["topOffsetPx"],
                offset
            );
        }
        for offset in [serde_json::json!(-1), serde_json::json!(12.5)] {
            assert!(serde_json::from_value::<OutputConfig>(
                serde_json::json!({"danmaku": {"topOffsetPx": offset}})
            )
            .is_err());
        }
    }

    /// 悬浮窗停留多久（rc.14 试玩）：新字段，旧配置没有时气泡 3 秒、小窗 5 秒；1–60 秒以外不收。
    #[test]
    fn floating_stay_times_are_new_fields_with_short_defaults() {
        let old = output(serde_json::json!({
            "bubble": {"enabled": true, "corner": "top-left", "offsetY": 120, "alsoDanmaku": false}
        }));
        assert_eq!(old.bubble.bubble_seconds, DEFAULT_BUBBLE_SECONDS);
        assert_eq!(old.bubble.mini_seconds, DEFAULT_MINI_SECONDS);
        assert_eq!((DEFAULT_BUBBLE_SECONDS, DEFAULT_MINI_SECONDS), (3, 5));
        assert_eq!(old.bubble.corner, BubbleCorner::TopLeft);
        old.validate().unwrap();
        let json = serde_json::to_value(&old).unwrap();
        assert_eq!(json["bubble"]["bubbleSeconds"], 3);
        assert_eq!(json["bubble"]["miniSeconds"], 5);
        for (bubble, mini, ok) in [(1, 60, true), (15, 30, true), (0, 5, false), (3, 61, false)] {
            let mut config = OutputConfig::default();
            config.bubble.bubble_seconds = bubble;
            config.bubble.mini_seconds = mini;
            assert_eq!(config.validate().is_ok(), ok, "{bubble} / {mini}");
        }
    }

    /// 聊天小窗的大小（2026-11-28 玩家）：新字段，旧配置没有时是原来的样子（宽 360、最高 75%）；范围以外不收。
    #[test]
    fn mini_size_is_new_fields_defaulting_to_the_old_look() {
        let old = output(serde_json::json!({
            "bubble": {"enabled": true, "corner": "bottom-right", "offsetY": 0, "alsoDanmaku": false, "miniSeconds": 8}
        }));
        assert_eq!(old.bubble.mini_width, 360);
        assert_eq!(old.bubble.mini_max_height_percent, 75);
        assert_eq!(old.bubble.mini_seconds, 8);
        old.validate().unwrap();
        let json = serde_json::to_value(&old).unwrap();
        assert_eq!(json["bubble"]["miniWidth"], 360);
        assert_eq!(json["bubble"]["miniMaxHeightPercent"], 75);
        for (width, percent, ok) in [
            (280, 30, true),
            (640, 95, true),
            (540, 90, true),
            (279, 75, false),
            (641, 75, false),
            (360, 29, false),
            (360, 96, false),
        ] {
            let mut config = OutputConfig::default();
            config.bubble.mini_width = width;
            config.bubble.mini_max_height_percent = percent;
            assert_eq!(config.validate().is_ok(), ok, "{width} / {percent}");
        }
    }

    /// 避让区（ADR 074）挂在 `output.overlay`：默认没有、不写进配置（玩家的 config.json 和以前一样）；写坏了的读的时候丢掉，
    /// 别的输出设置照常读（存的时候的严格检查在 `overlay::model::check_patch`）。
    #[test]
    fn avoid_zones_live_under_output_and_bad_ones_are_dropped() {
        let config = OutputConfig::default();
        assert!(config.overlay.is_empty());
        assert!(serde_json::to_value(&config)
            .unwrap()
            .get("overlay")
            .is_none());
        let with = output(serde_json::json!({"overlay": {"gameAvoidZones": {"lol": [
            {"id": "minimap", "space": "game", "rect": [0.82, 0.72, 1.0, 1.0]}
        ]}}}));
        with.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&with).unwrap()["overlay"]["gameAvoidZones"]["lol"][0]["id"],
            "minimap"
        );
        let bad = output(
            serde_json::json!({"danmaku": {"fontSize": 40}, "overlay": {"avoidZones": [
                {"id": "minimap", "space": "screen", "rect": [0.82, 0.72, 0.5, 1.0]}
            ]}}),
        );
        assert!(bad.overlay.is_empty(), "坏的丢掉");
        assert_eq!(bad.danmaku.font_size, 40, "别的照常读");
        bad.validate().unwrap();
        let not_an_object = output(serde_json::json!({"overlay": 7, "danmaku": {"fontSize": 41}}));
        assert!(not_an_object.overlay.is_empty());
        assert_eq!(not_an_object.danmaku.font_size, 41);
    }

    /// 悬浮窗的其余检查（离边距离、拖到的位置）照以前。
    #[test]
    fn bubble_offset_and_position_bounds() {
        let mut config = OutputConfig::default();
        config.bubble.offset_y = 801;
        assert!(config.validate().is_err());
        config.bubble.offset_y = 800;
        config.validate().unwrap();
        config.bubble.position = Some(FloatingPosition {
            corner: BubbleCorner::TopLeft,
            x: 10_001,
            y: 0,
        });
        assert!(config.validate().is_err());
    }
}
