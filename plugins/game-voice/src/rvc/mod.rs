//! RVC v2 实时变声子系统（动态加载 DirectML / CPU ONNX Runtime + 独立工作进程）。
//!
//! - [`assets`]：ONNX Runtime DirectML 运行时与 ContentVec / FCPE / RMVPE 基础模型的按需下载、校验与一键清理；
//! - [`ort_ffi`]：纯 Rust ONNX Protobuf 结构检查器 + `libloading` 动态加载 `onnxruntime.dll`（DirectML / CPU 自动回退）+ RVC v2 推理管线；
//! - [`sola`]：流式分块缓冲、采样率对齐、RMS 静音门限、RMS 响度匹配与 SOLA 互相关平滑拼接；
//! - [`worker`]：独立子进程 `kotone.exe __rvc-worker` 与长度前缀二进制 IPC 协议；
//! - [`processor`]：实现 [`crate::changer::MicProcessor`] 的 [`RvcOnnxProcessor`]。

pub mod assets;
pub mod ort_ffi;
pub mod processor;
pub mod sola;
pub mod voices;
pub mod worker;

use serde::{Deserialize, Serialize};

pub use worker::worker_main;

/// RVC 变声支持的最低 / 最高音高偏移（半音）。
pub const RVC_MIN_PITCH_SEMITONES: f32 = -24.0;
pub const RVC_MAX_PITCH_SEMITONES: f32 = 24.0;
/// 默认流式分块时长（毫秒）。
pub const DEFAULT_RVC_CHUNK_MS: u32 = 200;
/// 默认 RMS 静音门限（dBFS）。
pub const DEFAULT_SILENCE_THRESHOLD_DB: f32 = -55.0;
/// 默认 RMS 响度混合比例（0.0 = 紧跟输入包络，1.0 = 保持合成输出包络）。
pub const DEFAULT_RMS_MIX_RATE: f32 = 0.5;
/// 单个 RVC 声线预设的默认 RMS 响度混合比例与静音门限。
pub const DEFAULT_VOICE_RMS_MIX_RATE: f32 = 0.25;
pub const DEFAULT_VOICE_SILENCE_THRESHOLD_DB: f32 = -50.0;
pub const VOICE_MIN_PITCH_SEMITONES: f32 = -12.0;
pub const VOICE_MAX_PITCH_SEMITONES: f32 = 12.0;
pub const VOICE_MIN_SILENCE_DB: f32 = -80.0;
pub const VOICE_MAX_SILENCE_DB: f32 = -20.0;

/// 变声器运行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangerMode {
    #[default]
    Off,
    Dsp,
    Rvc,
}

impl ChangerMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Dsp => "dsp",
            Self::Rvc => "rvc",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "dsp" => Some(Self::Dsp),
            "rvc" => Some(Self::Rvc),
            _ => None,
        }
    }
}

/// 基频（F0）提取模型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum F0Engine {
    #[default]
    Fcpe,
    Rmvpe,
}

impl F0Engine {
    pub fn id(self) -> &'static str {
        match self {
            Self::Fcpe => "fcpe",
            Self::Rmvpe => "rmvpe",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fcpe" => Some(Self::Fcpe),
            "rmvpe" => Some(Self::Rmvpe),
            _ => None,
        }
    }

    pub fn model_filename(self) -> &'static str {
        match self {
            Self::Fcpe => assets::FCPE_FILENAME,
            Self::Rmvpe => assets::RMVPE_FILENAME,
        }
    }
}

/// 推理加速设备偏好。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InferenceDevice {
    #[default]
    Auto,
    Cpu,
}

impl InferenceDevice {
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "dml" | "directml" => Some(Self::Auto),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }
}

fn default_rms_mix_rate() -> f32 {
    DEFAULT_RMS_MIX_RATE
}

fn default_chunk_ms() -> u32 {
    DEFAULT_RVC_CHUNK_MS
}

fn default_silence_threshold_db() -> f32 {
    DEFAULT_SILENCE_THRESHOLD_DB
}

/// RVC 变声实时配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RvcActiveConfig {
    #[serde(default)]
    pub voice_id: Option<String>,
    #[serde(default)]
    pub pitch_semitones: f32,
    #[serde(default = "default_rms_mix_rate")]
    pub rms_mix_rate: f32,
    #[serde(default)]
    pub f0_engine: F0Engine,
    #[serde(default)]
    pub device: InferenceDevice,
    #[serde(default = "default_chunk_ms")]
    pub chunk_ms: u32,
    #[serde(default = "default_silence_threshold_db")]
    pub silence_threshold_db: f32,
}

impl Default for RvcActiveConfig {
    fn default() -> Self {
        Self {
            voice_id: None,
            pitch_semitones: 0.0,
            rms_mix_rate: DEFAULT_RMS_MIX_RATE,
            f0_engine: F0Engine::Fcpe,
            device: InferenceDevice::Auto,
            chunk_ms: DEFAULT_RVC_CHUNK_MS,
            silence_threshold_db: DEFAULT_SILENCE_THRESHOLD_DB,
        }
    }
}

