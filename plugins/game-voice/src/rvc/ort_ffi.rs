//! 纯 Rust ONNX Protobuf 检查器 + `libloading` 动态加载 `onnxruntime.dll`（DirectML / CPU 自动回退）+ RVC v2 推理引擎。

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{F0Engine, InferenceDevice};

// ---------------------------------------------------------------------------
// 1. 纯 Rust ONNX Protobuf 轻量解析器（不加载权重、不依赖 onnxruntime.dll）
// ---------------------------------------------------------------------------

/// ONNX TensorProto 数据类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnnxElemType {
    Float32,
    Float16,
    Int32,
    Int64,
    Other(i32),
}

impl OnnxElemType {
    fn from_proto(v: i32) -> Self {
        match v {
            1 => Self::Float32,
            6 => Self::Int32,
            7 => Self::Int64,
            10 => Self::Float16,
            other => Self::Other(other),
        }
    }
}

/// ONNX 张量维度描述。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnnxDim {
    Fixed(i64),
    Symbolic(String),
    Unknown,
}

/// ONNX 输入 / 输出张量元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnnxTensorInfo {
    pub name: String,
    pub elem_type: OnnxElemType,
    pub shape: Vec<OnnxDim>,
}

/// ONNX 模型结构检查结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnnxModelInspection {
    pub graph_name: String,
    pub producer: String,
    pub inputs: Vec<OnnxTensorInfo>,
    pub outputs: Vec<OnnxTensorInfo>,
    pub metadata: BTreeMap<String, String>,
    pub is_rvc_v2: bool,
    pub has_f0: bool,
    pub inferred_sample_rate: Option<u32>,
}

const WIRE_VARINT: u8 = 0;
const WIRE_64BIT: u8 = 1;
const WIRE_LEN: u8 = 2;
const WIRE_32BIT: u8 = 5;

fn read_varint<R: Read>(r: &mut R) -> Result<Option<u64>, String> {
    let mut result = 0_u64;
    let mut shift = 0_u32;
    let mut byte = [0_u8; 1];
    loop {
        let n = r
            .read(&mut byte)
            .map_err(|e| format!("读取 ONNX 失败：{e}"))?;
        if n == 0 {
            if shift == 0 {
                return Ok(None);
            }
            return Err("ONNX Protobuf varint 意外截断".into());
        }
        let b = byte[0];
        if shift >= 64 {
            return Err("ONNX Protobuf varint 溢出".into());
        }
        result |= u64::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            return Ok(Some(result));
        }
        shift += 7;
    }
}

fn read_bytes_exact<R: Read>(r: &mut R, len: u64, limit: u64) -> Result<Vec<u8>, String> {
    if len > limit {
        return Err(format!("ONNX 字段长度异常：{len} 字节"));
    }
    let mut buf = vec![0_u8; len as usize];
    r.read_exact(&mut buf)
        .map_err(|e| format!("读取 ONNX 字段失败：{e}"))?;
    Ok(buf)
}

fn skip_field<R: Read + Seek>(r: &mut R, wire_type: u8) -> Result<(), String> {
    match wire_type {
        WIRE_VARINT => {
            read_varint(r)?.ok_or_else(|| "ONNX Protobuf 缺少 varint".to_string())?;
            Ok(())
        }
        WIRE_64BIT => {
            r.seek(SeekFrom::Current(8))
                .map_err(|e| format!("跳过 64-bit 字段失败：{e}"))?;
            Ok(())
        }
        WIRE_LEN => {
            let len = read_varint(r)?.ok_or_else(|| "ONNX Protobuf 缺少长度前缀".to_string())?;
            let len_i64 = i64::try_from(len).map_err(|_| "ONNX 字段长度溢出".to_string())?;
            r.seek(SeekFrom::Current(len_i64))
                .map_err(|e| format!("跳过变长字段失败：{e}"))?;
            Ok(())
        }
        WIRE_32BIT => {
            r.seek(SeekFrom::Current(4))
                .map_err(|e| format!("跳过 32-bit 字段失败：{e}"))?;
            Ok(())
        }
        other => Err(format!("不支持的 Protobuf wire type: {other}")),
    }
}

fn parse_dimension(bytes: &[u8]) -> Result<OnnxDim, String> {
    let mut cur = std::io::Cursor::new(bytes);
    let mut dim = OnnxDim::Unknown;
    while let Some(tag) = read_varint(&mut cur)? {
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            (1, WIRE_VARINT) => {
                let v = read_varint(&mut cur)?.unwrap_or(0) as i64;
                dim = OnnxDim::Fixed(v);
            }
            (2, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 4096)?;
                dim = OnnxDim::Symbolic(String::from_utf8_lossy(&raw).into_owned());
            }
            _ => skip_field(&mut cur, wire)?,
        }
    }
    Ok(dim)
}

fn parse_tensor_shape(bytes: &[u8]) -> Result<Vec<OnnxDim>, String> {
    let mut cur = std::io::Cursor::new(bytes);
    let mut dims = Vec::new();
    while let Some(tag) = read_varint(&mut cur)? {
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            (1, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 64 * 1024)?;
                dims.push(parse_dimension(&raw)?);
            }
            _ => skip_field(&mut cur, wire)?,
        }
    }
    Ok(dims)
}

fn parse_type_tensor(bytes: &[u8]) -> Result<(OnnxElemType, Vec<OnnxDim>), String> {
    let mut cur = std::io::Cursor::new(bytes);
    let mut elem = OnnxElemType::Other(0);
    let mut shape = Vec::new();
    while let Some(tag) = read_varint(&mut cur)? {
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            (1, WIRE_VARINT) => {
                let v = read_varint(&mut cur)?.unwrap_or(0) as i32;
                elem = OnnxElemType::from_proto(v);
            }
            (2, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 256 * 1024)?;
                shape = parse_tensor_shape(&raw)?;
            }
            _ => skip_field(&mut cur, wire)?,
        }
    }
    Ok((elem, shape))
}

fn parse_type_proto(bytes: &[u8]) -> Result<(OnnxElemType, Vec<OnnxDim>), String> {
    let mut cur = std::io::Cursor::new(bytes);
    while let Some(tag) = read_varint(&mut cur)? {
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            (1, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 256 * 1024)?;
                return parse_type_tensor(&raw);
            }
            _ => skip_field(&mut cur, wire)?,
        }
    }
    Ok((OnnxElemType::Other(0), Vec::new()))
}

fn parse_value_info(bytes: &[u8]) -> Result<OnnxTensorInfo, String> {
    let mut cur = std::io::Cursor::new(bytes);
    let mut name = String::new();
    let mut elem_type = OnnxElemType::Other(0);
    let mut shape = Vec::new();
    while let Some(tag) = read_varint(&mut cur)? {
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            (1, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 4096)?;
                name = String::from_utf8_lossy(&raw).into_owned();
            }
            (2, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 256 * 1024)?;
                let (e, s) = parse_type_proto(&raw)?;
                elem_type = e;
                shape = s;
            }
            _ => skip_field(&mut cur, wire)?,
        }
    }
    Ok(OnnxTensorInfo {
        name,
        elem_type,
        shape,
    })
}

fn parse_metadata_entry(bytes: &[u8]) -> Result<(String, String), String> {
    let mut cur = std::io::Cursor::new(bytes);
    let mut key = String::new();
    let mut value = String::new();
    while let Some(tag) = read_varint(&mut cur)? {
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            (1, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 64 * 1024)?;
                key = String::from_utf8_lossy(&raw).into_owned();
            }
            (2, WIRE_LEN) => {
                let len = read_varint(&mut cur)?.unwrap_or(0);
                let raw = read_bytes_exact(&mut cur, len, 1024 * 1024)?;
                value = String::from_utf8_lossy(&raw).into_owned();
            }
            _ => skip_field(&mut cur, wire)?,
        }
    }
    Ok((key, value))
}

