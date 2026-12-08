//! RVC 运行时（ONNX Runtime DirectML）与基础模型（ContentVec / FCPE / RMVPE）的按需下载、校验与清理。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use kotone_plugin::sdk::Bridge;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};

use super::{RvcAssetsStatus, RvcRuntimeStatus};

/// ONNX Runtime DirectML NuGet 包版本。
pub const ORT_DML_NUGET_VERSION: &str = "1.20.1";
/// NuGet 官方包下载地址（`Microsoft.ML.OnnxRuntime.DirectML` 1.20.1）。
pub const ORT_DML_NUPKG_URL: &str = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.20.1/microsoft.ml.onnxruntime.directml.1.20.1.nupkg";
/// 插件数据目录下的下载缓存目标（相对插件目录）。
pub const ORT_DML_NUPKG_DEST: &str = "data/rvc/runtime/ort-dml.nupkg";
/// NuGet Catalog 官方登记的 SHA-512（Base64）。
pub const ORT_DML_NUPKG_SHA512_B64: &str =
    "MIlCvpqLOzjF3w5HzA7TA2wvfnvNTHiHwwjWttwrW6WZnQZym5rPQ0TaywSXzth7rCOU2qoWwbIMV45SHq0Uuw==";
pub const ORT_DML_NUPKG_SIZE: u64 = 15_844_459;

/// 提取出的核心运行时文件名。
pub const ONNXRUNTIME_DLL: &str = "onnxruntime.dll";
pub const DIRECTML_DLL: &str = "DirectML.dll";

/// 基础模型本地文件名。
pub const CONTENTVEC_FILENAME: &str = "vec-768-layer-12.onnx";
pub const FCPE_FILENAME: &str = "fcpe.onnx";
pub const RMVPE_FILENAME: &str = "rmvpe.onnx";

/// 下载目标（相对插件根目录）。
pub const CONTENTVEC_DEST: &str = "data/rvc/models/vec-768-layer-12.onnx";
pub const FCPE_DEST: &str = "data/rvc/models/fcpe.onnx";
pub const RMVPE_DEST: &str = "data/rvc/models/rmvpe.onnx";

/// ContentVec（768 维第 12 层特征，MIT 源权重转换，国内镜像优先 + 官方回退）。
pub const CONTENTVEC_URLS: &[&str] = &[
    "https://hf-mirror.com/Yasuo414/ContentVec-ONNX/resolve/main/contentvec_756.onnx",
    "https://huggingface.co/Yasuo414/ContentVec-ONNX/resolve/main/contentvec_756.onnx",
];
pub const CONTENTVEC_SHA256: &str =
    "ccb69c20f26235b3833dd340138553b18d70b569f1f7b650fcd2114abd2859e7";

/// FCPE（轻量低延迟 F0 提取，MIT 许可，国内镜像优先 + 官方回退）。
pub const FCPE_URLS: &[&str] = &[
    "https://hf-mirror.com/gzivdo/fcpe-onnx/resolve/main/fcpe.onnx",
    "https://huggingface.co/gzivdo/fcpe-onnx/resolve/main/fcpe.onnx",
];
pub const FCPE_SHA256: &str = "b7e4f3871b10641869b7ac5a2d56ed94deb37552c0336d77e17ad6e66760adf0";

/// RMVPE（高精度抗噪 F0 提取，MIT 许可，国内镜像优先 + 官方回退）。
pub const RMVPE_URLS: &[&str] = &[
    "https://hf-mirror.com/lj1995/VoiceConversionWebUI/resolve/main/rmvpe.onnx",
    "https://huggingface.co/lj1995/VoiceConversionWebUI/resolve/main/rmvpe.onnx",
];
pub const RMVPE_SHA256: &str = "5370e71ac80af8b4b7c793d27efd51fd8bf962de3a7ede0766dac0befa3660fd";

/// 下载进度状态机。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DownloadProgressState {
    #[default]
    Idle,
    Downloading {
        stage: String,
        asset: String,
        completed: u64,
        total: u64,
    },
    Ready,
    Error {
        message: String,
    },
}