impl RvcActiveConfig {
    pub fn sanitized(&self) -> Self {
        let pitch = if self.pitch_semitones.is_finite() {
            self.pitch_semitones
                .clamp(RVC_MIN_PITCH_SEMITONES, RVC_MAX_PITCH_SEMITONES)
        } else {
            0.0
        };
        let rms_mix = if self.rms_mix_rate.is_finite() {
            self.rms_mix_rate.clamp(0.0, 1.0)
        } else {
            DEFAULT_RMS_MIX_RATE
        };
        let silence_db = if self.silence_threshold_db.is_finite() {
            self.silence_threshold_db.clamp(-90.0, -10.0)
        } else {
            DEFAULT_SILENCE_THRESHOLD_DB
        };
        Self {
            voice_id: self
                .voice_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            pitch_semitones: if pitch == 0.0 { 0.0 } else { pitch },
            rms_mix_rate: rms_mix,
            f0_engine: self.f0_engine,
            device: self.device,
            chunk_ms: self.chunk_ms.clamp(100, 400),
            silence_threshold_db: silence_db,
        }
    }

    pub fn to_voice_params(&self) -> RvcVoiceParams {
        let clean = self.sanitized();
        RvcVoiceParams {
            pitch_semitones: clean.pitch_semitones,
            rms_mix_rate: clean.rms_mix_rate,
            silence_threshold_db: clean.silence_threshold_db,
            f0_engine: clean.f0_engine,
            device: clean.device,
        }
    }

    pub fn apply_voice_params(&mut self, voice_id: &str, params: &RvcVoiceParams) {
        let p = params.sanitized();
        self.voice_id = Some(voice_id.to_string());
        self.pitch_semitones = p.pitch_semitones;
        self.rms_mix_rate = p.rms_mix_rate;
        self.silence_threshold_db = p.silence_threshold_db;
        self.f0_engine = p.f0_engine;
        self.device = p.device;
    }
}

fn default_voice_rms_mix_rate() -> f32 {
    DEFAULT_VOICE_RMS_MIX_RATE
}

fn default_voice_silence_threshold_db() -> f32 {
    DEFAULT_VOICE_SILENCE_THRESHOLD_DB
}

/// 音色独立推理参数（持久化在 `data/rvc/voices.json` 中，并热更新给 RVC 工作进程）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RvcVoiceParams {
    #[serde(default)]
    pub pitch_semitones: f32,
    #[serde(default = "default_voice_rms_mix_rate")]
    pub rms_mix_rate: f32,
    #[serde(default = "default_voice_silence_threshold_db")]
    pub silence_threshold_db: f32,
    #[serde(default)]
    pub f0_engine: F0Engine,
    #[serde(default)]
    pub device: InferenceDevice,
}

impl Default for RvcVoiceParams {
    fn default() -> Self {
        Self {
            pitch_semitones: 0.0,
            rms_mix_rate: DEFAULT_VOICE_RMS_MIX_RATE,
            silence_threshold_db: DEFAULT_VOICE_SILENCE_THRESHOLD_DB,
            f0_engine: F0Engine::Fcpe,
            device: InferenceDevice::Auto,
        }
    }
}

impl RvcVoiceParams {
    pub fn sanitized(&self) -> Self {
        let pitch = if self.pitch_semitones.is_finite() {
            self.pitch_semitones
                .clamp(VOICE_MIN_PITCH_SEMITONES, VOICE_MAX_PITCH_SEMITONES)
        } else {
            0.0
        };
        let rms = if self.rms_mix_rate.is_finite() {
            self.rms_mix_rate.clamp(0.0, 1.0)
        } else {
            DEFAULT_VOICE_RMS_MIX_RATE
        };
        let silence = if self.silence_threshold_db.is_finite() {
            self.silence_threshold_db
                .clamp(VOICE_MIN_SILENCE_DB, VOICE_MAX_SILENCE_DB)
        } else {
            DEFAULT_VOICE_SILENCE_THRESHOLD_DB
        };
        Self {
            pitch_semitones: if pitch == 0.0 { 0.0 } else { pitch },
            rms_mix_rate: rms,
            silence_threshold_db: silence,
            f0_engine: self.f0_engine,
            device: self.device,
        }
    }
}

/// 音色包条目描述。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RvcVoiceEntry {
    pub id: String,
    pub name: String,
    pub model_path: String,
    pub sample_rate: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub signature_summary: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub created_at_ms: u64,
    pub verified: bool,
    #[serde(default)]
    pub params: RvcVoiceParams,
}

/// ONNX Runtime DirectML 运行时就绪状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RvcRuntimeStatus {
    pub ready: bool,
    pub onnxruntime_present: bool,
    pub directml_present: bool,
    pub runtime_dir: String,
    pub active_device: Option<String>,
}

/// RVC 运行时与基础模型资产总览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RvcAssetsStatus {
    pub runtime: RvcRuntimeStatus,
    pub contentvec_ready: bool,
    pub fcpe_ready: bool,
    pub rmvpe_ready: bool,
    pub models_dir: String,
    pub missing: Vec<String>,
    pub download_state: assets::DownloadProgressState,
}

/// RVC 实时推理遥测指标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RvcMetrics {
    pub active_device: Option<String>,
    pub last_infer_ms: u32,
    pub fallback_count: u64,
    pub silence_skipped: u64,
    pub chunks_processed: u64,
    pub worker_running: bool,
    pub last_error: Option<String>,
}
