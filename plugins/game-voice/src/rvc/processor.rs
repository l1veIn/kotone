//! RVC 流式推理处理器（实现 [`crate::changer::MicProcessor`]）。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::changer::{ChangerConfig, MicProcessor};

use super::sola::{
    apply_rms_mix, is_below_silence_gate, resample_to_exact_len, FixedContextBuffer,
    SolaCrossfader, DEFAULT_EXTRA_MS, DEFAULT_SOLA_BUFFER_MS, DEFAULT_SOLA_SEARCH_MS,
    RVC_FEATURE_SR,
};
use super::worker::RvcInferenceBackend;
use super::{RvcActiveConfig, RvcMetrics};

/// 线程安全的 RVC 实时遥测状态。
#[derive(Debug, Default)]
pub struct RvcTelemetry {
    pub last_infer_ms: AtomicU32,
    pub fallback_count: AtomicU64,
    pub silence_skipped: AtomicU64,
    pub chunks_processed: AtomicU64,
    pub worker_running: AtomicBool,
    pub active_device: Mutex<Option<String>>,
    pub last_error: Mutex<Option<String>>,
}

impl RvcTelemetry {
    pub fn snapshot(&self) -> RvcMetrics {
        RvcMetrics {
            active_device: self
                .active_device
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
            last_infer_ms: self.last_infer_ms.load(Ordering::Relaxed),
            fallback_count: self.fallback_count.load(Ordering::Relaxed),
            silence_skipped: self.silence_skipped.load(Ordering::Relaxed),
            chunks_processed: self.chunks_processed.load(Ordering::Relaxed),
            worker_running: self.worker_running.load(Ordering::Relaxed),
            last_error: self
                .last_error
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
        }
    }
}

/// RVC v2 流式音频处理器：固定块缓冲 + 历史上下文 + 静音门限 + RMS 匹配 + SOLA 拼接 + 超时直通回退。
pub struct RvcOnnxProcessor {
    router_sr: u32,
    config: RvcActiveConfig,
    block_frame_router: usize,
    extra_frame_router: usize,
    block_frame_16k: usize,
    extra_frame_16k: usize,
    ctx_16k: FixedContextBuffer,
    sola: SolaCrossfader,
    pending_in: VecDeque<f32>,
    pending_out: VecDeque<f32>,
    seq: u64,
    backend: Box<dyn RvcInferenceBackend>,
    telemetry: Arc<RvcTelemetry>,
}

impl RvcOnnxProcessor {
    pub fn new(
        router_sr: u32,
        config: RvcActiveConfig,
        backend: Box<dyn RvcInferenceBackend>,
    ) -> Self {
        let telemetry = Arc::new(RvcTelemetry::default());
        Self::with_telemetry(router_sr, config, backend, telemetry)
    }

    pub fn with_telemetry(
        router_sr: u32,
        config: RvcActiveConfig,
        backend: Box<dyn RvcInferenceBackend>,
        telemetry: Arc<RvcTelemetry>,
    ) -> Self {
        let clean = config.sanitized();
        let router_sr = router_sr.max(8_000);
        let (block_frame_router, extra_frame_router, block_frame_16k, extra_frame_16k) =
            compute_frame_sizes(router_sr, clean.chunk_ms);
        let ctx_16k = FixedContextBuffer::new(extra_frame_16k, block_frame_16k);
        let sola = SolaCrossfader::from_ms(
            router_sr,
            block_frame_router,
            DEFAULT_SOLA_BUFFER_MS,
            DEFAULT_SOLA_SEARCH_MS,
        );

        telemetry.worker_running.store(true, Ordering::Relaxed);
        *telemetry
            .active_device
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = backend.active_device();

        Self {
            router_sr,
            config: clean,
            block_frame_router,
            extra_frame_router,
            block_frame_16k,
            extra_frame_16k,
            ctx_16k,
            sola,
            pending_in: VecDeque::with_capacity(block_frame_router * 2),
            // 预填充 1 个分块静音延迟，保证每帧 process() 始终吐出与 input.len() 严格等长的连续流
            pending_out: VecDeque::from(vec![0.0_f32; block_frame_router]),
            seq: 0,
            backend,
            telemetry,
        }
    }

    pub fn telemetry(&self) -> Arc<RvcTelemetry> {
        self.telemetry.clone()
    }

    pub fn metrics(&self) -> RvcMetrics {
        self.telemetry.snapshot()
    }

    pub fn block_frame_router(&self) -> usize {
        self.block_frame_router
    }

    pub fn block_frame_16k(&self) -> usize {
        self.block_frame_16k
    }

    pub fn extra_frame_16k(&self) -> usize {
        self.extra_frame_16k
    }

