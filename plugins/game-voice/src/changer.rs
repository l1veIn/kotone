//! 实时变声器与可扩展麦克风处理管线（Pure-Rust DSP，MIT/Apache-2.0，零外部运行时依赖）。
//!
//! # 架构与扩展性（[`MicProcessor`]）
//!
//! [`VoiceRouter`] 在麦克风采集重采样到输出采样率之后、送入 [`crate::router::Mixer`] 之前，持有一个
//! `Box<dyn MicProcessor>`。所有音频帧均以单声道 `f32` PCM 传入 [`MicProcessor::process`]：
//!
//! - 默认实现是 [`DspVoiceChanger`]，全部纯 Rust 实时 DSP，低延迟、无外部模型文件；
//! - 未来接入神经网络变声引擎（例如 RVC v2 ONNX）时，只需新增一个结构体实现 [`MicProcessor`]，即可直接插入
//!   [`VoiceRouter`]，无需改动 `VoiceRouter` 或 `Mixer`：
//!
//! ```ignore
//! pub struct RvcOnnxProcessor {
//!     session: ort::Session,
//!     sample_rate: u32,
//!     hop_buf: Vec<f32>,
//!     bypass: bool,
//! }
//!
//! impl MicProcessor for RvcOnnxProcessor {
//!     fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
//!         // 累积到模型帧长后运行 ONNX 推理，将转换后的单声道 f32 PCM 写入 output
//!     }
//!     fn set_sample_rate(&mut self, rate: u32) { self.sample_rate = rate; }
//!     fn update_config(&mut self, config: &ChangerConfig) {
//!         self.bypass = config.preset == ChangerPreset::Off && config.pitch_semitones == 0.0;
//!     }
//!     fn reset(&mut self) { self.hop_buf.clear(); }
//!     fn is_bypass(&self) -> bool { self.bypass }
//! }
//! ```

use std::f32::consts::{PI, TAU};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::rvc::processor::{RvcOnnxProcessor, RvcTelemetry};
use crate::rvc::worker::{RvcWorkerClient, WorkerLaunchConfig};
use crate::rvc::{assets, voices, ChangerMode, F0Engine, InferenceDevice, RvcActiveConfig};

/// 音高微调范围（半音）。
pub const MIN_PITCH_SEMITONES: f32 = -12.0;
pub const MAX_PITCH_SEMITONES: f32 = 12.0;

/// 内置变声预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangerPreset {
    #[default]
    Off,
    Loli,
    Uncle,
    Robot,
    Radio,
    Ethereal,
}

impl ChangerPreset {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::Loli,
        Self::Uncle,
        Self::Robot,
        Self::Radio,
        Self::Ethereal,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Loli => "loli",
            Self::Uncle => "uncle",
            Self::Robot => "robot",
            Self::Radio => "radio",
            Self::Ethereal => "ethereal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "原声（关闭）",
            Self::Loli => "萝莉（升调）",
            Self::Uncle => "大叔（降调）",
            Self::Robot => "机器人",
            Self::Radio => "无线电",
            Self::Ethereal => "空灵混响",
        }
    }

    pub fn base_semitones(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Loli => 4.5,
            Self::Uncle => -4.0,
            Self::Robot => 0.0,
            Self::Radio => 0.0,
            Self::Ethereal => 0.0,
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "loli" => Some(Self::Loli),
            "uncle" => Some(Self::Uncle),
            "robot" => Some(Self::Robot),
            "radio" => Some(Self::Radio),
            "ethereal" => Some(Self::Ethereal),
            _ => None,
        }
    }
}

/// 变声器运行时配置（同步在插件设置与 `data/changer.json` 中）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangerConfig {
    /// 运行模式（`off` / `dsp` / `rvc`）；缺省且配置了预设或音高微调时向后兼容视为 `dsp`。
    #[serde(default)]
    pub mode: ChangerMode,
    #[serde(default)]
    pub preset: ChangerPreset,
    /// 自定义音高微调（半音，`-12.0..=12.0`），叠加在预设基础音高之上。
    #[serde(default)]
    pub pitch_semitones: f32,
    /// 本地耳返试听开关（默认关闭）。
    #[serde(default)]
    pub monitor: bool,
    /// RVC v2 神经网络变声参数。
    #[serde(default)]
    pub rvc: RvcActiveConfig,
}

impl Default for ChangerConfig {
    fn default() -> Self {
        Self {
            mode: ChangerMode::Off,
            preset: ChangerPreset::Off,
            pitch_semitones: 0.0,
            monitor: false,
            rvc: RvcActiveConfig::default(),
        }
    }
}

impl ChangerConfig {
    /// 清洗后的微调半音（屏蔽 NaN / -0.0，钳位到 `[-12.0, 12.0]`）。
    pub fn sanitized_pitch(&self) -> f32 {
        let p = if self.pitch_semitones.is_finite() {
            self.pitch_semitones
                .clamp(MIN_PITCH_SEMITONES, MAX_PITCH_SEMITONES)
        } else {
            0.0
        };
        if p == 0.0 {
            0.0
        } else {
            p
        }
    }

    /// 实际生效的移调半音（预设基础音高 + 自定义微调，钳位到 `[-12.0, 12.0]`）。
    pub fn effective_semitones(&self) -> f32 {
        let total = (self.preset.base_semitones() + self.sanitized_pitch())
            .clamp(MIN_PITCH_SEMITONES, MAX_PITCH_SEMITONES);
        if total == 0.0 {
            0.0
        } else {
            total
        }
    }