/// 单个模型资产规格。
#[derive(Debug, Clone, Copy)]
pub struct ModelAssetSpec {
    pub id: &'static str,
    pub filename: &'static str,
    pub dest: &'static str,
    pub urls: &'static [&'static str],
    pub sha256: &'static str,
    pub required: bool,
}

pub const BASE_MODEL_SPECS: &[ModelAssetSpec] = &[
    ModelAssetSpec {
        id: "contentvec",
        filename: CONTENTVEC_FILENAME,
        dest: CONTENTVEC_DEST,
        urls: CONTENTVEC_URLS,
        sha256: CONTENTVEC_SHA256,
        required: true,
    },
    ModelAssetSpec {
        id: "fcpe",
        filename: FCPE_FILENAME,
        dest: FCPE_DEST,
        urls: FCPE_URLS,
        sha256: FCPE_SHA256,
        required: true,
    },
    ModelAssetSpec {
        id: "rmvpe",
        filename: RMVPE_FILENAME,
        dest: RMVPE_DEST,
        urls: RMVPE_URLS,
        sha256: RMVPE_SHA256,
        required: false,
    },
];

/// 可选开源示例 RVC v2 声线规格（国内镜像优先 + 官方源回退）。
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DemoVoiceSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub sample_rate: u32,
    pub dest: &'static str,
    #[serde(skip)]
    pub urls: &'static [&'static str],
    #[serde(skip)]
    pub sha256: Option<&'static str>,
}

pub const DEMO_VOICE_URLS_MAHIRO: &[&str] = &[
    "https://hf-mirror.com/wok000/vcclient_model/resolve/main/rvc_v2_alpha/kikoto_mahiro/kikoto_mahiro_v2_40k_simple.onnx",
    "https://huggingface.co/wok000/vcclient_model/resolve/main/rvc_v2_alpha/kikoto_mahiro/kikoto_mahiro_v2_40k_simple.onnx",
];

pub const DEMO_VOICE_SPECS: &[DemoVoiceSpec] = &[DemoVoiceSpec {
    id: "kikoto-mahiro-v2",
    name: "黄琴まひろ（开源示例 RVC v2）",
    description: "w-okada 开源 RVC v2 示例声线（40kHz，下载后自动校验 ONNX 签名）",
    sample_rate: 40_000,
    dest: "data/rvc/voices/kikoto-mahiro-v2.onnx",
    urls: DEMO_VOICE_URLS_MAHIRO,
    sha256: None,
}];

pub fn find_demo_voice(id: Option<&str>) -> Result<&'static DemoVoiceSpec, String> {
    match id.map(str::trim).filter(|s| !s.is_empty()) {
        None => DEMO_VOICE_SPECS
            .first()
            .ok_or_else(|| "没有可用的示例声线".to_string()),
        Some(q) => DEMO_VOICE_SPECS
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(q))
            .ok_or_else(|| format!("找不到示例声线「{q}」")),
    }
}

pub fn rvc_root(data_dir: &Path) -> PathBuf {
    data_dir.join("rvc")
}

pub fn runtime_dir(data_dir: &Path) -> PathBuf {
    rvc_root(data_dir).join("runtime")
}

pub fn models_dir(data_dir: &Path) -> PathBuf {
    rvc_root(data_dir).join("models")
}

pub fn voices_dir(data_dir: &Path) -> PathBuf {
    rvc_root(data_dir).join("voices")
}

pub fn runtime_status(data_dir: &Path, active_device: Option<String>) -> RvcRuntimeStatus {
    let dir = runtime_dir(data_dir);
    let ort_ok = dir.join(ONNXRUNTIME_DLL).is_file();
    let dml_ok = dir.join(DIRECTML_DLL).is_file();
    RvcRuntimeStatus {
        ready: ort_ok,
        onnxruntime_present: ort_ok,
        directml_present: dml_ok,
        runtime_dir: dir.to_string_lossy().into_owned(),
        active_device,
    }
}

