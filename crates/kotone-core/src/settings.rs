//! 用户配置读写：~/.kotone/config.json（docs/development.md §5.1、§5.4）
//!
//! 首次运行生成默认配置；缺失字段用默认值合并，保证向前兼容。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// 热键后端选择（docs/development.md §3.6）。
/// Windows 上 RegisterHotKey 在部分游戏前台不投递事件且不支持鼠标侧键，
/// LL 键鼠钩子（WH_KEYBOARD_LL + WH_MOUSE_LL）是主路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HotkeyBackend {
    /// Windows 优先 LL 钩子，安装失败回退 RegisterHotKey；非 Windows 恒 RegisterHotKey
    #[default]
    Auto,
    /// 强制 LL 键鼠钩子（普通键失败仍回退并记录日志）
    Llhook,
    /// 强制 RegisterHotKey（tauri-plugin-global-shortcut）
    Register,
}

/// 用户配置（字段与 docs/development.md §5.4 config.json 对应）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// 热键后端：auto（默认）/ llhook / register
    #[serde(default)]
    pub hotkey_backend: HotkeyBackend,
    pub audio_device_id: String,
    /// 按键录音或琴音倾听时暂时降低 Windows 默认播放设备的音量。
    #[serde(default)]
    pub lower_speaker_volume_while_listening: bool,
    /// 当前 STT 引擎 ID（由活动模型推导后回写，兼容旧配置/CLI）
    pub stt_engine: String,
    /// 当前活动模型 ID。空 = 仍按 sttEngine + engineOptions.model 推导。
    #[serde(default)]
    pub active_model_id: String,
    /// 按模型 id 存放的 configSchema 值（语言、连接 id 等）。密钥不进这里。
    #[serde(default)]
    pub model_configs: std::collections::HashMap<String, serde_json::Value>,
    /// 引擎专有配置项
    pub engine_options: serde_json::Value,
    pub language: String,
    /// 评测录档开关（默认关；需要留语料复现时手动开）
    pub eval_recording: bool,
    /// VAD 静音判停阈值（ms，ADR-007；呼叫的说一句就走、唤醒生效，默认 700，
    /// 使用时 clamp 到 vad::SILENCE_MS_RANGE）
    #[serde(default = "default_vad_silence_ms")]
    pub vad_silence_ms: u32,
    /// 启动时自动以管理员重启自身（ADR 044 D1：默认开，英雄联盟这类游戏是管理员权限，普通权限的 Kotone
    /// 在它们前台时热键收不到、打字被挡）。还没用现在的说法问过（[`Settings::admin_prompt_revision`]）时
    /// 先不重开，窗口里先说明再弹 UAC；防循环见 elevation::should_auto_elevate。
    #[serde(default = "default_true")]
    pub run_as_admin_on_start: bool,
    /// 停止全部自动化（应用级热键，runtime 未运行时也有效；默认 Ctrl+Shift+F12，留空 = 关闭）。
    #[serde(default = "default_automation_stop_hotkey")]
    pub automation_stop_hotkey: String,
    /// 「以管理员权限重启」启动提示：用户勾选「不再提示」后置 true，不再弹窗（默认 false）
    #[serde(default)]
    pub admin_prompt_dismissed: bool,
    /// 提权重启成功后的「启动时自动请求管理员权限」询问：用户勾选「不再提醒」
    /// 后置 true，不再弹窗（默认 false；与 admin_prompt_dismissed 独立，两段式提示各记各的）
    #[serde(default)]
    pub auto_admin_prompt_dismissed: bool,
    /// 管理员身份的说明（ADR 044 D1）用第几版的说法问过：0 = 没问过（新装的、以前点过“不再提示”的、以前就开着的
    /// 都是 0）。比 `elevation::ADMIN_PROMPT_REVISION` 小时启动先不以管理员身份重开，窗口里说明一句再弹 UAC；
    /// 玩家点「好」或「先不用」、或者在「设置 → 系统」里拨了开关，就记成现在的版本。上面两个“不再提示”只读不再写。
    #[serde(default)]
    pub admin_prompt_revision: u32,
    /// 识别历史记录（默认 capped/1000 条/不含音频；off = 零开销不记录）
    #[serde(default)]
    pub history: crate::history::HistoryConfig,
    /// 桌面壳 UI 状态（首启向导等；缺省合并默认 = 未完成的向导会弹一次）
    #[serde(default)]
    pub ui: UiConfig,
    /// 模型存储配置（自定义目录；默认空 = ~/.kotone/models）
    #[serde(default)]
    pub models: ModelsConfig,
    /// 模型下载源配置（镜像 / 代理，见 DownloadConfig）
    #[serde(default)]
    pub download: DownloadConfig,
    /// 录音/发送音效提示（见 SoundFeedbackConfig；默认开启，音量 60）
    #[serde(default)]
    pub sound_feedback: SoundFeedbackConfig,
    /// silero VAD 内部参数（ADR-007；one-shot/solo 生效）。
    /// 与 `vad_silence_ms`（判停阈值，SilenceStopTracker 用）独立——
    /// 这里控制 silero 模型的帧级判定灵敏度。默认对齐 kotone-stt vad.rs 原硬编码值。
    #[serde(default)]
    pub vad: VadConfig,
    /// 热词命中加分（默认 3.5；越高热词越易命中，也越容易把背景噪声
    /// 识别成热词。X-ASR 等引擎 recognizer 级配置，改后需「停止→启动」重建）
    #[serde(default = "default_hotwords_score")]
    pub hotwords_score: f32,
    /// STT 最终文本与预览/发送之间的后处理；默认开启内置「屏蔽词」流程。
    #[serde(default)]
    pub post_processing: crate::postprocess::PostProcessingConfig,
    /// 后处理在线连接目录（不含 API key）。缺省空列表，旧配置零行为变化。
    #[serde(default)]
    pub connections: Vec<crate::connection::Connection>,
    /// 诊断记录（流程事件）；默认开启。关闭后不再写入 events.jsonl。
    #[serde(default)]
    pub diagnostics: DiagnosticsConfig,
    /// 独立语音助手入口、AI 连接、声音。
    #[serde(default)]
    pub assistant: crate::assistant::AssistantConfig,
    /// 输出的设置（ADR 061 第 5 期）：回答方式、弹幕的样子、悬浮窗。以前在 `assistant.*`，读旧配置时迁过来
    /// （[`crate::upgrade::move_output_settings`]）。
    #[serde(default)]
    pub output: crate::output::settings::OutputConfig,
    /// 内置 Agent（琴音）：权限模式与规则、不交给 AI 的已保存自动化。新字段，缺省 = 默认规则。
    #[serde(default)]
    pub agent: crate::agent::AgentConfig,
    /// 本机 Agent 工具服务（默认关闭；修改后需重启桌面实例才生效，见 docs/tool-service.md）。
    #[serde(default)]
    pub tool_service: ToolServiceConfig,
    /// 文字识别（统一模型清单的 OCR 类别）：当前选用的 OCR 模型。
    #[serde(default)]
    pub ocr: OcrConfig,
    /// 联网搜索（统一模型清单的 search 类别，ADR 026）。新字段。
    #[serde(default)]
    pub search: SearchConfig,
    /// 内置浏览器（ADR 031）：开关（设置 → 浏览器，ADR 038）和玩家加的扩展。新字段，旧版本会忽略。
    #[serde(default)]
    pub browser: BrowserConfig,
    /// 插件（ADR 038）：每个插件一份设置，按插件 id（`plugins.lol.sources.client`）。新字段，旧版本会忽略。
    /// 旧的 `lol.enabled`（ADR 035）读进来时搬到 `plugins.lol.sources.client`（[`migrate_plugins_json`]）。
    #[serde(default)]
    pub plugins: std::collections::BTreeMap<String, PluginConfig>,
    /// 热键表（ADR 040 D8）：`hotkeys.bindings`，每条 键 + 命令，或者玩家自己加的（叫她带一句话、运行一条自动化，ADR 063
    /// 只剩两种）。新字段，旧版本会忽略；热键的旧字段（呼叫键、`automationStopHotkey`、快捷指令
    /// `assistant.companion.quickMessages`）是它的镜像，每次保存照表写全（[`crate::hotkey_bindings`]、
    /// [`crate::hotkey_custom`]：读旧写新、旧写法照样能改）。
    #[serde(default)]
    pub hotkeys: crate::hotkey_bindings::HotkeysConfig,
    /// 玩家按游戏改的方法（ADR 061“入口和方法”）：游戏配置 id → 入口（`game_chat.send` …）→ 方法 id（`keys`、`console`、
    /// `lol/client` …）。缺省空 = 照先后（专门插件 > 游戏库 > 内置默认）。这一期只有数据和判断，界面位置 ADR 069 定。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub game_methods: crate::output::method::MethodChoices,
}

/// 一个插件的设置（config.json `plugins.<id>`，ADR 038 D6）。没写的项按插件清单（`plugin.toml`）的默认。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfig {
    /// 插件开关；没写 = 清单的 `enabled_by_default`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// 插件里的数据开关（清单的 `sources`）；没写的按清单的默认。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sources: std::collections::BTreeMap<String, bool>,
    /// 插件自己的其余设置（插件自己解析，宿主原样存）。走插件桥的插件：清单 `[[settings.fields]]` 的值按短名存在这里
    /// （ADR 066 第 2 期；`secret` 不在这里，在凭据库）。
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// 上面 `settings` 是照清单 `[settings] version` 的第几版存的（ADR 066 第 2 期）：0 = 还没照清单存过。插件的清单升了版本，
    /// 宿主启动它之前先调它的 migrate。新字段，旧版本会忽略。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub settings_version: u32,
    /// 插件的内置推送开关（清单的 `[[pushes]]`，ADR 043 D4，插件页「设置 → 推送」）：玩家动过的才写；没写的按清单的
    /// 默认（规则在 `kotone-plugin-api` 的 `Manifest::push_switch_in`）。新字段，旧版本会忽略。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pushes: std::collections::BTreeMap<String, bool>,
    /// 插件的“风险和许可”弹窗看过第几版（ADR 043 D8）：0 = 没看过。比界面的版本（`lib/plugins.ts` 的 `RISK_REVISION`）
    /// 小时，第一次打开有风险的开关、或者有风险的开关默认开着而第一次打开插件页，弹一次；弹出来就记成现在的版本。
    /// 只是提示，不管任何开关。新字段，旧版本会忽略。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub risk_seen: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Settings {
    /// 插件开着没有：设置里写了按设置，没写按清单的默认。
    pub fn plugin_enabled(&self, id: &str, by_default: bool) -> bool {
        self.plugins
            .get(id)
            .and_then(|p| p.enabled)
            .unwrap_or(by_default)
    }

    /// 插件里的某个数据开关开着没有（插件本身关着时也算关）。
    pub fn plugin_source_enabled(&self, id: &str, source: &str, by_default: bool) -> bool {
        self.plugins
            .get(id)
            .and_then(|p| p.sources.get(source).copied())
            .unwrap_or(by_default)
    }

    /// 玩家给插件的某条推送设的开关（`plugins.<id>.pushes.<推送>`）；没动过是 None（按清单的默认，ADR 043 D4）。
    pub fn plugin_push(&self, id: &str, push: &str) -> Option<bool> {
        self.plugins
            .get(id)
            .and_then(|p| p.pushes.get(push).copied())
    }
}

/// 内置浏览器（config.json `browser` 段，ADR 031）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserConfig {
    /// 内置浏览器开着没有（设置 → 浏览器，ADR 038 “怎么定的”；默认开）。关着时右侧栏没有“网页”、
    /// 开着的网页都关掉，她的工具清单里没有 `browser.*`。新字段：旧配置没有它时按开着读。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 玩家加的扩展：已解压的 Chrome / Edge 扩展文件夹（WebView2 只支持这种，没有应用商店）。
    /// 界面上叫“扩展”，不叫插件（插件是她身上的本事，ADR 038）。
    #[serde(default)]
    pub extensions: Vec<BrowserExtensionConfig>,
    /// 浏览器没开着时删掉的扩展（WebView2 给的扩展 id），下次打开浏览器时卸掉。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_uninstall: Vec<String>,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            extensions: Vec::new(),
            pending_uninstall: Vec::new(),
        }
    }
}

/// 一个扩展（Chrome / Edge 扩展）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserExtensionConfig {
    /// Kotone 自己的编号（插件文件夹路径的哈希），界面和命令用。
    #[serde(default)]
    pub id: String,
    /// 插件文件夹（里面有 manifest.json）。
    #[serde(default)]
    pub path: String,
    /// 插件名（manifest 里的 name）。
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// WebView2 装好后给的插件 id（装过才有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_id: Option<String>,
}

/// OCR 模型选择（config.json `ocr` 段）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrConfig {
    /// 当前 OCR 模型 ID（统一模型清单 `category=ocr`）。空 = 自动：按清单推荐顺序取第一个
    /// 已就绪的本地模型；都没有时为“未选择”。不会自动改用在线模型。
    #[serde(default)]
    pub active_model_id: String,
}

/// 联网搜索的选择（config.json `search` 段）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchConfig {
    /// 统一模型清单 `category=search` 的 ID。空 = 自动：有 DeepSeek 连接就用 DeepSeek 联网搜索，
    /// 否则不联网；`off` = 明确关掉。
    #[serde(default)]
    pub active_model_id: String,
}

/// 本机工具服务开关（config.json `toolService` 段）。
///
/// 只有显式开启时，桌面实例才在 127.0.0.1 随机端口上启动带会话凭证的工具服务。
/// 不提供固定端口或外网监听选项。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolServiceConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 工具服务的 OCR 后端配置（M2）。
    #[serde(default)]
    pub ocr: ToolOcrConfig,
}

/// 工具服务 OCR 配置（config.json `toolService.ocr` 段）。
///
/// 在线 OCR 默认关闭：只有用户显式指定一条已有连接（API key 仍在系统凭据库）后，
/// `deepseek-ocr` 后端才会就绪；Agent 不能通过参数改选其他连接或端点。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolOcrConfig {
    /// 用于 DeepSeek 在线 OCR 的连接 ID；None = 不启用在线 OCR（不会外发图像）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deepseek_connection_id: Option<String>,
}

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

/// 模型存储配置（config.json `models` 段）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsConfig {
    /// 自定义模型目录；空 = 默认 ~/.kotone/models
    #[serde(default)]
    pub dir: String,
}