fn parse_graph_proto<R: Read + Seek>(
    r: &mut R,
    graph_end: u64,
) -> Result<(String, Vec<OnnxTensorInfo>, Vec<OnnxTensorInfo>), String> {
    let mut graph_name = String::new();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();

    loop {
        let pos = r
            .stream_position()
            .map_err(|e| format!("读取 ONNX 偏移失败：{e}"))?;
        if pos >= graph_end {
            break;
        }
        let Some(tag) = read_varint(r)? else {
            break;
        };
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            // GraphProto.name = 2
            (2, WIRE_LEN) => {
                let len = read_varint(r)?.unwrap_or(0);
                let raw = read_bytes_exact(r, len, 64 * 1024)?;
                graph_name = String::from_utf8_lossy(&raw).into_owned();
            }
            // GraphProto.input = 11
            (11, WIRE_LEN) => {
                let len = read_varint(r)?.unwrap_or(0);
                let raw = read_bytes_exact(r, len, 512 * 1024)?;
                inputs.push(parse_value_info(&raw)?);
            }
            // GraphProto.output = 12
            (12, WIRE_LEN) => {
                let len = read_varint(r)?.unwrap_or(0);
                let raw = read_bytes_exact(r, len, 512 * 1024)?;
                outputs.push(parse_value_info(&raw)?);
            }
            // node(1) / initializer(5) 等大字段直接按偏移跳过，不加载权重进内存
            _ => skip_field(r, wire)?,
        }
    }

    Ok((graph_name, inputs, outputs))
}

fn parse_sample_rate_text(text: &str) -> Option<u32> {
    let lower = text.trim().to_ascii_lowercase();
    if lower.contains("48000") || lower.contains("48k") {
        Some(48_000)
    } else if lower.contains("40000") || lower.contains("40k") {
        Some(40_000)
    } else if lower.contains("32000") || lower.contains("32k") {
        Some(32_000)
    } else {
        None
    }
}

fn infer_rvc_sample_rate(
    metadata: &BTreeMap<String, String>,
    filename_hint: Option<&str>,
) -> Option<u32> {
    for key in ["sample_rate", "sr", "sampling_rate", "rate"] {
        if let Some(val) = metadata.get(key) {
            if let Some(sr) = parse_sample_rate_text(val) {
                return Some(sr);
            }
        }
    }
    if let Some(cfg_str) = metadata.get("config") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(cfg_str) {
            for k in ["sr", "sample_rate", "sampling_rate"] {
                if let Some(sr) = val.get(k).and_then(|v| {
                    v.as_u64()
                        .map(|n| n as u32)
                        .or_else(|| v.as_str().and_then(parse_sample_rate_text))
                }) {
                    if matches!(sr, 32_000 | 40_000 | 48_000) {
                        return Some(sr);
                    }
                }
            }
        }
    }
    filename_hint.and_then(parse_sample_rate_text)
}

/// 从任意 `Read + Seek` 流解析 ONNX ModelProto 的图签名与元数据。
pub fn inspect_onnx_reader<R: Read + Seek>(
    r: &mut R,
    filename_hint: Option<&str>,
) -> Result<OnnxModelInspection, String> {
    let total_len = r
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("定位 ONNX 末尾失败：{e}"))?;
    r.seek(SeekFrom::Start(0))
        .map_err(|e| format!("定位 ONNX 开头失败：{e}"))?;

    let mut producer = String::new();
    let mut graph_name = String::new();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut metadata = BTreeMap::new();

    loop {
        let pos = r
            .stream_position()
            .map_err(|e| format!("读取 ONNX 偏移失败：{e}"))?;
        if pos >= total_len {
            break;
        }
        let Some(tag) = read_varint(r)? else {
            break;
        };
        let field = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        match (field, wire) {
            // ModelProto.producer_name = 3
            (3, WIRE_LEN) => {
                let len = read_varint(r)?.unwrap_or(0);
                let raw = read_bytes_exact(r, len, 64 * 1024)?;
                producer = String::from_utf8_lossy(&raw).into_owned();
            }
            // ModelProto.graph = 8
            (8, WIRE_LEN) => {
                let len = read_varint(r)?.unwrap_or(0);
                let cur = r
                    .stream_position()
                    .map_err(|e| format!("读取 Graph 偏移失败：{e}"))?;
                let end = (cur + len).min(total_len);
                let (gn, gi, go) = parse_graph_proto(r, end)?;
                graph_name = gn;
                inputs = gi;
                outputs = go;
                r.seek(SeekFrom::Start(end))
                    .map_err(|e| format!("定位 Graph 结尾失败：{e}"))?;
            }
            // ModelProto.metadata_props = 14
            (14, WIRE_LEN) => {
                let len = read_varint(r)?.unwrap_or(0);
                let raw = read_bytes_exact(r, len, 1024 * 1024)?;
                let (k, v) = parse_metadata_entry(&raw)?;
                if !k.is_empty() {
                    metadata.insert(k, v);
                }
            }
            _ => skip_field(r, wire)?,
        }
    }

    let has_input = |name: &str| inputs.iter().any(|i| i.name == name);
    let has_f0 = has_input("pitch") && has_input("pitchf");
    let is_rvc_v2 = has_input("phone")
        && has_input("phone_lengths")
        && has_input("ds")
        && has_input("rnd")
        && !outputs.is_empty();
    let inferred_sample_rate = infer_rvc_sample_rate(&metadata, filename_hint);

    Ok(OnnxModelInspection {
        graph_name,
        producer,
        inputs,
        outputs,
        metadata,
        is_rvc_v2,
        has_f0,
        inferred_sample_rate,
    })
}

pub fn inspect_onnx_bytes(
    bytes: &[u8],
    filename_hint: Option<&str>,
) -> Result<OnnxModelInspection, String> {
    let mut cursor = std::io::Cursor::new(bytes);
    inspect_onnx_reader(&mut cursor, filename_hint)
}

pub fn inspect_onnx_file(path: &Path) -> Result<OnnxModelInspection, String> {
    let file = File::open(path).map_err(|e| format!("打不开 ONNX 文件 {}：{e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let hint = path.file_name().and_then(|s| s.to_str());
    inspect_onnx_reader(&mut reader, hint)
}

// ---------------------------------------------------------------------------
// 2. IEEE-754 Half (f16) 转换 + 纯 Rust FFT + Mel 频谱预处理
// ---------------------------------------------------------------------------

#[inline]
pub fn f32_to_f16(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;

    if exp == 0xFF {
        // Inf / NaN
        return sign | 0x7C00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let new_exp = exp - 127 + 15;
    if new_exp >= 31 {
        return sign | 0x7C00; // overflow -> Inf
    }
    if new_exp <= 0 {
        if new_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - new_exp + 13);
        return sign | (m as u16);
    }
    sign | ((new_exp as u16) << 10) | ((mant >> 13) as u16)
}

#[inline]
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x03FF);

    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign);
        }
        // subnormal
        let mut m = mant;
        let mut e = 127 - 14;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03FF;
        return f32::from_bits(sign | (e << 23) | (m << 13));
    }
    if exp == 31 {
        let nan_bit = if mant != 0 { 0x0040_0000 } else { 0 };
        return f32::from_bits(sign | 0x7F80_0000 | nan_bit | (mant << 13));
    }
    let new_exp = exp + (127 - 15);
    f32::from_bits(sign | (new_exp << 23) | (mant << 13))
}

/// 原地基-2 Cooley-Tukey FFT（要求 `re.len() == im.len()` 且为 2 的幂）。
fn fft_radix2(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);

    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len / 2;
        let angle_step = -std::f32::consts::TAU / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..half {
                let angle = angle_step * k as f32;
                let (sin_a, cos_a) = angle.sin_cos();
                let i1 = start + k;
                let i2 = i1 + half;
                let tr = re[i2] * cos_a - im[i2] * sin_a;
                let ti = re[i2] * sin_a + im[i2] * cos_a;
                re[i2] = re[i1] - tr;
                im[i2] = im[i1] - ti;
                re[i1] += tr;
                im[i1] += ti;
            }
        }
        len <<= 1;
    }
}

/// 16 kHz 下 128-bin Mel 频谱提取器（RMVPE / 频谱类 F0 模型使用：`n_fft=1024, hop=160, fmin=30, fmax=8000`）。
pub struct MelExtractor {
    n_fft: usize,
    hop_size: usize,
    n_mels: usize,
    hann: Vec<f32>,
    mel_filterbank: Vec<f32>, // [n_mels * n_bins]
    n_bins: usize,
}

impl MelExtractor {
    pub fn new_16k_rmvpe() -> Self {
        Self::new(16_000, 1024, 160, 128, 30.0, 8_000.0)
    }

