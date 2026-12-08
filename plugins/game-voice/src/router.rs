//! 游戏语音的转发与混音（ADR 020）：真麦克风 + 琴音“说给队友”的语音 → 虚拟麦克风 CABLE Input。
//!
//! 照 cpal `examples/feedback.rs`：一个输入流（真麦克风）把声音放进缓冲，一个输出流（CABLE Input）
//! 从缓冲里取；琴音的语音放进另一个缓冲，输出时混在一起。另外三点：
//! - 麦克风缓冲最多留 [`MAX_MIC_LATENCY_MS`]，多了丢最旧的，延迟不会越积越大；
//! - 琴音说话时把玩家的声音压到 [`DUCK_GAIN`]（照常见的语音软件“闪避”），在本体通过扬声器出声时平滑压低到
//!   [`COMPANION_DUCK_GAIN`]，两个人的声音不叠在一起；
//! - 麦克风音频在重采样到输出采样率之后、送入 [`Mixer`] 之前经过 `Box<dyn MicProcessor>`（默认 [`DspVoiceChanger`]），
//!   支持零开销直通、实时热更新参数、电平监测和防啸叫本地耳返。
//!
//! cpal 的流不能跨线程，所以输入/输出/耳返流都在自己的线程里打开并持有，`stop` / 丢弃时一起关。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::changer::{ChangerConfig, CompositeVoiceProcessor, MicProcessor};
use crate::devices::{self, InputChoice, Resampler};
use crate::rvc::processor::RvcTelemetry;
use crate::rvc::RvcMetrics;

/// 麦克风缓冲最多多少毫秒（超出丢最旧的）。
pub const MAX_MIC_LATENCY_MS: u32 = 200;
/// 耳返缓冲最多多少毫秒。
pub const MAX_MONITOR_LATENCY_MS: u32 = 150;
/// 琴音直接对队友说话（`game-voice.say`）时玩家声音的音量。
pub const DUCK_GAIN: f32 = 0.5;
/// 琴音在本地扬声器出声（`companion_audible`）时玩家声音的平滑闪避目标音量。
pub const COMPANION_DUCK_GAIN: f32 = 0.65;
/// 琴音的语音最多排多少秒。
pub const MAX_SPEECH_SECONDS: u32 = 60;

/// 混音的两个缓冲（都已经是输出采样率、单声道）。纯逻辑，便于测试。
#[derive(Debug)]
pub struct Mixer {
    rate: u32,
    mic: VecDeque<f32>,
    speech: VecDeque<f32>,
    pub mic_gain: f32,
    companion_speaking: bool,
    companion_gain: f32,
}

impl Mixer {
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            mic: VecDeque::new(),
            speech: VecDeque::new(),
            mic_gain: 1.0,
            companion_speaking: false,
            companion_gain: 1.0,
        }
    }

    fn cap(&self, ms: u32) -> usize {
        (u64::from(self.rate) * u64::from(ms) / 1000) as usize
    }

    pub fn push_mic(&mut self, samples: &[f32]) {
        self.mic.extend(samples);
        let cap = self.cap(MAX_MIC_LATENCY_MS);
        if self.mic.len() > cap {
            let drop = self.mic.len() - cap;
            self.mic.drain(..drop);
        }
    }

    /// 排进一句琴音的语音；返回这句要放多少毫秒。超过上限的部分丢掉。
    pub fn push_speech(&mut self, samples: &[f32]) -> u64 {
        let room = self
            .cap(MAX_SPEECH_SECONDS * 1000)
            .saturating_sub(self.speech.len());
        let take = samples.len().min(room);
        self.speech.extend(&samples[..take]);
        take as u64 * 1000 / u64::from(self.rate.max(1))
    }

    pub fn speaking(&self) -> bool {
        !self.speech.is_empty()
    }

    /// 设置琴音是否正在本地出声（触发平滑闪避包络）。
    pub fn set_companion_speaking(&mut self, speaking: bool) {
        self.companion_speaking = speaking;
    }

    pub fn companion_speaking(&self) -> bool {
        self.companion_speaking
    }

    pub fn companion_gain(&self) -> f32 {
        self.companion_gain
    }

    /// 清掉还没放的琴音语音（停止）。
    pub fn clear_speech(&mut self) {
        self.speech.clear();
    }

    /// 取下一个输出采样。
    pub fn next_sample(&mut self) -> f32 {
        let target = if self.companion_speaking {
            COMPANION_DUCK_GAIN
        } else {
            1.0
        };
        if (target - self.companion_gain).abs() > 1e-5 {
            let fs = self.rate.max(1) as f32;
            // 约 25 ms 快速闪避、160 ms 平滑恢复
            let tau = if target < self.companion_gain {
                0.025
            } else {
                0.160
            };
            let coeff = 1.0 - (-1.0 / (tau * fs)).exp();
            self.companion_gain += (target - self.companion_gain) * coeff;
        } else {
            self.companion_gain = target;
        }

        let speech = self.speech.pop_front();
        let mic = self.mic.pop_front().unwrap_or(0.0) * self.mic_gain * self.companion_gain;
        let out = match speech {
            Some(s) => s + mic * DUCK_GAIN,
            None => mic,
        };
        out.clamp(-1.0, 1.0)
    }
}

