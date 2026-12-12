//! 输出的设置（ADR 061 第 5 期，`config.json` 的 `output.*`）：回答方式（语音 / 弹幕）、弹幕的样子、悬浮窗（气泡、小窗）、
//! 覆盖层的避让区（ADR 074，`output.overlay`，[`crate::overlay::OverlayConfig`]）、说话队列的参数（ADR 073，`output.speech`，
//! 配置目录里是 `kotone.output.speech.*`，不在设置页上，[`speech_entries`]）。
//! 以前挂在伙伴的设置下（`assistant.defaultDelivery`、`assistant.danmaku*`、`assistant.bubble`）；读旧配置时照旧位置的值
//! 迁过来（`crate::upgrade::move_output_settings`，玩家看到的不变）。界面位置照旧在角色页「交互」。
//!
//! 声音（语音引擎、声音、音量、语速）不在这里：用当前会话的角色的声音（锚点“当前会话”），引擎和音量语速照旧在
//! `assistant.*`。

use crate::output::DeliveryKind;
use crate::overlay::OverlayConfig;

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
    /// 说话队列的参数（ADR 073 第 1 期从写死的常量开放成配置）。新字段，缺省和以前写死的一样。
    pub speech: SpeechSettings,
    /// 主聊天页局内轻流水的收纳方式（新字段，缺省 `live` = 实时收纳）。
    #[serde(default)]
    pub chat_stream_fold: ChatStreamFold,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            default_delivery: vec![DeliveryKind::Voice, DeliveryKind::Danmaku],
            danmaku: DanmakuConfig::default(),
            bubble: BubbleConfig::default(),
            overlay: OverlayConfig::default(),
            speech: SpeechSettings::default(),
            chat_stream_fold: ChatStreamFold::default(),
        }
    }
}

/// 主聊天页局内轻流水的收纳方式（`output.chatStreamFold`）。不认识的值按实时收纳处理。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatStreamFold {
    /// 稍后收纳：当前最底部的流水保持展开，出现新对话或大卡片后自动折叠之前的连续轻流水。
    AfterTurn,
    /// 全部展开：不自动折叠。
    Expand,
    /// 隐藏轻流水：主聊天流隐藏轻流水提醒，仅保留对话、大卡片与带操作按钮的卡片。
    Hide,
    /// 实时收纳（默认）：聊天流里连续的轻流水自动折叠，最底部仅露最新 2 条。
    #[default]
    #[serde(other)]
    Live,
}

/// 说话队列的参数（`output.speech`，配置目录 `kotone.output.speech.*`，ADR 073“地基硬编码参数借此开放为配置”）。缺省就是
/// ADR 061 以来写死的那几个数（[`crate::output::SpeechQueueConfig::default`]），玩家听到的不变。改了马上生效（宿主把新的
/// 换进说话队列）。不在设置页上（常用 = false），由搜索和伙伴调。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpeechSettings {
    /// 达到这个紧急度、且严格高于正在念的那条时，可以打断它（1–3）。
    pub interrupt_min_urgency: u8,
    /// 低紧急度的提醒先等多久，凑一起合并（毫秒，0–3000）。
    pub merge_window_ms: u32,
    /// 一次最多合并几条（1–6）。
    pub merge_max_items: u32,
    /// 别人的话最多排几条（2–20），再多丢最不要紧、最早的。
    pub queue_max_len: u32,
}

/// `interrupt_min_urgency` 的范围。
pub const INTERRUPT_MIN_URGENCY_RANGE: std::ops::RangeInclusive<u8> = 1..=3;
/// `merge_window_ms` 的范围。
pub const MERGE_WINDOW_MS_RANGE: std::ops::RangeInclusive<u32> = 0..=3_000;
/// `merge_max_items` 的范围。
pub const MERGE_MAX_ITEMS_RANGE: std::ops::RangeInclusive<u32> = 1..=6;
/// `queue_max_len` 的范围。
pub const QUEUE_MAX_LEN_RANGE: std::ops::RangeInclusive<u32> = 2..=20;

impl Default for SpeechSettings {
    fn default() -> Self {
        let queue = crate::output::SpeechQueueConfig::default();
        Self {
            interrupt_min_urgency: queue.interrupt_min_urgency,
            merge_window_ms: queue.merge_window.as_millis() as u32,
            merge_max_items: queue.merge_max_items as u32,
            queue_max_len: queue.queue_max_len as u32,
        }
    }
}