    pub fn new(
        sample_rate: u32,
        n_fft: usize,
        hop_size: usize,
        n_mels: usize,
        fmin: f32,
        fmax: f32,
    ) -> Self {
        let n_bins = n_fft / 2 + 1;
        let hann: Vec<f32> = (0..n_fft)
            .map(|i| 0.5 * (1.0 - (std::f32::consts::TAU * i as f32 / n_fft as f32).cos()))
            .collect();

        // Slaney / HTK mel 刻度近似（与 librosa/RMVPE 默认一致）
        let hz_to_mel = |f: f32| 2595.0 * (1.0 + f / 700.0).log10();
        let mel_to_hz = |m: f32| 700.0 * (10.0_f32.powf(m / 2595.0) - 1.0);

        let mel_min = hz_to_mel(fmin);
        let mel_max = hz_to_mel(fmax.min(sample_rate as f32 * 0.5));
        let mel_pts: Vec<f32> = (0..=(n_mels + 1))
            .map(|i| mel_to_hz(mel_min + (mel_max - mel_min) * i as f32 / (n_mels + 1) as f32))
            .collect();
        let fft_freqs: Vec<f32> = (0..n_bins)
            .map(|k| k as f32 * sample_rate as f32 / n_fft as f32)
            .collect();

        let mut fb = vec![0.0_f32; n_mels * n_bins];
        for m in 0..n_mels {
            let f_left = mel_pts[m];
            let f_center = mel_pts[m + 1];
            let f_right = mel_pts[m + 2];
            let enorm = 2.0 / (f_right - f_left).max(1e-6);
            for k in 0..n_bins {
                let f = fft_freqs[k];
                let w = if f >= f_left && f <= f_center {
                    (f - f_left) / (f_center - f_left).max(1e-6)
                } else if f > f_center && f <= f_right {
                    (f_right - f) / (f_right - f_center).max(1e-6)
                } else {
                    0.0
                };
                fb[m * n_bins + k] = w * enorm;
            }
        }

        Self {
            n_fft,
            hop_size,
            n_mels,
            hann,
            mel_filterbank: fb,
            n_bins,
        }
    }

    /// 输出 `[n_mels, T_frames]` 行优先展平张量与帧数 `T_frames`。
    pub fn extract(&self, audio: &[f32]) -> (Vec<f32>, usize) {
        if audio.is_empty() {
            return (Vec::new(), 0);
        }
        let pad = self.n_fft / 2;
        let t_frames = audio.len() / self.hop_size + 1;
        let mut out = vec![0.0_f32; self.n_mels * t_frames];

        let mut re = vec![0.0_f32; self.n_fft];
        let mut im = vec![0.0_f32; self.n_fft];
        let mut mag = vec![0.0_f32; self.n_bins];

        for frame_idx in 0..t_frames {
            let center = frame_idx * self.hop_size;
            for i in 0..self.n_fft {
                let pos = center as isize + i as isize - pad as isize;
                let s = if pos < 0 {
                    audio[(-pos as usize).min(audio.len() - 1)]
                } else if (pos as usize) >= audio.len() {
                    let over = pos as usize - audio.len() + 1;
                    audio[audio.len().saturating_sub(1 + over)]
                } else {
                    audio[pos as usize]
                };
                re[i] = s * self.hann[i];
                im[i] = 0.0;
            }
            fft_radix2(&mut re, &mut im);
            for k in 0..self.n_bins {
                mag[k] = (re[k] * re[k] + im[k] * im[k]).sqrt();
            }
            for m in 0..self.n_mels {
                let row = &self.mel_filterbank[m * self.n_bins..(m + 1) * self.n_bins];
                let mut e = 0.0_f32;
                for k in 0..self.n_bins {
                    e += row[k] * mag[k];
                }
                out[m * t_frames + frame_idx] = e.max(1e-5).ln();
            }
        }
        (out, t_frames)
    }
}

/// 将连续 Hz 基频转换为 RVC v2 所需的 `pitch`（1..=255 粗粒度梅尔整数）与移调后的 `pitchf`。
pub fn shift_and_quantize_f0(f0_hz: &[f32], semitones: f32) -> (Vec<i64>, Vec<f32>) {
    let ratio = 2.0_f32.powf(semitones / 12.0);
    let f0_min = 50.0_f32;
    let f0_max = 1100.0_f32;
    let f0_mel_min = 1127.0 * (1.0 + f0_min / 700.0).ln();
    let f0_mel_max = 1127.0 * (1.0 + f0_max / 700.0).ln();

    let mut pitch = Vec::with_capacity(f0_hz.len());
    let mut pitchf = Vec::with_capacity(f0_hz.len());

    for &f0 in f0_hz {
        if !f0.is_finite() || f0 <= 0.0 {
            pitch.push(1);
            pitchf.push(0.0);
            continue;
        }
        let shifted = f0 * ratio;
        pitchf.push(shifted);
        let mut mel = 1127.0 * (1.0 + shifted / 700.0).ln();
        if mel > 0.0 {
            mel = (mel - f0_mel_min) * 254.0 / (f0_mel_max - f0_mel_min) + 1.0;
        }
        let q = if mel <= 1.0 {
            1
        } else {
            mel.round().clamp(1.0, 255.0) as i64
        };
        pitch.push(q);
    }

    (pitch, pitchf)
}

/// 将 RMVPE 360-bin 概率输出解码为 Hz。
pub fn decode_rmvpe_salience(
    salience: &[f32],
    t_frames: usize,
    bins: usize,
    threshold: f32,
) -> Vec<f32> {
    if t_frames == 0 || bins == 0 || salience.len() < t_frames * bins {
        return Vec::new();
    }
    let mut f0 = Vec::with_capacity(t_frames);
    for t in 0..t_frames {
        let row = &salience[t * bins..(t + 1) * bins];
        let mut max_idx = 0usize;
        let mut max_val = f32::NEG_INFINITY;
        for (i, &v) in row.iter().enumerate() {
            if v.is_finite() && v > max_val {
                max_val = v;
                max_idx = i;
            }
        }
        if !max_val.is_finite() || max_val < threshold {
            f0.push(0.0);
            continue;
        }
        let start = max_idx.saturating_sub(4);
        let end = (max_idx + 4).min(bins - 1);
        let mut num = 0.0_f64;
        let mut den = 0.0_f64;
        for (b, &val) in row.iter().enumerate().take(end + 1).skip(start) {
            let w = f64::from(val.max(0.0));
            let cents = 20.0 * b as f64 + 1_997.379_408_437_619;
            num += w * cents;
            den += w;
        }
        if den <= 1e-9 {
            f0.push(0.0);
        } else {
            let cents = num / den;
            f0.push((10.0 * 2.0_f64.powf(cents / 1200.0)) as f32);
        }
    }
    f0
}

// ---------------------------------------------------------------------------
// 3. 动态加载 ONNX Runtime C API（1.14..1.20 兼容 vtable）
// ---------------------------------------------------------------------------

type OrtStatusPtr = *mut c_void;
type OrtEnvPtr = *mut c_void;
type OrtSessionPtr = *mut c_void;
type OrtSessionOptionsPtr = *mut c_void;
type OrtRunOptionsPtr = *const c_void;
type OrtValuePtr = *mut c_void;
type OrtMemoryInfoPtr = *mut c_void;
type OrtAllocatorPtr = *mut c_void;
type OrtTypeInfoPtr = *mut c_void;
type OrtTensorTypeAndShapeInfoPtr = *mut c_void;

#[cfg(windows)]
type OrtChar = u16;
#[cfg(not(windows))]
type OrtChar = c_char;

#[repr(C)]
struct OrtApiBase {
    get_api: unsafe extern "system" fn(version: u32) -> *const usize,
    _get_version_string: unsafe extern "system" fn() -> *const c_char,
}

type FnOrtGetApiBase = unsafe extern "system" fn() -> *const OrtApiBase;
type FnAppendDml =
    unsafe extern "system" fn(opts: OrtSessionOptionsPtr, device_id: c_int) -> OrtStatusPtr;