/// silero VAD 内部参数（config.json `vad` 段；ADR-007）。
/// 与 `vad_silence_ms`（判停阈值，SilenceStopTracker 用）独立。
/// 默认值 = kotone-stt vad.rs 原硬编码值。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VadConfig {
    /// 语音判定阈值（0.1–0.9，默认 0.5）。调高 → 更严格（背景噪声更难
    /// 被判成语音）；调低 → 更宽松、更容易误判。
    #[serde(default = "default_vad_threshold")]
    pub threshold: f32,
    /// 最短语音时长 ms（20–500，默认 50）。拉长可过滤短促噪声突发。
    #[serde(default = "default_vad_min_speech_ms")]
    pub min_speech_ms: u32,
    /// 最短静音时长 ms（20–500，默认 50）。
    #[serde(default = "default_vad_min_silence_ms")]
    pub min_silence_ms: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            threshold: default_vad_threshold(),
            min_speech_ms: default_vad_min_speech_ms(),
            min_silence_ms: default_vad_min_silence_ms(),
        }
    }
}

fn default_vad_threshold() -> f32 {
    0.5
}

fn default_vad_min_speech_ms() -> u32 {
    50
}

fn default_vad_min_silence_ms() -> u32 {
    50
}

/// 热词命中加分默认值（Sherpa 官方示例常用强度；SessionConfig 与
/// settings.hotwords_score 的共同真源，改动需两侧同步）
pub fn default_hotwords_score() -> f32 {
    3.5
}

/// 下载源选择（config.json `download.source`）。
/// 大模型优先使用 ModelScope 国内镜像，其他资源仍可使用 HF / GitHub 镜像。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadSource {
    /// ModelScope / 其他镜像优先，失败后自动回退官方源（默认）
    #[default]
    Auto,
    /// 只用官方源（huggingface.co / github.com）
    Official,
    /// 只用镜像（ModelScope / hf-mirror.com / ghProxy），不回退
    Mirror,
}

/// 模型下载配置（config.json `download` 段）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadConfig {
    /// 下载源：auto（默认）/ official / mirror
    #[serde(default)]
    pub source: DownloadSource,
    /// GitHub 加速代理前缀（默认 https://ghfast.top/）。
    /// 此类公益代理稳定性无保障、可能随时失效，故做成可配置项：
    /// 失效时换成其他可用前缀即可，无需升级版本。
    #[serde(default = "default_gh_proxy")]
    pub gh_proxy: String,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            source: DownloadSource::Auto,
            gh_proxy: default_gh_proxy(),
        }
    }
}

fn default_automation_stop_hotkey() -> String {
    "Ctrl+Shift+F12".into()
}

fn default_gh_proxy() -> String {
    "https://ghfast.top/".into()
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    /// 默认值对齐 docs/development.md §5.4 示例
    fn default() -> Self {
        Self {
            hotkey_backend: HotkeyBackend::Auto,
            audio_device_id: "default".into(),
            lower_speaker_volume_while_listening: false,
            stt_engine: "sherpa-streaming".into(),
            active_model_id: String::new(),
            model_configs: HashMap::new(),
            engine_options: serde_json::json!({
                "sherpa-streaming": { "provider": "cpu" }
            }),
            language: "zh".into(),
            eval_recording: false,
            vad_silence_ms: default_vad_silence_ms(),
            run_as_admin_on_start: true,
            automation_stop_hotkey: default_automation_stop_hotkey(),
            admin_prompt_dismissed: false,
            auto_admin_prompt_dismissed: false,
            admin_prompt_revision: 0,
            history: crate::history::HistoryConfig::default(),
            ui: UiConfig::default(),
            models: ModelsConfig::default(),
            download: DownloadConfig::default(),
            sound_feedback: SoundFeedbackConfig::default(),
            vad: VadConfig::default(),
            hotwords_score: default_hotwords_score(),
            post_processing: crate::postprocess::PostProcessingConfig::default(),
            connections: Vec::new(),
            diagnostics: DiagnosticsConfig::default(),
            assistant: crate::assistant::AssistantConfig::default(),
            output: Default::default(),
            agent: crate::agent::AgentConfig::default(),
            tool_service: ToolServiceConfig::default(),
            ocr: OcrConfig::default(),
            search: SearchConfig::default(),
            browser: BrowserConfig::default(),
            plugins: Default::default(),
            hotkeys: Default::default(),
            game_methods: Default::default(),
        }
    }
}

impl Settings {
    /// 呼叫她的键。她的连接和呼叫键只在 `assistant.connectionId` / `assistant.hotkey`（ADR 052）。
    pub fn call_hotkey(&self) -> &str {
        &self.assistant.hotkey
    }

    /// 她用的 API 连接。
    pub fn companion_connection_id(&self) -> &str {
        &self.assistant.connection_id
    }

    /// 琴音的 DeepSeek 连接：琴音正在用的（若是 DeepSeek）→ 第一条 DeepSeek 连接。
    /// DeepSeek 的语音识别、文字识别、语音合成没单独选连接时都用它（只配一个 DeepSeek 就能用全部功能）。
    pub fn deepseek_connection_id(&self) -> Option<String> {
        let is_deepseek = |c: &&crate::connection::Connection| {
            c.provider == "deepseek" || c.base_url.contains("api.deepseek.com")
        };
        let agent = self.assistant.connection_id.trim();
        self.connections
            .iter()
            .filter(is_deepseek)
            .find(|c| c.id == agent)
            .or_else(|| self.connections.iter().find(is_deepseek))
            .map(|c| c.id.clone())
    }

    /// 引擎专有项 + 当前活动模型的 configSchema 值。
    /// 旧家族 id 与新 I/O 引擎 id 的 engineOptions 会合并；活动模型 id 写入 `model`。
    pub fn session_options(&self, engine_id: &str) -> serde_json::Value {
        let canonical = crate::stt_ids::canonical_stt_engine(engine_id);
        let mut opts = serde_json::json!({});
        for key in crate::stt_ids::stt_engine_option_keys(engine_id)
            .iter()
            .copied()
            .chain(std::iter::once(engine_id))
            .chain(std::iter::once(canonical))
        {
            if let Some(extra) = self.engine_options.get(key) {
                merge_json_objects(&mut opts, extra);
            }
        }
        if !opts.is_object() {
            opts = serde_json::json!({});
        }
        let model_id = if !self.active_model_id.trim().is_empty() {
            self.active_model_id.clone()
        } else {
            opts.get("model")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string()
        };
        if let Some(cfg) = self.model_configs.get(&model_id) {
            if let (Some(base), Some(extra)) = (opts.as_object_mut(), cfg.as_object()) {
                for (k, v) in extra {
                    base.insert(k.clone(), v.clone());
                }
            }
        }
        if !model_id.is_empty() {
            if let Some(base) = opts.as_object_mut() {
                base.insert("model".into(), serde_json::json!(model_id));
            }
        }
        opts
    }
}

fn merge_json_objects(base: &mut serde_json::Value, extra: &serde_json::Value) {
    match (base.as_object_mut(), extra.as_object()) {
        (Some(dst), Some(src)) => {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        (None, Some(_)) => *base = extra.clone(),
        _ => {}
    }
}

/// 从当前 Settings 快照解析连接公开字段。密钥由后续凭据层补上。
pub struct SettingsConnectionResolver {
    settings: Arc<RwLock<Settings>>,
}

impl SettingsConnectionResolver {
    pub fn new(settings: Arc<RwLock<Settings>>) -> Self {
        Self { settings }
    }
}

impl crate::connection::ConnectionResolver for SettingsConnectionResolver {
    fn resolve(
        &self,
        connection_id: &str,
    ) -> Result<crate::connection::ResolvedConnection, String> {
        let id = connection_id.trim();
        if id.is_empty() {
            return Err("连接 ID 不能为空".into());
        }
        let settings = self.settings.read().unwrap();
        let found = settings
            .connections
            .iter()
            .find(|connection| connection.id == id)
            .ok_or_else(|| format!("未找到连接：{id}"))?;
        found.validate()?;
        Ok(crate::connection::ResolvedConnection::from_public(found))
    }
}

/// 默认静音判停阈值（ms）：`vadSilenceMs` 的缺省值（识别里的 `kotone_stt::hearing::vad::DEFAULT_SILENCE_MS` 照它）。
pub const DEFAULT_VAD_SILENCE_MS: u32 = 700;

fn default_vad_silence_ms() -> u32 {
    DEFAULT_VAD_SILENCE_MS
}

/// Kotone 用户数据目录：~/.kotone/
/// 环境变量：覆盖 Kotone 数据目录（默认 `~/.kotone`）。供 Agent 隔离运行与自动化测试使用；
/// 桌面端、CLI 与工具服务的描述文件目录都随之切换。
pub const HOME_ENV: &str = "KOTONE_HOME";

/// Kotone 数据目录：`KOTONE_HOME`，没设时是 `~/.kotone`。
///
/// 测试程序永远拿不到玩家真实的 `~/.kotone`：没设 `KOTONE_HOME` 的测试进程用自己的临时目录
/// （[`isolated_home`]）。以前一个夹具忘了关历史，每跑一次 `cargo test` 就往玩家的语音输入历史里
/// 追加一条“提醒”（2026-11-26 试玩讨论第九节）；这里兜底，哪个 crate 的测试都写不进去。
pub fn kotone_dir() -> PathBuf {
    isolated_home().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".kotone")
    })
}

/// 隔离的数据目录：设了 `KOTONE_HOME`（非空）就是它；没设但当前进程是测试程序，就是这个测试进程
/// 自己的临时目录；都不是时为 `None`（玩家真实的 `~/.kotone`）。凭据库的服务名也按它区分
/// （kotone-ai `secrets`），测试同样碰不到玩家存的 Key。
pub fn isolated_home() -> Option<PathBuf> {
    match std::env::var_os(HOME_ENV) {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => test_process_home().cloned(),
    }
}

/// 测试进程的数据目录：`<target>/tmp/kotone-test-home/<进程号>`（doctest 在系统临时目录下）。
/// 不是测试程序时为 `None`。整个进程只算一次，第一次用到时在 stderr 说一句。
///
/// 为什么看 exe 的位置：`cfg!(test)` 只在被测的那个 crate 里成立，管不到集成测试和别的 crate 的测试；
/// cargo feature 会合进 `cargo test` 顺手编出来的 `target/debug/kotone.exe`；`.cargo/config.toml` 的
/// `[env]` 连 `cargo run`（`pnpm dev`）也会改。cargo 的测试程序名字总带 16 位哈希，放在固定的地方
/// （nextest 跑的是同一批程序），`pnpm dev`、真机脚本跑的 `target/debug/kotone.exe` 和安装版都不在这些地方。
fn test_process_home() -> Option<&'static PathBuf> {
    static HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    HOME.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let tmp = test_binary_tmp(&exe, &std::env::temp_dir())?;
        let home = tmp
            .join("kotone-test-home")
            .join(std::process::id().to_string());
        // 进程号会被复用：先清掉上一个同号测试进程留下的，每次都从空目录开始（和 CI 上一样）。
        let _ = std::fs::remove_dir_all(&home);
        eprintln!(
            "kotone: 测试程序没设 {HOME_ENV}，数据目录用 {}（不碰真实的 ~/.kotone）",
            home.display()
        );
        Some(home)
    })
    .as_ref()
}

/// 认出 cargo 的测试程序，返回放测试数据的目录；不是测试程序返回 `None`。
/// - 旧布局：`<target>/<profile>/deps/<名字>-<16 位哈希>.exe` → `<target>/tmp`
/// - Cargo 1.100 起（build-dir 新布局，cargo#17354）：
///   `<target>/<profile>/build/<包>/<哈希>/out/<名字>-<哈希>.exe` → `<target>/tmp`
/// - doctest：rustdoc 编到 `<系统临时目录>/rustdoctest<随机>/` 里 → 系统临时目录
fn test_binary_tmp(exe: &Path, temp_dir: &Path) -> Option<PathBuf> {
    let parent = exe.parent()?;
    let parent_name = parent.file_name()?.to_str()?;
    if parent_name.starts_with("rustdoctest") {
        return Some(temp_dir.to_path_buf());
    }
    let stem = exe.file_stem()?.to_str()?;
    let (_, hash) = stem.rsplit_once('-')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let profile = match parent_name {
        "deps" => parent.parent()?,
        "out" => {
            let hash_dir = parent.parent()?;
            let build = hash_dir.parent()?.parent()?;
            if hash_dir.file_name()? != hash || build.file_name()? != "build" {
                return None;
            }
            build.parent()?
        }
        _ => return None,
    };
    Some(profile.parent()?.join("tmp"))
}

/// 配置文件（`~/.kotone/config.json`）。
pub fn config_path() -> PathBuf {
    kotone_dir().join("config.json")
}

/// 配置加载结果。损坏配置会被移动到 `.corrupt` 备份，并通过 `warning`
/// 交给桌面端显示；调用方不能再无声地用默认值覆盖原文件。
#[derive(Debug)]
pub struct SettingsLoadResult {
    pub settings: Settings,
    pub warning: Option<String>,
}

/// 串行化单进程内的配置修改，并保证磁盘写入、外部资源切换与内存发布按事务执行。
///
/// 外部资源（例如全局热键）无法和文件系统组成真正的原子事务，因此失败时会同时
/// 尝试恢复旧资源和旧配置；内存快照只会在全部步骤成功后发布。
pub struct SettingsRepository {
    current: Arc<RwLock<Settings>>,
    path: PathBuf,
    transaction: Mutex<()>,
}

impl SettingsRepository {
    pub fn new(current: Arc<RwLock<Settings>>) -> Self {
        Self::new_at(current, config_path())
    }

    pub fn new_at(current: Arc<RwLock<Settings>>, path: PathBuf) -> Self {
        Self {
            current,
            path,
            transaction: Mutex::new(()),
        }
    }

    pub fn snapshot(&self) -> Settings {
        self.current.read().unwrap().clone()
    }

    /// 仅修改配置的常用事务。
    pub fn update<M>(&self, mutate: M) -> Result<Settings, String>
    where
        M: FnOnce(&mut Settings) -> Result<(), String>,
    {
        self.update_with(mutate, |_, _| Ok(()), |_, _| Ok(()))
            .map(|(_, next, ())| next)
    }