impl SpeechSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !INTERRUPT_MIN_URGENCY_RANGE.contains(&self.interrupt_min_urgency) {
            return Err("说话队列的打断门槛必须在 1 到 3 之间".into());
        }
        if !MERGE_WINDOW_MS_RANGE.contains(&self.merge_window_ms) {
            return Err("说话队列的合并等待窗口必须在 0 到 3000 毫秒之间".into());
        }
        if !MERGE_MAX_ITEMS_RANGE.contains(&self.merge_max_items) {
            return Err("说话队列一次最多合并的条数必须在 1 到 6 之间".into());
        }
        if !QUEUE_MAX_LEN_RANGE.contains(&self.queue_max_len) {
            return Err("说话队列最多排的条数必须在 2 到 20 之间".into());
        }
        Ok(())
    }

    /// 换成说话队列的参数（超出范围的夹回范围里：手改 `config.json` 写坏了也不至于让队列不说话）。其余几项（玩家一直在说话
    /// 时等多久、合并以后最多多少字、最近的输出记几条）照 [`crate::output::SpeechQueueConfig::default`]。
    pub fn queue_config(&self) -> crate::output::SpeechQueueConfig {
        let clamp = |v: u32, r: &std::ops::RangeInclusive<u32>| v.clamp(*r.start(), *r.end());
        crate::output::SpeechQueueConfig {
            interrupt_min_urgency: self.interrupt_min_urgency.clamp(
                *INTERRUPT_MIN_URGENCY_RANGE.start(),
                *INTERRUPT_MIN_URGENCY_RANGE.end(),
            ),
            merge_window: std::time::Duration::from_millis(u64::from(clamp(
                self.merge_window_ms,
                &MERGE_WINDOW_MS_RANGE,
            ))),
            merge_max_items: clamp(self.merge_max_items, &MERGE_MAX_ITEMS_RANGE) as usize,
            queue_max_len: clamp(self.queue_max_len, &QUEUE_MAX_LEN_RANGE) as usize,
            ..crate::output::SpeechQueueConfig::default()
        }
    }
}

/// 读 `config.json` 时把 `output.speech` 里超出范围的数夹回范围（小数取整）。手改写坏了的不夹的话，之后玩家每次存设置
/// 都过不了 [`SpeechSettings::validate`]（存的是整份）；`u8` 装不下的数还会让整份配置读不进来、被当成坏的恢复默认。不是数的
/// 不动（照别的字段一样由读配置的校验管）。返回夹了哪几项。
pub fn clamp_speech_json(user: &mut serde_json::Value) -> Vec<&'static str> {
    let Some(speech) = user
        .get_mut("output")
        .and_then(|o| o.get_mut("speech"))
        .and_then(|s| s.as_object_mut())
    else {
        return Vec::new();
    };
    let ranges: [(&'static str, u32, u32); 4] = [
        (
            "interruptMinUrgency",
            u32::from(*INTERRUPT_MIN_URGENCY_RANGE.start()),
            u32::from(*INTERRUPT_MIN_URGENCY_RANGE.end()),
        ),
        (
            "mergeWindowMs",
            *MERGE_WINDOW_MS_RANGE.start(),
            *MERGE_WINDOW_MS_RANGE.end(),
        ),
        (
            "mergeMaxItems",
            *MERGE_MAX_ITEMS_RANGE.start(),
            *MERGE_MAX_ITEMS_RANGE.end(),
        ),
        (
            "queueMaxLen",
            *QUEUE_MAX_LEN_RANGE.start(),
            *QUEUE_MAX_LEN_RANGE.end(),
        ),
    ];
    let mut clamped = Vec::new();
    for (name, min, max) in ranges {
        let Some(value) = speech.get_mut(name) else {
            continue;
        };
        let Some(number) = value.as_f64() else {
            continue;
        };
        let fixed = number.round().clamp(f64::from(min), f64::from(max)) as u32;
        let fixed = serde_json::Value::from(fixed);
        if *value != fixed {
            *value = fixed;
            clamped.push(name);
        }
    }
    clamped
}