// OrtApi vtable 固定槽位（ONNX Runtime 1.14..1.20 只追加、不重排）
const SLOT_GET_ERROR_MESSAGE: usize = 2;
const SLOT_CREATE_ENV: usize = 3;
const SLOT_CREATE_SESSION: usize = 7;
const SLOT_RUN: usize = 9;
const SLOT_CREATE_SESSION_OPTIONS: usize = 10;
const SLOT_SET_EXECUTION_MODE: usize = 13;
const SLOT_DISABLE_MEM_PATTERN: usize = 17;
const SLOT_SET_GRAPH_OPT_LEVEL: usize = 23;
const SLOT_SET_INTRA_OP_THREADS: usize = 24;
const SLOT_SET_INTER_OP_THREADS: usize = 25;
const SLOT_SESSION_GET_INPUT_COUNT: usize = 30;
const SLOT_SESSION_GET_OUTPUT_COUNT: usize = 31;
const SLOT_SESSION_GET_INPUT_TYPE_INFO: usize = 33;
const SLOT_SESSION_GET_OUTPUT_TYPE_INFO: usize = 34;
const SLOT_SESSION_GET_INPUT_NAME: usize = 36;
const SLOT_SESSION_GET_OUTPUT_NAME: usize = 37;
const SLOT_CREATE_TENSOR_WITH_DATA: usize = 49;
const SLOT_GET_TENSOR_MUTABLE_DATA: usize = 51;
const SLOT_CAST_TYPE_INFO_TO_TENSOR_INFO: usize = 55;
const SLOT_GET_TENSOR_ELEMENT_TYPE: usize = 60;
const SLOT_GET_DIMENSIONS_COUNT: usize = 61;
const SLOT_GET_DIMENSIONS: usize = 62;
const SLOT_GET_TENSOR_SHAPE_ELEMENT_COUNT: usize = 64;
const SLOT_GET_TENSOR_TYPE_AND_SHAPE: usize = 65;
const SLOT_CREATE_CPU_MEMORY_INFO: usize = 69;
const SLOT_ALLOCATOR_FREE: usize = 76;
const SLOT_GET_ALLOCATOR_DEFAULT: usize = 78;
const SLOT_RELEASE_ENV: usize = 92;
const SLOT_RELEASE_STATUS: usize = 93;
const SLOT_RELEASE_MEMORY_INFO: usize = 94;
const SLOT_RELEASE_SESSION: usize = 95;
const SLOT_RELEASE_VALUE: usize = 96;
const SLOT_RELEASE_TYPE_INFO: usize = 98;
const SLOT_RELEASE_TENSOR_TYPE_AND_SHAPE_INFO: usize = 99;
const SLOT_RELEASE_SESSION_OPTIONS: usize = 100;

struct OrtVtable {
    _dml_lib: Option<libloading::Library>,
    _ort_lib: libloading::Library,
    table: *const usize,
    append_dml: Option<FnAppendDml>,
}

// 安全性：ONNX Runtime C API vtable 为只读函数指针表，内部跨线程共享安全。
unsafe impl Send for OrtVtable {}
unsafe impl Sync for OrtVtable {}

impl OrtVtable {
    unsafe fn slot<T: Copy>(&self, idx: usize) -> T {
        let ptr = *self.table.add(idx);
        std::mem::transmute_copy(&ptr)
    }

    unsafe fn status_to_result(&self, status: OrtStatusPtr) -> Result<(), String> {
        if status.is_null() {
            return Ok(());
        }
        let get_msg: unsafe extern "system" fn(OrtStatusPtr) -> *const c_char =
            self.slot(SLOT_GET_ERROR_MESSAGE);
        let release_status: unsafe extern "system" fn(OrtStatusPtr) =
            self.slot(SLOT_RELEASE_STATUS);
        let msg_ptr = get_msg(status);
        let msg = if msg_ptr.is_null() {
            "ONNX Runtime 返回未知错误".to_string()
        } else {
            CStr::from_ptr(msg_ptr).to_string_lossy().into_owned()
        };
        release_status(status);
        Err(msg)
    }

    fn load(runtime_dir: &Path) -> Result<Self, String> {
        let ort_path = runtime_dir.join(super::assets::ONNXRUNTIME_DLL);
        if !ort_path.is_file() {
            return Err(format!(
                "找不到 ONNX Runtime 运行时：{}",
                ort_path.display()
            ));
        }

        // 先尝试同目录预加载 DirectML.dll，确保 onnxruntime.dll 加载 DML EP 时命中插件目录
        let dml_path = runtime_dir.join(super::assets::DIRECTML_DLL);
        let dml_lib = if dml_path.is_file() {
            unsafe { libloading::Library::new(&dml_path).ok() }
        } else {
            None
        };

        let ort_lib = {
            #[cfg(windows)]
            unsafe {
                // LOAD_WITH_ALTERED_SEARCH_PATH (0x00000008) 优先在 onnxruntime.dll 所在目录查找依赖 DLL
                libloading::os::windows::Library::load_with_flags(&ort_path, 0x0000_0008)
                    .map(libloading::Library::from)
                    .or_else(|_| libloading::Library::new(&ort_path))
                    .map_err(|e| format!("加载 {} 失败：{e}", ort_path.display()))?
            }
            #[cfg(not(windows))]
            unsafe {
                libloading::Library::new(&ort_path)
                    .map_err(|e| format!("加载 {} 失败：{e}", ort_path.display()))?
            }
        };

        let get_api_base: FnOrtGetApiBase = unsafe {
            *ort_lib
                .get::<FnOrtGetApiBase>(b"OrtGetApiBase\0")
                .map_err(|e| format!("onnxruntime.dll 缺少 OrtGetApiBase 导出：{e}"))?
        };
        let base = unsafe { get_api_base() };
        if base.is_null() {
            return Err("OrtGetApiBase 返回空指针".into());
        }

        let mut table: *const usize = std::ptr::null();
        for ver in [14_u32, 17, 12] {
            let ptr = unsafe { ((*base).get_api)(ver) };
            if !ptr.is_null() {
                table = ptr;
                break;
            }
        }
        if table.is_null() {
            return Err("onnxruntime.dll 不支持兼容的 OrtApi 版本（12/14/17）".into());
        }

        let append_dml = unsafe {
            ort_lib
                .get::<FnAppendDml>(b"OrtSessionOptionsAppendExecutionProvider_DML\0")
                .ok()
                .map(|sym| *sym)
        };

        Ok(Self {
            _dml_lib: dml_lib,
            _ort_lib: ort_lib,
            table,
            append_dml,
        })
    }
}

struct OrtEnvGuard {
    api: std::sync::Arc<OrtVtable>,
    env: OrtEnvPtr,
    mem_info: OrtMemoryInfoPtr,
    allocator: OrtAllocatorPtr,
}

unsafe impl Send for OrtEnvGuard {}
unsafe impl Sync for OrtEnvGuard {}

impl OrtEnvGuard {
    fn new(api: std::sync::Arc<OrtVtable>) -> Result<Self, String> {
        unsafe {
            let create_env: unsafe extern "system" fn(
                c_int,
                *const c_char,
                *mut OrtEnvPtr,
            ) -> OrtStatusPtr = api.slot(SLOT_CREATE_ENV);
            let log_id = CString::new("kotone-rvc").unwrap();
            let mut env: OrtEnvPtr = std::ptr::null_mut();
            // 3 = ORT_LOGGING_LEVEL_ERROR
            api.status_to_result(create_env(3, log_id.as_ptr(), &mut env))?;

            let create_cpu_mem: unsafe extern "system" fn(
                c_int,
                c_int,
                *mut OrtMemoryInfoPtr,
            ) -> OrtStatusPtr = api.slot(SLOT_CREATE_CPU_MEMORY_INFO);
            let mut mem_info: OrtMemoryInfoPtr = std::ptr::null_mut();
            // OrtArenaAllocator=1, OrtMemTypeDefault=0
            if let Err(e) = api.status_to_result(create_cpu_mem(1, 0, &mut mem_info)) {
                let release_env: unsafe extern "system" fn(OrtEnvPtr) = api.slot(SLOT_RELEASE_ENV);
                release_env(env);
                return Err(e);
            }

            let get_alloc: unsafe extern "system" fn(*mut OrtAllocatorPtr) -> OrtStatusPtr =
                api.slot(SLOT_GET_ALLOCATOR_DEFAULT);
            let mut allocator: OrtAllocatorPtr = std::ptr::null_mut();
            if let Err(e) = api.status_to_result(get_alloc(&mut allocator)) {
                let release_mem: unsafe extern "system" fn(OrtMemoryInfoPtr) =
                    api.slot(SLOT_RELEASE_MEMORY_INFO);
                let release_env: unsafe extern "system" fn(OrtEnvPtr) = api.slot(SLOT_RELEASE_ENV);
                release_mem(mem_info);
                release_env(env);
                return Err(e);
            }

            Ok(Self {
                api,
                env,
                mem_info,
                allocator,
            })
        }
    }
}