/// 启动参数。
#[derive(Debug, Clone)]
pub struct RouterConfig {
    /// 输出设备名（VB-CABLE 的 CABLE Input）。
    pub output: String,
    /// 真麦克风：None = 不转发玩家的声音；Some("default") = 系统默认录音设备；其他 = 设备名。
    pub mic: Option<String>,
    pub mic_gain: f32,
    pub changer: ChangerConfig,
    /// 插件数据目录（RVC 模式用于定位 `data/rvc/` 下的运行时与模型）。
    pub data_dir: Option<PathBuf>,
}

struct Shared {
    mixer: Mutex<Mixer>,
    processor: Mutex<Box<dyn MicProcessor>>,
    mic_level: AtomicU32,
    companion_speaking: AtomicBool,
    monitor_enabled: AtomicBool,
    monitor_rate: AtomicU32,
    monitor_buf: Mutex<VecDeque<f32>>,
    error: Mutex<Option<String>>,
}

pub struct VoiceRouter {
    shared: Arc<Shared>,
    rvc_telemetry: Arc<RvcTelemetry>,
    rate: u32,
    /// 系统默认设备有时是虚拟线，保留这次真正打开的物理设备名。
    pub active_mic: Option<String>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn find_device(host: &cpal::Host, name: &str, input: bool) -> Result<cpal::Device, String> {
    if input {
        // 录音设备和本体的收音照同一条规矩找（`default` = 系统默认，但不收 CABLE Output；[`crate::devices`]）
        return devices::input_device(host, name).map(|(device, _)| device);
    }
    host.output_devices()
        .map_err(|e| format!("枚举播放设备失败：{e}"))?
        .find(|d| d.name().is_ok_and(|n| n == name))
        .ok_or_else(|| format!("找不到音频设备「{name}」"))
}

/// 转发哪个真麦克风（纯逻辑）：本体收音的那条规矩选出来的，再拦掉明确选成 CABLE Output 的
/// （会把自己的声音循环回去）。
fn forwarded_mic(choice: InputChoice) -> Result<InputChoice, String> {
    if devices::is_cable_output(choice.name()) {
        return Err("真麦克风不能选 CABLE Output（会把自己的声音循环回去）".into());
    }
    Ok(choice)
}

/// 本地耳返输出设备安全检查：绝不能输出到 `CABLE Input`，防止形成啸叫回环。
pub fn is_safe_monitor_output(name: &str) -> bool {
    !devices::is_cable(name, devices::CABLE_INPUT)
        && !name.trim().to_ascii_lowercase().starts_with("cable input")
}

/// 计算并更新麦克风实时电平（0.0..=1.0，快起慢落）。
pub fn update_level(prev: f32, samples: &[f32], rate: u32) -> f32 {
    if samples.is_empty() {
        return prev;
    }
    let peak = samples
        .iter()
        .filter(|s| s.is_finite())
        .fold(0.0_f32, |m, s| m.max(s.abs()))
        .clamp(0.0, 1.0);
    let dt = samples.len() as f32 / rate.max(1) as f32;
    let coeff = if peak > prev {
        1.0 - (-dt / 0.015).exp()
    } else {
        1.0 - (-dt / 0.180).exp()
    };
    (prev + (peak - prev) * coeff.clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

fn push_monitor_samples(shared: &Shared, samples: &[f32], rate: u32) {
    let cap = (u64::from(rate.max(8_000)) * u64::from(MAX_MONITOR_LATENCY_MS) / 1000) as usize;
    let mut buf = shared.monitor_buf.lock().unwrap_or_else(|p| p.into_inner());
    buf.extend(samples);
    if buf.len() > cap {
        let drop = buf.len() - cap;
        buf.drain(..drop);
    }
}

fn output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let channels = usize::from(config.channels.max(1));
    let error = shared.clone();
    device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                let companion = shared.companion_speaking.load(Ordering::Relaxed);
                let mut mixer = shared.mixer.lock().unwrap_or_else(|p| p.into_inner());
                mixer.set_companion_speaking(companion);
                for frame in output.chunks_mut(channels) {
                    frame.fill(T::from_sample(mixer.next_sample()));
                }
            },
            move |e| *error.error.lock().unwrap() = Some(format!("虚拟麦克风输出出错：{e}")),
            None,
        )
        .map_err(|e| format!("无法打开虚拟麦克风：{e}"))
}

