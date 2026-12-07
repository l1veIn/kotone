//! RVC 流式音频处理原语：采样率对齐、RMS 静音门限、RMS 响度匹配与 SOLA（同步重叠相加）拼接。

use std::f32::consts::PI;

/// RVC 特征提取固定采样率（ContentVec 与 F0 模型统一使用 16 kHz）。
pub const RVC_FEATURE_SR: u32 = 16_000;
/// 默认上下文历史窗长度（16 kHz 下 1.0 秒 = 16000 samples）。
pub const DEFAULT_EXTRA_MS: u32 = 1_000;
/// SOLA 交叉淡入淡出缓冲时长（毫秒）。
pub const DEFAULT_SOLA_BUFFER_MS: u32 = 40;
/// SOLA 归一化互相关搜索窗口时长（毫秒）。
pub const DEFAULT_SOLA_SEARCH_MS: u32 = 12;

/// 计算单声道 PCM 切片的均方根（RMS），过滤非有限值。
pub fn compute_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for &s in samples {
        if s.is_finite() {
            let v = f64::from(s);
            sum += v * v;
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64).sqrt() as f32
    }
}

/// 将线性 RMS 转换为 dBFS（零值返回 `-200.0`）。
pub fn rms_to_db(rms: f32) -> f32 {
    if !rms.is_finite() || rms <= 1e-10 {
        -200.0
    } else {
        20.0 * rms.log10()
    }
}

/// 判断输入帧是否低于 RMS 静音门限（低于门限可跳过神经网络推理以节省算力）。
pub fn is_below_silence_gate(samples: &[f32], threshold_db: f32) -> bool {
    rms_to_db(compute_rms(samples)) < threshold_db
}

/// 按 `rms_mix_rate`（`0.0..=1.0`）把输入参考音频的 RMS 包络混合到合成输出帧上。
///
/// - `rms_mix_rate = 0.0`：完全对齐输入响度包络；
/// - `rms_mix_rate = 1.0`：完全保持模型原始输出响度；
/// - `0.5`：二者几何均值平滑混合（标准 RVC 语义：`scale = (in_rms / out_rms) ^ (1 - rms_mix_rate)`）。
pub fn apply_rms_mix(input_ref: &[f32], synth: &mut [f32], rms_mix_rate: f32) {
    if input_ref.is_empty() || synth.is_empty() {
        return;
    }
    let mix = rms_mix_rate.clamp(0.0, 1.0);
    if (1.0 - mix).abs() < 1e-5 {
        return;
    }
    let in_rms = compute_rms(input_ref);
    let out_rms = compute_rms(synth);
    if out_rms < 1e-6 {
        return;
    }
    let ratio = (in_rms.max(1e-6) / out_rms).powf(1.0 - mix);
    let gain = ratio.clamp(0.1, 8.0);
    for s in synth.iter_mut() {
        *s = (*s * gain).clamp(-1.0, 1.0);
    }
}

/// 无状态 Hann 窗 Sinc 重采样（用于分块边界与模型输出采样率对齐）。
pub fn resample_sinc(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() {
        return Vec::new();
    }
    let src_rate = src_rate.max(1);
    let dst_rate = dst_rate.max(1);
    if src_rate == dst_rate {
        return input.to_vec();
    }

    let out_len =
        ((input.len() as u64 * u64::from(dst_rate) + u64::from(src_rate) / 2) / u64::from(src_rate))
            .max(1) as usize;
    let step = f64::from(src_rate) / f64::from(dst_rate);
    // 抗混叠低通截止比例：降采样时按 src/dst 缩窄 sinc 主瓣
    let cutoff = if dst_rate < src_rate {
        f64::from(dst_rate) / f64::from(src_rate)
    } else {
        1.0
    };
    const HALF_TAPS: isize = 8;
    let half_taps_f = HALF_TAPS as f64;
    let in_len = input.len() as isize;
    let mut out = Vec::with_capacity(out_len);

    for n in 0..out_len {
        let center = n as f64 * step;
        let center_idx = center.floor() as isize;
        let mut acc = 0.0_f64;
        let mut weight_sum = 0.0_f64;

        for k in -HALF_TAPS..=HALF_TAPS {
            let idx = center_idx + k;
            let sample = if idx >= 0 && idx < in_len {
                f64::from(input[idx as usize])
            } else {
                0.0
            };
            let dx = center - idx as f64;
            if dx.abs() > half_taps_f {
                continue;
            }
            let x = dx * cutoff;
            let sinc = if x.abs() < 1e-9 {
                1.0
            } else {
                let px = std::f64::consts::PI * x;
                px.sin() / px
            };
            // Hann 窗
            let win = 0.5 * (1.0 + (std::f64::consts::PI * dx / half_taps_f).cos());
            let w = sinc * win * cutoff;
            acc += sample * w;
            weight_sum += w;
        }
        let val = if weight_sum.abs() > 1e-9 {
            (acc / weight_sum) as f32
        } else {
            0.0
        };
        out.push(if val.is_finite() { val } else { 0.0 });
    }
    out
}