impl Drop for OrtEnvGuard {
    fn drop(&mut self) {
        unsafe {
            let release_mem: unsafe extern "system" fn(OrtMemoryInfoPtr) =
                self.api.slot(SLOT_RELEASE_MEMORY_INFO);
            let release_env: unsafe extern "system" fn(OrtEnvPtr) = self.api.slot(SLOT_RELEASE_ENV);
            if !self.mem_info.is_null() {
                release_mem(self.mem_info);
            }
            if !self.env.is_null() {
                release_env(self.env);
            }
        }
    }
}

#[derive(Debug, Clone)]
struct OrtSessionIo {
    name: String,
    c_name: CString,
    elem_type: i32,
    dims: Vec<i64>,
}

enum TensorBuffer {
    F32(Vec<f32>),
    F16(Vec<u16>),
    I64(Vec<i64>),
}

impl TensorBuffer {
    fn as_mut_ptr_len_type(&mut self) -> (*mut c_void, usize, i32) {
        match self {
            Self::F32(v) => (v.as_mut_ptr().cast(), v.len() * 4, 1),
            Self::F16(v) => (v.as_mut_ptr().cast(), v.len() * 2, 10),
            Self::I64(v) => (v.as_mut_ptr().cast(), v.len() * 8, 7),
        }
    }
}

struct OrtSessionHandle {
    env: std::sync::Arc<OrtEnvGuard>,
    session: OrtSessionPtr,
    inputs: Vec<OrtSessionIo>,
    outputs: Vec<OrtSessionIo>,
    active_device: String,
}

unsafe impl Send for OrtSessionHandle {}

impl Drop for OrtSessionHandle {
    fn drop(&mut self) {
        if !self.session.is_null() {
            unsafe {
                let release_sess: unsafe extern "system" fn(OrtSessionPtr) =
                    self.env.api.slot(SLOT_RELEASE_SESSION);
                release_sess(self.session);
            }
        }
    }
}

#[cfg(windows)]
fn path_to_ort_chars(path: &Path) -> Vec<OrtChar> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(not(windows))]
fn path_to_ort_chars(path: &Path) -> Vec<OrtChar> {
    let s = path.to_string_lossy();
    CString::new(s.as_ref())
        .unwrap_or_else(|_| CString::new("").unwrap())
        .into_bytes_with_nul()
        .into_iter()
        .map(|b| b as c_char)
        .collect()
}

type OrtOutputs = Vec<(Vec<i64>, Vec<f32>)>;

impl OrtSessionHandle {
    fn create(
        env: std::sync::Arc<OrtEnvGuard>,
        model_path: &Path,
        device: InferenceDevice,
    ) -> Result<Self, String> {
        if !model_path.is_file() {
            return Err(format!("找不到模型文件：{}", model_path.display()));
        }

        if device == InferenceDevice::Auto {
            if let Ok(sess) = Self::create_with_ep(env.clone(), model_path, true) {
                return Ok(sess);
            }
        }
        Self::create_with_ep(env, model_path, false)
    }

    fn create_with_ep(
        env: std::sync::Arc<OrtEnvGuard>,
        model_path: &Path,
        use_dml: bool,
    ) -> Result<Self, String> {
        let api = &env.api;
        unsafe {
            let create_opts: unsafe extern "system" fn(*mut OrtSessionOptionsPtr) -> OrtStatusPtr =
                api.slot(SLOT_CREATE_SESSION_OPTIONS);
            let release_opts: unsafe extern "system" fn(OrtSessionOptionsPtr) =
                api.slot(SLOT_RELEASE_SESSION_OPTIONS);
            let set_opt_level: unsafe extern "system" fn(
                OrtSessionOptionsPtr,
                c_int,
            ) -> OrtStatusPtr = api.slot(SLOT_SET_GRAPH_OPT_LEVEL);
            let set_exec_mode: unsafe extern "system" fn(
                OrtSessionOptionsPtr,
                c_int,
            ) -> OrtStatusPtr = api.slot(SLOT_SET_EXECUTION_MODE);
            let disable_mem_pat: unsafe extern "system" fn(OrtSessionOptionsPtr) -> OrtStatusPtr =
                api.slot(SLOT_DISABLE_MEM_PATTERN);
            let set_intra: unsafe extern "system" fn(OrtSessionOptionsPtr, c_int) -> OrtStatusPtr =
                api.slot(SLOT_SET_INTRA_OP_THREADS);
            let set_inter: unsafe extern "system" fn(OrtSessionOptionsPtr, c_int) -> OrtStatusPtr =
                api.slot(SLOT_SET_INTER_OP_THREADS);

            let mut opts: OrtSessionOptionsPtr = std::ptr::null_mut();
            api.status_to_result(create_opts(&mut opts))?;

            let init_res = (|| -> Result<String, String> {
                api.status_to_result(set_opt_level(opts, 99))?;
                if use_dml {
                    let append_dml = api
                        .append_dml
                        .ok_or_else(|| "onnxruntime.dll 未导出 DirectML EP".to_string())?;
                    // DirectML 要求顺序执行且关闭内存模式复用
                    api.status_to_result(set_exec_mode(opts, 0))?;
                    api.status_to_result(disable_mem_pat(opts))?;
                    api.status_to_result(append_dml(opts, 0))?;
                    Ok("DirectML".to_string())
                } else {
                    let _ = set_intra(opts, 4);
                    let _ = set_inter(opts, 1);
                    Ok("CPU".to_string())
                }
            })();

            let active_device = match init_res {
                Ok(dev) => dev,
                Err(e) => {
                    release_opts(opts);
                    return Err(e);
                }
            };

            let create_sess: unsafe extern "system" fn(
                OrtEnvPtr,
                *const OrtChar,
                OrtSessionOptionsPtr,
                *mut OrtSessionPtr,
            ) -> OrtStatusPtr = api.slot(SLOT_CREATE_SESSION);
            let wide = path_to_ort_chars(model_path);
            let mut session: OrtSessionPtr = std::ptr::null_mut();
            let sess_res =
                api.status_to_result(create_sess(env.env, wide.as_ptr(), opts, &mut session));
            release_opts(opts);
            sess_res?;

            let mut handle = Self {
                env,
                session,
                inputs: Vec::new(),
                outputs: Vec::new(),
                active_device,
            };
            handle.inputs = handle.inspect_ios(true)?;
            handle.outputs = handle.inspect_ios(false)?;
            Ok(handle)
        }
    }

    fn inspect_ios(&self, is_input: bool) -> Result<Vec<OrtSessionIo>, String> {
        let api = &self.env.api;
        unsafe {
            let get_count: unsafe extern "system" fn(OrtSessionPtr, *mut usize) -> OrtStatusPtr =
                api.slot(if is_input {
                    SLOT_SESSION_GET_INPUT_COUNT
                } else {
                    SLOT_SESSION_GET_OUTPUT_COUNT
                });
            let get_name: unsafe extern "system" fn(
                OrtSessionPtr,
                usize,
                OrtAllocatorPtr,
                *mut *mut c_char,
            ) -> OrtStatusPtr = api.slot(if is_input {
                SLOT_SESSION_GET_INPUT_NAME
            } else {
                SLOT_SESSION_GET_OUTPUT_NAME
            });
            let get_type_info: unsafe extern "system" fn(
                OrtSessionPtr,
                usize,
                *mut OrtTypeInfoPtr,
            ) -> OrtStatusPtr = api.slot(if is_input {
                SLOT_SESSION_GET_INPUT_TYPE_INFO
            } else {
                SLOT_SESSION_GET_OUTPUT_TYPE_INFO
            });
            let alloc_free: unsafe extern "system" fn(
                OrtAllocatorPtr,
                *mut c_void,
            ) -> OrtStatusPtr = api.slot(SLOT_ALLOCATOR_FREE);
            let cast_tensor: unsafe extern "system" fn(
                OrtTypeInfoPtr,
                *mut OrtTensorTypeAndShapeInfoPtr,
            ) -> OrtStatusPtr = api.slot(SLOT_CAST_TYPE_INFO_TO_TENSOR_INFO);
            let get_elem_type: unsafe extern "system" fn(
                OrtTensorTypeAndShapeInfoPtr,
                *mut c_int,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_TENSOR_ELEMENT_TYPE);
            let get_dims_count: unsafe extern "system" fn(
                OrtTensorTypeAndShapeInfoPtr,
                *mut usize,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_DIMENSIONS_COUNT);
            let get_dims: unsafe extern "system" fn(
                OrtTensorTypeAndShapeInfoPtr,
                *mut i64,
                usize,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_DIMENSIONS);
            let release_type: unsafe extern "system" fn(OrtTypeInfoPtr) =
                api.slot(SLOT_RELEASE_TYPE_INFO);

            let mut count = 0usize;
            api.status_to_result(get_count(self.session, &mut count))?;
            let mut list = Vec::with_capacity(count);

            for idx in 0..count {
                let mut name_ptr: *mut c_char = std::ptr::null_mut();
                api.status_to_result(get_name(
                    self.session,
                    idx,
                    self.env.allocator,
                    &mut name_ptr,
                ))?;
                let name = if name_ptr.is_null() {
                    format!("io_{idx}")
                } else {
                    let s = CStr::from_ptr(name_ptr).to_string_lossy().into_owned();
                    let _ = alloc_free(self.env.allocator, name_ptr.cast());
                    s
                };
                let c_name = CString::new(name.as_str()).unwrap_or_default();

                let mut type_info: OrtTypeInfoPtr = std::ptr::null_mut();
                api.status_to_result(get_type_info(self.session, idx, &mut type_info))?;
                let mut tensor_info: OrtTensorTypeAndShapeInfoPtr = std::ptr::null_mut();
                let mut elem_type = 1_i32;
                let mut dims = Vec::new();

                if !type_info.is_null() {
                    if api
                        .status_to_result(cast_tensor(type_info, &mut tensor_info))
                        .is_ok()
                        && !tensor_info.is_null()
                    {
                        let _ = api.status_to_result(get_elem_type(tensor_info, &mut elem_type));
                        let mut ndims = 0usize;
                        if api
                            .status_to_result(get_dims_count(tensor_info, &mut ndims))
                            .is_ok()
                        {
                            dims.resize(ndims, -1);
                            if ndims > 0 {
                                let _ = api.status_to_result(get_dims(
                                    tensor_info,
                                    dims.as_mut_ptr(),
                                    ndims,
                                ));
                            }
                        }
                    }
                    release_type(type_info);
                }

                list.push(OrtSessionIo {
                    name,
                    c_name,
                    elem_type,
                    dims,
                });
            }
            Ok(list)
        }
    }