fn monitor_output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let channels = usize::from(config.channels.max(1));
    device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                let mut buf = shared.monitor_buf.lock().unwrap_or_else(|p| p.into_inner());
                for frame in output.chunks_mut(channels) {
                    let s = buf.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0);
                    frame.fill(T::from_sample(s));
                }
            },
            |_| {},
            None,
        )
        .map_err(|e| format!("无法打开耳返设备：{e}"))
}

fn open_monitor_stream(host: &cpal::Host, shared: &Arc<Shared>) -> Option<cpal::Stream> {
    let device = host.default_output_device()?;
    let name = device.name().ok()?;
    if !is_safe_monitor_output(&name) {
        return None;
    }
    let out_config = device.default_output_config().ok()?;
    let mon_rate = out_config.sample_rate().0;
    shared.monitor_rate.store(mon_rate, Ordering::Relaxed);
    let stream_config: cpal::StreamConfig = out_config.clone().into();
    let stream = match out_config.sample_format() {
        cpal::SampleFormat::F32 => {
            monitor_output_stream::<f32>(&device, &stream_config, shared.clone())
        }
        cpal::SampleFormat::I16 => {
            monitor_output_stream::<i16>(&device, &stream_config, shared.clone())
        }
        cpal::SampleFormat::U16 => {
            monitor_output_stream::<u16>(&device, &stream_config, shared.clone())
        }
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    Some(stream)
}

fn input_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    out_rate: u32,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let mut resampler = Resampler::new(config.sample_rate.0, out_rate);
    let mut dsp_buf: Vec<f32> = Vec::with_capacity(1024);
    let mut mon_resampler: Option<(u32, Resampler)> = None;
    let error = shared.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let mono: Vec<f32> = data
                    .chunks(channels)
                    .map(|f| {
                        f.iter()
                            .map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s))
                            .sum::<f32>()
                            / f.len() as f32
                    })
                    .collect();
                let samples = resampler.process(&mono);
                if samples.is_empty() {
                    return;
                }

                // 实时麦克风电平监测（无论是否旁路均统计）
                let prev = f32::from_bits(shared.mic_level.load(Ordering::Relaxed));
                let next_level = update_level(prev, &samples, out_rate);
                shared
                    .mic_level
                    .store(next_level.to_bits(), Ordering::Relaxed);

                let mut proc_guard = shared.processor.lock().unwrap_or_else(|p| p.into_inner());
                let processed: &[f32] = if proc_guard.is_bypass() {
                    &samples
                } else {
                    proc_guard.process(&samples, &mut dsp_buf);
                    &dsp_buf
                };
                drop(proc_guard);

                if shared.monitor_enabled.load(Ordering::Relaxed) {
                    let mon_rate = shared.monitor_rate.load(Ordering::Relaxed);
                    if mon_rate == 0 || mon_rate == out_rate {
                        push_monitor_samples(&shared, processed, out_rate);
                    } else {
                        let rs = match &mut mon_resampler {
                            Some((r, rs)) if *r == mon_rate => rs,
                            slot => {
                                *slot = Some((mon_rate, Resampler::new(out_rate, mon_rate)));
                                &mut slot.as_mut().unwrap().1
                            }
                        };
                        let resampled_mon = rs.process(processed);
                        push_monitor_samples(&shared, &resampled_mon, mon_rate);
                    }
                }

                shared
                    .mixer
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push_mic(processed);
            },
            move |e| *error.error.lock().unwrap() = Some(format!("麦克风出错：{e}")),
            None,
        )
        .map_err(|e| format!("无法打开麦克风：{e}"))
}

