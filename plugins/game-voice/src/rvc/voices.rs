//! RVC 声线模型管理：本地 `.onnx` 导入校验、开源示例声线下载、`data/rvc/voices.json` 元数据与独立参数持久化。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kotone_plugin::sdk::Bridge;
use serde::{Deserialize, Serialize};

use super::assets::{
    self, download_with_mirrors, find_demo_voice, voices_dir, DownloadProgressState,
    DEMO_VOICE_SPECS,
};
use super::ort_ffi::{inspect_onnx_file, OnnxModelInspection};
use super::{F0Engine, InferenceDevice, RvcVoiceEntry, RvcVoiceParams};

/// 声线注册表文件名（位于 `data/rvc/voices.json`）。
pub const VOICES_INDEX_FILE: &str = "voices.json";

/// 声线注册表（持久化在 `data/rvc/voices.json`）。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicesRegistry {
    #[serde(default)]
    pub active_voice_id: Option<String>,
    #[serde(default)]
    pub voices: Vec<RvcVoiceEntry>,
}

/// 单条声线参数补丁。
#[derive(Debug, Clone, Default)]
pub struct VoiceParamsPatch {
    pub pitch_semitones: Option<f32>,
    pub rms_mix_rate: Option<f32>,
    pub silence_threshold_db: Option<f32>,
    pub f0_engine: Option<F0Engine>,
    pub device: Option<InferenceDevice>,
}

/// 开源示例声线在状态查询中的视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DemoVoiceStatus {
    pub id: String,
    pub name: String,
    pub description: String,
    pub sample_rate: u32,
    pub installed: bool,
}

pub fn voices_index_path(data_dir: &Path) -> PathBuf {
    assets::rvc_root(data_dir).join(VOICES_INDEX_FILE)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 读取 `data/rvc/voices.json`（缺失或损坏时返回空注册表）。
pub fn load_voices(data_dir: &Path) -> VoicesRegistry {
    let Ok(text) = std::fs::read_to_string(voices_index_path(data_dir)) else {
        return VoicesRegistry::default();
    };
    let Ok(mut reg) = serde_json::from_str::<VoicesRegistry>(&text) else {
        return VoicesRegistry::default();
    };
    for v in &mut reg.voices {
        v.params = v.params.sanitized();
    }
    if let Some(active) = &reg.active_voice_id {
        if !reg.voices.iter().any(|v| &v.id == active) {
            reg.active_voice_id = None;
        }
    }
    reg
}

/// 写入 `data/rvc/voices.json`。
pub fn save_voices(data_dir: &Path, reg: &VoicesRegistry) -> Result<(), String> {
    let root = assets::rvc_root(data_dir);
    std::fs::create_dir_all(&root).map_err(|e| format!("创建 RVC 数据目录失败：{e}"))?;
    let mut clean = reg.clone();
    for v in &mut clean.voices {
        v.params = v.params.sanitized();
    }
    if let Some(active) = &clean.active_voice_id {
        if !clean.voices.iter().any(|v| &v.id == active) {
            clean.active_voice_id = None;
        }
    }
    let text = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
    std::fs::write(voices_index_path(data_dir), text)
        .map_err(|e| format!("写入 voices.json 失败：{e}"))
}

/// 解析某条声线的实际 `.onnx` 模型文件路径。
pub fn resolve_voice_path(data_dir: &Path, entry: &RvcVoiceEntry) -> PathBuf {
    let by_id = voices_dir(data_dir).join(format!("{}.onnx", entry.id));
    if by_id.is_file() {
        return by_id;
    }
    let stored = PathBuf::from(&entry.model_path);
    if stored.is_absolute() && stored.is_file() {
        return stored;
    }
    let rel = data_dir
        .parent()
        .map(|p| p.join(&entry.model_path))
        .unwrap_or_else(|| data_dir.join(&entry.model_path));
    if rel.is_file() {
        return rel;
    }
    by_id
}

fn slugify_voice_id(raw: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "rvc-voice".to_string()
    } else {
        trimmed
    }
}

