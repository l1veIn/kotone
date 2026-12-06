//! 浏览器、OCR、搜索、工具服务、模型存储/下载与 VAD 配置段。

use super::default_true;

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

/// 默认静音判停阈值（ms）：`vadSilenceMs` 的缺省值（识别里的 `kotone_stt::hearing::vad::DEFAULT_SILENCE_MS` 照它）。
pub const DEFAULT_VAD_SILENCE_MS: u32 = 700;

pub(super) fn default_vad_silence_ms() -> u32 {
    DEFAULT_VAD_SILENCE_MS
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

fn default_gh_proxy() -> String {
    "https://ghfast.top/".into()
}
