//! wav 编解码（16kHz/16bit/mono）。
//!
//! 原来在 `eval.rs` 里；评测搬进 `kotone-stt::hearing` 以后（ADR 056），平台层的录音回放还要用，所以留在 core（识别记录的
//! 录音 ADR 070 第 1 期跟着识别记录搬进语音输入插件，插件里照抄了一份：插件不依赖本体）。

use std::path::Path;

/// 全线统一采样率（16kHz mono f32）
pub const SAMPLE_RATE: u32 = 16000;

/// f32 PCM（-1..1）→ 16bit PCM wav 文件
pub fn write_wav(path: &Path, pcm: &[f32]) -> std::io::Result<()> {
    use std::io::Write as _;
    let data_len = (pcm.len() * 2) as u32;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);

    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_len).to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&1u16.to_le_bytes())?; // mono
    f.write_all(&SAMPLE_RATE.to_le_bytes())?;
    f.write_all(&(SAMPLE_RATE * 2).to_le_bytes())?; // byte rate
    f.write_all(&2u16.to_le_bytes())?; // block align
    f.write_all(&16u16.to_le_bytes())?; // bits per sample
    f.write_all(b"data")?;
    f.write_all(&data_len.to_le_bytes())?;
    for &s in pcm {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        f.write_all(&v.to_le_bytes())?;
    }
    f.flush()
}

/// 读取 16bit PCM mono wav → f32 PCM（-1..1）
pub fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let data = std::fs::read(path).map_err(|e| format!("读取 wav 失败 {}: {e}", path.display()))?;
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(format!("不是有效的 RIFF/WAVE 文件：{}", path.display()));
    }
    let mut pos = 12usize;
    let mut fmt_checked = false;
    let mut pcm: Option<Vec<f32>> = None;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = pos + 8;
        if body + size > data.len() {
            break;
        }
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err("wav fmt chunk 过短".into());
                }
                let format = u16::from_le_bytes(data[body..body + 2].try_into().unwrap());
                let channels = u16::from_le_bytes(data[body + 2..body + 4].try_into().unwrap());
                let bits = u16::from_le_bytes(data[body + 14..body + 16].try_into().unwrap());
                if format != 1 || channels != 1 || bits != 16 {
                    return Err(format!(
                        "仅支持 16bit PCM mono wav（format={format} channels={channels} bits={bits}）"
                    ));
                }
                fmt_checked = true;
            }
            b"data" => {
                pcm = Some(
                    data[body..body + size]
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                        .collect(),
                );
            }
            _ => {}
        }
        pos = body + size + (size & 1); // chunk 按 2 字节对齐
    }
    if !fmt_checked {
        return Err("wav 缺少 fmt chunk".into());
    }
    pcm.ok_or_else(|| "wav 缺少 data chunk".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let pcm: Vec<f32> = (0..1600).map(|i| (i as f32 / 1600.0) * 2.0 - 1.0).collect();
        write_wav(&path, &pcm).unwrap();
        let back = read_wav(&path).unwrap();
        assert_eq!(back.len(), pcm.len());
        for (a, b) in pcm.iter().zip(back.iter()) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
    }

    #[test]
    fn read_wav_rejects_non_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.wav");
        std::fs::write(&path, b"not a wav").unwrap();
        assert!(read_wav(&path).is_err());
    }
}