fn unique_voice_id(reg: &VoicesRegistry, vdir: &Path, seed: &str) -> String {
    let base = slugify_voice_id(seed);
    let taken = |cand: &str| {
        reg.voices.iter().any(|v| v.id == cand) || vdir.join(format!("{cand}.onnx")).exists()
    };
    if !taken(&base) {
        return base;
    }
    for n in 2..10_000 {
        let cand = format!("{base}-{n}");
        if !taken(&cand) {
            return cand;
        }
    }
    format!("{base}-{}", now_ms())
}

fn validate_rvc_v2_inspection(info: &OnnxModelInspection) -> Result<(u32, String), String> {
    let required = ["phone", "phone_lengths", "pitch", "pitchf", "ds", "rnd"];
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|name| !info.inputs.iter().any(|t| t.name == *name))
        .collect();
    if !missing.is_empty() || info.outputs.is_empty() || !info.is_rvc_v2 || !info.has_f0 {
        let found_inputs: Vec<&str> = info.inputs.iter().map(|i| i.name.as_str()).collect();
        return Err(format!(
            "该 ONNX 模型不是有效的 RVC v2（含 F0）声线模型（缺少输入：{}；当前输入：{}）",
            if missing.is_empty() {
                "输出节点".to_string()
            } else {
                missing.join(", ")
            },
            if found_inputs.is_empty() {
                "无".to_string()
            } else {
                found_inputs.join(", ")
            }
        ));
    }

    let sample_rate = match info.inferred_sample_rate {
        Some(32_000) => 32_000,
        Some(48_000) => 48_000,
        _ => 40_000,
    };
    let in_names: Vec<&str> = info.inputs.iter().map(|t| t.name.as_str()).collect();
    let out_names: Vec<&str> = info.outputs.iter().map(|t| t.name.as_str()).collect();
    let summary = format!(
        "RVC v2 · {} Hz · 输入({}) · 输出({})",
        sample_rate,
        in_names.join(", "),
        out_names.join(", ")
    );
    Ok((sample_rate, summary))
}

/// 导入本地 `.onnx` RVC v2 声线模型：校验签名、推断采样率、复制到 `data/rvc/voices/<slug>.onnx` 并写入 `voices.json`。
pub fn import_local_onnx(
    data_dir: &Path,
    source_path: &Path,
    custom_name: Option<&str>,
) -> Result<RvcVoiceEntry, String> {
    let raw_str = source_path.to_string_lossy();
    let trimmed = raw_str.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("请填写或选择本地 .onnx 模型路径".into());
    }
    let src = Path::new(trimmed);
    if !src.is_file() {
        return Err(format!("找不到 ONNX 模型文件：{}", src.display()));
    }
    let is_onnx = src
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("onnx"));
    if !is_onnx {
        return Err("声线模型必须是 .onnx 文件".into());
    }

    let info = inspect_onnx_file(src)?;
    let (sample_rate, signature_summary) = validate_rvc_v2_inspection(&info)?;

    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("rvc-voice");
    let display_name = custom_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(stem)
        .to_string();

    let vdir = voices_dir(data_dir);
    std::fs::create_dir_all(&vdir).map_err(|e| format!("创建声线目录失败：{e}"))?;

    let mut reg = load_voices(data_dir);
    let id = unique_voice_id(&reg, &vdir, stem);
    let dest = vdir.join(format!("{id}.onnx"));
    std::fs::copy(src, &dest).map_err(|e| format!("复制声线模型失败：{e}"))?;

    let entry = RvcVoiceEntry {
        id: id.clone(),
        name: display_name,
        model_path: dest.to_string_lossy().into_owned(),
        sample_rate,
        description: format!(
            "本地导入（{}）",
            src.file_name().and_then(|s| s.to_str()).unwrap_or("onnx")
        ),
        signature_summary,
        source: "local".into(),
        created_at_ms: now_ms(),
        verified: true,
        params: RvcVoiceParams::default(),
    };
    reg.voices.push(entry.clone());
    if reg.active_voice_id.is_none() {
        reg.active_voice_id = Some(id);
    }
    save_voices(data_dir, &reg)?;
    Ok(entry)
}