struct OpenedRoute {
    streams: Vec<cpal::Stream>,
    monitor_stream: Option<cpal::Stream>,
    rate: u32,
    mic: Option<String>,
}

fn open(config: &RouterConfig, shared: &Arc<Shared>) -> Result<OpenedRoute, String> {
    let host = cpal::default_host();
    let out_device = find_device(&host, &config.output, false)?;
    let out_config = out_device
        .default_output_config()
        .map_err(|e| format!("读取虚拟麦克风格式失败：{e}"))?;
    let rate = out_config.sample_rate().0;
    shared.mixer.lock().unwrap().rate = rate;
    shared.processor.lock().unwrap().set_sample_rate(rate);
    let stream_config: cpal::StreamConfig = out_config.clone().into();
    let output = match out_config.sample_format() {
        cpal::SampleFormat::F32 => {
            output_stream::<f32>(&out_device, &stream_config, shared.clone())
        }
        cpal::SampleFormat::I16 => {
            output_stream::<i16>(&out_device, &stream_config, shared.clone())
        }
        cpal::SampleFormat::U16 => {
            output_stream::<u16>(&out_device, &stream_config, shared.clone())
        }
        other => Err(format!("暂不支持虚拟麦克风的格式 {other}")),
    }?;
    let mut streams = vec![output];
    let mut active_mic = None;
    if let Some(mic) = &config.mic {
        let (in_device, choice) = devices::input_device(&host, mic)?;
        active_mic = Some(forwarded_mic(choice)?.name().to_owned());
        let in_config = in_device
            .default_input_config()
            .map_err(|e| format!("读取麦克风格式失败：{e}"))?;
        let stream_config: cpal::StreamConfig = in_config.clone().into();
        let input = match in_config.sample_format() {
            cpal::SampleFormat::F32 => {
                input_stream::<f32>(&in_device, &stream_config, rate, shared.clone())
            }
            cpal::SampleFormat::I16 => {
                input_stream::<i16>(&in_device, &stream_config, rate, shared.clone())
            }
            cpal::SampleFormat::U16 => {
                input_stream::<u16>(&in_device, &stream_config, rate, shared.clone())
            }
            other => Err(format!("暂不支持麦克风的格式 {other}")),
        }?;
        streams.push(input);
    }
    for stream in &streams {
        stream.play().map_err(|e| format!("无法开始转发：{e}"))?;
    }
    let monitor_stream = if config.mic.is_some() && shared.monitor_enabled.load(Ordering::Relaxed) {
        open_monitor_stream(&host, shared)
    } else {
        None
    };
    Ok(OpenedRoute {
        streams,
        monitor_stream,
        rate,
        mic: active_mic,
    })
}