    /// 解析当前生效的变声模式（向后兼容旧版无 `mode` 字段的配置：若预设非 `off` 或音高微调非 0，则自动按 `dsp` 生效）。
    pub fn effective_mode(&self) -> ChangerMode {
        match self.mode {
            ChangerMode::Rvc => ChangerMode::Rvc,
            ChangerMode::Dsp => {
                if self.is_dsp_active() {
                    ChangerMode::Dsp
                } else {
                    ChangerMode::Off
                }
            }
            ChangerMode::Off => {
                if self.is_dsp_active() {
                    ChangerMode::Dsp
                } else {
                    ChangerMode::Off
                }
            }
        }
    }

    pub fn is_dsp_active(&self) -> bool {
        self.preset != ChangerPreset::Off || self.sanitized_pitch().abs() > 1e-4
    }

    /// 变声器是否处于激活状态（`dsp` 预设/微调生效，或处于 `rvc` 模式）。
    pub fn is_enabled(&self) -> bool {
        self.effective_mode() != ChangerMode::Off
    }
}

/// 实时麦克风音频处理器抽象接口。
///
/// 任何单声道 `f32` PCM 处理器（纯 Rust DSP、或未来的 RVC v2 ONNX 推理等）只要实现此 trait，
/// 即可直接通过 `Box<dyn MicProcessor>` 注入 [`crate::router::VoiceRouter`]。
pub trait MicProcessor: Send {
    /// 处理一帧单声道 `f32` PCM（输入已重采样至 `sample_rate`），结果写入 `output`。
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>);
    /// 更新采样率（Hz）。
    fn set_sample_rate(&mut self, rate: u32);
    /// 热更新配置（无需重启音频流）。
    fn update_config(&mut self, config: &ChangerConfig);
    /// 清空内部延迟线与滤波器状态。
    fn reset(&mut self);
    /// 是否可零开销直通（关闭状态且无音高偏移）。
    fn is_bypass(&self) -> bool;
}

/// 软削波与有限值保护，确保输出严格落在 `[-1.0, 1.0]` 且无 NaN / Inf。
#[inline]
fn soft_limit(s: f32) -> f32 {
    if !s.is_finite() {
        return 0.0;
    }
    s.tanh().clamp(-1.0, 1.0)
}

// ---------------------------------------------------------------------------
// RBJ Audio EQ Cookbook 二阶 Biquad 滤波器组
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::identity()
    }
}

impl Biquad {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    fn process_sample(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        let z1 = self.b1 * x - self.a1 * y + self.z2;
        let z2 = self.b2 * x - self.a2 * y;
        self.z1 = if z1.abs() < 1e-18 { 0.0 } else { z1 };
        self.z2 = if z2.abs() < 1e-18 { 0.0 } else { z2 };
        y
    }