/// 校验并注册已下载的声线文件（若结构不合法则删除该文件）。
pub fn register_downloaded_voice(
    data_dir: &Path,
    id: &str,
    name: &str,
    description: &str,
    fallback_sample_rate: u32,
    downloaded_path: &Path,
) -> Result<RvcVoiceEntry, String> {
    let info = match inspect_onnx_file(downloaded_path) {
        Ok(info) => info,
        Err(e) => {
            let _ = std::fs::remove_file(downloaded_path);
            return Err(e);
        }
    };
    let (detected_sr, signature_summary) = match validate_rvc_v2_inspection(&info) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_file(downloaded_path);
            return Err(e);
        }
    };
    let sample_rate = info.inferred_sample_rate.unwrap_or(
        if matches!(fallback_sample_rate, 32_000 | 40_000 | 48_000) {
            fallback_sample_rate
        } else {
            detected_sr
        },
    );

    let mut reg = load_voices(data_dir);
    let entry = if let Some(existing) = reg.voices.iter_mut().find(|v| v.id == id) {
        existing.name = name.to_string();
        existing.model_path = downloaded_path.to_string_lossy().into_owned();
        existing.sample_rate = sample_rate;
        existing.description = description.to_string();
        existing.signature_summary = signature_summary;
        existing.source = "demo".into();
        existing.verified = true;
        existing.clone()
    } else {
        let entry = RvcVoiceEntry {
            id: id.to_string(),
            name: name.to_string(),
            model_path: downloaded_path.to_string_lossy().into_owned(),
            sample_rate,
            description: description.to_string(),
            signature_summary,
            source: "demo".into(),
            created_at_ms: now_ms(),
            verified: true,
            params: RvcVoiceParams::default(),
        };
        reg.voices.push(entry.clone());
        entry
    };
    if reg.active_voice_id.is_none() {
        reg.active_voice_id = Some(id.to_string());
    }
    save_voices(data_dir, &reg)?;
    Ok(entry)
}

/// 下载可选开源示例 RVC v2 声线（`hf-mirror.com` 优先 + 官方回退），下载完成后自动校验并注册。
pub async fn download_demo_voice(
    bridge: &Bridge,
    data_dir: &Path,
    demo_id: Option<&str>,
    mut on_progress: impl FnMut(DownloadProgressState),
) -> Result<RvcVoiceEntry, String> {
    let spec = find_demo_voice(demo_id)?;
    let vdir = voices_dir(data_dir);
    std::fs::create_dir_all(&vdir).map_err(|e| format!("创建声线目录失败：{e}"))?;

    on_progress(DownloadProgressState::Downloading {
        stage: "demo".into(),
        asset: spec.name.to_string(),
        completed: 0,
        total: 1,
    });

    let path = match download_with_mirrors(bridge, spec.urls, spec.dest, spec.sha256).await {
        Ok(p) => p,
        Err(e) => {
            on_progress(DownloadProgressState::Error { message: e.clone() });
            return Err(e);
        }
    };

    match register_downloaded_voice(
        data_dir,
        spec.id,
        spec.name,
        spec.description,
        spec.sample_rate,
        &path,
    ) {
        Ok(entry) => {
            on_progress(DownloadProgressState::Ready);
            Ok(entry)
        }
        Err(e) => {
            on_progress(DownloadProgressState::Error { message: e.clone() });
            Err(e)
        }
    }
}

/// 重命名声线模型。
pub fn rename_voice(data_dir: &Path, id: &str, new_name: &str) -> Result<RvcVoiceEntry, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("声线名称不能为空".into());
    }
    let mut reg = load_voices(data_dir);
    let updated = {
        let entry = reg
            .voices
            .iter_mut()
            .find(|v| v.id == id)
            .ok_or_else(|| format!("找不到声线「{id}」"))?;
        entry.name = trimmed.to_string();
        entry.clone()
    };
    save_voices(data_dir, &reg)?;
    Ok(updated)
}