impl VoiceRouter {
    /// 打开设备开始转发；设备打不开时返回原因。
    pub fn start(config: RouterConfig) -> Result<Self, String> {
        let composite =
            CompositeVoiceProcessor::new(48_000, config.changer.clone(), config.data_dir.clone());
        let rvc_telemetry = composite.telemetry();
        let processor: Box<dyn MicProcessor> = Box::new(composite);
        let shared = Arc::new(Shared {
            mixer: Mutex::new(Mixer::new(48_000)),
            processor: Mutex::new(processor),
            mic_level: AtomicU32::new(0.0_f32.to_bits()),
            companion_speaking: AtomicBool::new(false),
            monitor_enabled: AtomicBool::new(config.changer.monitor),
            monitor_rate: AtomicU32::new(0),
            monitor_buf: Mutex::new(VecDeque::new()),
            error: Mutex::new(None),
        });
        shared.mixer.lock().unwrap().mic_gain = config.mic_gain.clamp(0.0, 4.0);
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread_shared = shared.clone();
        let thread_stop = stop.clone();
        let has_mic = config.mic.is_some();
        let thread = std::thread::Builder::new()
            .name("kotone-voice-router".into())
            .spawn(move || match open(&config, &thread_shared) {
                Ok(mut route) => {
                    let _ = ready_tx.send(Ok((route.rate, route.mic)));
                    let host = cpal::default_host();
                    while !thread_stop.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        let want_monitor =
                            has_mic && thread_shared.monitor_enabled.load(Ordering::Relaxed);
                        if want_monitor && route.monitor_stream.is_none() {
                            route.monitor_stream = open_monitor_stream(&host, &thread_shared);
                        } else if !want_monitor && route.monitor_stream.is_some() {
                            drop(route.monitor_stream.take());
                            thread_shared.monitor_buf.lock().unwrap().clear();
                        }
                    }
                    drop(route.monitor_stream);
                    drop(route.streams);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| format!("无法启动转发线程：{e}"))?;
        match ready_rx.recv() {
            Ok(Ok((rate, active_mic))) => Ok(Self {
                shared,
                rvc_telemetry,
                rate,
                active_mic,
                stop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err("转发线程异常退出".into())
            }
        }
    }

    /// 热更新变声器参数（不重启音频流）。
    pub fn set_changer(&self, config: ChangerConfig) {
        self.shared
            .monitor_enabled
            .store(config.monitor, Ordering::Relaxed);
        if !config.monitor {
            self.shared.monitor_buf.lock().unwrap().clear();
        }
        self.shared
            .processor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .update_config(&config);
    }

    /// 重置变声器内部滤波与延迟线状态。
    pub fn reset_changer(&self) {
        self.shared
            .processor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reset();
        self.shared.monitor_buf.lock().unwrap().clear();
    }

    /// 实时麦克风输入电平（`0.0..=1.0`）。
    pub fn mic_level(&self) -> f32 {
        f32::from_bits(self.shared.mic_level.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    /// 实时 RVC 推理遥测指标（无锁读取，不阻塞音频线程）。
    pub fn rvc_metrics(&self) -> RvcMetrics {
        self.rvc_telemetry.snapshot()
    }

    /// 通知路由琴音是否在本地出声（触发平滑闪避包络）。
    pub fn set_companion_speaking(&self, speaking: bool) {
        self.shared
            .companion_speaking
            .store(speaking, Ordering::Relaxed);
    }

    pub fn companion_speaking(&self) -> bool {
        self.shared.companion_speaking.load(Ordering::Relaxed)
    }

    /// 把一句语音（任意采样率，单声道）送进虚拟麦克风；返回要放多少毫秒。
    pub fn say(&self, samples: &[f32], sample_rate: u32) -> u64 {
        let resampled = Resampler::new(sample_rate.max(1), self.rate).process(samples);
        self.shared.mixer.lock().unwrap().push_speech(&resampled)
    }

    /// 琴音的语音还在放。
    pub fn speaking(&self) -> bool {
        self.shared.mixer.lock().unwrap().speaking()
    }

    /// 停掉还没放完的琴音语音（玩家的声音照常转发）。
    pub fn hush(&self) {
        self.shared.mixer.lock().unwrap().clear_speech();
    }

    /// 设备出过的错（拔掉设备等）。
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }
}

impl Drop for VoiceRouter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 从一个录音设备录 `ms` 毫秒，返回最大振幅（0–1）。`game-voice.test` 用它从 CABLE Output
/// 录回测试音，确认虚拟麦克风通了。
pub fn measure_peak(device: &str, ms: u64) -> Result<f32, String> {
    let host = cpal::default_host();
    let input = find_device(&host, device, true)?;
    let config = input
        .default_input_config()
        .map_err(|e| format!("读取「{device}」的格式失败：{e}"))?;
    let peak = Arc::new(Mutex::new(0f32));
    fn build<T>(
        input: &cpal::Device,
        config: &cpal::StreamConfig,
        peak: Arc<Mutex<f32>>,
    ) -> Result<cpal::Stream, String>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        input
            .build_input_stream(
                config,
                move |data: &[T], _| {
                    let loudest = data
                        .iter()
                        .map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s).abs())
                        .fold(0f32, f32::max);
                    let mut p = peak.lock().unwrap();
                    *p = p.max(loudest);
                },
                |_| {},
                None,
            )
            .map_err(|e| format!("无法录音：{e}"))
    }
    let stream_config: cpal::StreamConfig = config.clone().into();
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(&input, &stream_config, peak.clone()),
        cpal::SampleFormat::I16 => build::<i16>(&input, &stream_config, peak.clone()),
        cpal::SampleFormat::U16 => build::<u16>(&input, &stream_config, peak.clone()),
        other => Err(format!("暂不支持的录音格式 {other}")),
    }?;
    stream.play().map_err(|e| format!("无法录音：{e}"))?;
    std::thread::sleep(std::time::Duration::from_millis(ms));
    drop(stream);
    let value = *peak.lock().unwrap();
    Ok(value)
}