    fn run(
        &self,
        feeds: &mut [(&CString, &[i64], TensorBuffer)],
        output_names: &[&CString],
    ) -> Result<OrtOutputs, String> {
        let api = &self.env.api;
        unsafe {
            let create_tensor: unsafe extern "system" fn(
                OrtMemoryInfoPtr,
                *mut c_void,
                usize,
                *const i64,
                usize,
                c_int,
                *mut OrtValuePtr,
            ) -> OrtStatusPtr = api.slot(SLOT_CREATE_TENSOR_WITH_DATA);
            let release_val: unsafe extern "system" fn(OrtValuePtr) = api.slot(SLOT_RELEASE_VALUE);
            let run_fn: unsafe extern "system" fn(
                OrtSessionPtr,
                OrtRunOptionsPtr,
                *const *const c_char,
                *const OrtValuePtr,
                usize,
                *const *const c_char,
                usize,
                *mut OrtValuePtr,
            ) -> OrtStatusPtr = api.slot(SLOT_RUN);
            let get_data: unsafe extern "system" fn(OrtValuePtr, *mut *mut c_void) -> OrtStatusPtr =
                api.slot(SLOT_GET_TENSOR_MUTABLE_DATA);
            let get_type_shape: unsafe extern "system" fn(
                OrtValuePtr,
                *mut OrtTensorTypeAndShapeInfoPtr,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_TENSOR_TYPE_AND_SHAPE);
            let get_elem_type: unsafe extern "system" fn(
                OrtTensorTypeAndShapeInfoPtr,
                *mut c_int,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_TENSOR_ELEMENT_TYPE);
            let get_dims_count: unsafe extern "system" fn(
                OrtTensorTypeAndShapeInfoPtr,
                *mut usize,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_DIMENSIONS_COUNT);
            let get_dims: unsafe extern "system" fn(
                OrtTensorTypeAndShapeInfoPtr,
                *mut i64,
                usize,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_DIMENSIONS);
            let get_elem_count: unsafe extern "system" fn(
                OrtTensorTypeAndShapeInfoPtr,
                *mut usize,
            ) -> OrtStatusPtr = api.slot(SLOT_GET_TENSOR_SHAPE_ELEMENT_COUNT);
            let release_tsi: unsafe extern "system" fn(OrtTensorTypeAndShapeInfoPtr) =
                api.slot(SLOT_RELEASE_TENSOR_TYPE_AND_SHAPE_INFO);

            let mut in_names = Vec::with_capacity(feeds.len());
            let mut in_vals: Vec<OrtValuePtr> = Vec::with_capacity(feeds.len());

            for (name, shape, buf) in feeds.iter_mut() {
                let (ptr, byte_len, elem_ty) = buf.as_mut_ptr_len_type();
                let mut val: OrtValuePtr = std::ptr::null_mut();
                if let Err(e) = api.status_to_result(create_tensor(
                    self.env.mem_info,
                    ptr,
                    byte_len,
                    shape.as_ptr(),
                    shape.len(),
                    elem_ty,
                    &mut val,
                )) {
                    for v in in_vals {
                        release_val(v);
                    }
                    return Err(e);
                }
                in_names.push(name.as_ptr());
                in_vals.push(val);
            }

            let out_c_names: Vec<*const c_char> = output_names.iter().map(|c| c.as_ptr()).collect();
            let mut out_vals: Vec<OrtValuePtr> = vec![std::ptr::null_mut(); output_names.len()];

            let run_res = api.status_to_result(run_fn(
                self.session,
                std::ptr::null(),
                in_names.as_ptr(),
                in_vals.as_ptr(),
                in_vals.len(),
                out_c_names.as_ptr(),
                out_c_names.len(),
                out_vals.as_mut_ptr(),
            ));

            for v in in_vals {
                release_val(v);
            }

            if let Err(e) = run_res {
                for v in out_vals {
                    if !v.is_null() {
                        release_val(v);
                    }
                }
                return Err(e);
            }

            let mut parsed = Vec::with_capacity(out_vals.len());
            for val in out_vals {
                if val.is_null() {
                    continue;
                }
                let mut tsi: OrtTensorTypeAndShapeInfoPtr = std::ptr::null_mut();
                let res = (|| -> Result<(Vec<i64>, Vec<f32>), String> {
                    api.status_to_result(get_type_shape(val, &mut tsi))?;
                    let mut elem_ty = 1_i32;
                    api.status_to_result(get_elem_type(tsi, &mut elem_ty))?;
                    let mut ndims = 0usize;
                    api.status_to_result(get_dims_count(tsi, &mut ndims))?;
                    let mut dims = vec![0_i64; ndims];
                    if ndims > 0 {
                        api.status_to_result(get_dims(tsi, dims.as_mut_ptr(), ndims))?;
                    }
                    let mut count = 0usize;
                    api.status_to_result(get_elem_count(tsi, &mut count))?;
                    let mut data_ptr: *mut c_void = std::ptr::null_mut();
                    api.status_to_result(get_data(val, &mut data_ptr))?;

                    let floats = if count == 0 || data_ptr.is_null() {
                        Vec::new()
                    } else if elem_ty == 1 {
                        std::slice::from_raw_parts(data_ptr as *const f32, count).to_vec()
                    } else if elem_ty == 10 {
                        let raw = std::slice::from_raw_parts(data_ptr as *const u16, count);
                        raw.iter().copied().map(f16_to_f32).collect()
                    } else if elem_ty == 7 {
                        let raw = std::slice::from_raw_parts(data_ptr as *const i64, count);
                        raw.iter().map(|&x| x as f32).collect()
                    } else if elem_ty == 6 {
                        let raw = std::slice::from_raw_parts(data_ptr as *const i32, count);
                        raw.iter().map(|&x| x as f32).collect()
                    } else {
                        return Err(format!("不支持的输出张量类型：{elem_ty}"));
                    };
                    Ok((dims, floats))
                })();

                if !tsi.is_null() {
                    release_tsi(tsi);
                }
                release_val(val);
                parsed.push(res?);
            }
            Ok(parsed)
        }
    }
}

// ---------------------------------------------------------------------------
// 4. RVC v2 完整推理管线封装（ContentVec + F0 + RVC Synthesizer）
// ---------------------------------------------------------------------------

struct FastRng(u64);