/// 说话队列的四项在配置目录里的样子（`kotone.output.speech.*`；地基的模块自己登记，ADR 073）。不在设置页上、不算常用，
/// 改了马上生效。
pub fn speech_entries() -> Vec<crate::config::registry::Entry> {
    use crate::config::registry::{settings_key, Entry};
    use crate::config::{Effect, FieldKind, FieldSpec};
    let defaults = SpeechSettings::default();
    let tags = |extra: &[&str]| -> Vec<String> {
        ["推送", "提醒", "频率", "语音", "说话队列"]
            .iter()
            .chain(extra)
            .map(|t| t.to_string())
            .collect()
    };
    let field = |path: &str,
                 label: &str,
                 description: &str,
                 default: u32,
                 min: u32,
                 max: u32,
                 extra: &[&str]| {
        Entry::settings(
            path,
            FieldSpec {
                key: settings_key(path),
                kind: FieldKind::Number,
                label: label.into(),
                description: description.into(),
                options: Vec::new(),
                default: Some(default.into()),
                required: false,
                min: Some(f64::from(min)),
                max: Some(f64::from(max)),
                show_if: None,
                group: None,
                common: false,
                tags: tags(extra),
                effect: Effect::Immediate,
            },
            None,
        )
    };
    vec![
        field(
            "output.speech.interruptMinUrgency",
            "打断正在说的话的紧急度门槛",
            "1–3，缺省 2。新来的一句提醒紧急度达到它、而且比正在念的那句更紧急时，打断正在念的那句（被打断的不再重念，能改弹幕的改弹幕）。只有紧急度低于它的提醒才先等一会儿、和同一批来的合并成一句（见 kotone.output.speech.merge_window_ms）；设成 1 = 没有低于它的，提醒都不等也不合并。调高了更少打断、合并得更多，要紧的提醒可能晚一点才说；调低了更容易打断。她自己的话不会被提醒打断。",
            u32::from(defaults.interrupt_min_urgency),
            u32::from(*INTERRUPT_MIN_URGENCY_RANGE.start()),
            u32::from(*INTERRUPT_MIN_URGENCY_RANGE.end()),
            &["打断", "紧急"],
        ),
        field(
            "output.speech.mergeWindowMs",
            "低紧急度提醒合并等待",
            "毫秒，0–3000，缺省 300。紧急度低于打断门槛（kotone.output.speech.interrupt_min_urgency）的提醒先等这么久，同一批来的合并成一句念；达到门槛的不等。调大了更容易合并、提醒更少更集中，但每条晚一点说；0 = 不等，来了就说（前面有话在念时排着的几条，轮到时照样合并）。",
            defaults.merge_window_ms,
            *MERGE_WINDOW_MS_RANGE.start(),
            *MERGE_WINDOW_MS_RANGE.end(),
            &["合并", "等待", "太吵", "刷屏"],
        ),
        field(
            "output.speech.mergeMaxItems",
            "一次最多合并几条",
            "1–6，缺省 3。合并时一句里最多放几条提醒（只合并紧急度低于打断门槛的）；1 = 不合并。调大了一句更长、总条数更少。",
            defaults.merge_max_items,
            *MERGE_MAX_ITEMS_RANGE.start(),
            *MERGE_MAX_ITEMS_RANGE.end(),
            &["合并", "太吵", "刷屏"],
        ),
        field(
            "output.speech.queueMaxLen",
            "提醒最多排几条",
            "2–20，缺省 8。插件、自动化这些要说的话最多排几条，再多就丢掉最不要紧、最早来的那条（能改弹幕的改弹幕）。调小了扎堆时丢得更多、更安静；调大了说得更全，但旧提醒可能过时才轮到。",
            defaults.queue_max_len,
            *QUEUE_MAX_LEN_RANGE.start(),
            *QUEUE_MAX_LEN_RANGE.end(),
            &["排队", "队列", "丢弃", "太吵"],
        ),
    ]
}

/// 弹幕的样子（`output.danmaku`）：从右往左飘，按距离和速度算时间。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DanmakuConfig {
    pub speed_px_per_sec: u32,
    pub font_size: u32,
    /// 文字、描边和表情整体的不透明度，10–100%。
    pub opacity_percent: u32,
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
            opacity_percent: 100,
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