    /// 带外部资源切换的配置事务。
    ///
    /// 顺序为：从最新内存快照构造 next → 写盘 next → apply → 发布 next。
    /// apply 失败时调用 rollback，并把磁盘恢复为 old；返回值同时携带 old/next，
    /// 便于调用方在提交后更新窗口等非关键 UI 副作用。
    pub fn update_with<M, A, R, T>(
        &self,
        mutate: M,
        apply: A,
        rollback: R,
    ) -> Result<(Settings, Settings, T), String>
    where
        M: FnOnce(&mut Settings) -> Result<(), String>,
        A: FnOnce(&Settings, &Settings) -> Result<T, String>,
        R: FnOnce(&Settings, &Settings) -> Result<(), String>,
    {
        let _transaction = self.transaction.lock().unwrap();
        let old = self.current.read().unwrap().clone();
        let mut next = old.clone();
        mutate(&mut next)?;
        // 热键：改了旧字段（旧写法）就改表，最后把旧字段照表写回（ADR 040 D8）
        next.reconcile_hotkeys(&old);
        save_to(&self.path, &next)?;

        let applied = match apply(&old, &next) {
            Ok(value) => value,
            Err(apply_error) => {
                let rollback_resource_error = rollback(&old, &next).err();
                let rollback_file_error = save_to(&self.path, &old).err();
                let mut message = format!("应用配置失败，已回滚: {apply_error}");
                if let Some(error) = rollback_resource_error {
                    message.push_str(&format!("；恢复外部资源失败: {error}"));
                }
                if let Some(error) = rollback_file_error {
                    message.push_str(&format!("；恢复配置文件失败: {error}"));
                }
                return Err(message);
            }
        };

        *self.current.write().unwrap() = next.clone();
        // 她的权限存在这里（「设置 → 权限」页改的就是它）：写回权限表文件里的副本（ADR 059，`permissions::store`）
        if old.agent.permissions != next.agent.permissions && self.path == config_path() {
            crate::permissions::store::sync_companion(&next.agent.permissions);
        }
        Ok((old, next, applied))
    }
}

/// 读取配置：文件不存在时生成默认配置并落盘（首次运行）；
/// 已存在时按默认值合并缺失字段（老版本配置向前兼容）。
pub fn load() -> Settings {
    load_with_diagnostic().settings
}

/// 桌面端启动使用：除配置外返回可直接展示给用户的恢复诊断。
pub fn load_with_diagnostic() -> SettingsLoadResult {
    load_from_with_diagnostic(&config_path())
}

/// 保存配置（原子写入：先写临时文件再重命名）
pub fn save(settings: &Settings) -> Result<(), String> {
    save_to(&config_path(), settings)
}

/// 从指定路径读取配置（测试可用临时目录）
pub fn load_from(path: &Path) -> Settings {
    load_from_with_diagnostic(path).settings
}

pub fn load_from_with_diagnostic(path: &Path) -> SettingsLoadResult {
    if !path.exists() {
        let defaults = Settings::default();
        // 首次运行落盘默认配置；失败不致命，下次启动再试
        let _ = save_to(path, &defaults);
        return SettingsLoadResult {
            settings: defaults,
            warning: None,
        };
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(error) => return recover_invalid_config(path, format!("读取失败: {error}")),
    };
    let user = match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(user) => user,
        Err(error) => return recover_invalid_config(path, format!("JSON 解析失败: {error}")),
    };
    remember_old_active_game(path, &user);
    match settings_from_file_json(user) {
        Ok(settings) => SettingsLoadResult {
            settings,
            warning: None,
        },
        Err(error) => recover_invalid_config(path, error),
    }
}

/// 以前设置里的“当前游戏配置”（`activeProfileId`，ADR 069 第 4 期删了，读的时候丢掉）：还没记过最近在玩的游戏时，照它记一次
/// （`known_games::LAST_PLAYED_FILE`，和配置文件同一个目录）——升级以后没在玩游戏时她照旧知道是哪个游戏（审查 3）。
fn remember_old_active_game(path: &Path, user: &serde_json::Value) {
    let (Some(id), Some(dir)) = (
        user.get(crate::upgrade::ACTIVE_PROFILE)
            .and_then(serde_json::Value::as_str),
        path.parent(),
    ) else {
        return;
    };
    if crate::known_games::last_played_in(dir).is_none() {
        crate::known_games::remember_played_in(dir, id);
    }
}

/// 文件里的 JSON → 设置：先跑读旧写新的迁移，再以默认值为底、文件盖上去（缺的字段用默认，所以只存覆写的文件和旧的完整
/// 文件一样读，ADR 073），最后跑设置上的整理。`save_to` 也用它核对只存覆写的那份读回来一样。
fn settings_from_file_json(mut user: serde_json::Value) -> Result<Settings, String> {
    // 以默认值为底、用户配置覆盖，实现缺失字段合并
    let mut merged = serde_json::to_value(Settings::default()).unwrap_or_default();
    lift_voice_input_json(&mut user);
    park_retired_voice_input_json(&mut user);
    migrate_legacy_post_processing_json(&mut user);
    migrate_legacy_upgrade_json(&mut user);
    migrate_call_hotkey_json(&mut user);
    migrate_call_idle_json(&mut user);
    migrate_call_mode_json(&mut user);
    migrate_plugins_json(&mut user);
    crate::hotkey_bindings::migrate_hotkeys_json(&mut user);
    // 输出设置从 `assistant.*` 挪到 `output.*`（ADR 061 第 5 期）：旧位置的值迁过来
    crate::upgrade::move_output_settings(&mut user);
    // 说话队列的参数（ADR 073）手改出了范围：夹回去（不然之后每次存设置都过不了校验）
    let clamped = crate::output::settings::clamp_speech_json(&mut user);
    if !clamped.is_empty() {
        crate::log::log(&format!(
            "settings: output.speech 的 {} 超出范围，读的时候夹回范围了",
            clamped.join("、")
        ));
    }
    merge_json(&mut merged, &user);
    let mut settings: Settings =
        serde_json::from_value(merged).map_err(|error| format!("配置项不合法: {error}"))?;
    settings.assistant.normalize_voices();
    migrate_legacy_engine_ids(&mut settings);
    // 改了名的工具（ADR 058 第 2 期，ADR 072 的对照表）：玩家给旧名字设的权限规则跟到新名字上
    crate::upgrade::settings(&mut settings);
    settings.post_processing.normalize_active_id();
    // 快捷指令搬进热键表（ADR 040 第 3 期）：表里没有这个 id 的加进去，有的以表为准；再照表写回旧字段
    settings.adopt_quick_messages_on_load();
    settings.sync_hotkey_mirrors();
    Ok(settings)
}

/// 0.1.x 从未写过 Agent、工具服务或呼叫键迁移标记。已试用过 0.2 的配置保留现状。
///
/// 提醒助手退掉以后（ADR 052），她的连接和呼叫键只在 `assistant.connectionId` / `assistant.hotkey`。
/// 旧配置里的 `ui.legacyUpgrade`（“只用语音输入”的老用户模式，ADR 056 第 3 期删掉）程序不再用，
/// 只在这里当一次性的迁移线索读，不再写回（`UiConfig` 没有这个字段，保存时就没了）：
/// - `optedIn`（启用了她）：两个字段换成 `companionBindings` 里她自己的；
/// - 0.1.x（没有这个字段）、`pending` / `dismissed`（还没启用她）：两个字段原来是旧提醒助手的连接和键，清空，
///   旧连接不会变成她的模型（连接本身还在「API 连接」里）；以前启用过又选回只用语音输入的，
///   `companionBindings` 一样去掉。
///
/// `companionBindings` 读完就去掉。0.1.x 升级怎么搬由 ADR 072 定（`upgrade.rs` 替掉这些迁移函数）。
fn migrate_legacy_upgrade_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let has_agent_settings = object.contains_key("agent")
        || object.contains_key("toolService")
        || object
            .get("assistant")
            .and_then(|assistant| assistant.get("callHotkeyDefaulted"))
            .is_some();
    let legacy = object
        .get_mut("ui")
        .and_then(|ui| ui.as_object_mut())
        .and_then(|ui| ui.remove("legacyUpgrade"));
    let opted_in = match legacy.as_ref().and_then(|value| value.as_str()) {
        None if !has_agent_settings => false,
        Some("pending" | "dismissed") => false,
        Some("optedIn") => true,
        _ => return,
    };
    let Some(assistant) = object
        .entry("assistant")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
    else {
        return;
    };
    let bindings = assistant.remove("companionBindings");
    let hers = |field: &str| {
        bindings
            .as_ref()
            .and_then(|bindings| bindings.get(field))
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string()
    };
    // 还没启用她的一律清空
    let (hotkey, connection_id) = if opted_in {
        (hers("hotkey"), hers("connectionId"))
    } else {
        (String::new(), String::new())
    };
    assistant.insert("hotkey".into(), hotkey.into());
    assistant.insert("connectionId".into(), connection_id.into());
}

/// 默认呼叫键从 ` 改成 Ctrl+`（[`crate::assistant::CALL_HOTKEY_REVISION`]）：更早的配置里还是旧默认的
/// 呼叫键跟着改，并记上版本，之后玩家自己设回 ` 不会再被改。在 [`migrate_legacy_upgrade_json`] 之后跑：
/// 0.1.x 升级用户的呼叫键那时已经搬到 `assistant.hotkey`（还没启用她的是空的）。
fn migrate_call_hotkey_json(user: &mut serde_json::Value) {
    use crate::assistant::{CALL_HOTKEY_REVISION, DEFAULT_CALL_HOTKEY, OLD_DEFAULT_CALL_HOTKEY};
    let Some(assistant) = user
        .get_mut("assistant")
        .and_then(|assistant| assistant.as_object_mut())
    else {
        return;
    };
    let revision = assistant
        .get("callHotkeyRevision")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    if revision >= u64::from(CALL_HOTKEY_REVISION) {
        return;
    }
    if let Some(value) = assistant
        .get_mut("hotkey")
        .filter(|value| value.as_str() == Some(OLD_DEFAULT_CALL_HOTKEY))
    {
        *value = DEFAULT_CALL_HOTKEY.into();
    }
    assistant.insert("callHotkeyRevision".into(), CALL_HOTKEY_REVISION.into());
}

/// 通话（ADR 033）取代“回答完接着听”：以前把接着听关掉（`followUpSeconds: 0`）的玩家不想她一直听，
/// 新字段缺省成“不通话”；其余用缺省 30 秒。已经有 `callIdleSeconds` 的不动。
fn migrate_call_idle_json(user: &mut serde_json::Value) {
    let Some(assistant) = user
        .get_mut("assistant")
        .and_then(|assistant| assistant.as_object_mut())
    else {
        return;
    };
    if assistant.contains_key("callIdleSeconds") {
        return;
    }
    if assistant.get("followUpSeconds").and_then(|v| v.as_u64()) == Some(0) {
        assistant.insert("callIdleSeconds".into(), 0.into());
    }
}

/// 呼叫以后怎么听的缺省改成了自动（ADR 054），只给新装：配置文件里没有 `assistant.callMode` 的老用户照旧是说一句就走，
/// 读取时写明（旧版本认识这个值）。玩家选过的不动。
fn migrate_call_mode_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let Some(assistant) = object
        .entry("assistant")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
    else {
        return;
    };
    assistant
        .entry("callMode")
        .or_insert_with(|| "one-shot".into());
}

/// 插件重构（ADR 038）：旧的 `lol.enabled`（ADR 035，英雄联盟对局数据）搬到 `plugins.lol.sources.client`
/// （英雄联盟插件的“读客户端数据”开关）。已经有新字段的按新字段；旧段落读完就丢掉，下次保存不再写
/// （旧版本读不到 `lol` 时按默认“开”，这是装回旧版的代价）。
pub fn migrate_plugins_json(user: &mut serde_json::Value) {
    migrate_voice_chat_json(user);
    migrate_music_json(user);
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let Some(old) = object.remove("lol") else {
        return;
    };
    let Some(enabled) = old.get("enabled").and_then(|v| v.as_bool()) else {
        return;
    };
    let plugins = object
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}));
    let Some(lol) = plugins
        .as_object_mut()
        .map(|p| p.entry("lol").or_insert_with(|| serde_json::json!({})))
        .and_then(|lol| lol.as_object_mut())
    else {
        return;
    };
    let Some(sources) = lol
        .entry("sources")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
    else {
        return;
    };
    sources.entry("client").or_insert(enabled.into());
}

/// 放歌（`music` 段：音质、音量，ADR 034）搬进放歌插件（ADR 038 第 4 步）：→ `plugins.music.settings`；
/// 左侧栏里的音乐页（`music`）成了插件页（`plugin:music`）。新字段已经有了的不覆盖。
fn migrate_music_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    if let Some(serde_json::Value::Object(old)) = object.remove("music") {
        if !old.is_empty() {
            let plugins = object
                .entry("plugins")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(settings) = plugins
                .as_object_mut()
                .map(|p| p.entry("music").or_insert_with(|| serde_json::json!({})))
                .and_then(|p| p.as_object_mut())
                .map(|p| p.entry("settings").or_insert_with(|| serde_json::json!({})))
                .and_then(|s| s.as_object_mut())
            {
                for (key, value) in old {
                    settings.entry(key).or_insert(value);
                }
            }
        }
    }
    let sidebar = object
        .get_mut("ui")
        .and_then(|ui| ui.get_mut("sidebar"))
        .and_then(|s| s.as_object_mut());
    if let Some(sidebar) = sidebar {
        for key in ["order", "hidden"] {
            if let Some(serde_json::Value::Array(ids)) = sidebar.get_mut(key) {
                for id in ids.iter_mut() {
                    if id.as_str() == Some("music") {
                        *id = serde_json::Value::String("plugin:music".into());
                    }
                }
            }
        }
    }
}

/// 0.2 以前的游戏语音（`voiceChat` 段，ADR 020）搬进游戏语音插件（ADR 038 第 4 步）：
/// `voiceChat.enabled` → `plugins.game-voice.enabled`，其余字段（自己的麦克风、音量、记下的默认麦克风）
/// → `plugins.game-voice.settings`。新字段已经有了的不覆盖。
fn migrate_voice_chat_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let Some(serde_json::Value::Object(mut old)) = object.remove("voiceChat") else {
        return;
    };
    let enabled = old.remove("enabled");
    let plugins = object
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}));
    let Some(plugin) = plugins
        .as_object_mut()
        .map(|p| {
            p.entry("game-voice")
                .or_insert_with(|| serde_json::json!({}))
        })
        .and_then(|p| p.as_object_mut())
    else {
        return;
    };
    if let Some(enabled @ serde_json::Value::Bool(_)) = enabled {
        plugin.entry("enabled").or_insert(enabled);
    }
    if old.is_empty() {
        return;
    }
    let Some(settings) = plugin
        .entry("settings")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
    else {
        return;
    };
    for (key, value) in old {
        settings.entry(key).or_insert(value);
    }
}

/// 语音输入插件的设置（ADR 038 第 5 步，读旧写新）里还在用的两项：文字处理和识别记录（`postprocess.*` 工具、
/// `kotone-core::history` 照常用，ADR 070 重写语音输入时搬进新插件）。配置文件里写在 `plugins.voice-input.settings`
/// 下面；读进来时搬回顶层，程序里仍是 [`Settings`] 上的字段。
/// 语音输入删掉以后（ADR 056 第 2 期）那里的其余几项（输入条、语音输入自己的几个热键）和顶层的说话键、交互方式
/// 程序不再读，留在 `plugins.voice-input.settings` 里原样写回，由 ADR 072 升级时处理（[`park_retired_voice_input_json`]）。
/// 装回旧版本时旧版本找不到这几项，会按它的默认值来（和 `lol.enabled`、`voiceChat`、`music` 搬家一样的代价）。
pub const VOICE_INPUT_SETTINGS: &[&str] = &["postProcessing", "history"];
const VOICE_INPUT_PLUGIN: &str = "voice-input";