    fn infer_timeout(&self) -> Duration {
        let ms = u64::from(self.config.chunk_ms).saturating_mul(2).max(180);
        Duration::from_millis(ms)
    }

    fn rebuild_buffers(&mut self) {
        let (br, er, b16, e16) = compute_frame_sizes(self.router_sr, self.config.chunk_ms);
        self.block_frame_router = br;
        self.extra_frame_router = er;
        self.block_frame_16k = b16;
        self.extra_frame_16k = e16;
        self.ctx_16k = FixedContextBuffer::new(e16, b16);
        self.sola = SolaCrossfader::from_ms(
            self.router_sr,
            br,
            DEFAULT_SOLA_BUFFER_MS,
            DEFAULT_SOLA_SEARCH_MS,
        );
        self.pending_in.clear();
        self.pending_out.clear();
        self.pending_out.extend(std::iter::repeat_n(0.0_f32, br));
    }

    fn process_available_chunks(&mut self) {
        while self.pending_in.len() >= self.block_frame_router {
            let mut chunk_router = Vec::with_capacity(self.block_frame_router);
            for _ in 0..self.block_frame_router {
                if let Some(s) = self.pending_in.pop_front() {
                    chunk_router.push(if s.is_finite() { s } else { 0.0 });
                }
            }

            let chunk_16k = resample_to_exact_len(
                &chunk_router,
                self.router_sr,
                RVC_FEATURE_SR,
                self.block_frame_16k,
            );
            let window_16k = self.ctx_16k.push_block(&chunk_16k);

            // RMS 静音门限：低于门限时直接跳过神经网络推理
            if is_below_silence_gate(&chunk_router, self.config.silence_threshold_db) {
                self.telemetry
                    .silence_skipped
                    .fetch_add(1, Ordering::Relaxed);
                let silence_candidate =
                    vec![0.0_f32; self.block_frame_router + self.sola.sola_buffer_frame()];
                let out_block = self
                    .sola
                    .process(&silence_candidate, self.block_frame_router);
                self.pending_out.extend(out_block);
                continue;
            }

            self.seq = self.seq.wrapping_add(1);
            let timeout = self.infer_timeout();
            match self.backend.infer_chunk(
                self.seq,
                &window_16k,
                self.config.pitch_semitones,
                self.config.rms_mix_rate,
                timeout,
            ) {
                Ok(res) => {
                    self.telemetry
                        .last_infer_ms
                        .store(res.infer_ms, Ordering::Relaxed);
                    self.telemetry
                        .chunks_processed
                        .fetch_add(1, Ordering::Relaxed);
                    *self
                        .telemetry
                        .active_device
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = Some(res.active_device);
                    *self
                        .telemetry
                        .last_error
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = None;

                    let total_router = self.extra_frame_router + self.block_frame_router;
                    let mut synth_router = resample_to_exact_len(
                        &res.samples_out,
                        res.out_sample_rate,
                        self.router_sr,
                        total_router,
                    );

                    // 对合成块（当前帧区段）做 RMS 响度包络匹配
                    let active_slice = &mut synth_router[self.extra_frame_router..total_router];
                    apply_rms_mix(&chunk_router, active_slice, self.config.rms_mix_rate);

                    let need = self.block_frame_router
                        + self.sola.sola_buffer_frame()
                        + self.sola.sola_search_frame();
                    let start = total_router.saturating_sub(need);
                    let candidate = &synth_router[start..total_router];
                    let out_block = self.sola.process(candidate, self.block_frame_router);
                    self.pending_out.extend(out_block);
                }
                Err(err) => {
                    // 超时或错误时安全回退直通，确保音频不断流
                    self.telemetry
                        .fallback_count
                        .fetch_add(1, Ordering::Relaxed);
                    *self
                        .telemetry
                        .last_error
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = Some(err);
                    self.sola.seed_passthrough(&chunk_router);
                    self.pending_out.extend(chunk_router);
                }
            }
        }
    }
}

impl MicProcessor for RvcOnnxProcessor {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.clear();
        output.reserve(input.len());

        self.pending_in.extend(input.iter().copied());
        self.process_available_chunks();

        for &orig in input {
            let sample = self.pending_out.pop_front().unwrap_or(orig);
            output.push(if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            });
        }
    }

    fn set_sample_rate(&mut self, rate: u32) {
        let rate = rate.max(8_000);
        if self.router_sr == rate {
            return;
        }
        self.router_sr = rate;
        self.rebuild_buffers();
    }

    fn update_config(&mut self, config: &ChangerConfig) {
        let clean = config.rvc.sanitized();
        let chunk_changed = clean.chunk_ms != self.config.chunk_ms;
        self.config = clean.clone();
        let _ = self.backend.update_params(&clean.to_voice_params());
        if chunk_changed {
            self.rebuild_buffers();
        }
    }

    fn reset(&mut self) {
        self.ctx_16k.reset();
        self.sola.reset();
        self.pending_in.clear();
        self.pending_out.clear();
        self.pending_out
            .extend(std::iter::repeat_n(0.0_f32, self.block_frame_router));
    }

    fn is_bypass(&self) -> bool {
        false
    }
}