impl FastRng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u32(&mut self) -> u32 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)) >> 32) as u32
    }

    fn next_uniform_open0(&mut self) -> f32 {
        let u = (self.next_u32() as f64 + 1.0) / ((u64::from(u32::MAX) + 2) as f64);
        u as f32
    }

    fn fill_normal(&mut self, len: usize, scale: f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let u1 = self.next_uniform_open0().max(1e-7);
            let u2 = self.next_uniform_open0();
            let mag = (-2.0 * u1.ln()).sqrt() * scale;
            let angle = std::f32::consts::TAU * u2;
            out.push(mag * angle.cos());
            if out.len() < len {
                out.push(mag * angle.sin());
            }
        }
        out
    }
}

fn make_float_buffer(data: Vec<f32>, elem_type: i32) -> TensorBuffer {
    if elem_type == 10 {
        TensorBuffer::F16(data.into_iter().map(f32_to_f16).collect())
    } else {
        TensorBuffer::F32(data)
    }
}

/// RVC v2 实时推理引擎（在独立工作进程内运行）。
pub struct OrtRvcEngine {
    contentvec: OrtSessionHandle,
    f0_session: OrtSessionHandle,
    f0_engine: F0Engine,
    voice: OrtSessionHandle,
    model_sample_rate: u32,
    active_device: String,
    mel: MelExtractor,
    rng: FastRng,
}

impl OrtRvcEngine {
    pub fn load(
        runtime_dir: &Path,
        contentvec_path: &Path,
        f0_path: &Path,
        f0_engine: F0Engine,
        voice_path: &Path,
        sample_rate_hint: u32,
        device: InferenceDevice,
    ) -> Result<Self, String> {
        let api = std::sync::Arc::new(OrtVtable::load(runtime_dir)?);
        let env = std::sync::Arc::new(OrtEnvGuard::new(api)?);

        let inspected = inspect_onnx_file(voice_path)?;
        if !inspected.is_rvc_v2 {
            return Err(format!(
                "音色模型 {} 不符合 RVC v2 ONNX 接口签名（缺少 phone / phone_lengths / ds / rnd）",
                voice_path.display()
            ));
        }

        let model_sample_rate = inspected
            .inferred_sample_rate
            .unwrap_or(match sample_rate_hint {
                32_000 | 40_000 | 48_000 => sample_rate_hint,
                _ => 40_000,
            });

        let contentvec = OrtSessionHandle::create(env.clone(), contentvec_path, device)?;
        let f0_session = OrtSessionHandle::create(env.clone(), f0_path, device)?;
        let voice = OrtSessionHandle::create(env, voice_path, device)?;

        let active_device = if voice.active_device == "DirectML" {
            "DirectML".to_string()
        } else {
            "CPU".to_string()
        };

        Ok(Self {
            contentvec,
            f0_session,
            f0_engine,
            voice,
            model_sample_rate,
            active_device,
            mel: MelExtractor::new_16k_rmvpe(),
            rng: FastRng::new(0x5256_4332_4B4F_544F),
        })
    }

    pub fn active_device(&self) -> &str {
        &self.active_device
    }

    pub fn model_sample_rate(&self) -> u32 {
        self.model_sample_rate
    }

    pub fn set_f0_engine(&mut self, engine: F0Engine) {
        self.f0_engine = engine;
    }

    /// 对固定长度 `audio_16k` 执行 ContentVec -> F0 -> RVC v2 合成推理。
    pub fn infer_chunk(
        &mut self,
        audio_16k: &[f32],
        pitch_semitones: f32,
        _rms_mix_rate: f32,
    ) -> Result<Vec<f32>, String> {
        if audio_16k.is_empty() {
            return Ok(Vec::new());
        }

        // 1) ContentVec 特征提取：[1, T_cv, 768]
        let cv_in = self
            .contentvec
            .inputs
            .first()
            .ok_or("ContentVec 模型缺少输入张量")?
            .clone();
        let cv_out = self
            .contentvec
            .outputs
            .first()
            .ok_or("ContentVec 模型缺少输出张量")?
            .clone();
        let cv_shape: Vec<i64> = match cv_in.dims.len() {
            3 => vec![1, 1, audio_16k.len() as i64],
            _ => vec![1, audio_16k.len() as i64],
        };
        let cv_buf = make_float_buffer(audio_16k.to_vec(), cv_in.elem_type);
        let mut cv_feeds = vec![(&cv_in.c_name, cv_shape.as_slice(), cv_buf)];
        let cv_res = self.contentvec.run(&mut cv_feeds, &[&cv_out.c_name])?;
        let (cv_dims, cv_data) = cv_res.into_iter().next().ok_or("ContentVec 未返回输出")?;
        if cv_dims.len() < 3 || cv_dims[2] != 768 {
            return Err(format!("ContentVec 输出维度异常：{cv_dims:?}"));
        }
        let t_cv = cv_dims[1].max(0) as usize;
        if t_cv == 0 {
            return Ok(vec![0.0; audio_16k.len()]);
        }

        // 2) F0 提取
        let f0_raw = self.run_f0(audio_16k)?;

        // RVC 标准帧率 100Hz（16kHz / 160）；ContentVec 50Hz（16kHz / 320）需 2x repeat_interleave
        let target_100hz = (audio_16k.len() / 160).max(1);
        let (phone_data, t_phone) = if t_cv * 2 <= target_100hz + 4 {
            let mut doubled = Vec::with_capacity(t_cv * 2 * 768);
            for frame in cv_data.as_chunks::<768>().0 {
                doubled.extend_from_slice(frame);
                doubled.extend_from_slice(frame);
            }
            (doubled, t_cv * 2)
        } else {
            (cv_data, t_cv)
        };

        let t_frames = t_phone.min(f0_raw.len().max(1)).max(1);
        let mut f0_aligned = f0_raw;
        f0_aligned.resize(t_frames, *f0_aligned.last().unwrap_or(&0.0));
        let phone_trimmed = &phone_data[..(t_frames * 768).min(phone_data.len())];

        let (pitch, pitchf) = shift_and_quantize_f0(&f0_aligned, pitch_semitones);

        // 3) RVC v2 声学合成推理
        let find_in = |name: &str| self.voice.inputs.iter().find(|i| i.name == name).cloned();
        let phone_io = find_in("phone").ok_or("RVC 模型缺少输入 phone")?;
        let len_io = find_in("phone_lengths").ok_or("RVC 模型缺少输入 phone_lengths")?;
        let ds_io = find_in("ds").ok_or("RVC 模型缺少输入 ds")?;
        let rnd_io = find_in("rnd").ok_or("RVC 模型缺少输入 rnd")?;
        let pitch_io = find_in("pitch");
        let pitchf_io = find_in("pitchf");
        let out_io = self
            .voice
            .outputs
            .first()
            .ok_or("RVC 模型缺少输出张量")?
            .clone();

        let phone_shape = [1_i64, t_frames as i64, 768];
        let len_shape = [1_i64];
        let pitch_shape = [1_i64, t_frames as i64];
        let ds_shape = [1_i64];
        let rnd_shape = [1_i64, 192, t_frames as i64];

        let rnd_vec = self.rng.fill_normal(192 * t_frames, 0.66666);

        let mut feeds: Vec<(&CString, &[i64], TensorBuffer)> = vec![
            (
                &phone_io.c_name,
                &phone_shape,
                make_float_buffer(phone_trimmed.to_vec(), phone_io.elem_type),
            ),
            (
                &len_io.c_name,
                &len_shape,
                TensorBuffer::I64(vec![t_frames as i64]),
            ),
            (&ds_io.c_name, &ds_shape, TensorBuffer::I64(vec![0])),
            (
                &rnd_io.c_name,
                &rnd_shape,
                make_float_buffer(rnd_vec, rnd_io.elem_type),
            ),
        ];

        if let Some(ref p_io) = pitch_io {
            feeds.push((&p_io.c_name, &pitch_shape, TensorBuffer::I64(pitch)));
        }
        if let Some(ref pf_io) = pitchf_io {
            feeds.push((
                &pf_io.c_name,
                &pitch_shape,
                make_float_buffer(pitchf, pf_io.elem_type),
            ));
        }

        let voice_res = self.voice.run(&mut feeds, &[&out_io.c_name])?;
        let (_dims, mut pcm) = voice_res
            .into_iter()
            .next()
            .ok_or("RVC 模型未返回音频输出")?;
        for s in &mut pcm {
            if !s.is_finite() {
                *s = 0.0;
            } else {
                *s = s.clamp(-1.0, 1.0);
            }
        }
        Ok(pcm)
    }