/// 重采样到精确长度（优先保持时间对齐）。
pub fn resample_to_exact_len(
    input: &[f32],
    src_rate: u32,
    dst_rate: u32,
    target_len: usize,
) -> Vec<f32> {
    if target_len == 0 {
        return Vec::new();
    }
    let mut out = resample_sinc(input, src_rate, dst_rate);
    if out.len() > target_len {
        out.truncate(target_len);
    } else if out.len() < target_len {
        let pad = *out.last().unwrap_or(&0.0);
        out.resize(target_len, pad);
    }
    out
}

/// 固定块 + 历史上下文装配器（保证每次送入 ONNX 的输入采样数恒定）。
#[derive(Debug, Clone)]
pub struct FixedContextBuffer {
    extra_len: usize,
    block_len: usize,
    history: Vec<f32>,
}

impl FixedContextBuffer {
    pub fn new(extra_len: usize, block_len: usize) -> Self {
        let extra_len = extra_len.max(160);
        let block_len = block_len.max(160);
        Self {
            extra_len,
            block_len,
            history: vec![0.0; extra_len],
        }
    }

    pub fn extra_len(&self) -> usize {
        self.extra_len
    }

    pub fn block_len(&self) -> usize {
        self.block_len
    }

    pub fn total_window_len(&self) -> usize {
        self.extra_len + self.block_len
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
    }

    /// 推入一块 `block_len` 新采样，返回 `[history, new_block]` 固定长度窗口并滚动更新 `history`。
    pub fn push_block(&mut self, block: &[f32]) -> Vec<f32> {
        let mut adjusted = Vec::with_capacity(self.block_len);
        if block.len() >= self.block_len {
            adjusted.extend_from_slice(&block[..self.block_len]);
        } else {
            adjusted.extend_from_slice(block);
            adjusted.resize(self.block_len, 0.0);
        }

        let mut window = Vec::with_capacity(self.extra_len + self.block_len);
        window.extend_from_slice(&self.history);
        window.extend_from_slice(&adjusted);

        if self.block_len >= self.extra_len {
            let start = self.block_len - self.extra_len;
            self.history.copy_from_slice(&adjusted[start..]);
        } else {
            let keep = self.extra_len - self.block_len;
            self.history.copy_within(self.block_len.., 0);
            self.history[keep..].copy_from_slice(&adjusted);
        }

        window
    }
}

/// SOLA（Synchronized Overlap-Add）互相关相位对齐与余弦平方交叉淡入淡出拼接器。
#[derive(Debug, Clone)]
pub struct SolaCrossfader {
    sola_buffer_frame: usize,
    sola_search_frame: usize,
    sola_buffer: Vec<f32>,
    fade_in: Vec<f32>,
    fade_out: Vec<f32>,
}

impl SolaCrossfader {
    pub fn new(sample_rate: u32, sola_buffer_frame: usize, sola_search_frame: usize) -> Self {
        let _ = sample_rate;
        let buf_len = sola_buffer_frame.max(16);
        let search_len = sola_search_frame.max(1);
        let mut fade_in = Vec::with_capacity(buf_len);
        let mut fade_out = Vec::with_capacity(buf_len);
        for i in 0..buf_len {
            let phase = (i as f32 + 0.5) / buf_len as f32;
            let s = (0.5 * PI * phase).sin();
            let w_in = s * s;
            fade_in.push(w_in);
            fade_out.push(1.0 - w_in);
        }
        Self {
            sola_buffer_frame: buf_len,
            sola_search_frame: search_len,
            sola_buffer: vec![0.0; buf_len],
            fade_in,
            fade_out,
        }
    }