pub fn inspect_assets_status(
    data_dir: &Path,
    download_state: DownloadProgressState,
    active_device: Option<String>,
) -> RvcAssetsStatus {
    let rt = runtime_status(data_dir, active_device);
    let mdir = models_dir(data_dir);
    let contentvec_ready = mdir.join(CONTENTVEC_FILENAME).is_file();
    let fcpe_ready = mdir.join(FCPE_FILENAME).is_file();
    let rmvpe_ready = mdir.join(RMVPE_FILENAME).is_file();

    let mut missing = Vec::new();
    if !rt.onnxruntime_present {
        missing.push(format!("runtime/{ONNXRUNTIME_DLL}"));
    }
    if !rt.directml_present {
        missing.push(format!("runtime/{DIRECTML_DLL}"));
    }
    if !contentvec_ready {
        missing.push(format!("models/{CONTENTVEC_FILENAME}"));
    }
    if !fcpe_ready {
        missing.push(format!("models/{FCPE_FILENAME}"));
    }

    RvcAssetsStatus {
        runtime: rt,
        contentvec_ready,
        fcpe_ready,
        rmvpe_ready,
        models_dir: mdir.to_string_lossy().into_owned(),
        missing,
        download_state,
    }
}

/// 校验文件 SHA-256（小写十六进制）。
pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<(), String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("打不开文件 {}：{e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取文件 {} 失败：{e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
        return Err(format!(
            "SHA-256 校验失败（{}）：期望 {}，实际 {}",
            path.display(),
            expected_hex.trim(),
            actual
        ));
    }
    Ok(())
}

/// 校验文件 SHA-512（Base64，与 NuGet catalog `packageHash` 一致）。
pub fn verify_sha512_b64_file(path: &Path, expected_b64: &str) -> Result<(), String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("打不开文件 {}：{e}", path.display()))?;
    let mut hasher = Sha512::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取文件 {} 失败：{e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
    if actual != expected_b64.trim() {
        return Err(format!(
            "SHA-512 校验失败（{}）：期望 {}，实际 {}",
            path.display(),
            expected_b64.trim(),
            actual
        ));
    }
    Ok(())
}

/// 按国内镜像优先、官方源回退的顺序尝试下载文件并做哈希校验。
pub async fn download_with_mirrors(
    bridge: &Bridge,
    urls: &[&str],
    dest: &str,
    sha256: Option<&str>,
) -> Result<PathBuf, String> {
    if urls.is_empty() {
        return Err("没有可用的下载地址".into());
    }
    let mut errors = Vec::new();
    for url in urls {
        match bridge.download(url, dest, sha256).await {
            Ok(path) => {
                if let Some(expected) = sha256 {
                    if let Err(e) = verify_sha256_file(&path, expected) {
                        let _ = std::fs::remove_file(&path);
                        errors.push(format!("{url}: {e}"));
                        continue;
                    }
                }
                return Ok(path);
            }
            Err(e) => {
                errors.push(format!("{url}: {e}"));
            }
        }
    }
    Err(format!("所有下载源均失败：{}", errors.join("；")))
}