    fn run_f0(&self, audio_16k: &[f32]) -> Result<Vec<f32>, String> {
        let f0_in = self
            .f0_session
            .inputs
            .first()
            .ok_or("F0 模型缺少输入张量")?
            .clone();
        let f0_out = self
            .f0_session
            .outputs
            .first()
            .ok_or("F0 模型缺少输出张量")?
            .clone();

        // 判断输入是否为梅尔频谱（如 RMVPE [1, 128, T] 或 [1, T, 128]）或原始波形（[1, N, 1] / [1, N]）
        let is_mel_128 = f0_in.dims.len() == 3 && f0_in.dims.contains(&128);
        let (shape, buf, t_hint) =
            if is_mel_128 || self.f0_engine == F0Engine::Rmvpe && f0_in.dims.get(1) == Some(&128) {
                let (mel_data, t_frames) = self.mel.extract(audio_16k);
                // 若模型期望 [1, T, 128] 则转置，否则保持 [1, 128, T]
                if f0_in.dims.get(2) == Some(&128) {
                    let mut transposed = vec![0.0_f32; t_frames * 128];
                    for m in 0..128 {
                        for t in 0..t_frames {
                            transposed[t * 128 + m] = mel_data[m * t_frames + t];
                        }
                    }
                    (
                        vec![1_i64, t_frames as i64, 128],
                        make_float_buffer(transposed, f0_in.elem_type),
                        t_frames,
                    )
                } else {
                    (
                        vec![1_i64, 128, t_frames as i64],
                        make_float_buffer(mel_data, f0_in.elem_type),
                        t_frames,
                    )
                }
            } else if f0_in.dims.len() == 3 {
                // gzivdo/fcpe-onnx 契约: [1, n_samples, 1]
                (
                    vec![1_i64, audio_16k.len() as i64, 1],
                    make_float_buffer(audio_16k.to_vec(), f0_in.elem_type),
                    audio_16k.len() / 160 + 1,
                )
            } else {
                // [1, n_samples]
                (
                    vec![1_i64, audio_16k.len() as i64],
                    make_float_buffer(audio_16k.to_vec(), f0_in.elem_type),
                    audio_16k.len() / 160 + 1,
                )
            };

        let mut feeds = vec![(&f0_in.c_name, shape.as_slice(), buf)];
        let res = self.f0_session.run(&mut feeds, &[&f0_out.c_name])?;
        let (out_dims, out_data) = res.into_iter().next().ok_or("F0 模型未返回输出")?;

        if out_dims.len() == 3 && out_dims[2] == 360 {
            let t_frames = out_dims[1].max(0) as usize;
            Ok(decode_rmvpe_salience(&out_data, t_frames, 360, 0.03))
        } else if out_data.is_empty() {
            Ok(vec![0.0; t_hint.max(1)])
        } else {
            Ok(out_data
                .into_iter()
                .map(|v| if v.is_finite() && v > 0.0 { v } else { 0.0 })
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                break;
            } else {
                out.push(byte | 0x80);
            }
        }
    }

    fn encode_len_field(field: u32, data: &[u8], out: &mut Vec<u8>) {
        encode_varint((u64::from(field) << 3) | u64::from(WIRE_LEN), out);
        encode_varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    fn encode_varint_field(field: u32, val: u64, out: &mut Vec<u8>) {
        encode_varint((u64::from(field) << 3) | u64::from(WIRE_VARINT), out);
        encode_varint(val, out);
    }

    fn encode_value_info(name: &str, elem_type: i32, dims: &[i64]) -> Vec<u8> {
        let mut shape = Vec::new();
        for &d in dims {
            let mut dim = Vec::new();
            if d >= 0 {
                encode_varint_field(1, d as u64, &mut dim);
            } else {
                encode_len_field(2, b"T", &mut dim);
            }
            encode_len_field(1, &dim, &mut shape);
        }
        let mut tensor_type = Vec::new();
        encode_varint_field(1, elem_type as u64, &mut tensor_type);
        encode_len_field(2, &shape, &mut tensor_type);
        let mut type_proto = Vec::new();
        encode_len_field(1, &tensor_type, &mut type_proto);
        let mut vi = Vec::new();
        encode_len_field(1, name.as_bytes(), &mut vi);
        encode_len_field(2, &type_proto, &mut vi);
        vi
    }

    fn encode_metadata(k: &str, v: &str) -> Vec<u8> {
        let mut m = Vec::new();
        encode_len_field(1, k.as_bytes(), &mut m);
        encode_len_field(2, v.as_bytes(), &mut m);
        m
    }

    #[test]
    fn pure_rust_onnx_inspector_parses_rvc_v2_signature_and_sample_rate() {
        let mut graph = Vec::new();
        encode_len_field(2, b"rvc_v2_synth", &mut graph);
        // 模拟大尺寸 initializer 权重（field 5），验证解析器可高速跳过
        let fake_weights = vec![0xAB_u8; 4096];
        encode_len_field(5, &fake_weights, &mut graph);

        for (name, ty, dims) in [
            ("phone", 1, &[-1_i64, -1, 768][..]),
            ("phone_lengths", 7, &[1][..]),
            ("pitch", 7, &[1, -1][..]),
            ("pitchf", 1, &[1, -1][..]),
            ("ds", 7, &[1][..]),
            ("rnd", 1, &[1, 192, -1][..]),
        ] {
            let vi = encode_value_info(name, ty, dims);
            encode_len_field(11, &vi, &mut graph);
        }
        let out_vi = encode_value_info("audio", 1, &[1, 1, -1]);
        encode_len_field(12, &out_vi, &mut graph);

        let mut model = Vec::new();
        encode_len_field(3, b"pytorch", &mut model);
        encode_len_field(8, &graph, &mut model);
        let meta = encode_metadata("sample_rate", "40000");
        encode_len_field(14, &meta, &mut model);

        let info = inspect_onnx_bytes(&model, Some("kotone_voice.onnx")).unwrap();
        assert_eq!(info.graph_name, "rvc_v2_synth");
        assert_eq!(info.producer, "pytorch");
        assert!(info.is_rvc_v2);
        assert!(info.has_f0);
        assert_eq!(info.inferred_sample_rate, Some(40_000));
        assert_eq!(info.inputs.len(), 6);
        assert_eq!(info.outputs.len(), 1);
        assert_eq!(info.inputs[0].name, "phone");
        assert_eq!(info.inputs[0].elem_type, OnnxElemType::Float32);

        // 文件名回退推断 48k
        let mut model_no_meta = Vec::new();
        encode_len_field(8, &graph, &mut model_no_meta);
        let info2 = inspect_onnx_bytes(&model_no_meta, Some("klee_48k_v2.onnx")).unwrap();
        assert_eq!(info2.inferred_sample_rate, Some(48_000));
    }

    #[test]
    fn f16_roundtrip_and_f0_coarse_quantization_are_accurate() {
        for &v in &[0.0_f32, 1.0, -1.0, 0.25, -3.5, 440.0] {
            let h = f32_to_f16(v);
            let back = f16_to_f32(h);
            assert!((v - back).abs() <= v.abs() * 0.002 + 1e-4, "{v} -> {back}");
        }

        let (pitch, pitchf) = shift_and_quantize_f0(&[0.0, 220.0, 440.0], 12.0);
        assert_eq!(pitch[0], 1);
        assert_eq!(pitchf[0], 0.0);
        assert!((pitchf[1] - 440.0).abs() < 0.01);
        assert!((pitchf[2] - 880.0).abs() < 0.01);
        assert!(pitch[1] > 1 && pitch[2] > pitch[1] && pitch[2] <= 255);
    }

    #[test]
    fn mel_extractor_produces_finite_spectrogram_with_expected_frames() {
        let mel = MelExtractor::new_16k_rmvpe();
        let audio: Vec<f32> = (0..3200)
            .map(|i| 0.4 * (std::f32::consts::TAU * 440.0 * i as f32 / 16_000.0).sin())
            .collect();
        let (spec, t_frames) = mel.extract(&audio);
        assert_eq!(t_frames, 3200 / 160 + 1);
        assert_eq!(spec.len(), 128 * t_frames);
        assert!(spec.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn missing_runtime_dll_returns_clean_error_without_panic() {
        let dir = tempfile::tempdir().unwrap();
        let res = OrtVtable::load(dir.path());
        assert!(res.is_err());
    }
}