    pub fn from_ms(sample_rate: u32, block_frame: usize, buffer_ms: u32, search_ms: u32) -> Self {
        let rate = u64::from(sample_rate.max(8_000));
        let max_buf = (block_frame / 2).max(16);
        let buf_frame = ((rate * u64::from(buffer_ms)) / 1000) as usize;
        let buf_frame = buf_frame.clamp(16, max_buf);
        let search_frame = (((rate * u64::from(search_ms)) / 1000) as usize).max(8);
        Self::new(sample_rate, buf_frame, search_frame)
    }

    pub fn sola_buffer_frame(&self) -> usize {
        self.sola_buffer_frame
    }

    pub fn sola_search_frame(&self) -> usize {
        self.sola_search_frame
    }

    pub fn reset(&mut self) {
        self.sola_buffer.fill(0.0);
    }

    /// 寻找归一化互相关最高的对齐偏移，完成交叉淡入淡出并更新尾部 `sola_buffer`。
    ///
    /// `candidate` 期望包含至少 `block_frame + sola_buffer_frame` 个采样（若带搜索余量则包含
    /// `block_frame + sola_buffer_frame + sola_search_frame` 个采样），返回长度为 `block_frame` 的无缝拼接输出。
    pub fn process(&mut self, candidate: &[f32], block_frame: usize) -> Vec<f32> {
        let l = self.sola_buffer_frame;
        if block_frame == 0 {
            return Vec::new();
        }
        if candidate.len() < block_frame + l {
            // 候选长度不足时安全回退：按已有部分平滑混合并补零
            let mut out = vec![0.0; block_frame];
            let copy_len = candidate.len().min(block_frame);
            out[..copy_len].copy_from_slice(&candidate[..copy_len]);
            let cross = l.min(copy_len);
            for i in 0..cross {
                out[i] = self.sola_buffer[i] * self.fade_out[i] + out[i] * self.fade_in[i];
            }
            self.sola_buffer.fill(0.0);
            return out;
        }

        let max_offset = (candidate.len() - (block_frame + l)).min(self.sola_search_frame);
        let mut best_offset = 0usize;
        let mut best_score = f64::NEG_INFINITY;

        // 归一化互相关：dot(sola_buffer, candidate[off..off+L]) / sqrt(energy + eps)
        let buf_energy: f64 = self
            .sola_buffer
            .iter()
            .map(|&v| f64::from(v) * f64::from(v))
            .sum();

        if buf_energy > 1e-12 {
            for offset in 0..=max_offset {
                let slice = &candidate[offset..offset + l];
                let mut dot = 0.0_f64;
                let mut energy = 0.0_f64;
                for i in 0..l {
                    let a = f64::from(self.sola_buffer[i]);
                    let b = f64::from(slice[i]);
                    dot += a * b;
                    energy += b * b;
                }
                let score = dot / (energy.sqrt() + 1e-9);
                if score > best_score {
                    best_score = score;
                    best_offset = offset;
                }
            }
        }

        let aligned = &candidate[best_offset..];
        let mut out = Vec::with_capacity(block_frame);
        let cross_len = l.min(block_frame);
        for i in 0..cross_len {
            let mixed = self.sola_buffer[i] * self.fade_out[i] + aligned[i] * self.fade_in[i];
            out.push(mixed);
        }
        if block_frame > cross_len {
            out.extend_from_slice(&aligned[cross_len..block_frame]);
        }

        self.sola_buffer
            .copy_from_slice(&aligned[block_frame..block_frame + l]);
        out
    }

