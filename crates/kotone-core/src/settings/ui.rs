//! 界面、侧边栏、音效提示与诊断记录配置段（config.json 的 `ui` / `soundFeedback` / `diagnostics`）。

use super::default_true;

/// 诊断记录开关（config.json `diagnostics` 段）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsConfig {
    /// 是否写入流程事件。默认 true。
    #[serde(default = "default_true")]
    pub recording: bool,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self { recording: true }
    }
}

/// 桌面壳 UI 状态（config.json `ui` 段）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiConfig {
    /// 新用户的首启向导是否完成。
    #[serde(default)]
    pub first_run_completed: bool,
    /// app 启动后自动进入 Running（warmup 引擎 + 注册热键 + 显示悬浮窗）；默认 false
    #[serde(default)]
    pub auto_start: bool,
    /// 用户在新版本弹窗里选了「不再提醒」：启动时不再自动弹出（关于页仍可手动检查，也可重新打开）。
    #[serde(default)]
    pub update_prompt_disabled: bool,
    /// 左侧栏页面的顺序和隐藏（ADR 034 第六节）。空 = 默认。新字段，旧版本会忽略。
    #[serde(default)]
    pub sidebar: SidebarConfig,
    /// 左侧栏底部的固定位置给哪个插件的小页面（ADR 066 第 3 期，插件清单 `[sidebar]`）：玩家在插件的设置里选的插件 id。
    /// 空（默认）、或选的插件没开 / 没有小页面 = 给先开的那个。新字段，旧版本会忽略。
    #[serde(default)]
    pub sidebar_app: String,
    /// 聊天页“准备好了吗”里点过“就用这个键”（ADR 054 第 4 条：呼叫键还是默认的时候，玩家说了就用它，这一行才算 ✓）。
    /// 新字段，旧配置没有 = 没点过。
    #[serde(default)]
    pub call_key_chosen: bool,
}

/// 左侧栏（config.json `ui.sidebar`，ADR 034 第六节）：页面 id 的顺序（在各自的分组里排）和隐藏的页面。
/// 不认识的 id 忽略；新加的页面按默认位置出现；“设置”（`advanced`）不能隐藏（前端保证，这里也不信任）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarConfig {
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub hidden: Vec<String>,
}

/// 不能隐藏的页面：设置（藏了就回不来了）。
pub const SIDEBAR_ALWAYS_SHOWN: &[&str] = &["advanced"];

impl SidebarConfig {
    /// 保存前整理：去重、去空、太长的不要，“设置”不能隐藏。
    pub fn normalize(&mut self) {
        fn clean(ids: &mut Vec<String>) {
            let mut seen = std::collections::HashSet::new();
            ids.retain(|id| {
                let id = id.trim();
                !id.is_empty() && id.len() <= 40 && seen.insert(id.to_string())
            });
            ids.truncate(40);
        }
        clean(&mut self.order);
        clean(&mut self.hidden);
        self.hidden
            .retain(|id| !SIDEBAR_ALWAYS_SHOWN.contains(&id.as_str()));
    }
}

/// 录音/发送音效提示（config.json `soundFeedback` 段）。
///
/// 面向不开悬浮窗/全屏游戏场景：开始监听时播放「录制音」（上扬），
/// 消息发送成功时播放「发送音」（下沉）。录制音与发送音独立开关、
/// 独立音量、各自从 3 个内置音效中选择（soundId），未来各自支持自定义上传。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundFeedbackConfig {
    #[serde(default)]
    pub record: SoundFeedbackItemConfig,
    #[serde(default)]
    pub send: SoundFeedbackItemConfig,
}

impl Default for SoundFeedbackConfig {
    fn default() -> Self {
        Self {
            record: SoundFeedbackItemConfig::default(),
            send: SoundFeedbackItemConfig {
                sound_id: "fall".into(),
                ..SoundFeedbackItemConfig::default()
            },
        }
    }
}

/// 单个音效（录制/发送）配置
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundFeedbackItemConfig {
    /// 是否启用（默认 true）
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 音量百分比 0-100（默认 60；使用时 clamp 后转增益）
    #[serde(default = "default_sound_feedback_volume")]
    pub volume: u8,
    /// 内置音效 id（rise/ding-up/chirp-up | fall/knock/ding-down；默认 rise）
    #[serde(default = "default_record_sound_id")]
    pub sound_id: String,
}

impl Default for SoundFeedbackItemConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 60,
            sound_id: "rise".into(),
        }
    }
}

fn default_sound_feedback_volume() -> u8 {
    SoundFeedbackItemConfig::default().volume
}

fn default_record_sound_id() -> String {
    SoundFeedbackItemConfig::default().sound_id
}