/// 测试音：`seconds` 秒 440 Hz，振幅 0.3，16 kHz。
pub fn test_tone(seconds: f32) -> (Vec<f32>, u32) {
    let rate = 16_000u32;
    let n = (seconds * rate as f32) as usize;
    let tone = (0..n)
        .map(|i| 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin())
        .collect();
    (tone, rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_passes_through_and_old_audio_is_dropped() {
        let mut m = Mixer::new(1000); // 1 kHz：1 毫秒 1 个采样
        m.push_mic(&[0.1; 50]);
        assert!((m.next_sample() - 0.1).abs() < 1e-6);
        // 超过 200 ms 的部分丢最旧的
        m.push_mic(&vec![0.2; 500]);
        let mut n = 0;
        while m.mic.pop_front().is_some() {
            n += 1;
        }
        assert_eq!(n, 200);
        assert_eq!(m.next_sample(), 0.0, "silence when nothing is buffered");
    }

    #[test]
    fn speech_ducks_the_player_and_is_clamped() {
        let mut m = Mixer::new(1000);
        m.push_mic(&[0.4; 10]);
        assert_eq!(m.push_speech(&[0.5; 3]), 3);
        assert!(m.speaking());
        assert!((m.next_sample() - (0.5 + 0.4 * DUCK_GAIN)).abs() < 1e-6);
        m.push_speech(&[0.95; 5]);
        m.mic_gain = 2.0;
        m.clear_speech();
        assert!(!m.speaking());
        assert!((m.next_sample() - 0.8).abs() < 1e-6, "mic gain applies");
        m.push_speech(&[0.9; 1]);
        m.push_mic(&[0.9; 1]);
        assert_eq!(m.next_sample(), 1.0, "clamped");
    }

    #[test]
    fn companion_speaking_smoothly_ducks_mic_to_target_gain() {
        let mut m = Mixer::new(48_000);
        m.set_companion_speaking(true);
        assert!(m.companion_speaking());
        m.push_mic(&vec![1.0; 9_600]); // 200 ms
        let first = m.next_sample();
        assert!(
            first > COMPANION_DUCK_GAIN && first < 1.0,
            "smooth attack: {first}"
        );
        let mut last = first;
        for _ in 0..8_000 {
            last = m.next_sample();
        }
        assert!(
            (last - COMPANION_DUCK_GAIN).abs() < 0.01,
            "converges to {COMPANION_DUCK_GAIN}, got {last}"
        );

        m.set_companion_speaking(false);
        let mut recovered = last;
        for _ in 0..40_000 {
            m.push_mic(&[1.0]);
            recovered = m.next_sample();
        }
        assert!(
            (recovered - 1.0).abs() < 0.01,
            "recovers to 1.0, got {recovered}"
        );
    }

    #[test]
    fn monitor_output_rejects_cable_input_to_prevent_feedback() {
        assert!(!is_safe_monitor_output(
            "CABLE Input (VB-Audio Virtual Cable)"
        ));
        assert!(!is_safe_monitor_output(
            "CABLE Input (2- VB-Audio Virtual Cable)"
        ));
        assert!(is_safe_monitor_output("扬声器 (Realtek(R) Audio)"));
        assert!(is_safe_monitor_output("Headphones (USB Audio)"));
    }

    #[test]
    fn level_meter_has_fast_attack_and_smooth_decay() {
        let rate = 48_000;
        let loud = vec![0.8_f32; 480]; // 10 ms
        let l1 = update_level(0.0, &loud, rate);
        assert!(l1 > 0.35, "fast attack expected, got {l1}");
        let silence = vec![0.0_f32; 480];
        let l2 = update_level(l1, &silence, rate);
        assert!(
            l2 < l1 && l2 > l1 * 0.8,
            "smooth decay expected: {l1} -> {l2}"
        );
    }

    /// 评估第二节第 4 条：`game-voice.default_mic` 把 Windows 默认麦克风设成 CABLE Output 以后，
    /// 转发的麦克风是“默认”的，下次重开转发（重启 Kotone、改音量）不该失败，而是照样转发真麦克风。
    #[test]
    fn the_default_mic_still_forwards_after_windows_switched_to_cable() {
        const CABLE: &str = "CABLE Output (VB-Audio Virtual Cable)";
        const USB: &str = "麦克风 (USB Audio)";
        let devices = || Ok(vec![CABLE.to_string(), USB.to_string()]);
        let reopened = devices::choose_input("default", Some(CABLE), devices)
            .and_then(forwarded_mic)
            .map(|choice| choice.name().to_string());
        assert_eq!(reopened, Ok(USB.to_string()));
        // 明确选成 CABLE Output 还是不行（会把自己的声音循环回去）
        assert!(devices::choose_input(CABLE, Some(USB), devices)
            .and_then(forwarded_mic)
            .is_err());
    }

    #[test]
    fn speech_queue_is_bounded() {
        let mut m = Mixer::new(10);
        let ms = m.push_speech(&vec![0.1; 10 * (MAX_SPEECH_SECONDS as usize + 5)]);
        assert_eq!(ms, u64::from(MAX_SPEECH_SECONDS) * 1000);
    }

    /// 真机：往 CABLE Input 放一秒 440 Hz，同时从 CABLE Output 录回来，确认声音过去了。
    #[test]
    #[ignore = "needs VB-CABLE on this machine"]
    fn tone_reaches_cable_output() {
        let cable = crate::cable::detect();
        let (Some(input), Some(output)) = (cable.input, cable.output) else {
            panic!("VB-CABLE not installed");
        };
        let host = cpal::default_host();
        let rec = find_device(&host, &output, true).unwrap();
        let rec_config = rec.default_input_config().unwrap();
        let channels = usize::from(rec_config.channels());
        let captured = Arc::new(Mutex::new(Vec::<f32>::new()));
        let sink = captured.clone();
        let stream = rec
            .build_input_stream(
                &rec_config.clone().into(),
                move |data: &[f32], _| {
                    let mut out = sink.lock().unwrap();
                    out.extend(data.chunks(channels).map(|f| f[0]));
                },
                |e| eprintln!("{e}"),
                None,
            )
            .unwrap();
        stream.play().unwrap();
        let router = VoiceRouter::start(RouterConfig {
            output: input,
            mic: None,
            mic_gain: 1.0,
            changer: ChangerConfig::default(),
            data_dir: None,
        })
        .unwrap();
        let rate = 16_000;
        let tone: Vec<f32> = (0..rate)
            .map(|i| 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin())
            .collect();
        assert!(router.say(&tone, rate) >= 990);
        std::thread::sleep(std::time::Duration::from_millis(1600));
        assert!(!router.speaking());
        drop(router);
        drop(stream);
        let samples = captured.lock().unwrap();
        let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        let loud = samples.iter().filter(|s| s.abs() > 0.1).count();
        println!(
            "captured {} samples, peak {peak:.3}, loud {loud}",
            samples.len()
        );
        assert!(
            peak > 0.2 && loud > 1000,
            "the tone should come out of CABLE Output"
        );
    }
}