/// 语音输入删掉以后（ADR 056 第 2 期）程序不再读、但 0.2.0 升级要搬的旧字段（ADR 072 搬迁表“说话键（含方式）和
/// 频道切换、重发、文字处理的键”那一行，和悬浮窗）。读配置时从顶层原样挪进 `plugins.voice-input.settings`，名字不变，
/// 只带着走、程序不读；插件设置照原样存，所以每次保存照样写回。ADR 072 从那里搬。
///
/// 这五项 rc.17 自己就存在 `plugins.voice-input.settings` 下面（[`VOICE_INPUT_SETTINGS`] 以前也管它们），顶层的只会是
/// 0.1.x 写的：那里已经有了，以那里为准。
pub const RETIRED_VOICE_INPUT_IN_PLUGIN: &[&str] = &[
    "overlay",
    "channelCycleHotkey",
    "resendLastHotkey",
    "togglePostProcessingHotkey",
    "cyclePostProcessingHotkey",
];
/// 这三项（说话键和它的方式、交互方式、旧的自动发送）rc.17 一直写在顶层：顶层有就以顶层为准（装回 rc.17 改过的也算数）。
pub const RETIRED_VOICE_INPUT_AT_TOP: &[&str] = &["hotkey", "interactionMode", "autoSend"];

/// 读：把 [`RETIRED_VOICE_INPUT_IN_PLUGIN`]、[`RETIRED_VOICE_INPUT_AT_TOP`] 从顶层挪进 `plugins.voice-input.settings`。
pub fn park_retired_voice_input_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let moved: Vec<(&str, serde_json::Value, bool)> = RETIRED_VOICE_INPUT_IN_PLUGIN
        .iter()
        .map(|key| (*key, false))
        .chain(RETIRED_VOICE_INPUT_AT_TOP.iter().map(|key| (*key, true)))
        .filter_map(|(key, top_wins)| object.remove(key).map(|v| (key, v, top_wins)))
        .collect();
    if moved.is_empty() {
        return;
    }
    let plugins = object
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}));
    let Some(settings) = plugins
        .as_object_mut()
        .map(|p| {
            p.entry(VOICE_INPUT_PLUGIN)
                .or_insert_with(|| serde_json::json!({}))
        })
        .and_then(|p| p.as_object_mut())
        .map(|p| p.entry("settings").or_insert_with(|| serde_json::json!({})))
        .and_then(|s| s.as_object_mut())
    else {
        return;
    };
    for (key, value, top_wins) in moved {
        if top_wins {
            settings.insert(key.to_string(), value);
        } else {
            settings.entry(key.to_string()).or_insert(value);
        }
    }
}

/// 读：`plugins.voice-input.settings` 里有的搬回顶层（新位置为准，盖过旧版本写的同名顶层字段）；
/// 没有的用顶层的旧字段。
pub fn lift_voice_input_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let lifted: Vec<(String, serde_json::Value)> = object
        .get_mut("plugins")
        .and_then(|p| p.get_mut(VOICE_INPUT_PLUGIN))
        .and_then(|p| p.get_mut("settings"))
        .and_then(|s| s.as_object_mut())
        .map(|settings| {
            VOICE_INPUT_SETTINGS
                .iter()
                .filter_map(|key| settings.remove(*key).map(|v| (key.to_string(), v)))
                .collect()
        })
        .unwrap_or_default();
    for (key, value) in lifted {
        object.insert(key, value);
    }
}

/// 写：顶层的这几项搬进 `plugins.voice-input.settings`（插件自己的其余设置、开关不动）。
pub fn stash_voice_input_json(value: &mut serde_json::Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    let moved: Vec<(&str, serde_json::Value)> = VOICE_INPUT_SETTINGS
        .iter()
        .filter_map(|key| object.remove(*key).map(|v| (*key, v)))
        .collect();
    if moved.is_empty() {
        return;
    }
    let plugins = object
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}));
    let Some(settings) = plugins
        .as_object_mut()
        .map(|p| {
            p.entry(VOICE_INPUT_PLUGIN)
                .or_insert_with(|| serde_json::json!({}))
        })
        .and_then(|p| p.as_object_mut())
        .map(|p| p.entry("settings").or_insert_with(|| serde_json::json!({})))
        .and_then(|s| s.as_object_mut())
    else {
        return;
    };
    for (key, value) in moved {
        settings.insert(key.to_string(), value);
    }
}

/// 旧配置只有单条 `pipeline`：空流程改种默认屏蔽词；有步骤则收成一条可切换流程。
fn migrate_legacy_post_processing_json(user: &mut serde_json::Value) {
    let Some(post) = user.get("postProcessing") else {
        return;
    };
    if post.get("pipelines").is_some() {
        return;
    }
    let enabled = post.get("enabled").and_then(|value| value.as_bool());
    let legacy = post
        .get("pipeline")
        .cloned()
        .and_then(|value| serde_json::from_value::<crate::postprocess::PipelineConfig>(value).ok());
    match legacy {
        Some(pipeline) if !pipeline.steps.is_empty() => {
            if let Some(post) = user.get_mut("postProcessing") {
                *post =
                    serde_json::to_value(crate::postprocess::PostProcessingConfig::with_pipeline(
                        enabled.unwrap_or(true),
                        pipeline,
                    ))
                    .unwrap_or_else(|_| serde_json::json!({}));
            }
        }
        _ => {
            if let Some(object) = user.as_object_mut() {
                object.remove("postProcessing");
            }
        }
    }
}