/// 删除声线模型：移除 `.onnx` 文件并在匹配时清空 `active_voice_id`。
pub fn delete_voice(data_dir: &Path, id: &str) -> Result<VoicesRegistry, String> {
    let mut reg = load_voices(data_dir);
    let idx = reg
        .voices
        .iter()
        .position(|v| v.id == id)
        .ok_or_else(|| format!("找不到声线「{id}」"))?;
    let entry = reg.voices.remove(idx);

    let by_id = voices_dir(data_dir).join(format!("{}.onnx", entry.id));
    if by_id.is_file() {
        let _ = std::fs::remove_file(&by_id);
    }
    let stored = PathBuf::from(&entry.model_path);
    if stored.is_file() && stored.starts_with(voices_dir(data_dir)) {
        let _ = std::fs::remove_file(&stored);
    }

    if reg.active_voice_id.as_deref() == Some(id) {
        reg.active_voice_id = None;
    }
    save_voices(data_dir, &reg)?;
    Ok(reg)
}

/// 选中当前激活的声线。
pub fn select_voice(data_dir: &Path, id: &str) -> Result<RvcVoiceEntry, String> {
    let mut reg = load_voices(data_dir);
    let entry = reg
        .voices
        .iter()
        .find(|v| v.id == id)
        .cloned()
        .ok_or_else(|| format!("找不到声线「{id}」"))?;
    reg.active_voice_id = Some(entry.id.clone());
    save_voices(data_dir, &reg)?;
    Ok(entry)
}

/// 更新某条声线的独立推理参数并持久化到 `data/rvc/voices.json`。
pub fn update_voice_params(
    data_dir: &Path,
    id: &str,
    patch: VoiceParamsPatch,
) -> Result<RvcVoiceEntry, String> {
    let mut reg = load_voices(data_dir);
    let updated = {
        let entry = reg
            .voices
            .iter_mut()
            .find(|v| v.id == id)
            .ok_or_else(|| format!("找不到声线「{id}」"))?;
        if let Some(pitch) = patch.pitch_semitones {
            entry.params.pitch_semitones = pitch;
        }
        if let Some(rms) = patch.rms_mix_rate {
            entry.params.rms_mix_rate = rms;
        }
        if let Some(silence) = patch.silence_threshold_db {
            entry.params.silence_threshold_db = silence;
        }
        if let Some(f0) = patch.f0_engine {
            entry.params.f0_engine = f0;
        }
        if let Some(dev) = patch.device {
            entry.params.device = dev;
        }
        entry.params = entry.params.sanitized();
        entry.clone()
    };
    save_voices(data_dir, &reg)?;
    Ok(updated)
}

/// 按 ID 或名称查找声线（精确 ID → 精确名称忽略大小写 → 子串匹配）。
pub fn find_voice_by_id_or_name(data_dir: &Path, query: &str) -> Option<RvcVoiceEntry> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let reg = load_voices(data_dir);
    if let Some(exact_id) = reg.voices.iter().find(|v| v.id == q) {
        return Some(exact_id.clone());
    }
    let q_lower = q.to_lowercase();
    if let Some(exact_id_ci) = reg.voices.iter().find(|v| v.id.to_lowercase() == q_lower) {
        return Some(exact_id_ci.clone());
    }
    if let Some(exact_name) = reg.voices.iter().find(|v| v.name.to_lowercase() == q_lower) {
        return Some(exact_name.clone());
    }
    reg.voices.into_iter().find(|v| {
        v.name.to_lowercase().contains(&q_lower) || v.id.to_lowercase().contains(&q_lower)
    })
}