    fn normalize(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        if a0.abs() < 1e-12 || !a0.is_finite() {
            return Self::identity();
        }
        let inv = 1.0 / a0;
        Self {
            b0: (b0 * inv) as f32,
            b1: (b1 * inv) as f32,
            b2: (b2 * inv) as f32,
            a1: (a1 * inv) as f32,
            a2: (a2 * inv) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn clamped_omega(fs: u32, f0: f64) -> (f64, f64) {
        let fs = f64::from(fs.max(8_000));
        let f = f0.clamp(20.0, fs * 0.45);
        let w0 = std::f64::consts::TAU * f / fs;
        (w0.sin(), w0.cos())
    }

    fn low_pass(fs: u32, f0: f64, q: f64) -> Self {
        let (sin_w, cos_w) = Self::clamped_omega(fs, f0);
        let alpha = sin_w / (2.0 * q.max(0.1));
        let b1 = 1.0 - cos_w;
        let b0 = b1 * 0.5;
        let b2 = b0;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    fn high_pass(fs: u32, f0: f64, q: f64) -> Self {
        let (sin_w, cos_w) = Self::clamped_omega(fs, f0);
        let alpha = sin_w / (2.0 * q.max(0.1));
        let b1 = -(1.0 + cos_w);
        let b0 = (1.0 + cos_w) * 0.5;
        let b2 = b0;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    #[allow(dead_code)]
    fn band_pass(fs: u32, f0: f64, q: f64) -> Self {
        let (sin_w, cos_w) = Self::clamped_omega(fs, f0);
        let alpha = sin_w / (2.0 * q.max(0.1));
        let b0 = alpha;
        let b1 = 0.0;
        let b2 = -alpha;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    fn peaking_eq(fs: u32, f0: f64, q: f64, db_gain: f64) -> Self {
        let a = 10.0_f64.powf(db_gain / 40.0);
        let (sin_w, cos_w) = Self::clamped_omega(fs, f0);
        let alpha = sin_w / (2.0 * q.max(0.1));
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha / a;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    fn low_shelf(fs: u32, f0: f64, db_gain: f64) -> Self {
        let a = 10.0_f64.powf(db_gain / 40.0);
        let (sin_w, cos_w) = Self::clamped_omega(fs, f0);
        let alpha = sin_w / 2.0 * 2.0_f64.sqrt(); // S = 1.0
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    fn high_shelf(fs: u32, f0: f64, db_gain: f64) -> Self {
        let a = 10.0_f64.powf(db_gain / 40.0);
        let (sin_w, cos_w) = Self::clamped_omega(fs, f0);
        let alpha = sin_w / 2.0 * 2.0_f64.sqrt(); // S = 1.0
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }
}

// ---------------------------------------------------------------------------
// 实时双头 Hann 窗环形延迟线变调器（~26 ms 颗粒窗口）
// ---------------------------------------------------------------------------

struct PitchShifter {
    sample_rate: u32,
    window_len: usize,
    buf: Vec<f32>,
    write_idx: usize,
    phase: f32,
}

impl PitchShifter {
    fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            sample_rate: sample_rate.max(8_000),
            window_len: 1,
            buf: Vec::new(),
            write_idx: 0,
            phase: 0.0,
        };
        s.resize_for_rate(sample_rate);
        s
    }

    fn resize_for_rate(&mut self, rate: u32) {
        self.sample_rate = rate.max(8_000);
        // 26 ms 窗长（在 24-30 ms 区间内，兼顾人声基频周期与低延迟）
        let win = ((u64::from(self.sample_rate) * 26) / 1000) as usize;
        self.window_len = win.max(64);
        let buf_len = (self.window_len * 2 + 64).next_power_of_two();
        self.buf = vec![0.0; buf_len];
        self.write_idx = 0;
        self.phase = 0.0;
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.write_idx = 0;
        self.phase = 0.0;
    }

    #[inline]
    fn read_delayed(&self, delay_samples: f32) -> f32 {
        let len = self.buf.len();
        let mask = len - 1;
        let d = delay_samples.clamp(1.0, (len - 4) as f32);
        let base = d.floor() as usize;
        let frac = d - base as f32;
        let idx0 = (self.write_idx + len - base) & mask;
        let idx1 = (idx0 + len - 1) & mask;
        let a = self.buf[idx0];
        let b = self.buf[idx1];
        a + (b - a) * frac
    }

    #[inline]
    fn process_sample(&mut self, x: f32, semitones: f32) -> f32 {
        let len = self.buf.len();
        let mask = len - 1;
        self.write_idx = (self.write_idx + 1) & mask;
        self.buf[self.write_idx] = x;

        if semitones.abs() < 1e-4 {
            return x;
        }

        let ratio = 2.0_f32.powf(semitones / 12.0);
        let win = self.window_len as f32;
        // 两个相差 0.5 相位的 Hann 窗：sin^2(pi*p0) + sin^2(pi*p1) = 1.0（恒定总增益）
        let p0 = self.phase;
        let p1 = (p0 + 0.5).rem_euclid(1.0);

        let safety = 2.0;
        let y0 = self.read_delayed(p0 * win + safety);
        let y1 = self.read_delayed(p1 * win + safety);

        let s0 = (PI * p0).sin();
        let w0 = s0 * s0;
        let w1 = 1.0 - w0;

        self.phase = (self.phase + (1.0 - ratio) / win).rem_euclid(1.0);
        y0 * w0 + y1 * w1
    }
}

// ---------------------------------------------------------------------------
// 机器人效果：80 Hz 环形调制 + 8 ms 反馈梳状谐振器
// ---------------------------------------------------------------------------

struct RobotEffect {
    sample_rate: u32,
    osc_phase: f32,
    comb: Vec<f32>,
    comb_idx: usize,
}

impl RobotEffect {
    fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            sample_rate: sample_rate.max(8_000),
            osc_phase: 0.0,
            comb: Vec::new(),
            comb_idx: 0,
        };
        s.resize_for_rate(sample_rate);
        s
    }

    fn resize_for_rate(&mut self, rate: u32) {
        self.sample_rate = rate.max(8_000);
        let delay = ((u64::from(self.sample_rate) * 8) / 1000) as usize;
        self.comb = vec![0.0; delay.max(16)];
        self.comb_idx = 0;
        self.osc_phase = 0.0;
    }

    fn reset(&mut self) {
        self.comb.fill(0.0);
        self.comb_idx = 0;
        self.osc_phase = 0.0;
    }

    #[inline]
    fn process_sample(&mut self, x: f32) -> f32 {
        let carrier = (TAU * self.osc_phase).sin();
        self.osc_phase = (self.osc_phase + 80.0 / self.sample_rate as f32).fract();

        let ring = 0.72 * (x * carrier) + 0.28 * x;

        let delayed = self.comb[self.comb_idx];
        let next = (ring + 0.52 * delayed).clamp(-2.0, 2.0);
        self.comb[self.comb_idx] = if next.abs() < 1e-18 { 0.0 } else { next };
        self.comb_idx += 1;
        if self.comb_idx >= self.comb.len() {
            self.comb_idx = 0;
        }
        0.55 * ring + 0.45 * delayed
    }
}

// ---------------------------------------------------------------------------
// Schroeder 混响（4 路并联低通阻尼梳状滤波器 + 2 路串联全通滤波器）
// ---------------------------------------------------------------------------

struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    feedback: f32,
    damp: f32,
    filter_store: f32,
}

impl CombFilter {
    fn new(delay_samples: usize, feedback: f32, damp: f32) -> Self {
        Self {
            buf: vec![0.0; delay_samples.max(8)],
            idx: 0,
            feedback,
            damp,
            filter_store: 0.0,
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
        self.filter_store = 0.0;
    }

    #[inline]
    fn process_sample(&mut self, input: f32) -> f32 {
        let out = self.buf[self.idx];
        let filtered = out * (1.0 - self.damp) + self.filter_store * self.damp;
        self.filter_store = if filtered.abs() < 1e-18 {
            0.0
        } else {
            filtered
        };
        let write = input + self.filter_store * self.feedback;
        self.buf[self.idx] = if write.abs() < 1e-18 { 0.0 } else { write };
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct AllPassFilter {
    buf: Vec<f32>,
    idx: usize,
    gain: f32,
}

impl AllPassFilter {
    fn new(delay_samples: usize, gain: f32) -> Self {
        Self {
            buf: vec![0.0; delay_samples.max(4)],
            idx: 0,
            gain,
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    fn process_sample(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = -input + buf_out;
        let write = input + buf_out * self.gain;
        self.buf[self.idx] = if write.abs() < 1e-18 { 0.0 } else { write };
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct SchroederReverb {
    combs: [CombFilter; 4],
    allpasses: [AllPassFilter; 2],
}

impl SchroederReverb {
    fn new(sample_rate: u32) -> Self {
        let rate = u64::from(sample_rate.max(8_000));
        let samples = |ms_tenths: u64| ((rate * ms_tenths) / 10_000) as usize;
        Self {
            combs: [
                CombFilter::new(samples(297), 0.78, 0.25),
                CombFilter::new(samples(371), 0.80, 0.25),
                CombFilter::new(samples(411), 0.81, 0.25),
                CombFilter::new(samples(437), 0.82, 0.25),
            ],
            allpasses: [
                AllPassFilter::new(samples(50), 0.5),
                AllPassFilter::new(samples(17), 0.5),
            ],
        }
    }

    fn reset(&mut self) {
        for c in &mut self.combs {
            c.reset();
        }
        for a in &mut self.allpasses {
            a.reset();
        }
    }

    #[inline]
    fn process_sample(&mut self, x: f32) -> f32 {
        let scaled = x * 0.25;
        let mut wet = 0.0;
        for c in &mut self.combs {
            wet += c.process_sample(scaled);
        }
        for a in &mut self.allpasses {
            wet = a.process_sample(wet);
        }
        0.62 * x + 0.55 * wet
    }
}

// ---------------------------------------------------------------------------
// DspVoiceChanger：内置纯 Rust 实时变声器
// ---------------------------------------------------------------------------

/// 纯 Rust 实时 DSP 变声器，支持 6 种内置预设与连续音高微调。
pub struct DspVoiceChanger {
    sample_rate: u32,
    config: ChangerConfig,
    pitch: PitchShifter,
    robot: RobotEffect,
    reverb: SchroederReverb,
    eq_bank: Vec<Biquad>,
}

impl DspVoiceChanger {
    pub fn new(sample_rate: u32, config: ChangerConfig) -> Self {
        let rate = sample_rate.max(8_000);
        let mut s = Self {
            sample_rate: rate,
            config: ChangerConfig::default(),
            pitch: PitchShifter::new(rate),
            robot: RobotEffect::new(rate),
            reverb: SchroederReverb::new(rate),
            eq_bank: Vec::new(),
        };
        s.update_config(&config);
        s
    }

    fn rebuild_filters(&mut self) {
        let fs = self.sample_rate;
        self.eq_bank = match self.config.preset {
            ChangerPreset::Off => Vec::new(),
            ChangerPreset::Loli => vec![
                Biquad::high_pass(fs, 120.0, 0.707),
                Biquad::peaking_eq(fs, 2_800.0, 1.0, 3.5),
                Biquad::high_shelf(fs, 4_500.0, 4.0),
            ],
            ChangerPreset::Uncle => vec![
                Biquad::low_shelf(fs, 220.0, 4.5),
                Biquad::peaking_eq(fs, 180.0, 1.0, 2.5),
                Biquad::high_shelf(fs, 3_200.0, -4.5),
                Biquad::low_pass(fs, 4_800.0, 0.707),
            ],
            ChangerPreset::Robot => vec![
                Biquad::high_pass(fs, 180.0, 0.707),
                Biquad::peaking_eq(fs, 1_400.0, 1.2, 3.0),
                Biquad::low_pass(fs, 4_200.0, 0.707),
            ],
            // 无线电：300–3000 Hz 窄带带通（四阶高通+四阶低通）+ 中频冲击感
            ChangerPreset::Radio => vec![
                Biquad::high_pass(fs, 320.0, 0.707),
                Biquad::high_pass(fs, 320.0, 0.707),
                Biquad::low_pass(fs, 2_800.0, 0.707),
                Biquad::low_pass(fs, 2_800.0, 0.707),
                Biquad::peaking_eq(fs, 1_300.0, 1.6, 5.0),
            ],
            ChangerPreset::Ethereal => vec![
                Biquad::high_pass(fs, 100.0, 0.707),
                Biquad::high_shelf(fs, 5_000.0, 3.5),
            ],
        };
    }
}

impl MicProcessor for DspVoiceChanger {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.clear();
        output.reserve(input.len());

        if self.is_bypass() {
            output.extend_from_slice(input);
            return;
        }

        let semitones = self.config.effective_semitones();
        let preset = self.config.preset;

        for &sample in input {
            let mut y = if sample.is_finite() { sample } else { 0.0 };

            if semitones.abs() > 1e-4 {
                y = self.pitch.process_sample(y, semitones);
            }

            if preset == ChangerPreset::Robot {
                y = self.robot.process_sample(y);
            }

            for bq in &mut self.eq_bank {
                y = bq.process_sample(y);
            }

            if preset == ChangerPreset::Radio {
                // 无线电轻微过载饱和
                y = (y * 2.0).tanh() * 0.85;
            } else if preset == ChangerPreset::Ethereal {
                y = self.reverb.process_sample(y);
            }

            output.push(soft_limit(y));
        }
    }

    fn set_sample_rate(&mut self, rate: u32) {
        let rate = rate.max(8_000);
        if self.sample_rate == rate {
            return;
        }
        self.sample_rate = rate;
        self.pitch.resize_for_rate(rate);
        self.robot.resize_for_rate(rate);
        self.reverb = SchroederReverb::new(rate);
        self.rebuild_filters();
    }

    fn update_config(&mut self, config: &ChangerConfig) {
        let preset_changed = self.config.preset != config.preset;
        self.config = ChangerConfig {
            mode: config.mode,
            preset: config.preset,
            pitch_semitones: config.sanitized_pitch(),
            monitor: config.monitor,
            rvc: config.rvc.sanitized(),
        };
        if preset_changed {
            self.robot.reset();
            self.reverb.reset();
            self.rebuild_filters();
        }
    }

    fn reset(&mut self) {
        self.pitch.reset();
        self.robot.reset();
        self.reverb.reset();
        for bq in &mut self.eq_bank {
            bq.reset();
        }
    }

    fn is_bypass(&self) -> bool {
        self.config.effective_mode() != ChangerMode::Dsp
    }
}

/// RVC 处理器工厂回调（生产环境启动 `__rvc-worker` 子进程，测试可注入 Mock 后端）。
pub type RvcProcessorFactory =
    Box<dyn FnMut(u32, &RvcActiveConfig) -> Result<Box<dyn MicProcessor>, String> + Send>;

type RvcKey = (Option<String>, InferenceDevice, F0Engine);

/// 复合变声处理器：在 `Off` / `Dsp` / `Rvc` 之间无缝热切换，无需重启音频流。
/// 离开 `Rvc` 模式时立即释放内部 RVC 处理器并终止工作子进程以回收显存与内存。
pub struct CompositeVoiceProcessor {
    sample_rate: u32,
    config: ChangerConfig,
    dsp: DspVoiceChanger,
    rvc: Option<Box<dyn MicProcessor>>,
    rvc_factory: Option<RvcProcessorFactory>,
    active_rvc_key: Option<RvcKey>,
    last_rvc_error: Option<String>,
    telemetry: Arc<RvcTelemetry>,
}

impl CompositeVoiceProcessor {
    pub fn new(sample_rate: u32, config: ChangerConfig, data_dir: Option<PathBuf>) -> Self {
        let telemetry = Arc::new(RvcTelemetry::default());
        let tel_c = telemetry.clone();
        let factory: Option<RvcProcessorFactory> = data_dir.map(|dir| {
            Box::new(move |rate: u32, rvc: &RvcActiveConfig| {
                spawn_rvc_processor(&dir, rate, rvc, tel_c.clone())
            }) as RvcProcessorFactory
        });
        Self::with_factory_and_telemetry(sample_rate, config, factory, telemetry)
    }

    pub fn with_factory(
        sample_rate: u32,
        config: ChangerConfig,
        rvc_factory: Option<RvcProcessorFactory>,
    ) -> Self {
        Self::with_factory_and_telemetry(
            sample_rate,
            config,
            rvc_factory,
            Arc::new(RvcTelemetry::default()),
        )
    }

    pub fn with_factory_and_telemetry(
        sample_rate: u32,
        config: ChangerConfig,
        rvc_factory: Option<RvcProcessorFactory>,
        telemetry: Arc<RvcTelemetry>,
    ) -> Self {
        let rate = sample_rate.max(8_000);
        let dsp = DspVoiceChanger::new(rate, config.clone());
        let mut proc = Self {
            sample_rate: rate,
            config: ChangerConfig::default(),
            dsp,
            rvc: None,
            rvc_factory,
            active_rvc_key: None,
            last_rvc_error: None,
            telemetry,
        };
        proc.update_config(&config);
        proc
    }

    pub fn has_active_rvc(&self) -> bool {
        self.rvc.is_some()
    }

    pub fn last_rvc_error(&self) -> Option<&str> {
        self.last_rvc_error.as_deref()
    }

    pub fn telemetry(&self) -> Arc<RvcTelemetry> {
        self.telemetry.clone()
    }
}

fn spawn_rvc_processor(
    data_dir: &std::path::Path,
    sample_rate: u32,
    rvc: &RvcActiveConfig,
    telemetry: Arc<RvcTelemetry>,
) -> Result<Box<dyn MicProcessor>, String> {
    let clean = rvc.sanitized();
    let voice_id = clean
        .voice_id
        .as_deref()
        .ok_or_else(|| "未选择 RVC 音色模型".to_string())?;
    let runtime_dir = assets::runtime_dir(data_dir);
    let models_dir = assets::models_dir(data_dir);
    let contentvec_path = models_dir.join(assets::CONTENTVEC_FILENAME);
    let f0_path = models_dir.join(clean.f0_engine.model_filename());

    let reg = voices::load_voices(data_dir);
    let (voice_path, model_sr) = if let Some(entry) = reg.voices.iter().find(|v| v.id == voice_id) {
        (
            voices::resolve_voice_path(data_dir, entry),
            entry.sample_rate,
        )
    } else {
        let voices_dir = assets::voices_dir(data_dir);
        let candidate = PathBuf::from(voice_id);
        let path = if candidate.is_absolute() {
            candidate
        } else if voice_id.ends_with(".onnx") {
            voices_dir.join(voice_id)
        } else {
            let direct = voices_dir.join(format!("{voice_id}.onnx"));
            if direct.is_file() {
                direct
            } else {
                voices_dir.join(voice_id).join("model.onnx")
            }
        };
        (path, 40_000)
    };

    let client = RvcWorkerClient::spawn(&WorkerLaunchConfig {
        runtime_dir,
        contentvec_path,
        f0_path,
        f0_engine: clean.f0_engine,
        voice_path,
        sample_rate: model_sr,
        device: clean.device,
    })?;

    Ok(Box::new(RvcOnnxProcessor::with_telemetry(
        sample_rate,
        clean,
        Box::new(client),
        telemetry,
    )))
}

impl MicProcessor for CompositeVoiceProcessor {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        match self.config.effective_mode() {
            ChangerMode::Off => {
                output.clear();
                output.extend_from_slice(input);
            }
            ChangerMode::Dsp => {
                self.dsp.process(input, output);
            }
            ChangerMode::Rvc => {
                if let Some(rvc) = self.rvc.as_mut() {
                    rvc.process(input, output);
                } else {
                    output.clear();
                    output.extend_from_slice(input);
                }
            }
        }
    }

    fn set_sample_rate(&mut self, rate: u32) {
        let rate = rate.max(8_000);
        if self.sample_rate == rate {
            return;
        }
        self.sample_rate = rate;
        self.dsp.set_sample_rate(rate);
        if let Some(rvc) = self.rvc.as_mut() {
            rvc.set_sample_rate(rate);
        }
    }

    fn update_config(&mut self, config: &ChangerConfig) {
        self.config = ChangerConfig {
            mode: config.mode,
            preset: config.preset,
            pitch_semitones: config.sanitized_pitch(),
            monitor: config.monitor,
            rvc: config.rvc.sanitized(),
        };
        self.dsp.update_config(&self.config);

        if self.config.effective_mode() != ChangerMode::Rvc {
            // 离开 RVC 模式立即释放子进程与显存/内存
            self.rvc.take();
            self.active_rvc_key = None;
            self.last_rvc_error = None;
            self.telemetry
                .worker_running
                .store(false, std::sync::atomic::Ordering::Relaxed);
            self.telemetry
                .last_infer_ms
                .store(0, std::sync::atomic::Ordering::Relaxed);
            *self
                .telemetry
                .active_device
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = None;
            *self
                .telemetry
                .last_error
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = None;
            return;
        }

        let want_key: RvcKey = (
            self.config.rvc.voice_id.clone(),
            self.config.rvc.device,
            self.config.rvc.f0_engine,
        );
        if self.rvc.is_some() && self.active_rvc_key.as_ref() == Some(&want_key) {
            if let Some(rvc) = self.rvc.as_mut() {
                rvc.update_config(&self.config);
            }
            return;
        }

        // 需要切换音色/设备/F0 时先关闭旧 worker 再起新 worker
        self.rvc.take();
        self.active_rvc_key = None;
        if let Some(factory) = self.rvc_factory.as_mut() {
            match factory(self.sample_rate, &self.config.rvc) {
                Ok(proc) => {
                    self.rvc = Some(proc);
                    self.active_rvc_key = Some(want_key);
                    self.last_rvc_error = None;
                    *self
                        .telemetry
                        .last_error
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = None;
                }
                Err(e) => {
                    self.last_rvc_error = Some(e.clone());
                    *self
                        .telemetry
                        .last_error
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = Some(e);
                }
            }
        }
    }

    fn reset(&mut self) {
        self.dsp.reset();
        if let Some(rvc) = self.rvc.as_mut() {
            rvc.reset();
        }
    }

    fn is_bypass(&self) -> bool {
        match self.config.effective_mode() {
            ChangerMode::Off => true,
            ChangerMode::Dsp => self.dsp.is_bypass(),
            ChangerMode::Rvc => self.rvc.as_ref().is_none_or(|r| r.is_bypass()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave(freq: f32, rate: u32, len: usize, amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (TAU * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum: f32 = samples.iter().map(|s| s * s).sum();
        (sum / samples.len() as f32).sqrt()
    }

    /// 用自相关/DFT 能量法测单音主频（只找候选频率范围内能量最高的频点）。
    fn dominant_frequency(samples: &[f32], rate: u32, min_hz: f32, max_hz: f32) -> f32 {
        let mut best_freq = min_hz;
        let mut best_mag = -1.0_f32;
        let mut f = min_hz;
        while f <= max_hz {
            let mut re = 0.0_f32;
            let mut im = 0.0_f32;
            let step = TAU * f / rate as f32;
            for (i, &s) in samples.iter().enumerate() {
                let angle = step * i as f32;
                re += s * angle.cos();
                im -= s * angle.sin();
            }
            let mag = re * re + im * im;
            if mag > best_mag {
                best_mag = mag;
                best_freq = f;
            }
            f += 2.0;
        }
        best_freq
    }

    #[test]
    fn bypass_passes_samples_unchanged_when_off_and_zero_pitch() {
        let mut changer = DspVoiceChanger::new(48_000, ChangerConfig::default());
        assert!(changer.is_bypass());
        let input = sine_wave(440.0, 48_000, 1024, 0.4);
        let mut output = Vec::new();
        changer.process(&input, &mut output);
        assert_eq!(output, input);
    }

    #[test]
    fn custom_pitch_from_off_preset_disables_bypass_and_shifts() {
        let cfg = ChangerConfig {
            preset: ChangerPreset::Off,
            pitch_semitones: 5.0,
            monitor: false,
            ..Default::default()
        };
        assert!(cfg.is_enabled());
        assert_eq!(cfg.effective_semitones(), 5.0);
        let mut changer = DspVoiceChanger::new(48_000, cfg);
        assert!(!changer.is_bypass());
        let input = sine_wave(440.0, 48_000, 4800, 0.35);
        let mut output = Vec::new();
        changer.process(&input, &mut output);
        assert!(output
            .iter()
            .all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
        let peak_hz = dominant_frequency(&output[2400..], 48_000, 400.0, 800.0);
        let expected = 440.0 * 2.0_f32.powf(5.0 / 12.0);
        assert!(
            (peak_hz - expected).abs() < 25.0,
            "expected ~{expected:.1} Hz, got {peak_hz:.1} Hz"
        );
    }

    #[test]
    fn all_six_presets_produce_finite_bounded_audio() {
        let input = sine_wave(300.0, 48_000, 4096, 0.8);
        let mut spike = input.clone();
        spike[100] = 3.5; // 故意超出 1.0，验证激活 DSP 时的软削波钳位
        spike[101] = f32::NAN;
        for &preset in ChangerPreset::ALL {
            let mut changer = DspVoiceChanger::new(
                48_000,
                ChangerConfig {
                    preset,
                    pitch_semitones: 0.0,
                    monitor: false,
                    ..Default::default()
                },
            );
            let test_in = if preset == ChangerPreset::Off {
                &input
            } else {
                &spike
            };
            let mut output = Vec::new();
            changer.process(test_in, &mut output);
            assert_eq!(output.len(), test_in.len(), "preset {}", preset.id());
            for &s in &output {
                assert!(
                    s.is_finite() && (-1.0..=1.0).contains(&s),
                    "preset {} produced out-of-range sample {s}",
                    preset.id()
                );
            }
            assert!(rms(&output) > 0.01, "preset {} silent", preset.id());
        }
    }

    #[test]
    fn pitch_shifter_shifts_frequency_up_for_loli_and_down_for_uncle() {
        let rate = 48_000;
        let input = sine_wave(400.0, rate, 9600, 0.35);

        let mut loli = DspVoiceChanger::new(
            rate,
            ChangerConfig {
                preset: ChangerPreset::Loli,
                pitch_semitones: 0.0,
                monitor: false,
                ..Default::default()
            },
        );
        let mut out_up = Vec::new();
        loli.process(&input, &mut out_up);
        let up_hz = dominant_frequency(&out_up[4800..], rate, 300.0, 800.0);
        let expected_up = 400.0 * 2.0_f32.powf(4.5 / 12.0);
        assert!(
            (up_hz - expected_up).abs() < 30.0,
            "loli expected ~{expected_up:.1} Hz, got {up_hz:.1} Hz"
        );

        let mut uncle = DspVoiceChanger::new(
            rate,
            ChangerConfig {
                preset: ChangerPreset::Uncle,
                pitch_semitones: 0.0,
                monitor: false,
                ..Default::default()
            },
        );
        let mut out_down = Vec::new();
        uncle.process(&input, &mut out_down);
        let down_hz = dominant_frequency(&out_down[4800..], rate, 200.0, 600.0);
        let expected_down = 400.0 * 2.0_f32.powf(-4.0 / 12.0);
        assert!(
            (down_hz - expected_down).abs() < 30.0,
            "uncle expected ~{expected_down:.1} Hz, got {down_hz:.1} Hz"
        );
    }

    #[test]
    fn radio_preset_attenuates_out_of_band_frequencies() {
        let rate = 48_000;
        let mut changer = DspVoiceChanger::new(
            rate,
            ChangerConfig {
                preset: ChangerPreset::Radio,
                pitch_semitones: 0.0,
                monitor: false,
                ..Default::default()
            },
        );
        let mid = sine_wave(1_200.0, rate, 9600, 0.25);
        let low = sine_wave(70.0, rate, 9600, 0.25);
        let high = sine_wave(7_000.0, rate, 9600, 0.25);

        let mut out_mid = Vec::new();
        changer.process(&mid, &mut out_mid);
        changer.reset();

        let mut out_low = Vec::new();
        changer.process(&low, &mut out_low);
        changer.reset();

        let mut out_high = Vec::new();
        changer.process(&high, &mut out_high);

        let rms_mid = rms(&out_mid[2400..]);
        let rms_low = rms(&out_low[2400..]);
        let rms_high = rms(&out_high[2400..]);
        assert!(
            rms_mid > rms_low * 4.0,
            "expected 70 Hz attenuated vs 1200 Hz: mid={rms_mid:.4}, low={rms_low:.4}"
        );
        assert!(
            rms_mid > rms_high * 4.0,
            "expected 7000 Hz attenuated vs 1200 Hz: mid={rms_mid:.4}, high={rms_high:.4}"
        );
    }

    #[test]
    fn ethereal_reverb_leaves_audible_tail_after_impulse() {
        let rate = 48_000;
        let mut changer = DspVoiceChanger::new(
            rate,
            ChangerConfig {
                preset: ChangerPreset::Ethereal,
                pitch_semitones: 0.0,
                monitor: false,
                ..Default::default()
            },
        );
        let mut input = vec![0.0; 12_000];
        input[..64].fill(0.7);
        let mut output = Vec::new();
        changer.process(&input, &mut output);
        let tail_rms = rms(&output[2_000..6_000]);
        assert!(tail_rms > 0.01, "expected reverb tail, got rms={tail_rms}");
    }

    #[test]
    fn reset_clears_reverb_and_delay_state() {
        let rate = 48_000;
        let mut changer = DspVoiceChanger::new(
            rate,
            ChangerConfig {
                preset: ChangerPreset::Ethereal,
                pitch_semitones: 0.0,
                monitor: false,
                ..Default::default()
            },
        );
        let loud = sine_wave(440.0, rate, 2400, 0.7);
        let mut out = Vec::new();
        changer.process(&loud, &mut out);
        changer.reset();
        let silence = vec![0.0; 1024];
        changer.process(&silence, &mut out);
        assert!(
            rms(&out) < 1e-6,
            "after reset silence should produce silence, got {}",
            rms(&out)
        );
    }

    #[test]
    fn dynamic_config_update_switches_presets_and_clamps_pitch() {
        let mut changer = DspVoiceChanger::new(48_000, ChangerConfig::default());
        assert!(changer.is_bypass());
        changer.update_config(&ChangerConfig {
            preset: ChangerPreset::Loli,
            pitch_semitones: 20.0, // 超过上限会被钳位
            monitor: true,
            ..Default::default()
        });
        assert!(!changer.is_bypass());
        assert_eq!(changer.config.effective_semitones(), 12.0);
        changer.update_config(&ChangerConfig::default());
        assert!(changer.is_bypass());
    }

    #[test]
    fn changer_config_backward_compat_deserialization_preserves_dsp_mode() {
        let legacy_json = r#"{"preset":"loli","pitchSemitones":2.5,"monitor":true}"#;
        let cfg: ChangerConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(cfg.preset, ChangerPreset::Loli);
        assert_eq!(cfg.effective_mode(), ChangerMode::Dsp);
        assert!(cfg.is_enabled());

        let rvc_json = r#"{
            "mode": "rvc",
            "preset": "off",
            "pitchSemitones": 0,
            "monitor": false,
            "rvc": {
                "voiceId": "kotone-v2",
                "pitchSemitones": 4.0,
                "rmsMixRate": 0.35,
                "f0Engine": "rmvpe",
                "device": "cpu"
            }
        }"#;
        let rvc_cfg: ChangerConfig = serde_json::from_str(rvc_json).unwrap();
        assert_eq!(rvc_cfg.effective_mode(), ChangerMode::Rvc);
        assert_eq!(rvc_cfg.rvc.voice_id.as_deref(), Some("kotone-v2"));
        assert_eq!(rvc_cfg.rvc.f0_engine, F0Engine::Rmvpe);
        assert_eq!(rvc_cfg.rvc.device, InferenceDevice::Cpu);
    }

    #[test]
    fn composite_processor_switches_modes_seamlessly_and_shuts_down_rvc_on_exit() {
        use crate::rvc::worker::{RvcInferenceBackend, WorkerChunkOutput};
        use crate::rvc::RvcVoiceParams;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        struct TrackingBackend {
            shutdown_flag: Arc<AtomicBool>,
        }
        impl RvcInferenceBackend for TrackingBackend {
            fn infer_chunk(
                &mut self,
                seq: u64,
                samples_16k: &[f32],
                _pitch: f32,
                _rms: f32,
                _timeout: std::time::Duration,
            ) -> Result<WorkerChunkOutput, String> {
                Ok(WorkerChunkOutput {
                    seq,
                    samples_out: crate::rvc::sola::resample_sinc(samples_16k, 16_000, 40_000),
                    out_sample_rate: 40_000,
                    infer_ms: 5,
                    active_device: "MockDML".into(),
                })
            }
            fn update_params(&mut self, _p: &RvcVoiceParams) -> Result<(), String> {
                Ok(())
            }
            fn active_device(&self) -> Option<String> {
                Some("MockDML".into())
            }
            fn model_sample_rate(&self) -> u32 {
                40_000
            }
            fn shutdown(&mut self) {
                self.shutdown_flag.store(true, Ordering::SeqCst);
            }
        }

        let spawns = Arc::new(AtomicUsize::new(0));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let spawns_c = spawns.clone();
        let shut_c = shutdown_flag.clone();

        let factory: RvcProcessorFactory = Box::new(move |rate, rvc| {
            spawns_c.fetch_add(1, Ordering::SeqCst);
            shut_c.store(false, Ordering::SeqCst);
            Ok(Box::new(RvcOnnxProcessor::new(
                rate,
                rvc.clone(),
                Box::new(TrackingBackend {
                    shutdown_flag: shut_c.clone(),
                }),
            )))
        });

        let mut comp =
            CompositeVoiceProcessor::with_factory(48_000, ChangerConfig::default(), Some(factory));
        assert!(comp.is_bypass());
        assert!(!comp.has_active_rvc());

        let input = sine_wave(440.0, 48_000, 1024, 0.3);
        let mut out = Vec::new();
        comp.process(&input, &mut out);
        assert_eq!(out, input);

        // 切到 DSP
        comp.update_config(&ChangerConfig {
            mode: ChangerMode::Dsp,
            preset: ChangerPreset::Robot,
            ..Default::default()
        });
        assert!(!comp.is_bypass());
        assert!(!comp.has_active_rvc());
        comp.process(&input, &mut out);
        assert_ne!(out, input);

        // 切到 RVC
        comp.update_config(&ChangerConfig {
            mode: ChangerMode::Rvc,
            rvc: RvcActiveConfig {
                voice_id: Some("kotone".into()),
                chunk_ms: 100,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        assert!(comp.has_active_rvc());
        assert!(!comp.is_bypass());
        comp.process(&input, &mut out);
        assert_eq!(out.len(), input.len());

        // 离开 RVC 切回 DSP：立即释放 worker
        comp.update_config(&ChangerConfig {
            mode: ChangerMode::Dsp,
            preset: ChangerPreset::Loli,
            ..Default::default()
        });
        assert!(!comp.has_active_rvc());
        assert!(shutdown_flag.load(Ordering::SeqCst));

        // 切回 Off：零开销直通
        comp.update_config(&ChangerConfig::default());
        assert!(comp.is_bypass());
    }
}