/// 旧家族引擎 id / `online-asr` 伞：加载时改写成现在的引擎 id，并把旧键选项抄到新键。
fn migrate_legacy_engine_ids(s: &mut Settings) {
    let from = s.stt_engine.clone();
    let to = match from.as_str() {
        "sherpa-onnx-x-asr-zh-en" => "sherpa-streaming",
        "sherpa-onnx-sensevoice" | "sherpa-onnx-funasr-nano" => "sherpa-offline",
        "online-asr" => {
            let hinted = s
                .engine_options
                .get("online-asr")
                .and_then(|v| v.get("model"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if s.active_model_id == "volcano-asr" || hinted == "volcano-asr" {
                "volcano-asr"
            } else if s.active_model_id == "iflytek-asr" || hinted == "iflytek-asr" {
                "iflytek-asr"
            } else {
                "volcano-asr"
            }
        }
        _ => return,
    };
    copy_engine_options_key(&mut s.engine_options, &from, to);
    if s.active_model_id.trim().is_empty() {
        if let Some(model) = s
            .engine_options
            .get(&from)
            .and_then(|v| v.get("model"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            s.active_model_id = model.to_string();
        }
    }
    s.stt_engine = to.to_string();
}

fn copy_engine_options_key(opts: &mut serde_json::Value, from: &str, to: &str) {
    let Some(src) = opts.get(from).cloned() else {
        return;
    };
    if from == to {
        return;
    }
    if !opts.is_object() {
        *opts = serde_json::json!({});
    }
    let Some(base) = opts.as_object_mut() else {
        return;
    };
    let dest = base
        .entry(to.to_string())
        .or_insert_with(|| serde_json::json!({}));
    merge_json_objects(dest, &src);
}

fn recover_invalid_config(path: &Path, reason: String) -> SettingsLoadResult {
    let backup = next_corrupt_path(path);
    let defaults = Settings::default();
    let warning = match std::fs::rename(path, &backup) {
        Ok(()) => {
            let save_note = save_to(path, &defaults)
                .err()
                .map(|error| format!("；默认配置写入失败: {error}"))
                .unwrap_or_default();
            format!(
                "配置文件损坏，已恢复默认配置。原文件已保留为 {}（{reason}）{save_note}",
                backup.display()
            )
        }
        Err(backup_error) => format!(
            "配置文件无法读取，已在本次运行中使用默认配置，但未覆盖原文件（{reason}；备份失败: {backup_error}）"
        ),
    };
    crate::log::log(&format!("settings recovery: {warning}"));
    SettingsLoadResult {
        settings: defaults,
        warning: Some(warning),
    }
}

fn next_corrupt_path(path: &Path) -> PathBuf {
    let first = path.with_extension("json.corrupt");
    if !first.exists() {
        return first;
    }
    for index in 1..=9999 {
        let candidate = path.with_extension(format!("json.corrupt.{index}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    path.with_extension(format!("json.corrupt.{}", std::process::id()))
}

/// 写入指定路径（原子写入）
pub fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    let save_lock = settings_file_lock(path);
    let _save = save_lock.lock().unwrap();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }
    // 热键的旧字段是表的镜像：有代码直接改了旧字段（没经过 reconcile）时，先算进表里（ADR 040 D8）
    let fixed = crate::hotkey_bindings::with_direct_edits(settings);
    let settings = fixed.as_ref().unwrap_or(settings);
    let value = file_json(settings)?;
    let json = serde_json::to_string_pretty(&value).map_err(|e| format!("序列化配置失败: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("写入配置失败: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("落盘配置失败: {e}"))?;
    Ok(())
}

/// 写进 `config.json` 的样子：只有相对默认值的覆写（ADR 073，[`crate::config::overrides`]），语音输入的两段寄存在插件设置下
/// （[`stash_voice_input_json`]）。兜底：只存覆写的那份照读配置的路子读回来，和完整的那份读回来不一样（读配置时有迁移看
/// “有没有这一项”，没列进 `PINNED` 的），就整份照旧写，记一笔日志——玩家下次打开看到的一定和现在一样。
fn file_json(settings: &Settings) -> Result<serde_json::Value, String> {
    file_json_with(settings, crate::config::overrides::prune)
}

fn file_json_with(
    settings: &Settings,
    prune: impl Fn(&serde_json::Value, &serde_json::Value) -> serde_json::Value,
) -> Result<serde_json::Value, String> {
    let full = serde_json::to_value(settings).map_err(|e| format!("序列化配置失败: {e}"))?;
    let defaults =
        serde_json::to_value(Settings::default()).map_err(|e| format!("序列化配置失败: {e}"))?;
    let mut pruned = prune(&full, &defaults);
    stash_voice_input_json(&mut pruned);
    let mut whole = full;
    stash_voice_input_json(&mut whole);
    let read_back = |value: &serde_json::Value| {
        settings_from_file_json(value.clone())
            .ok()
            .and_then(|s| serde_json::to_value(s).ok())
            .map(comparable)
    };
    let expected = read_back(&whole);
    if expected.is_some() && read_back(&pruned) == expected {
        return Ok(pruned);
    }
    crate::log::log(
        "settings: only-overrides copy would read back differently; writing the whole file",
    );
    Ok(whole)
}

/// 比较两份读回来的设置时不算的差别：空的插件条目（`plugins.<id>` 什么都没写，和没有这一条一样——语音输入那两段寄存在
/// `plugins.voice-input.settings` 下，读的时候搬回顶层，留下一条空的 `voice-input`）。
fn comparable(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(plugins) = value
        .get_mut("plugins")
        .and_then(serde_json::Value::as_object_mut)
    {
        plugins.retain(|_, entry| entry.as_object().map_or(true, |e| !e.is_empty()));
    }
    value
}

fn settings_file_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let locks = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    locks
        .lock()
        .unwrap()
        .entry(path.to_path_buf())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// 浅层递归合并：patch 中的对象键覆盖 base，其余类型整体替换
pub fn merge_json(base: &mut serde_json::Value, patch: &serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(b), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(slot) => merge_json(slot, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试程序拿不到玩家真实的 `~/.kotone`：没设 `KOTONE_HOME` 时是这个测试进程自己的临时目录。
    #[test]
    fn test_binary_never_resolves_the_real_kotone_home() {
        let home = test_process_home().expect("cargo 的测试程序应被认出来");
        assert!(
            home.ends_with(Path::new("kotone-test-home").join(std::process::id().to_string())),
            "{}",
            home.display()
        );
        let real = dirs::home_dir().unwrap().join(".kotone");
        assert_ne!(home, &real);
        if !matches!(std::env::var_os(HOME_ENV), Some(v) if !v.is_empty()) {
            assert_eq!(kotone_dir(), *home);
            assert_eq!(isolated_home().as_ref(), Some(home));
            assert_eq!(config_path(), home.join("config.json"));
        }
    }

    /// 只认 cargo 的测试程序（新旧两种布局、doctest）；`pnpm dev` 和真机脚本跑的
    /// `target/debug/kotone.exe`、安装版、example 都照旧用 `~/.kotone`。
    #[test]
    fn test_binary_tmp_only_matches_cargo_test_binaries() {
        let temp = Path::new("/tmp-root");
        let tmp = |exe: &str| test_binary_tmp(Path::new(exe), temp);
        let target_tmp = Some(PathBuf::from("/r/target/tmp"));
        assert_eq!(
            tmp("/r/target/debug/deps/orchestrator-0123456789abcdef.exe"),
            target_tmp
        );
        assert_eq!(
            tmp("/r/target/debug/build/kotone-core/0123456789abcdef/out/kotone_core-0123456789abcdef.exe"),
            target_tmp
        );
        assert_eq!(
            tmp("/r/target/x86_64-pc-windows-msvc/release/deps/history-fedcba9876543210"),
            Some(PathBuf::from("/r/target/x86_64-pc-windows-msvc/tmp"))
        );
        assert_eq!(
            tmp("/tmp-root/rustdoctestAbC123/rust_out.exe"),
            Some(temp.to_path_buf())
        );
        for not_test in [
            "/r/target/debug/kotone.exe",
            "/r/target/debug/kotone-cli.exe",
            "/r/target/release/kotone.exe",
            "/r/target/debug/examples/stdio_server.exe",
            "/r/target/debug/deps/kotone-cli.exe",
            "/r/target/debug/deps/kotone-0123456789abcdeg.exe",
            "/r/target/debug/build/kotone-core/0123456789abcdef/out/kotone_core-fedcba9876543210.exe",
            "/r/target/debug/other/kotone-core/0123456789abcdef/out/kotone_core-0123456789abcdef.exe",
            "/Program Files/Kotone/kotone.exe",
            "/Users/A/AppData/Local/Kotone/kotone-0123456789abcdef.exe",
        ] {
            assert_eq!(tmp(not_test), None, "{not_test}");
        }
    }

    /// 放歌和左侧栏是新字段（ADR 034）：旧配置没有它们时用默认；旧的 `agent.musicSite` 读到就丢掉；
    /// 不认识的音质按默认；“设置”不能隐藏、重复的去掉。
    #[test]
    fn sidebar_is_a_new_section_and_music_site_is_dropped() {
        // 旧配置：有 agent.musicSite，没有 ui.sidebar
        let mut json = serde_json::to_value(Settings::default()).unwrap();
        json["agent"]["musicSite"] = serde_json::json!("qq");
        json["ui"].as_object_mut().unwrap().remove("sidebar");
        let old: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(old.ui.sidebar, SidebarConfig::default());
        assert!(!serde_json::to_string(&old).unwrap().contains("musicSite"));
        let mut sidebar = SidebarConfig {
            order: vec![
                "plugin:music".into(),
                "plugin:music".into(),
                " ".into(),
                "assistant".into(),
            ],
            hidden: vec!["advanced".into(), "general".into()],
        };
        sidebar.normalize();
        assert_eq!(sidebar.order, vec!["plugin:music", "assistant"]);
        assert_eq!(sidebar.hidden, vec!["general"]);
    }

    /// 放歌搬进插件（ADR 038 第 4 步）：旧的 `music` 段搬进 `plugins.music.settings`，左侧栏的 `music`
    /// 换成 `plugin:music`；新字段已经有了的不覆盖。
    /// ADR 058 第 2 期（ADR 072 的对照表）：她的 `speak` 并进了 `say`，玩家给 `speak` 设的权限规则跟到 `say` 上。
    #[test]
    fn permission_rules_for_renamed_tools_follow_the_new_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"agent":{"permissions":{"rules":{"speak":"deny","web.search":"ask"}}}}"#,
        )
        .unwrap();
        let rules = load_from(&path).agent.permissions.rules;
        assert_eq!(rules.get("say"), Some(&crate::agent::Rule::Deny));
        assert!(!rules.contains_key("speak"));
        assert_eq!(rules.get("web.search"), Some(&crate::agent::Rule::Ask));
    }

    /// ADR 069 第 4 期审查 3：老配置里的“当前游戏配置”读的时候丢掉，但还没记过最近在玩的游戏时照它记一次；记过了不盖，
    /// “通用”不算游戏。
    #[test]
    fn the_old_active_game_becomes_the_last_played_one_once() {
        use crate::known_games::{last_played_in, remember_played_in};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"activeProfileId":"generic"}"#).unwrap();
        let _ = load_from(&path);
        assert_eq!(last_played_in(dir.path()), None, "通用不是游戏");
        std::fs::write(&path, r#"{"activeProfileId":"minesim"}"#).unwrap();
        let _ = load_from(&path);
        assert_eq!(last_played_in(dir.path()).as_deref(), Some("minesim"));
        remember_played_in(dir.path(), "farmsim");
        let _ = load_from(&path);
        assert_eq!(
            last_played_in(dir.path()).as_deref(),
            Some("farmsim"),
            "记过了不盖"
        );
    }

    #[test]
    fn admin_prompt_revision_is_a_new_field_and_old_answers_are_kept() {
        // ADR 044 D1：旧配置没有 adminPromptRevision = 0（还没用新说法问过）；写过的 runAsAdminOnStart 照原样读，
        // 没写的按新默认（开）；两个旧的“不再提示”照原样留着（只加不改，原则 19）
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"runAsAdminOnStart":false,"adminPromptDismissed":true,"autoAdminPromptDismissed":true}"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert!(!s.run_as_admin_on_start);
        assert_eq!(s.admin_prompt_revision, 0);
        assert!(s.admin_prompt_dismissed && s.auto_admin_prompt_dismissed);
        std::fs::write(&path, r#"{"language":"zh"}"#).unwrap();
        let s = load_from(&path);
        assert!(s.run_as_admin_on_start, "没写的按新默认");
        assert_eq!(s.admin_prompt_revision, 0);
        // 记下问过：写回去、读回来
        let mut answered = s.clone();
        answered.admin_prompt_revision = 1;
        answered.run_as_admin_on_start = false;
        let json = serde_json::to_value(&answered).unwrap();
        assert_eq!(json["adminPromptRevision"], 1);
        assert_eq!(json["runAsAdminOnStart"], false);
        let back: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(back.admin_prompt_revision, 1);
        assert!(!back.run_as_admin_on_start);
    }

    #[test]
    fn old_music_settings_and_sidebar_move_into_the_music_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"music":{"quality":"lossless","volume":12},"ui":{"sidebar":{"order":["music","assistant"],"hidden":["music"]}}}"#,
        )
        .unwrap();
        let s = load_from(&path);
        let settings = &s.plugins["music"].settings;
        assert_eq!(settings["quality"], "lossless");
        assert_eq!(settings["volume"], 12);
        assert!(s.plugin_enabled("music", true), "开关没写：按清单默认");
        assert_eq!(s.ui.sidebar.order, vec!["plugin:music", "assistant"]);
        assert_eq!(s.ui.sidebar.hidden, vec!["plugin:music"]);
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains(r#""music":{"quality""#), "{text}");

        std::fs::write(
            &path,
            r#"{"music":{"volume":12},"plugins":{"music":{"settings":{"volume":40}}}}"#,
        )
        .unwrap();
        assert_eq!(load_from(&path).plugins["music"].settings["volume"], 40);

        // 没有旧字段：不写空段
        assert!(!serde_json::to_string(&Settings::default())
            .unwrap()
            .contains(r#""music""#));
    }

    /// 插件（ADR 038）：旧的 `lol.enabled` 读进来时搬到 `plugins.lol.sources.client`，之后不再写 `lol`；
    /// 已经有新字段的不被旧字段覆盖；没写的开关按清单默认。
    #[test]
    fn old_voice_chat_moves_into_the_game_voice_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"voiceChat":{"enabled":true,"includeMic":false,"micGain":150,"previousDefaultMic":"{0.0.1}"}}"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert!(s.plugin_enabled("game-voice", false));
        let settings = &s.plugins["game-voice"].settings;
        assert_eq!(settings["includeMic"], false);
        assert_eq!(settings["micGain"], 150);
        assert_eq!(settings["previousDefaultMic"], "{0.0.1}");
        assert!(!settings.contains_key("enabled"));
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("voiceChat"), "{text}");

        // 旧版里关着（默认）：插件也关着
        std::fs::write(&path, r#"{"voiceChat":{"enabled":false}}"#).unwrap();
        let s = load_from(&path);
        assert!(!s.plugin_enabled("game-voice", true));
        assert!(s.plugins["game-voice"].settings.is_empty());

        // 新字段已经有了：旧字段不覆盖
        std::fs::write(
            &path,
            r#"{"voiceChat":{"enabled":true,"micGain":150},"plugins":{"game-voice":{"enabled":false,"settings":{"micGain":80}}}}"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert!(!s.plugin_enabled("game-voice", true));
        assert_eq!(s.plugins["game-voice"].settings["micGain"], 80);

        // 没有旧字段：不写空段
        let fresh = Settings::default();
        assert!(!serde_json::to_string(&fresh)
            .unwrap()
            .contains("game-voice"));
    }

    #[test]
    fn old_lol_switch_moves_into_the_lol_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"lol":{"enabled":false}}"#).unwrap();
        let s = load_from(&path);
        assert!(!s.plugin_source_enabled("lol", "client", true));
        assert!(s.plugin_source_enabled("lol", "stats", true));
        assert!(s.plugin_enabled("lol", true));
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("\"lol\":{\"enabled\""), "{text}");
        assert!(
            text.contains(r#""plugins":{"lol":{"sources":{"client":false}}}"#),
            "{text}"
        );

        // 新字段已经有了：旧字段不覆盖
        std::fs::write(
            &path,
            r#"{"lol":{"enabled":false},"plugins":{"lol":{"sources":{"client":true},"settings":{"x":1}}}}"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert!(s.plugin_source_enabled("lol", "client", false));
        assert_eq!(s.plugins["lol"].settings["x"], 1);

        // 旧版里开着（默认）：也搬过去，等于默认
        std::fs::write(&path, r#"{"lol":{"enabled":true}}"#).unwrap();
        assert!(load_from(&path).plugin_source_enabled("lol", "client", false));

        // 没有旧字段、没有新字段：按清单默认，不写空段
        let fresh = Settings::default();
        assert!(fresh.plugins.is_empty());
        assert!(fresh.plugin_enabled("music", true));
        assert!(!fresh.plugin_enabled("music", false));
        assert!(serde_json::to_string(&fresh)
            .unwrap()
            .contains(r#""plugins":{}"#));
    }

    /// 插件的“风险和许可”弹窗看过第几版（ADR 043 D8）：新字段，旧配置读进来是 0（没看过）、不写出去；
    /// 记过的写回去、读回来；别的字段照旧。
    #[test]
    fn plugin_risk_seen_is_a_new_field() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"plugins":{"lol":{"sources":{"control":true},"pushes":{"opening":false}}}}"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert_eq!(s.plugins["lol"].risk_seen, 0);
        assert!(s.plugin_source_enabled("lol", "control", false));
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("riskSeen"), "{text}");

        let mut seen = s.clone();
        seen.plugins.get_mut("lol").unwrap().risk_seen = 1;
        let json = serde_json::to_value(&seen).unwrap();
        assert_eq!(json["plugins"]["lol"]["riskSeen"], 1);
        assert_eq!(json["plugins"]["lol"]["pushes"]["opening"], false);
        let back: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(back.plugins["lol"].risk_seen, 1);
        assert_eq!(back.plugin_push("lol", "opening"), Some(false));
    }

    /// 浏览器插件是新字段（ADR 031）：旧配置没有它时为空；写进去的能原样读回；只写了路径的条目默认启用。
    #[test]
    fn browser_extensions_are_a_new_optional_section() {
        let old: Settings = serde_json::from_value(serde_json::json!({
            "hotkey": {"key": "F8", "mode": "hold"},
            "audioDeviceId": "",
            "sttEngine": "",
            "engineOptions": {},
            "autoSend": true,
            "activeProfileId": null,
            "language": "zh",
            "evalRecording": false,
            "runAsAdminOnStart": false
        }))
        .unwrap();
        assert!(old.browser.extensions.is_empty() && old.browser.pending_uninstall.is_empty());
        let mut s = Settings::default();
        s.browser.extensions.push(BrowserExtensionConfig {
            id: "abc".into(),
            path: r"C:\ext\adblock".into(),
            name: "去广告".into(),
            enabled: false,
            installed_id: Some("edge-id".into()),
        });
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["browser"]["extensions"][0]["installedId"], "edge-id");
        let back: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(back.browser, s.browser);
        let minimal: BrowserExtensionConfig =
            serde_json::from_value(serde_json::json!({"path": "C:/ext"})).unwrap();
        assert!(minimal.enabled && minimal.installed_id.is_none());
    }

    /// 内置浏览器的开关（设置 → 浏览器，ADR 038）是新字段：默认开；旧配置没有 `browser` 段、或者段里只有扩展
    /// （0.2.0-rc 写的）都按开着读，扩展原样留着；关掉写成 `browser.enabled = false`，能读回。
    #[test]
    fn browser_switch_is_a_new_field_that_defaults_to_on() {
        assert!(Settings::default().browser.enabled);
        assert_eq!(
            serde_json::to_value(Settings::default()).unwrap()["browser"]["enabled"],
            true
        );
        let base = serde_json::json!({
            "hotkey": {"key": "F8", "mode": "hold"},
            "audioDeviceId": "",
            "sttEngine": "",
            "engineOptions": {},
            "autoSend": true,
            "activeProfileId": null,
            "language": "zh",
            "evalRecording": false,
            "runAsAdminOnStart": false
        });
        let old: Settings = serde_json::from_value(base.clone()).unwrap();
        assert!(old.browser.enabled);
        let mut rc = base.clone();
        rc["browser"] =
            serde_json::json!({"extensions": [{"path": "C:/ext/adblock", "name": "去广告"}]});
        let rc: Settings = serde_json::from_value(rc).unwrap();
        assert!(rc.browser.enabled);
        assert_eq!(rc.browser.extensions[0].name, "去广告");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut off = base;
        off["browser"] = serde_json::json!({"enabled": false});
        std::fs::write(&path, off.to_string()).unwrap();
        let loaded = load_from(&path);
        assert!(!loaded.browser.enabled);
        assert!(loaded.browser.extensions.is_empty());
        let json = serde_json::to_value(&loaded).unwrap();
        assert_eq!(json["browser"]["enabled"], false);
    }

    const OLD_QWEN: &str = r#"{"id":"old","displayName":"千问","provider":"dashscope","baseUrl":"https://dashscope.aliyuncs.com/compatible-mode/v1","model":"qwen-plus"}"#;

    #[test]
    fn old_profiles_keep_their_voice_input_settings_but_not_the_reminder_key_or_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let original: serde_json::Value = serde_json::from_str(&format!(
            r#"{{
                "hotkey": {{"key": "F8", "mode": "hold"}},
                "audioDeviceId": "Test microphone",
                "assistant": {{"hotkey": "F9", "interactionMode": "dictation", "connectionId": "old",
                              "speechEngine": "kokoro", "defaultDelivery": ["danmaku"]}},
                "connections": [{OLD_QWEN}],
                "ui": {{"firstRunCompleted": false, "autoStart": true}},
                "lowerSpeakerVolumeWhileListening": true
            }}"#
        ))
        .unwrap();
        std::fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
        let old = load_from(&path);
        assert!(!old.ui.first_run_completed);
        assert!(old.ui.auto_start);
        assert_eq!(old.audio_device_id, "Test microphone");
        // 旧提醒助手的键和连接不留给她（ADR 052）；连接本身还在「API 连接」里
        assert_eq!(old.assistant.hotkey, "");
        assert_eq!(old.assistant.connection_id, "");
        assert_eq!(old.call_hotkey(), "");
        assert_eq!(old.companion_connection_id(), "");
        assert_eq!(old.connections.len(), 1);
        assert_eq!(old.connections[0].id, "old");
        assert_eq!(
            old.assistant.speech_engine,
            crate::assistant::SpeechEngine::Kokoro
        );
        // 回答方式挪到了 output.defaultDelivery（ADR 061 第 5 期）：旧位置的值迁过来
        assert_eq!(
            old.output.default_delivery,
            vec![crate::output::DeliveryKind::Danmaku]
        );
        assert!(old.lower_speaker_volume_while_listening);
        // 读取不改文件
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap(),
            original
        );
        // 说话键（语音输入删了，程序不读）保存下来了，留给 ADR 072 搬
        let saved_path = dir.path().join("saved.json");
        save_to(&saved_path, &old).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&saved_path).unwrap()).unwrap();
        assert_eq!(
            saved["plugins"]["voice-input"]["settings"]["hotkey"],
            serde_json::json!({"key": "F8", "mode": "hold"})
        );
        // 老用户模式删了（ADR 056 第 3 期）：不再写 ui.legacyUpgrade
        assert!(saved["ui"].get("legacyUpgrade").is_none());
    }

    #[test]
    fn dismissed_profiles_lose_the_reminder_key_and_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"ui":{{"legacyUpgrade":"dismissed","startPage":"voiceInput"}},
                    "assistant":{{"hotkey":"F9","connectionId":"old"}},"connections":[{OLD_QWEN}]}}"#
            ),
        )
        .unwrap();
        let dismissed = load_from_with_diagnostic(&path);
        assert!(dismissed.warning.is_none(), "老用户模式的字段照常能读");
        let dismissed = dismissed.settings;
        assert_eq!(dismissed.assistant.hotkey, "");
        assert_eq!(dismissed.assistant.connection_id, "");
        assert_eq!(dismissed.call_hotkey(), "");
        assert_eq!(dismissed.connections[0].id, "old");
        // 存一次再读：旧连接还是不是她的；老用户模式的两个字段不再写回（ADR 056 第 3 期）
        save_to(&path, &dismissed).unwrap();
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(disk["ui"].get("legacyUpgrade").is_none());
        assert!(disk["ui"].get("startPage").is_none());
        let again = load_from(&path);
        assert_eq!(again.assistant.connection_id, "");
    }

    #[test]
    fn opted_in_profiles_move_her_connection_and_call_key_into_assistant() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"ui":{{"legacyUpgrade":"optedIn"}},"connections":[{OLD_QWEN}],
                    "assistant":{{"hotkey":"F9","connectionId":"old","interactionMode":"dictation",
                                 "companionBindings":{{"hotkey":"Ctrl+Backquote","connectionId":"game"}}}}}}"#
            ),
        )
        .unwrap();
        let opted_in = load_from(&path);
        assert_eq!(opted_in.assistant.hotkey, "Ctrl+Backquote");
        assert_eq!(opted_in.assistant.connection_id, "game");
        assert_eq!(opted_in.call_hotkey(), "Ctrl+Backquote");
        assert_eq!(opted_in.companion_connection_id(), "game");
        assert_eq!(opted_in.connections[0].id, "old");
        save_to(&path, &opted_in).unwrap();
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(disk["ui"].get("legacyUpgrade").is_none());
        assert_eq!(disk["assistant"]["hotkey"], "Ctrl+Backquote");
        assert_eq!(disk["assistant"]["connectionId"], "game");
        assert!(disk["assistant"].get("companionBindings").is_none());
        assert_eq!(load_from(&path).companion_connection_id(), "game");
    }

    #[test]
    fn opted_in_without_bindings_never_hands_her_the_reminder_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            br#"{"ui":{"legacyUpgrade":"optedIn"},"assistant":{"hotkey":"F9","connectionId":"old"}}"#,
        )
        .unwrap();
        let opted_in = load_from(&path);
        assert_eq!(opted_in.assistant.hotkey, "");
        assert_eq!(opted_in.assistant.connection_id, "");
    }

    #[test]
    fn going_back_to_voice_input_clears_her_bindings_too() {
        // 启用过她、又选回“继续使用语音输入法”（老用户模式，已删）：companionBindings 一样去掉，再启用时重新设
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            br#"{"ui":{"legacyUpgrade":"dismissed"},"assistant":{"hotkey":"F9","connectionId":"old",
                "companionBindings":{"hotkey":"Ctrl+Backquote","connectionId":"game"}}}"#,
        )
        .unwrap();
        let dismissed = load_from(&path);
        assert_eq!(dismissed.assistant.hotkey, "");
        assert_eq!(dismissed.assistant.connection_id, "");
        assert_eq!(dismissed.call_hotkey(), "");
        save_to(&path, &dismissed).unwrap();
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(disk["assistant"].get("companionBindings").is_none());
    }

    #[test]
    fn old_user_mode_values_written_by_an_older_build_still_read() {
        // 设置接口传进来的旧值（不经过读文件的迁移）也照常能读；老用户模式删了（ADR 056 第 3 期），不再写回
        for raw in [
            r#"{"legacyUpgrade":"optedIn"}"#,
            r#"{"legacyUpgrade":"pending","startPage":"voiceInput","firstRunCompleted":true}"#,
            r#"{"legacyUpgrade":"dismissed","startPage":"somethingNew"}"#,
        ] {
            let ui: UiConfig = serde_json::from_str(raw).unwrap();
            let written = serde_json::to_value(&ui).unwrap();
            assert!(written.get("legacyUpgrade").is_none(), "{raw}");
            assert!(written.get("startPage").is_none(), "{raw}");
        }
        let ui: UiConfig =
            serde_json::from_str(r#"{"legacyUpgrade":"pending","firstRunCompleted":true}"#)
                .unwrap();
        assert!(ui.first_run_completed);
    }

    #[test]
    fn turning_follow_up_off_also_turns_calls_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        for (raw, expected) in [
            (r#"{"assistant":{"followUpSeconds":0}}"#, 0),
            (r#"{"assistant":{"followUpSeconds":8}}"#, 30),
            (r#"{"assistant":{"voiceId":"v"}}"#, 30),
            (
                r#"{"assistant":{"followUpSeconds":0,"callIdleSeconds":45}}"#,
                45,
            ),
        ] {
            std::fs::write(&path, raw).unwrap();
            assert_eq!(
                load_from(&path).assistant.call_idle_seconds,
                expected,
                "{raw}"
            );
        }
    }

    #[test]
    fn the_old_default_call_key_moves_to_ctrl_backquote_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        // rc1 的默认 `：改成 Ctrl+`（英雄联盟的“只攻击英雄”键不再被吞）。
        std::fs::write(
            &path,
            br#"{"ui":{"firstRunCompleted":true,"legacyUpgrade":"notNeeded"},"assistant":{"hotkey":"Backquote","callHotkeyDefaulted":true}}"#,
        )
        .unwrap();
        let migrated = load_from(&path);
        assert_eq!(migrated.assistant.hotkey, "Ctrl+Backquote");
        assert_eq!(
            migrated.assistant.call_hotkey_revision,
            crate::assistant::CALL_HOTKEY_REVISION
        );
        // 之后玩家自己设回 `：不再改。
        let mut back = migrated.clone();
        back.assistant.hotkey = "Backquote".into();
        save_to(&path, &back).unwrap();
        assert_eq!(load_from(&path).assistant.hotkey, "Backquote");
        // 自己设过别的键：不动。
        std::fs::write(
            &path,
            br#"{"assistant":{"hotkey":"F9","callHotkeyDefaulted":true}}"#,
        )
        .unwrap();
        assert_eq!(load_from(&path).assistant.hotkey, "F9");
        // 0.1.x 升级用户：启用她以后的呼叫键（以前在 companionBindings）搬过来以后照样改。
        std::fs::write(
            &path,
            br#"{"ui":{"legacyUpgrade":"optedIn"},"assistant":{"hotkey":"F9","companionBindings":{"hotkey":"Backquote","connectionId":"game"}}}"#,
        )
        .unwrap();
        let upgraded = load_from(&path);
        assert_eq!(upgraded.assistant.hotkey, "Ctrl+Backquote");
        assert_eq!(upgraded.call_hotkey(), "Ctrl+Backquote");
        // 全新安装直接是新默认。
        let fresh = load_from(&dir.path().join("fresh.json"));
        assert_eq!(fresh.call_hotkey(), "Ctrl+Backquote");
    }

    #[test]
    fn fresh_profiles_and_previously_opted_in_preview_profiles_keep_new_behavior() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let fresh = load_from(&path);
        assert_eq!(
            fresh.assistant.hotkey,
            crate::assistant::DEFAULT_CALL_HOTKEY
        );
        assert_eq!(
            load_from(&path).assistant.hotkey,
            crate::assistant::DEFAULT_CALL_HOTKEY
        );

        std::fs::write(
            &path,
            br#"{"ui":{"firstRunCompleted":true},"assistant":{"hotkey":"","callHotkeyDefaulted":true}}"#,
        )
        .unwrap();
        let preview = load_from(&path);
        assert!(preview.ui.first_run_completed);
        assert!(preview.assistant.hotkey.is_empty());

        std::fs::write(
            &path,
            br#"{"toolService":{"enabled":true},"ui":{"firstRunCompleted":true}}"#,
        )
        .unwrap();
        let isolated_preview = load_from(&path);
        assert!(isolated_preview.tool_service.enabled);

        std::fs::write(&path, br#"{"assistant":{"hotkey":"F9"}}"#).unwrap();
        let old = load_from(&path);
        assert_eq!(old.assistant.hotkey, "", "旧提醒键不留给她（ADR 052）");
    }

    #[test]
    fn default_values_match_doc() {
        let s = Settings::default();
        assert_eq!(
            s.assistant.interaction_mode,
            crate::assistant::AssistantInteractionMode::PushToTalk
        );
        assert_eq!(
            s.assistant.speech_engine,
            crate::assistant::SpeechEngine::System
        );
        assert_eq!(s.hotkey_backend, HotkeyBackend::Auto);
        assert_eq!(s.audio_device_id, "default");
        assert!(!s.lower_speaker_volume_while_listening);
        assert_eq!(s.stt_engine, "sherpa-streaming");
        assert!(s.active_model_id.is_empty());
        assert!(s.model_configs.is_empty());
        assert_eq!(s.language, "zh");
        assert!(!s.eval_recording);
        assert_eq!(s.vad_silence_ms, 700);
        assert_eq!(s.vad.threshold, 0.5);
        assert_eq!(s.vad.min_speech_ms, 50);
        assert_eq!(s.vad.min_silence_ms, 50);
        assert_eq!(s.hotwords_score, 3.5);
        assert!(s.engine_options["sherpa-streaming"]["provider"] == "cpu");
        assert_eq!(s.session_options("sherpa-streaming")["provider"], "cpu");
        assert_eq!(
            s.session_options("sherpa-onnx-x-asr-zh-en")["provider"],
            "cpu"
        );
        // ADR 044 D1：默认以管理员身份运行，但还没问过（第一次先说明再弹 UAC）
        assert!(s.run_as_admin_on_start);
        assert_eq!(s.admin_prompt_revision, 0);
        // 新装的表里正好呼叫键、停下热键两条（ADR 040 D4；说话跟着语音输入删掉了，ADR 056）
        assert_eq!(s.hotkeys.bindings.len(), 2);
        assert!(!s.admin_prompt_dismissed);
        assert!(!s.auto_admin_prompt_dismissed);
        assert_eq!(s.history.mode, crate::history::HistoryMode::Capped);
        assert_eq!(s.history.max_records, 1000);
        assert!(!s.history.include_audio);
        assert!(!s.ui.first_run_completed);
        assert!(!s.ui.auto_start);
        assert!(
            s.models.dir.is_empty(),
            "默认模型目录为空 = ~/.kotone/models"
        );
        assert_eq!(s.download.source, DownloadSource::Auto);
        assert_eq!(s.download.gh_proxy, "https://ghfast.top/");
        assert!(s.diagnostics.recording);
        assert!(s.post_processing.enabled);
        assert_eq!(s.post_processing.active_pipeline_id, "blocklist");
        assert_eq!(s.post_processing.pipelines.len(), 1);
        assert_eq!(s.post_processing.pipelines[0].display_name, "屏蔽词");
        assert_eq!(
            s.post_processing.pipelines[0].steps[0].processor_id,
            "builtin.blocklist-filter"
        );
        assert!(!s.tool_service.enabled, "工具服务必须默认关闭");
    }

    /// ADR 074 审查：手改 config.json 把避让区写坏了，读的时候只丢那几块、记日志，整份配置不恢复默认。
    #[test]
    fn broken_avoid_zones_do_not_reset_the_whole_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"toolService":{"enabled":true},"output":{"danmaku":{"fontSize":40},"overlay":{
                "avoidZones":[{"id":"top","space":"screen","rect":[0.0,0.0,1.0,0.05]},{"id":"bad","space":"screen","rect":[1.0,0.0,0.0,1.0]}],
                "gameAvoidZones":{"lol":"坏"}}}}"#,
        )
        .unwrap();
        let loaded = load_from_with_diagnostic(&path);
        assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
        assert!(loaded.settings.tool_service.enabled, "别的设置还在");
        assert_eq!(loaded.settings.output.danmaku.font_size, 40);
        let overlay = &loaded.settings.output.overlay;
        assert_eq!(overlay.avoid_zones.len(), 1);
        assert_eq!(overlay.avoid_zones[0].id, "top");
        assert!(overlay.game_avoid_zones.is_empty());
        std::fs::write(
            &path,
            r#"{"toolService":{"enabled":true},"output":{"overlay":"坏"}}"#,
        )
        .unwrap();
        let loaded = load_from_with_diagnostic(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.settings.tool_service.enabled);
        assert!(loaded.settings.output.overlay.is_empty());
    }

    #[test]
    fn tool_service_setting_defaults_off_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        // 旧配置缺 toolService 段：合并默认值 = 关闭
        std::fs::write(&path, r#"{"language":"zh"}"#).unwrap();
        let loaded = load_from_with_diagnostic(&path);
        assert!(loaded.warning.is_none());
        assert!(!loaded.settings.tool_service.enabled);

        std::fs::write(&path, r#"{"toolService":{"enabled":true}}"#).unwrap();
        assert!(load_from(&path).tool_service.enabled);

        let mut settings = Settings::default();
        settings.tool_service.enabled = true;
        save_to(&path, &settings).unwrap();
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["toolService"]["enabled"], serde_json::json!(true));
        assert!(load_from(&path).tool_service.enabled);

        // 类型错误不被静默当成开启
        let bad: Result<Settings, _> = serde_json::from_value({
            let mut merged = serde_json::to_value(Settings::default()).unwrap();
            merge_json(
                &mut merged,
                &serde_json::json!({"toolService":{"enabled":"yes"}}),
            );
            merged
        });
        assert!(bad.is_err());

        // 在线 OCR 连接默认未配置，配置后 round-trip
        assert!(Settings::default()
            .tool_service
            .ocr
            .deepseek_connection_id
            .is_none());
        std::fs::write(
            &path,
            r#"{"toolService":{"enabled":true,"ocr":{"deepseekConnectionId":"ds"}}}"#,
        )
        .unwrap();
        assert_eq!(
            load_from(&path)
                .tool_service
                .ocr
                .deepseek_connection_id
                .as_deref(),
            Some("ds")
        );
    }

    #[test]
    fn load_seeds_default_blocklist_pipeline_from_legacy_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"postProcessing":{"enabled":false,"pipeline":{"id":"default","steps":[]}}}"#,
        )
        .unwrap();
        let settings = load_from(&path);
        assert!(settings.post_processing.enabled);
        assert_eq!(settings.post_processing.active_pipeline_id, "blocklist");
        assert_eq!(
            settings.post_processing.pipelines[0].steps[0].processor_id,
            "builtin.blocklist-filter"
        );
    }

    #[test]
    fn load_wraps_legacy_custom_pipeline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{
              "postProcessing":{
                "enabled":true,
                "pipeline":{
                  "id":"mine",
                  "steps":[{"id":"s1","processorId":"mock.append-exclamation","enabled":true}]
                }
              }
            }"#,
        )
        .unwrap();
        let settings = load_from(&path);
        assert!(settings.post_processing.enabled);
        assert_eq!(settings.post_processing.active_pipeline_id, "mine");
        assert_eq!(settings.post_processing.pipelines.len(), 1);
        assert_eq!(settings.post_processing.pipelines[0].display_name, "mine");
        assert_eq!(
            settings.post_processing.pipelines[0].steps[0].processor_id,
            "mock.append-exclamation"
        );
    }

    #[test]
    fn roundtrip_serialize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let s = Settings {
            automation_stop_hotkey: "Alt+V".into(),
            hotkey_backend: HotkeyBackend::Llhook,
            lower_speaker_volume_while_listening: true,
            stt_engine: "mock-stream".into(),
            ..Settings::default()
        };
        save_to(&path, &s).unwrap();

        let loaded = load_from(&path);
        assert_eq!(loaded.automation_stop_hotkey, "Alt+V");
        assert_eq!(loaded.hotkey_backend, HotkeyBackend::Llhook);
        assert!(loaded.lower_speaker_volume_while_listening);
        assert_eq!(loaded.stt_engine, "mock-stream");
    }

    #[test]
    fn session_options_merge_family_and_io_keys() {
        let mut s = Settings {
            engine_options: serde_json::json!({
                "sherpa-onnx-sensevoice": { "threads": 2 },
                "sherpa-offline": { "model": "sense-voice-zh-en-ja-ko-yue-2024-07-17" }
            }),
            active_model_id: "sense-voice-zh-en-ja-ko-yue-2024-07-17".into(),
            ..Settings::default()
        };
        s.model_configs.insert(
            "sense-voice-zh-en-ja-ko-yue-2024-07-17".into(),
            serde_json::json!({ "language": "yue" }),
        );
        let opts = s.session_options("sherpa-onnx-sensevoice");
        assert_eq!(opts["threads"], 2);
        assert_eq!(opts["language"], "yue");
        assert_eq!(opts["model"], "sense-voice-zh-en-ja-ko-yue-2024-07-17");
        let via_io = s.session_options("sherpa-offline");
        assert_eq!(via_io["language"], "yue");
        assert_eq!(via_io["model"], "sense-voice-zh-en-ja-ko-yue-2024-07-17");
    }

    #[test]
    fn session_options_do_not_mix_legacy_offline_families() {
        let s = Settings {
            active_model_id: String::new(),
            engine_options: serde_json::json!({
                "sherpa-onnx-sensevoice": {
                    "model": "sense-voice-zh-en-ja-ko-yue-2024-07-17",
                    "language": "yue"
                }
            }),
            ..Settings::default()
        };

        let sensevoice = s.session_options("sherpa-onnx-sensevoice");
        assert_eq!(
            sensevoice["model"],
            "sense-voice-zh-en-ja-ko-yue-2024-07-17"
        );
        assert_eq!(sensevoice["language"], "yue");
    }

    #[test]
    fn load_rewrites_legacy_online_asr_engine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{ "sttEngine": "online-asr", "activeModelId": "iflytek-asr" }"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert_eq!(s.stt_engine, "iflytek-asr");

        std::fs::write(
            &path,
            r#"{ "sttEngine": "online-asr", "engineOptions": { "online-asr": { "model": "volcano-asr" } } }"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert_eq!(s.stt_engine, "volcano-asr");
    }

    #[test]
    fn load_rewrites_legacy_sherpa_family_engine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{
                "sttEngine": "sherpa-onnx-x-asr-zh-en",
                "engineOptions": {
                    "sherpa-onnx-x-asr-zh-en": { "provider": "cpu", "model": "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05" }
                }
            }"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert_eq!(s.stt_engine, "sherpa-streaming");
        assert_eq!(
            s.active_model_id,
            "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05"
        );
        assert_eq!(s.engine_options["sherpa-streaming"]["provider"], "cpu");

        std::fs::write(&path, r#"{ "sttEngine": "sherpa-onnx-sensevoice" }"#).unwrap();
        let s = load_from(&path);
        assert_eq!(s.stt_engine, "sherpa-offline");
    }

    #[test]
    fn first_run_creates_default_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        assert!(!path.exists());
        let s = load_from(&path);
        assert_eq!(s.automation_stop_hotkey, "Ctrl+Shift+F12");
        assert!(path.exists(), "首次运行应落盘默认配置");
    }

    #[test]
    fn missing_fields_merged_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        // 老版本配置只写了部分字段
        std::fs::write(
            &path,
            r#"{ "automationStopHotkey": "F9", "language": "en" }"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert_eq!(s.automation_stop_hotkey, "F9");
        assert_eq!(
            s.hotkey_backend,
            HotkeyBackend::Auto,
            "缺失字段用默认值合并"
        );
        assert_eq!(s.language, "en");
        assert_eq!(s.stt_engine, "sherpa-streaming");
        assert!(!s.eval_recording);
        assert!(!s.lower_speaker_volume_while_listening);
        assert_eq!(
            s.download.source,
            DownloadSource::Auto,
            "老配置缺 download 段合并默认"
        );
        assert_eq!(s.download.gh_proxy, "https://ghfast.top/");
        assert!(!s.ui.first_run_completed, "老配置缺 ui 段合并默认 = 未完成");
        assert_eq!(s.vad.threshold, 0.5, "老配置缺 vad 段合并默认");
        assert_eq!(s.vad.min_speech_ms, 50);
        assert_eq!(s.vad.min_silence_ms, 50);
        assert_eq!(s.hotwords_score, 3.5, "老配置缺 hotwordsScore 合并默认");
        assert!(
            s.sound_feedback.record.enabled && s.sound_feedback.send.enabled,
            "老配置缺 soundFeedback 段合并默认 = 两者开启"
        );
        assert_eq!(s.sound_feedback.record.volume, 60);
        assert_eq!(s.sound_feedback.send.volume, 60);
        assert_eq!(s.sound_feedback.record.sound_id, "rise", "录制音默认上扬");
        assert_eq!(s.sound_feedback.send.sound_id, "fall", "发送音默认下沉");
    }

    #[test]
    fn speaker_volume_setting_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let settings = Settings {
            lower_speaker_volume_while_listening: true,
            ..Settings::default()
        };
        save_to(&path, &settings).unwrap();

        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["lowerSpeakerVolumeWhileListening"], true);
        assert!(load_from(&path).lower_speaker_volume_while_listening);
    }

    #[test]
    fn sound_feedback_partial_patch_preserves_siblings() {
        // 音效卡片只 patch 单项的某个键：其余键与另一项全部保留
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{ "soundFeedback": { "record": { "enabled": false, "soundId": "chirp-up" }, "send": { "volume": 40 } } }"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert!(!s.sound_feedback.record.enabled);
        assert_eq!(s.sound_feedback.record.sound_id, "chirp-up");
        assert_eq!(s.sound_feedback.record.volume, 60);
        assert_eq!(s.sound_feedback.send.volume, 40);
        assert_eq!(s.sound_feedback.send.sound_id, "fall");
        assert!(s.sound_feedback.send.enabled);

        let mut merged = serde_json::to_value(&s).unwrap();
        merge_json(
            &mut merged,
            &serde_json::json!({ "soundFeedback": { "record": { "volume": 25 } } }),
        );
        let patched: Settings = serde_json::from_value(merged).unwrap();
        assert!(
            !patched.sound_feedback.record.enabled,
            "未 patch 的 enabled 保留"
        );
        assert_eq!(patched.sound_feedback.record.sound_id, "chirp-up");
        assert_eq!(patched.sound_feedback.record.volume, 25);
        assert_eq!(patched.sound_feedback.send.volume, 40, "另一项不受影响");
    }

    #[test]
    fn vad_partial_patch_preserves_siblings() {
        // 高级页滑块只 patch vad 段里的单个键：merge_json 嵌套合并应保留兄弟键
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        // 手写一段含 vad 段的 JSON，模拟用户已改过阈值
        std::fs::write(
            &path,
            r#"{ "vad": { "threshold": 0.7 }, "hotwordsScore": 6 }"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert_eq!(s.vad.threshold, 0.7);
        assert_eq!(s.vad.min_speech_ms, 50, "兄弟键保留默认");
        assert_eq!(s.vad.min_silence_ms, 50);
        assert_eq!(s.hotwords_score, 6.0);

        // 模拟前端 patch 只带一个子键：vad.threshold 覆盖，其余不动
        let mut merged = serde_json::to_value(&s).unwrap();
        merge_json(
            &mut merged,
            &serde_json::json!({ "vad": { "minSpeechMs": 120 } }),
        );
        let patched: Settings = serde_json::from_value(merged).unwrap();
        assert_eq!(patched.vad.threshold, 0.7, "未 patch 的键保留");
        assert_eq!(patched.vad.min_speech_ms, 120);
        assert_eq!(patched.vad.min_silence_ms, 50);
    }

    #[test]
    fn download_config_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut s = Settings::default();
        s.download.source = DownloadSource::Mirror;
        s.download.gh_proxy = "https://gh-proxy.example.com/".into();
        save_to(&path, &s).unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded.download.source, DownloadSource::Mirror);
        assert_eq!(loaded.download.gh_proxy, "https://gh-proxy.example.com/");
        // 序列化键名 camelCase：ghProxy / source 小写枚举
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"ghProxy\""));
        assert!(raw.contains("\"mirror\""));
    }

    #[test]
    fn download_source_rejects_unknown_value() {
        // 非法枚举值整体回退默认（serde 反序列化失败 → unwrap_or_default）
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{ "download": { "source": "fastest", "ghProxy": "https://x/" } }"#,
        )
        .unwrap();
        let s = load_from(&path);
        assert_eq!(s.download.source, DownloadSource::Auto);
        assert_eq!(s.download.gh_proxy, "https://ghfast.top/");
    }

    #[test]
    fn ui_first_run_completed_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut s = Settings::default();
        s.ui.first_run_completed = true;
        save_to(&path, &s).unwrap();
        let loaded = load_from(&path);
        assert!(loaded.ui.first_run_completed);
    }

    #[test]
    fn old_start_page_values_still_read_and_are_dropped() {
        // ui.startPage 只有“打开时显示语音输入”一个取值有用，跟老用户模式一起删了（ADR 056 第 3 期）：
        // 旧配置里的值（含以后的、不认识的）照常读进来，不当成坏配置，保存时不再写
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        for raw in [
            br#"{"agent":{},"toolService":{},"ui":{"firstRunCompleted":true,"startPage":"voiceInput"}}"#.as_slice(),
            br#"{"agent":{},"toolService":{},"ui":{"firstRunCompleted":true,"startPage":"somethingNew"}}"#.as_slice(),
        ] {
            std::fs::write(&path, raw).unwrap();
            let loaded = load_from_with_diagnostic(&path);
            assert!(loaded.warning.is_none());
            assert!(loaded.settings.ui.first_run_completed);
            save_to(&path, &loaded.settings).unwrap();
            let disk: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert!(disk["ui"].get("startPage").is_none());
            assert_eq!(disk["ui"]["firstRunCompleted"], true);
        }

        // 0.1.x 配置里没有这个字段
        std::fs::write(
            &path,
            br#"{"hotkey":{"key":"F8","mode":"hold"},"ui":{"firstRunCompleted":true,"autoStart":true}}"#,
        )
        .unwrap();
        let old = load_from_with_diagnostic(&path);
        assert!(old.warning.is_none());
        assert!(old.settings.ui.auto_start);
    }

    #[test]
    fn auto_start_and_models_dir_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut s = Settings::default();
        s.ui.auto_start = true;
        s.models.dir = "D:\\kotone-models".into();
        save_to(&path, &s).unwrap();
        let loaded = load_from(&path);
        assert!(loaded.ui.auto_start);
        assert_eq!(loaded.models.dir, "D:\\kotone-models");
    }

    #[test]
    fn corrupt_file_falls_back_to_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, "not json {{{").unwrap();
        let loaded = load_from_with_diagnostic(&path);
        assert_eq!(loaded.settings.automation_stop_hotkey, "Ctrl+Shift+F12");
        assert!(loaded.warning.is_some());
        let backup = path.with_extension("json.corrupt");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "not json {{{");
        assert!(path.exists(), "恢复后应写入一份新的默认配置");
    }

    #[test]
    fn corrupt_backup_never_overwrites_an_existing_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(path.with_extension("json.corrupt"), "older broken config").unwrap();
        std::fs::write(&path, "new broken config").unwrap();

        let loaded = load_from_with_diagnostic(&path);
        assert!(loaded.warning.is_some());
        assert_eq!(
            std::fs::read_to_string(path.with_extension("json.corrupt")).unwrap(),
            "older broken config"
        );
        assert_eq!(
            std::fs::read_to_string(path.with_extension("json.corrupt.1")).unwrap(),
            "new broken config"
        );
    }

    #[test]
    fn unreadable_config_is_preserved_before_default_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("original"), "keep me").unwrap();

        let loaded = load_from_with_diagnostic(&path);

        assert!(loaded.warning.is_some());
        assert!(path.is_file(), "恢复后的 config.json 应为默认配置文件");
        assert_eq!(
            std::fs::read_to_string(path.with_extension("json.corrupt").join("original")).unwrap(),
            "keep me"
        );
    }

    #[test]
    fn repository_does_not_publish_or_persist_failed_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let old = Settings::default();
        save_to(&path, &old).unwrap();
        let shared = Arc::new(RwLock::new(old.clone()));
        let repository = SettingsRepository::new_at(shared.clone(), path.clone());

        let error = repository
            .update_with(
                |next| {
                    next.automation_stop_hotkey = "Alt+V".into();
                    Ok(())
                },
                |_, _| Err::<(), _>("模拟热键注册冲突".into()),
                |_, _| Ok(()),
            )
            .unwrap_err();

        assert!(error.contains("模拟热键注册冲突"));
        assert_eq!(
            shared.read().unwrap().automation_stop_hotkey,
            "Ctrl+Shift+F12"
        );
        assert_eq!(load_from(&path).automation_stop_hotkey, "Ctrl+Shift+F12");
    }

    #[test]
    fn repository_merges_each_serial_update_from_latest_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let old = Settings::default();
        save_to(&path, &old).unwrap();
        let shared = Arc::new(RwLock::new(old));
        let repository = SettingsRepository::new_at(shared.clone(), path.clone());

        repository
            .update(|next| {
                next.language = "en".into();
                Ok(())
            })
            .unwrap();
        repository
            .update(|next| {
                next.audio_device_id = "mic-2".into();
                Ok(())
            })
            .unwrap();

        let memory = shared.read().unwrap().clone();
        let disk = load_from(&path);
        assert_eq!(memory.language, "en");
        assert_eq!(memory.audio_device_id, "mic-2");
        assert_eq!(disk.language, memory.language);
        assert_eq!(disk.audio_device_id, memory.audio_device_id);
    }

    #[test]
    fn repository_does_not_publish_when_config_save_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::create_dir(&path).unwrap(); // rename(tmp, directory) 必然失败
        let shared = Arc::new(RwLock::new(Settings::default()));
        let repository = SettingsRepository::new_at(shared.clone(), path);

        let result = repository.update(|next| {
            next.language = "en".into();
            Ok(())
        });

        assert!(result.is_err());
        assert_eq!(shared.read().unwrap().language, "zh");
    }

    #[test]
    fn repository_serializes_concurrent_mutations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let initial = Settings::default();
        save_to(&path, &initial).unwrap();
        let shared = Arc::new(RwLock::new(initial));
        let repository = Arc::new(SettingsRepository::new_at(shared.clone(), path.clone()));
        let mut workers = Vec::new();
        for _ in 0..16 {
            let repository = repository.clone();
            workers.push(std::thread::spawn(move || {
                repository.update(|next| {
                    next.history.max_records += 1;
                    Ok(())
                })
            }));
        }
        for worker in workers {
            worker.join().unwrap().unwrap();
        }

        assert_eq!(shared.read().unwrap().history.max_records, 1016);
        assert_eq!(load_from(&path).history.max_records, 1016);
    }

    /// 语音输入搬进插件（ADR 038 第 5 步）：旧配置的顶层字段读得进来，保存时写进
    /// `plugins.voice-input.settings`，再读回来一样；插件自己的开关和别的设置不动。
    /// 语音输入删掉以后（ADR 056 第 2 期）只剩文字处理和识别记录两项还这样搬。
    #[test]
    fn voice_input_settings_are_read_old_and_written_new() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            serde_json::json!({
                "history": {"mode": "off"},
                "postProcessing": {"enabled": false, "activePipelineId": "blocklist", "pipelines": [
                    {"id": "blocklist", "displayName": "我的屏蔽词", "steps": []}
                ]},
                "plugins": {"voice-input": {"enabled": true, "settings": {"note": "插件自己的"}}}
            })
            .to_string(),
        )
        .unwrap();
        let old = load_from(&path);
        assert_eq!(old.history.mode, crate::history::HistoryMode::Off);
        assert!(!old.post_processing.enabled);
        assert_eq!(old.post_processing.pipelines[0].display_name, "我的屏蔽词");

        save_to(&path, &old).unwrap();
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for key in VOICE_INPUT_SETTINGS {
            assert!(file.get(*key).is_none(), "{key} 不再写在顶层");
            assert!(
                file["plugins"]["voice-input"]["settings"]
                    .get(*key)
                    .is_some(),
                "{key} 写进插件"
            );
        }
        assert_eq!(file["plugins"]["voice-input"]["enabled"], true);
        assert_eq!(
            file["plugins"]["voice-input"]["settings"]["note"],
            "插件自己的"
        );

        let again = load_from(&path);
        assert_eq!(again.history.mode, crate::history::HistoryMode::Off);
        assert_eq!(
            again.post_processing.pipelines[0].display_name,
            "我的屏蔽词"
        );
        assert!(again.plugins["voice-input"]
            .settings
            .get("history")
            .is_none());
    }

    /// 新旧两处都有（装回过旧版本又升级）：新位置为准。
    #[test]
    fn voice_input_settings_in_the_new_place_win() {
        let mut user = serde_json::json!({
            "history": {"mode": "capped"},
            "plugins": {"voice-input": {"settings": {"history": {"mode": "off"}}}}
        });
        lift_voice_input_json(&mut user);
        assert_eq!(user["history"]["mode"], "off");
        assert!(user["plugins"]["voice-input"]["settings"]
            .as_object()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn save_to_serializes_the_shared_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join("config.json"));
        let barrier = Arc::new(std::sync::Barrier::new(17));
        let mut workers = Vec::new();
        for index in 0..16 {
            let path = path.clone();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                let settings = Settings {
                    language: format!("lang-{index}"),
                    ..Settings::default()
                };
                barrier.wait();
                save_to(&path, &settings)
            }));
        }
        barrier.wait();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }

        let loaded = load_from(&path);
        assert!(loaded.language.starts_with("lang-"));
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn legacy_config_without_connections_defaults_to_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        let settings = load_from(&path);
        assert!(settings.connections.is_empty());
    }

    #[test]
    fn settings_connection_resolver_reads_public_fields_only() {
        use crate::connection::{Connection, ConnectionKind, ConnectionResolver};

        let mut settings = Settings::default();
        settings.connections.push(Connection {
            id: "dashscope-main".into(),
            display_name: "通义".into(),
            kind: ConnectionKind::Remote,
            provider: "dashscope".into(),
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            model: "qwen-turbo".into(),
        });
        let resolver = SettingsConnectionResolver::new(Arc::new(RwLock::new(settings)));
        let resolved = resolver.resolve("dashscope-main").unwrap();
        assert_eq!(resolved.model, "qwen-turbo");
        assert!(resolved.api_key.is_none());
        assert!(resolver
            .resolve("missing")
            .unwrap_err()
            .contains("未找到连接"));
    }

    /// 以前的 `save_to`：整份写（ADR 073 以前的完整文件就是这个样子）。
    fn write_old_full_file(path: &Path, settings: &Settings) {
        let mut value = serde_json::to_value(settings).unwrap();
        stash_voice_input_json(&mut value);
        std::fs::write(path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    }

    fn read_raw(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// ADR 073 只存非默认：旧的完整文件照常读；再写出去只剩覆写（和默认一样的不写，读配置时的迁移要看的几项照写）；
    /// 再读回来值一样。
    /// 手改 `config.json` 把说话队列的四项写出范围（太大、太小、负数、小数、`u8` 装不下的数）：读的时候夹回范围，别的项照样
    /// 读进来（不把整份当坏的恢复默认），之后存设置照常过得了校验。
    #[test]
    fn out_of_range_speech_parameters_are_clamped_on_load() {
        use crate::output::settings::SpeechSettings;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"vadSilenceMs": 1234, "output": {"speech": {"interruptMinUrgency": 9, "mergeWindowMs": 99999, "mergeMaxItems": 0, "queueMaxLen": -3}}}"#,
        )
        .unwrap();
        let loaded = load_from_with_diagnostic(&path);
        assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
        let loaded = loaded.settings;
        assert_eq!(loaded.vad_silence_ms, 1234);
        assert_eq!(
            loaded.output.speech,
            SpeechSettings {
                interrupt_min_urgency: 3,
                merge_window_ms: 3000,
                merge_max_items: 1,
                queue_max_len: 2,
            }
        );
        assert_eq!(loaded.output.validate(), Ok(()));
        // u8 装不下的数、小数
        std::fs::write(
            &path,
            r#"{"vadSilenceMs": 1234, "output": {"speech": {"interruptMinUrgency": 300, "mergeWindowMs": 450.6}}}"#,
        )
        .unwrap();
        let loaded = load_from_with_diagnostic(&path);
        assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
        let loaded = loaded.settings;
        assert_eq!(loaded.vad_silence_ms, 1234);
        assert_eq!(loaded.output.speech.interrupt_min_urgency, 3);
        assert_eq!(loaded.output.speech.merge_window_ms, 451);
        // 之后存别的设置照常能存（存的时候校验整份输出设置）
        let repository = SettingsRepository::new_at(Arc::new(RwLock::new(loaded)), path.clone());
        let (_, next, ()) = repository
            .update_with(
                |next| {
                    next.vad_silence_ms = 900;
                    next.output.validate()
                },
                |_, _| Ok(()),
                |_, _| Ok(()),
            )
            .unwrap();
        assert_eq!(next.vad_silence_ms, 900);
        assert_eq!(load_from(&path).output.speech, next.output.speech);
        // 范围里的不动，不是数的照旧由读配置的校验管
        let mut json =
            serde_json::json!({"output": {"speech": {"mergeWindowMs": 300, "queueMaxLen": "8"}}});
        assert!(crate::output::settings::clamp_speech_json(&mut json).is_empty());
        assert_eq!(json["output"]["speech"]["queueMaxLen"], "8");
    }

    #[test]
    fn old_full_file_reads_then_writes_only_overrides_and_reads_back_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut settings = Settings {
            hotkey_backend: HotkeyBackend::Llhook,
            ..Settings::default()
        };
        settings.output.danmaku.font_size = 40;
        settings.output.speech.merge_window_ms = 800;
        settings.tool_service.enabled = true;
        settings.post_processing.enabled = false;
        settings.plugins.entry("lol".into()).or_default().enabled = Some(false);
        write_old_full_file(&path, &settings);
        let old = read_raw(&path);
        assert!(old.get("vadSilenceMs").is_some(), "旧文件是整份的");

        let loaded = load_from(&path);
        assert_eq!(loaded.hotkey_backend, HotkeyBackend::Llhook);
        assert_eq!(loaded.output.danmaku.font_size, 40);
        assert_eq!(loaded.output.speech.merge_window_ms, 800);
        assert!(!loaded.post_processing.enabled);
        save_to(&path, &loaded).unwrap();
        let written = read_raw(&path);
        // 只剩覆写
        for absent in [
            "vadSilenceMs",
            "language",
            "audioDeviceId",
            "sttEngine",
            "ui",
            "vad",
            "download",
        ] {
            assert!(
                written.get(absent).is_none(),
                "{absent} 和默认一样，不该写：{written}"
            );
        }
        assert_eq!(written["hotkeyBackend"], "llhook");
        assert_eq!(
            written["output"],
            serde_json::json!({"danmaku": {"fontSize": 40}, "speech": {"mergeWindowMs": 800}})
        );
        assert_eq!(written["toolService"], serde_json::json!({"enabled": true}));
        assert_eq!(written["plugins"]["lol"]["enabled"], false);
        // 读配置时的迁移看的几项照写（和默认一样也写）
        for pinned in crate::config::overrides::PINNED {
            let found = pinned
                .split('.')
                .try_fold(&written, |node, part| node.get(part));
            assert!(found.is_some(), "{pinned} 要一直写：{written}");
        }
        // 文字处理改了一项：整段写（寄存在语音输入插件的设置下）
        let post = &written["plugins"]["voice-input"]["settings"]["postProcessing"];
        assert_eq!(post["enabled"], false);
        assert!(post.get("pipelines").is_some(), "整段写：{post}");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.len() * 3 < serde_json::to_string_pretty(&old).unwrap().len(),
            "只存覆写的文件小得多"
        );

        // 再读回来值一样
        let again = load_from(&path);
        assert_eq!(
            serde_json::to_value(&again).unwrap(),
            serde_json::to_value(&loaded).unwrap()
        );
        // 再存一次、再读：稳定
        save_to(&path, &again).unwrap();
        assert_eq!(read_raw(&path), written);
    }

    /// 新装的默认配置只写那几项要一直写的；读回来就是默认。
    #[test]
    fn a_default_config_is_tiny_and_reads_back_as_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let first = load_from(&path);
        let written = read_raw(&path);
        let mut keys: Vec<&String> = written.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["assistant", "automationStopHotkey", "hotkeys"],
            "{written}"
        );
        let again = load_from(&path);
        assert_eq!(
            serde_json::to_value(&again).unwrap(),
            serde_json::to_value(&first).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&again).unwrap(),
            serde_json::to_value(Settings::default()).unwrap()
        );
    }

    /// 0.1.x 那种很老的配置（没有呼叫键的迁移标记、没有热键表、没有 callMode）：读进来迁好，只存覆写以后再读一样——迁移看
    /// “有没有这一项”的几处不会因为不写默认值而再迁一次。
    #[test]
    fn migrated_old_configs_survive_only_overrides() {
        for old in [
            serde_json::json!({"hotkey": "F2", "assistant": {"hotkey": "`", "followUpSeconds": 0}}),
            serde_json::json!({"ui": {"legacyUpgrade": "optedIn"}, "assistant": {"companionBindings": {"hotkey": "F9", "connectionId": "ds"}}}),
            serde_json::json!({"agent": {"progressSpeech": false}, "assistant": {"hotkey": "`", "callHotkeyRevision": 1}}),
            serde_json::json!({"postProcessing": {"enabled": true, "pipeline": {"steps": [{"kind": "blocklist"}]}}}),
            serde_json::json!({"music": {"volume": 40}, "voiceChat": {"enabled": true}, "lol": {"enabled": false}}),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.json");
            std::fs::write(&path, old.to_string()).unwrap();
            let loaded = load_from(&path);
            save_to(&path, &loaded).unwrap();
            let again = load_from(&path);
            let same = |s: &Settings| comparable(serde_json::to_value(s).unwrap());
            assert_eq!(same(&again), same(&loaded), "{old}");
            assert!(
                read_raw(&path).get("vadSilenceMs").is_none(),
                "只存覆写：{old}"
            );
            save_to(&path, &again).unwrap();
            assert_eq!(same(&load_from(&path)), same(&loaded), "{old}");
        }
    }

    /// 兜底：只存覆写的那份读回来会不一样（读配置时有迁移看“有没有这一项”、又没列进 `PINNED` 的）就整份照旧写。这里用
    /// 一个不钉 `assistant.callIdleSeconds` 的去默认来演：把“接着听”关了（`followUpSeconds: 0`）、通话超时还是缺省 30 秒时，
    /// 不写 `callIdleSeconds` 读回来会被迁成 0（不通话）。
    #[test]
    fn overrides_that_would_read_back_differently_fall_back_to_the_whole_file() {
        let mut settings = Settings::default();
        settings.assistant.follow_up_seconds = 0;
        assert_eq!(settings.assistant.call_idle_seconds, 30);
        let without_pin = |full: &serde_json::Value, default: &serde_json::Value| {
            let mut pruned = crate::config::overrides::prune(full, default);
            pruned["assistant"]
                .as_object_mut()
                .unwrap()
                .remove("callIdleSeconds");
            pruned
        };
        let written = file_json_with(&settings, without_pin).unwrap();
        assert_eq!(written["assistant"]["callIdleSeconds"], 30, "整份写");
        assert!(written.get("vadSilenceMs").is_some(), "整份写");
        let back = settings_from_file_json(written).unwrap();
        assert_eq!(back.assistant.call_idle_seconds, 30);
        // 照常（钉着）只写覆写，读回来一样
        let written = file_json(&settings).unwrap();
        assert!(written.get("vadSilenceMs").is_none());
        assert_eq!(written["assistant"]["callIdleSeconds"], 30);
        assert_eq!(
            settings_from_file_json(written)
                .unwrap()
                .assistant
                .call_idle_seconds,
            30
        );
    }
}