/// 列出内置开源示例声线及其安装状态。
pub fn demo_voices_status(data_dir: &Path) -> Vec<DemoVoiceStatus> {
    let reg = load_voices(data_dir);
    DEMO_VOICE_SPECS
        .iter()
        .map(|spec| DemoVoiceStatus {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            description: spec.description.to_string(),
            sample_rate: spec.sample_rate,
            installed: reg.voices.iter().any(|v| v.id == spec.id)
                || voices_dir(data_dir)
                    .join(format!("{}.onnx", spec.id))
                    .is_file(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_plugin::bridge::Dirs;
    use kotone_plugin::sdk::{PluginServer, ToolError, ToolOutput};
    use kotone_plugin::testing::{Fake, FakeHost};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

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
        encode_varint((u64::from(field) << 3) | 2, out);
        encode_varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    fn encode_varint_field(field: u32, val: u64, out: &mut Vec<u8>) {
        encode_varint(u64::from(field) << 3, out);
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

    pub(crate) fn synthetic_rvc_v2_onnx(sample_rate: Option<&str>) -> Vec<u8> {
        let mut graph = Vec::new();
        encode_len_field(2, b"rvc_v2_synth", &mut graph);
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
        if let Some(sr) = sample_rate {
            let meta = encode_metadata("sample_rate", sr);
            encode_len_field(14, &meta, &mut model);
        }
        model
    }

    fn synthetic_non_rvc_onnx() -> Vec<u8> {
        let mut graph = Vec::new();
        encode_len_field(2, b"bad_model", &mut graph);
        let vi = encode_value_info("input", 1, &[1, 16000]);
        encode_len_field(11, &vi, &mut graph);
        let out_vi = encode_value_info("output", 1, &[1, 16000]);
        encode_len_field(12, &out_vi, &mut graph);
        let mut model = Vec::new();
        encode_len_field(8, &graph, &mut model);
        model
    }

    #[test]
    fn import_validates_extension_existence_and_rvc_signature() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();

        // 不存在的文件
        let err = import_local_onnx(&data, &src_dir.join("missing.onnx"), None).unwrap_err();
        assert!(err.contains("找不到"));

        // 非 .onnx 扩展名
        let txt = src_dir.join("voice.pth");
        std::fs::write(&txt, b"weights").unwrap();
        let err = import_local_onnx(&data, &txt, None).unwrap_err();
        assert!(err.contains(".onnx"));

        // 非 RVC v2 签名
        let bad_onnx = src_dir.join("bad.onnx");
        std::fs::write(&bad_onnx, synthetic_non_rvc_onnx()).unwrap();
        let err = import_local_onnx(&data, &bad_onnx, None).unwrap_err();
        assert!(err.contains("RVC v2"));
    }

    #[test]
    fn import_rename_update_params_find_and_delete_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();

        // 1. 导入两条同茎文件验证防冲突与自动检测采样率
        let model1 = src_dir.join("Kotone_48k.onnx");
        std::fs::write(&model1, synthetic_rvc_v2_onnx(None)).unwrap();
        let e1 = import_local_onnx(&data, &model1, Some("琴音声线")).unwrap();
        assert_eq!(e1.id, "kotone-48k");
        assert_eq!(e1.name, "琴音声线");
        assert_eq!(e1.sample_rate, 48_000);
        assert!(e1.verified);
        assert_eq!(e1.params.pitch_semitones, 0.0);
        assert_eq!(e1.params.rms_mix_rate, 0.25);
        assert_eq!(e1.params.silence_threshold_db, -50.0);
        assert_eq!(e1.params.f0_engine, F0Engine::Fcpe);
        assert_eq!(e1.params.device, InferenceDevice::Auto);
        assert!(voices_dir(&data).join("kotone-48k.onnx").is_file());

        let e2 = import_local_onnx(&data, &model1, Some("Sweet Voice")).unwrap();
        assert_eq!(e2.id, "kotone-48k-2");
        assert!(voices_dir(&data).join("kotone-48k-2.onnx").is_file());

        // 第一条自动成为 active_voice_id
        let reg = load_voices(&data);
        assert_eq!(reg.active_voice_id.as_deref(), Some("kotone-48k"));

        // 2. 重命名
        let renamed = rename_voice(&data, "kotone-48k", "元气少女音").unwrap();
        assert_eq!(renamed.name, "元气少女音");
        assert!(rename_voice(&data, "kotone-48k", "   ").is_err());

        // 3. 更新每条声线独立参数并校验钳位
        let updated = update_voice_params(
            &data,
            "kotone-48k",
            VoiceParamsPatch {
                pitch_semitones: Some(25.0),
                rms_mix_rate: Some(-0.5),
                silence_threshold_db: Some(-10.0),
                f0_engine: Some(F0Engine::Rmvpe),
                device: Some(InferenceDevice::Cpu),
            },
        )
        .unwrap();
        assert_eq!(updated.params.pitch_semitones, 12.0);
        assert_eq!(updated.params.rms_mix_rate, 0.0);
        assert_eq!(updated.params.silence_threshold_db, -20.0);
        assert_eq!(updated.params.f0_engine, F0Engine::Rmvpe);
        assert_eq!(updated.params.device, InferenceDevice::Cpu);

        // 重读持久化验证
        let reg2 = load_voices(&data);
        assert_eq!(reg2.voices[0].params, updated.params);
        assert_eq!(reg2.voices[1].params, RvcVoiceParams::default());

        // 4. find_voice_by_id_or_name 匹配顺序
        assert_eq!(
            find_voice_by_id_or_name(&data, "kotone-48k-2").unwrap().id,
            "kotone-48k-2"
        );
        assert_eq!(
            find_voice_by_id_or_name(&data, "sweet voice").unwrap().id,
            "kotone-48k-2"
        );
        assert_eq!(
            find_voice_by_id_or_name(&data, "少女").unwrap().id,
            "kotone-48k"
        );
        assert!(find_voice_by_id_or_name(&data, "不存在").is_none());

        // 5. 删除非当前声线时保留 active_voice_id
        let reg3 = delete_voice(&data, "kotone-48k-2").unwrap();
        assert!(!voices_dir(&data).join("kotone-48k-2.onnx").exists());
        assert_eq!(reg3.active_voice_id.as_deref(), Some("kotone-48k"));

        // 删除当前激活声线时清空 active_voice_id
        let reg4 = delete_voice(&data, "kotone-48k").unwrap();
        assert!(!voices_dir(&data).join("kotone-48k.onnx").exists());
        assert!(reg4.voices.is_empty());
        assert_eq!(reg4.active_voice_id, None);
    }

    #[tokio::test]
    async fn download_demo_voice_falls_back_to_official_and_verifies_onnx() {
        let dir = tempfile::tempdir().unwrap();
        let valid_bytes = synthetic_rvc_v2_onnx(Some("40000"));
        let mut downloads = BTreeMap::new();
        // 只放官方源，测试镜像失败后自动回退官方源
        downloads.insert(assets::DEMO_VOICE_URLS_MAHIRO[1].to_string(), valid_bytes);

        let entry_out: Arc<Mutex<Option<RvcVoiceEntry>>> = Arc::new(Mutex::new(None));
        let entry_out_c = entry_out.clone();
        let data_dir = dir.path().join("data");
        let data_dir_c = data_dir.clone();

        let manifest = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "demo-voice-test"
name = "示例声线测试"
version = "0.1.0"
description = "测试示例声线下载"

[[tools]]
name = "demo-voice-test.run"
title = "Run"
description = "Run demo voice test"
effect = "local"
visible_to = ["page"]
input_schema = { type = "object", properties = {} }
"#;

        let server = PluginServer::from_toml(manifest).unwrap().tool(
            "demo-voice-test.run",
            move |ctx, _| {
                let out = entry_out_c.clone();
                let d = data_dir_c.clone();
                async move {
                    let entry = download_demo_voice(ctx.bridge(), &d, None, |_| {})
                        .await
                        .map_err(ToolError::new)?;
                    *out.lock().unwrap() = Some(entry);
                    Ok(ToolOutput::text("ok"))
                }
            },
        );

        let host = FakeHost::start_with(
            server,
            Fake {
                builtin: true,
                dirs: Some(Dirs {
                    data: data_dir.to_string_lossy().into_owned(),
                    cache: dir.path().join("cache").to_string_lossy().into_owned(),
                    logs: dir.path().join("logs").to_string_lossy().into_owned(),
                }),
                downloads,
                ..Fake::default()
            },
        )
        .await
        .unwrap();

        let res = host
            .call_tool("demo-voice-test.run", serde_json::json!({}))
            .await
            .unwrap();
        assert!(!res.is_error, "{}", res.text);
        let entry = entry_out.lock().unwrap().clone().unwrap();
        assert_eq!(entry.id, "kikoto-mahiro-v2");
        assert_eq!(entry.sample_rate, 40_000);
        assert!(entry.verified);
        assert_eq!(
            load_voices(&data_dir).active_voice_id.as_deref(),
            Some("kikoto-mahiro-v2")
        );
        host.close().await;
    }
}