/// 从 `Microsoft.ML.OnnxRuntime.DirectML` NuGet `.nupkg` 提取 `win-x64` 的 `onnxruntime.dll` 与 `DirectML.dll`。
pub fn extract_runtime_nupkg(nupkg_path: &Path, target_runtime_dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(nupkg_path)
        .map_err(|e| format!("打不开运行时安装包 {}：{e}", nupkg_path.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("运行时安装包格式损坏：{e}"))?;
    std::fs::create_dir_all(target_runtime_dir).map_err(|e| format!("创建运行时目录失败：{e}"))?;

    let mut got_ort = false;
    let mut got_dml = false;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取运行时安装包条目失败：{e}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(safe_rel) = entry.enclosed_name() else {
            continue;
        };
        let norm = safe_rel.to_string_lossy().replace('\\', "/");
        let lower = norm.to_ascii_lowercase();
        if !lower.starts_with("runtimes/win-x64/native/") {
            continue;
        }
        let Some(file_name) = safe_rel.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let out_name = if file_name.eq_ignore_ascii_case(ONNXRUNTIME_DLL) {
            got_ort = true;
            ONNXRUNTIME_DLL
        } else if file_name.eq_ignore_ascii_case(DIRECTML_DLL) {
            got_dml = true;
            DIRECTML_DLL
        } else {
            continue;
        };
        let dest = target_runtime_dir.join(out_name);
        let mut out = std::fs::File::create(&dest)
            .map_err(|e| format!("写入 {} 失败：{e}", dest.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("解压 {} 失败：{e}", dest.display()))?;
        out.flush()
            .map_err(|e| format!("刷新 {} 失败：{e}", dest.display()))?;
    }

    if !got_ort || !got_dml {
        return Err(format!(
            "运行时安装包缺少必需的原生库（onnxruntime.dll={got_ort}, DirectML.dll={got_dml}）"
        ));
    }
    Ok(())
}

/// 按需下载并提取 ONNX Runtime DirectML 运行时（已存在时直接跳过）。
pub async fn ensure_runtime(
    bridge: &Bridge,
    data_dir: &Path,
    mut on_progress: impl FnMut(DownloadProgressState),
) -> Result<RvcRuntimeStatus, String> {
    let rt_dir = runtime_dir(data_dir);
    if rt_dir.join(ONNXRUNTIME_DLL).is_file() && rt_dir.join(DIRECTML_DLL).is_file() {
        let status = runtime_status(data_dir, None);
        on_progress(DownloadProgressState::Ready);
        return Ok(status);
    }

    on_progress(DownloadProgressState::Downloading {
        stage: "runtime".into(),
        asset: format!("Microsoft.ML.OnnxRuntime.DirectML {ORT_DML_NUGET_VERSION}"),
        completed: 0,
        total: ORT_DML_NUPKG_SIZE,
    });

    let nupkg_path =
        match download_with_mirrors(bridge, &[ORT_DML_NUPKG_URL], ORT_DML_NUPKG_DEST, None).await {
            Ok(p) => p,
            Err(e) => {
                on_progress(DownloadProgressState::Error { message: e.clone() });
                return Err(e);
            }
        };

    if let Err(e) = verify_sha512_b64_file(&nupkg_path, ORT_DML_NUPKG_SHA512_B64) {
        let _ = std::fs::remove_file(&nupkg_path);
        on_progress(DownloadProgressState::Error { message: e.clone() });
        return Err(e);
    }

    if let Err(e) = extract_runtime_nupkg(&nupkg_path, &rt_dir) {
        on_progress(DownloadProgressState::Error { message: e.clone() });
        return Err(e);
    }
    let _ = std::fs::remove_file(&nupkg_path);

    let status = runtime_status(data_dir, None);
    on_progress(DownloadProgressState::Ready);
    Ok(status)
}

/// 按需下载基础模型（默认下载 ContentVec + FCPE；`include_rmvpe = true` 时额外下载 RMVPE）。
pub async fn ensure_models(
    bridge: &Bridge,
    data_dir: &Path,
    include_rmvpe: bool,
    mut on_progress: impl FnMut(DownloadProgressState),
) -> Result<RvcAssetsStatus, String> {
    let mdir = models_dir(data_dir);
    std::fs::create_dir_all(&mdir).map_err(|e| format!("创建模型目录失败：{e}"))?;

    let selected: Vec<&ModelAssetSpec> = BASE_MODEL_SPECS
        .iter()
        .filter(|spec| spec.required || include_rmvpe)
        .collect();
    let total = selected.len() as u64;

    for (idx, spec) in selected.iter().enumerate() {
        let target = mdir.join(spec.filename);
        if target.is_file() {
            continue;
        }
        on_progress(DownloadProgressState::Downloading {
            stage: "models".into(),
            asset: spec.filename.to_string(),
            completed: idx as u64,
            total,
        });
        if let Err(e) = download_with_mirrors(bridge, spec.urls, spec.dest, Some(spec.sha256)).await
        {
            on_progress(DownloadProgressState::Error { message: e.clone() });
            return Err(e);
        }
    }

    on_progress(DownloadProgressState::Ready);
    Ok(inspect_assets_status(
        data_dir,
        DownloadProgressState::Ready,
        None,
    ))
}

/// 按需下载单个基础模型（`contentvec` / `fcpe` / `rmvpe`）。
pub async fn ensure_single_model(
    bridge: &Bridge,
    data_dir: &Path,
    model_id: &str,
    mut on_progress: impl FnMut(DownloadProgressState),
) -> Result<RvcAssetsStatus, String> {
    let spec = BASE_MODEL_SPECS
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(model_id))
        .ok_or_else(|| format!("未知基础模型：{model_id}"))?;
    let mdir = models_dir(data_dir);
    std::fs::create_dir_all(&mdir).map_err(|e| format!("创建模型目录失败：{e}"))?;
    let target = mdir.join(spec.filename);
    if !target.is_file() {
        on_progress(DownloadProgressState::Downloading {
            stage: "models".into(),
            asset: spec.filename.to_string(),
            completed: 0,
            total: 1,
        });
        if let Err(e) = download_with_mirrors(bridge, spec.urls, spec.dest, Some(spec.sha256)).await
        {
            on_progress(DownloadProgressState::Error { message: e.clone() });
            return Err(e);
        }
    }
    on_progress(DownloadProgressState::Ready);
    Ok(inspect_assets_status(
        data_dir,
        DownloadProgressState::Ready,
        None,
    ))
}