impl Drop for RvcOnnxProcessor {
    fn drop(&mut self) {
        self.telemetry
            .worker_running
            .store(false, Ordering::Relaxed);
        self.backend.shutdown();
    }
}

fn compute_frame_sizes(router_sr: u32, chunk_ms: u32) -> (usize, usize, usize, usize) {
    let chunk_ms = chunk_ms.clamp(100, 400);
    let block_router = ((u64::from(router_sr) * u64::from(chunk_ms)) / 1000).max(160) as usize;
    let extra_router =
        ((u64::from(router_sr) * u64::from(DEFAULT_EXTRA_MS)) / 1000).max(160) as usize;
    let block_16k = ((u64::from(RVC_FEATURE_SR) * u64::from(chunk_ms)) / 1000).max(160) as usize;
    let extra_16k =
        ((u64::from(RVC_FEATURE_SR) * u64::from(DEFAULT_EXTRA_MS)) / 1000).max(160) as usize;
    (block_router, extra_router, block_16k, extra_16k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rvc::worker::MockRvcBackend;
    use std::f32::consts::TAU;

    fn sine(freq: f32, sr: u32, len: usize, amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (TAU * freq * i as f32 / sr as f32).sin())
            .collect()
    }

    #[test]
    fn processor_buffers_fixed_chunks_and_runs_inference_at_constant_window_size() {
        let backend = Box::new(MockRvcBackend::default());
        let cfg = RvcActiveConfig {
            chunk_ms: 200,
            silence_threshold_db: -55.0,
            ..Default::default()
        };
        let mut proc = RvcOnnxProcessor::new(48_000, cfg, backend);
        assert_eq!(proc.block_frame_router(), 9_600);
        assert_eq!(proc.block_frame_16k(), 3_200);
        assert_eq!(proc.extra_frame_16k(), 16_000);

        // 分 10ms 小块喂入 200ms 语音（共 9600 samples），验证累积凑满固定块才调用一次推理
        let audio = sine(300.0, 48_000, 9_600, 0.35);
        let mut out = Vec::new();
        for frame in audio.chunks(480) {
            proc.process(frame, &mut out);
            assert_eq!(out.len(), frame.len());
        }
        let metrics = proc.metrics();
        assert_eq!(metrics.chunks_processed, 1);
        assert_eq!(metrics.silence_skipped, 0);
        assert_eq!(metrics.fallback_count, 0);
    }

    #[test]
    fn silence_gate_skips_inference_completely_for_quiet_chunks() {
        let backend = Box::new(MockRvcBackend::default());
        let cfg = RvcActiveConfig {
            chunk_ms: 100,
            silence_threshold_db: -50.0,
            ..Default::default()
        };
        let mut proc = RvcOnnxProcessor::new(48_000, cfg, backend);
        let quiet = vec![1e-4_f32; 4_800 * 3]; // 3 个 100ms 静音块
        let mut out = Vec::new();
        proc.process(&quiet, &mut out);
        assert_eq!(out.len(), quiet.len());
        let m = proc.metrics();
        assert_eq!(m.silence_skipped, 3);
        assert_eq!(m.chunks_processed, 0);
    }

    #[test]
    fn slow_backend_triggers_timeout_fallback_to_passthrough() {
        let backend = Box::new(MockRvcBackend {
            infer_delay: Duration::from_millis(500), // 超过 max(100*2, 180) = 200ms 超时阈值
            ..Default::default()
        });
        let cfg = RvcActiveConfig {
            chunk_ms: 100,
            silence_threshold_db: -60.0,
            ..Default::default()
        };
        let mut proc = RvcOnnxProcessor::new(48_000, cfg, backend);

        // 喂入 2 个块：第 1 块消耗预填充静音延迟，第 2 块吐出第 1 块的直通回退信号
        let block1 = sine(440.0, 48_000, 4_800, 0.4);
        let block2 = vec![0.0_f32; 4_800];
        let mut out1 = Vec::new();
        let mut out2 = Vec::new();
        proc.process(&block1, &mut out1);
        proc.process(&block2, &mut out2);

        let m = proc.metrics();
        assert_eq!(m.fallback_count, 1);
        assert!(m.last_error.as_deref().unwrap_or("").contains("超时"));
        assert_eq!(out2, block1);
    }
}
