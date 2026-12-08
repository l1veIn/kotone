//! 用户配置读写：~/.kotone/config.json（docs/development.md §5.1、§5.4）
//!
//! 首次运行生成默认配置；缺失字段用默认值合并，保证向前兼容。

mod services;
mod storage;
mod ui;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use services::default_vad_silence_ms;

/// 读旧配置时的迁移挪到了 `upgrade.rs`（ADR 072）：别处按原来的名字引用的这几个从这里照旧拿得到。
pub use crate::upgrade::old_config::{
    migrate_plugins_json, park_retired_game_voice_json, park_retired_voice_input_json,
    RETIRED_GAME_VOICE, RETIRED_VOICE_INPUT_AT_TOP, RETIRED_VOICE_INPUT_IN_PLUGIN,
};
pub use services::{
    default_hotwords_score, BrowserConfig, BrowserExtensionConfig, DownloadConfig, DownloadSource,
    ModelsConfig, OcrConfig, SearchConfig, ToolOcrConfig, ToolServiceConfig, VadConfig,
    DEFAULT_VAD_SILENCE_MS,
};
pub(crate) use storage::merge_json_objects;
pub use storage::{
    config_path, isolated_home, kotone_dir, load, load_from, load_from_with_diagnostic,
    load_with_diagnostic, merge_json, peek_elevation, save, save_to, SettingsLoadResult,
    SettingsRepository, HOME_ENV,
};
pub use ui::{
    DiagnosticsConfig, SidebarConfig, SoundFeedbackConfig, SoundFeedbackItemConfig, UiConfig,
    SIDEBAR_ALWAYS_SHOWN,
};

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
    /// 配置是哪一版写的（ADR 072）：[`crate::upgrade::CONFIG_VERSION`]（2）= 0.2.0 起。文件里没有这一项的是 0.2 以前的配置，读进来是
    /// 0：第一次启动先备份、再升级，跑完写 2（[`crate::upgrade::to_0_2`]）。是 0 时不写进文件（升级以前哪里存了一次，照样认得出是
    /// 以前的配置）。程序自己写，玩家、她、外部 Agent 都不改（配置目录里是内部项）。
    #[serde(
        default = "crate::upgrade::current_config_version",
        skip_serializing_if = "crate::upgrade::is_before_0_2"
    )]
    pub config_version: u32,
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
    /// 旧的 `lol.enabled`（ADR 035）读进来时搬到 `plugins.lol.sources.client`（[`crate::upgrade::old_config::migrate_plugins_json`]）。
    #[serde(default)]
    pub plugins: std::collections::BTreeMap<String, PluginConfig>,
    /// 热键表（ADR 040 D8）：`hotkeys.bindings`，每条 键 + 命令，或者玩家自己加的（叫她带一句话、运行一条自动化，ADR 063
    /// 只剩两种）。新字段，旧版本会忽略；热键的旧字段（呼叫键、`automationStopHotkey`、快捷指令
    /// `assistant.companion.quickMessages`）是它的镜像，每次保存照表写全（[`crate::hotkey_bindings`]、
    /// [`crate::hotkey_custom`]：读旧写新、旧写法照样能改）。
    #[serde(default)]
    pub hotkeys: crate::hotkey_bindings::HotkeysConfig,
    /// 玩家按游戏改的方法（ADR 061“入口和方法”）：游戏 id → 入口（`game_chat.send` …）→ 方法 id（`screen`、插件经桥登记的
    /// `<插件 id>/<方法短名>`，例如游戏库的按键发法、英雄联盟选人阶段的 `lol/chat_client` …；以前的 `keys`、`console`、
    /// `lol/client` 升级时换掉）。缺省空 = 照先后（专门插件 > 游戏库 > 内置默认）。这一期只有数据和判断，界面位置 ADR 069 定。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub game_methods: crate::output::method::MethodChoices,
    /// 快捷轮盘（ADR 076）：全局与按游戏覆盖的扇区轮盘配置。
    #[serde(default)]
    pub radial_menu: crate::radial::RadialMenuConfig,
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
    /// 以前插件的内置推送开关（`plugins.<id>.pushes.<推送>`，ADR 043 D4）。推送这个概念删了（ADR 068 收尾，第 9b 期），这一项
    /// **只给升级读**：外壳各插件的升级照它记“关过推送”的那一笔（`entry.pushes.remove(..)`），rc.17 升上来的不能丢这个来源。
    /// 没有别的地方读它，界面上也没有。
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

fn default_automation_stop_hotkey() -> String {
    "Ctrl+Shift+F12".into()
}

pub(super) fn default_true() -> bool {
    true
}

impl Default for Settings {
    /// 默认值对齐 docs/development.md §5.4 示例
    fn default() -> Self {
        Self {
            config_version: crate::upgrade::CONFIG_VERSION,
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
            ui: UiConfig::default(),
            models: ModelsConfig::default(),
            download: DownloadConfig::default(),
            sound_feedback: SoundFeedbackConfig::default(),
            vad: VadConfig::default(),
            hotwords_score: default_hotwords_score(),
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
            radial_menu: Default::default(),
        }
    }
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

#[cfg(test)]
mod tests;