/// 一键清理运行时 DLL 与缓存。
pub fn clear_runtime(data_dir: &Path) -> Result<(), String> {
    let dir = runtime_dir(data_dir);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)
            .map_err(|e| format!("清理运行时目录失败（可能仍有进程占用）：{e}"))?;
    }
    Ok(())
}

/// 一键清理已下载的基础模型。
pub fn clear_models(data_dir: &Path) -> Result<(), String> {
    let dir = models_dir(data_dir);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("清理基础模型目录失败：{e}"))?;
    }
    Ok(())
}

/// 一键清理全部 RVC 资产（运行时 + 基础模型 + 音色目录）。
pub fn clear_all(data_dir: &Path) -> Result<(), String> {
    let root = rvc_root(data_dir);
    if root.exists() {
        std::fs::remove_dir_all(&root).map_err(|e| format!("清理 RVC 数据目录失败：{e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_plugin::bridge::Dirs;
    use kotone_plugin::sdk::PluginServer;
    use kotone_plugin::testing::{Fake, FakeHost};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    fn fake_nupkg_bytes(ort_bytes: &[u8], dml_bytes: &[u8]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("runtimes/win-x64/native/onnxruntime.dll", opts)
                .unwrap();
            zip.write_all(ort_bytes).unwrap();
            zip.start_file("runtimes/win-x64/native/DirectML.dll", opts)
                .unwrap();
            zip.write_all(dml_bytes).unwrap();
            zip.start_file("../../evil.dll", opts).unwrap();
            zip.write_all(b"nope").unwrap();
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn status_and_cleanup_helpers_manage_runtime_and_models() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();

        let empty = inspect_assets_status(data, DownloadProgressState::Idle, None);
        assert!(!empty.runtime.ready);
        assert!(!empty.contentvec_ready);
        assert!(!empty.fcpe_ready);
        assert_eq!(empty.missing.len(), 4);

        let rt = runtime_dir(data);
        let mdir = models_dir(data);
        std::fs::create_dir_all(&rt).unwrap();
        std::fs::create_dir_all(&mdir).unwrap();
        std::fs::write(rt.join(ONNXRUNTIME_DLL), b"ort").unwrap();
        std::fs::write(rt.join(DIRECTML_DLL), b"dml").unwrap();
        std::fs::write(mdir.join(CONTENTVEC_FILENAME), b"cv").unwrap();
        std::fs::write(mdir.join(FCPE_FILENAME), b"fcpe").unwrap();

        let ready =
            inspect_assets_status(data, DownloadProgressState::Ready, Some("DirectML".into()));
        assert!(ready.runtime.ready);
        assert!(ready.contentvec_ready);
        assert!(ready.fcpe_ready);
        assert!(!ready.rmvpe_ready);
        assert!(ready.missing.is_empty());

        clear_runtime(data).unwrap();
        assert!(!rt.exists());
        assert!(mdir.exists());

        clear_models(data).unwrap();
        assert!(!mdir.exists());

        std::fs::create_dir_all(voices_dir(data)).unwrap();
        std::fs::write(voices_dir(data).join("demo.onnx"), b"v").unwrap();
        clear_all(data).unwrap();
        assert!(!rvc_root(data).exists());
    }

    #[test]
    fn extract_runtime_nupkg_extracts_win_x64_dlls_and_ignores_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let nupkg = dir.path().join("ort.nupkg");
        let rt = dir.path().join("runtime");
        std::fs::write(&nupkg, fake_nupkg_bytes(b"ORT_BIN", b"DML_BIN")).unwrap();

        extract_runtime_nupkg(&nupkg, &rt).unwrap();
        assert_eq!(std::fs::read(rt.join(ONNXRUNTIME_DLL)).unwrap(), b"ORT_BIN");
        assert_eq!(std::fs::read(rt.join(DIRECTML_DLL)).unwrap(), b"DML_BIN");
        assert!(!dir.path().join("evil.dll").exists());
    }

    #[test]
    fn sha256_and_sha512_verification_detect_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sample.bin");
        let payload = b"kotone-rvc-verify";
        std::fs::write(&p, payload).unwrap();

        let hex256 = format!("{:x}", Sha256::digest(payload));
        verify_sha256_file(&p, &hex256).unwrap();
        assert!(verify_sha256_file(&p, "0000").is_err());

        let b64_512 = base64::engine::general_purpose::STANDARD.encode(Sha512::digest(payload));
        verify_sha512_b64_file(&p, &b64_512).unwrap();
        assert!(verify_sha512_b64_file(&p, "AAAA").is_err());
    }

    #[tokio::test]
    async fn download_with_mirrors_falls_back_to_official_url() {
        let dir = tempfile::tempdir().unwrap();
        let data_bytes = b"fake-fcpe-onnx-bytes".to_vec();
        let expected_sha = format!("{:x}", Sha256::digest(&data_bytes));

        let mirror_url = "https://hf-mirror.com/example/fcpe.onnx";
        let official_url = "https://huggingface.co/example/fcpe.onnx";
        let mut downloads = BTreeMap::new();
        // 只给官方源放文件，国内镜像缺省失败 → 自动回退官方源
        downloads.insert(official_url.to_string(), data_bytes.clone());

        let result_path: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let result_path_clone = result_path.clone();
        let expected_sha_clone = expected_sha.clone();

        let manifest = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "mirror-test"
name = "镜像测试"
version = "0.1.0"
description = "测试镜像回退"

[[tools]]
name = "mirror-test.run"
title = "Run"
description = "Run mirror test"
effect = "local"
visible_to = ["companion"]
input_schema = { type = "object", properties = {} }
"#;

        let server =
            PluginServer::from_toml(manifest)
                .unwrap()
                .tool("mirror-test.run", move |ctx, _| {
                    let out = result_path_clone.clone();
                    let sha = expected_sha_clone.clone();
                    async move {
                        let p = download_with_mirrors(
                            ctx.bridge(),
                            &[mirror_url, official_url],
                            FCPE_DEST,
                            Some(&sha),
                        )
                        .await
                        .map_err(kotone_plugin::sdk::ToolError::new)?;
                        *out.lock().unwrap() = Some(p.to_string_lossy().into_owned());
                        Ok(kotone_plugin::sdk::ToolOutput::text("ok"))
                    }
                });

        let root = dir.path();
        let host = FakeHost::start_with(
            server,
            Fake {
                builtin: true,
                dirs: Some(Dirs {
                    data: root.join("data").to_string_lossy().into_owned(),
                    cache: root.join("cache").to_string_lossy().into_owned(),
                    logs: root.join("logs").to_string_lossy().into_owned(),
                }),
                downloads,
                ..Fake::default()
            },
        )
        .await
        .unwrap();

        let call = host
            .call_tool("mirror-test.run", serde_json::json!({}))
            .await
            .unwrap();
        assert!(!call.is_error, "{}", call.text);
        let downloaded = result_path.lock().unwrap().clone().unwrap();
        assert_eq!(std::fs::read(downloaded).unwrap(), data_bytes);
        host.close().await;
    }
}