    /// 在直通回退或静音门限帧上同步更新内部 SOLA 尾部状态，避免下一帧恢复推理时跳变。
    pub fn seed_passthrough(&mut self, tail: &[f32]) {
        let l = self.sola_buffer_frame;
        if tail.len() >= l {
            let start = tail.len() - l;
            self.sola_buffer.copy_from_slice(&tail[start..]);
        } else {
            self.sola_buffer.fill(0.0);
            let dst = l - tail.len();
            self.sola_buffer[dst..].copy_from_slice(tail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn sine(freq: f32, sr: u32, offset: usize, len: usize, amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (TAU * freq * (offset + i) as f32 / sr as f32).sin())
            .collect()
    }

    #[test]
    fn sola_crossfade_stitches_phase_shifted_periodic_waveforms_without_clicks() {
        let sr = 48_000;
        let block = 2400; // 50 ms
        let mut sola = SolaCrossfader::from_ms(sr, block, 20, 12);
        let l = sola.sola_buffer_frame();
        let search = sola.sola_search_frame();

        // 第一帧建立稳态正弦波尾部（220 Hz，周期 ~218 samples）
        let chunk1 = sine(220.0, sr, 0, block + l + search, 0.5);
        let _ = sola.process(&chunk1, block);

        // 第二帧故意整体偏移 75 个采样（模拟分块边缘相位错位），验证 SOLA 互相关能对齐波峰并消除跳变
        let chunk2 = sine(220.0, sr, block + 75, block + l + search, 0.5);
        let out2 = sola.process(&chunk2, block);
        assert_eq!(out2.len(), block);

        // 检查相邻采样差分：220 Hz @ 48kHz 幅度 0.5 的最大正常差分约 0.0144；无咔哒声尖峰
        let max_diff = out2
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_diff < 0.03,
            "expected click-free stitching, max sample jump = {max_diff}"
        );
    }

    #[test]
    fn fixed_context_buffer_keeps_constant_window_and_rolls_history() {
        let mut buf = FixedContextBuffer::new(400, 200);
        assert_eq!(buf.total_window_len(), 600);

        let b1: Vec<f32> = (1..=200).map(|x| x as f32).collect();
        let w1 = buf.push_block(&b1);
        assert_eq!(w1.len(), 600);
        assert!(w1[..400].iter().all(|&v| v == 0.0));
        assert_eq!(w1[400], 1.0);
        assert_eq!(w1[599], 200.0);

        let b2: Vec<f32> = (201..=400).map(|x| x as f32).collect();
        let w2 = buf.push_block(&b2);
        assert_eq!(w2.len(), 600);
        assert_eq!(w2[200], 1.0);
        assert_eq!(w2[399], 200.0);
        assert_eq!(w2[400], 201.0);
        assert_eq!(w2[599], 400.0);
    }

    #[test]
    fn resample_aligns_rates_between_48k_16k_and_40k() {
        let s48 = sine(440.0, 48_000, 0, 9_600, 0.4); // 200ms @ 48k
        let s16 = resample_to_exact_len(&s48, 48_000, 16_000, 3_200);
        assert_eq!(s16.len(), 3_200);

        let s40 = resample_to_exact_len(&s16, 16_000, 40_000, 8_000);
        assert_eq!(s40.len(), 8_000);

        let back48 = resample_to_exact_len(&s40, 40_000, 48_000, 9_600);
        assert_eq!(back48.len(), 9_600);
        let rms_orig = compute_rms(&s48[480..9_120]);
        let rms_back = compute_rms(&back48[480..9_120]);
        assert!(
            (rms_orig - rms_back).abs() < 0.04,
            "rms preserved across 48k->16k->40k->48k: {rms_orig} vs {rms_back}"
        );
    }

    #[test]
    fn silence_gate_and_rms_loudness_matching_behave_as_expected() {
        let quiet = vec![1e-4_f32; 1600]; // -80 dBFS
        assert!(is_below_silence_gate(&quiet, -55.0));

        let speech = sine(300.0, 16_000, 0, 1600, 0.25);
        assert!(!is_below_silence_gate(&speech, -55.0));

        let input_ref = sine(200.0, 48_000, 0, 4800, 0.2);
        let mut synth = sine(350.0, 48_000, 0, 4800, 0.8);
        apply_rms_mix(&input_ref, &mut synth, 0.0); // 完全匹配输入包络
        let in_rms = compute_rms(&input_ref);
        let matched_rms = compute_rms(&synth);
        assert!(
            (in_rms - matched_rms).abs() < 0.02,
            "expected matched rms {in_rms}, got {matched_rms}"
        );
    }
}