/// 悬浮窗聊天小窗里的卡片显示模式（`output.bubble.cardMode`）。不认识的值按完整内容处理。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleCardMode {
    /// 仅显示摘要：小窗里不放卡片内容，只显示一句摘要，最省内存。
    Summary,
    /// 完整内容（默认）：小窗里正常渲染插件卡片的紧凑视图。
    #[default]
    #[serde(other)]
    Full,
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
    /// 聊天小窗里的卡片显示模式（新字段，缺省 `full` = 完整内容；`summary` = 仅显示摘要，最省内存）。
    #[serde(default)]
    pub card_mode: BubbleCardMode,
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
            card_mode: BubbleCardMode::default(),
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
        self.bubble.validate()?;
        self.speech.validate()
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
        if !(10..=100).contains(&self.opacity_percent) {
            return Err("弹幕不透明度必须在 10% 到 100% 之间".into());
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
        assert_eq!(older.danmaku.opacity_percent, 100);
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
            serde_json::json!({"opacityPercent":9}),
            serde_json::json!({"opacityPercent":101}),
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
    fn danmaku_opacity_round_trips_integer_percentages() {
        for value in [10, 37, 100] {
            let config = output(serde_json::json!({"danmaku": {"opacityPercent": value}}));
            config.validate().unwrap();
            assert_eq!(config.danmaku.opacity_percent, value);
            assert_eq!(
                serde_json::to_value(config).unwrap()["danmaku"]["opacityPercent"],
                value
            );
        }
        assert!(serde_json::from_value::<OutputConfig>(
            serde_json::json!({"danmaku": {"opacityPercent": 37.5}})
        )
        .is_err());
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

    /// 说话队列的参数（ADR 073）：新字段，旧配置没有时和以前写死的一样（打断门槛 2、合并窗口 300 毫秒、最多合并 3 条、
    /// 最多排 8 条）；范围以外不收；换成队列的参数时夹回范围里。
    #[test]
    fn speech_settings_default_to_the_old_constants() {
        let old = output(serde_json::json!({"danmaku": {"fontSize": 40}}));
        assert_eq!(old.speech, SpeechSettings::default());
        assert_eq!(
            old.speech,
            SpeechSettings {
                interrupt_min_urgency: 2,
                merge_window_ms: 300,
                merge_max_items: 3,
                queue_max_len: 8,
            }
        );
        assert_eq!(
            old.speech.queue_config(),
            crate::output::SpeechQueueConfig::default()
        );
        let json = serde_json::to_value(&old).unwrap();
        assert_eq!(json["speech"]["mergeWindowMs"], 300);
        assert_eq!(json["speech"]["interruptMinUrgency"], 2);
        for (speech, ok) in [
            (
                serde_json::json!({"interruptMinUrgency": 1, "mergeWindowMs": 0, "mergeMaxItems": 1, "queueMaxLen": 2}),
                true,
            ),
            (
                serde_json::json!({"interruptMinUrgency": 3, "mergeWindowMs": 3000, "mergeMaxItems": 6, "queueMaxLen": 20}),
                true,
            ),
            (serde_json::json!({"interruptMinUrgency": 0}), false),
            (serde_json::json!({"interruptMinUrgency": 4}), false),
            (serde_json::json!({"mergeWindowMs": 3001}), false),
            (serde_json::json!({"mergeMaxItems": 0}), false),
            (serde_json::json!({"mergeMaxItems": 7}), false),
            (serde_json::json!({"queueMaxLen": 1}), false),
            (serde_json::json!({"queueMaxLen": 21}), false),
        ] {
            let config = output(serde_json::json!({ "speech": speech }));
            assert_eq!(config.validate().is_ok(), ok, "{speech}");
        }
        let wild = SpeechSettings {
            interrupt_min_urgency: 9,
            merge_window_ms: 99_999,
            merge_max_items: 0,
            queue_max_len: 100,
        };
        let queue = wild.queue_config();
        assert_eq!(queue.interrupt_min_urgency, 3);
        assert_eq!(queue.merge_window, std::time::Duration::from_millis(3_000));
        assert_eq!(queue.merge_max_items, 1);
        assert_eq!(queue.queue_max_len, 20);
    }

    /// 聊天轻流水收纳方式（`output.chatStreamFold`）与小窗卡片显示模式（`output.bubble.cardMode`）：
    /// 旧配置缺省时自动落到 `live` 与 `full`，四种 / 两种枚举值可无损往返，未知值宽容回落默认。
    #[test]
    fn chat_stream_fold_and_bubble_card_mode_defaults_and_roundtrip() {
        let old = output(serde_json::json!({
            "bubble": {"enabled": true, "corner": "bottom-right", "offsetY": 0, "alsoDanmaku": false}
        }));
        assert_eq!(old.chat_stream_fold, ChatStreamFold::Live);
        assert_eq!(old.bubble.card_mode, BubbleCardMode::Full);
        old.validate().unwrap();
        let json = serde_json::to_value(&old).unwrap();
        assert_eq!(json["chatStreamFold"], "live");
        assert_eq!(json["bubble"]["cardMode"], "full");

        for (raw, expected) in [
            ("live", ChatStreamFold::Live),
            ("after_turn", ChatStreamFold::AfterTurn),
            ("expand", ChatStreamFold::Expand),
            ("hide", ChatStreamFold::Hide),
        ] {
            let parsed = output(serde_json::json!({"chatStreamFold": raw}));
            assert_eq!(parsed.chat_stream_fold, expected, "{raw}");
            assert_eq!(
                serde_json::to_value(&parsed).unwrap()["chatStreamFold"],
                raw
            );
            parsed.validate().unwrap();
        }
        assert_eq!(
            output(serde_json::json!({"chatStreamFold": "future_mode"})).chat_stream_fold,
            ChatStreamFold::Live
        );

        for (raw, expected) in [
            ("full", BubbleCardMode::Full),
            ("summary", BubbleCardMode::Summary),
        ] {
            let parsed = output(serde_json::json!({"bubble": {"cardMode": raw}}));
            assert_eq!(parsed.bubble.card_mode, expected, "{raw}");
            assert_eq!(
                serde_json::to_value(&parsed).unwrap()["bubble"]["cardMode"],
                raw
            );
            parsed.validate().unwrap();
        }
        assert_eq!(
            output(serde_json::json!({"bubble": {"cardMode": "future_mode"}}))
                .bubble
                .card_mode,
            BubbleCardMode::Full
        );
    }
}
