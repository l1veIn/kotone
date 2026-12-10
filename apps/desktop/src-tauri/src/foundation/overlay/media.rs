//! 覆盖层贴图媒体协议与安全缓存（`Layer::Media`，`kotone-media`）。
//!
//! 职责：
//! - 接收本机图片路径或 `http(s)` 网络图片链接，校验大小（≤ 8 MB）与二进制魔数（仅放行 PNG / JPEG / WebP / GIF，严格拒绝 SVG 等可执行格式）；
//! - 将图片缓存到应用自有目录（`<KOTONE_HOME>/overlay-media/`），分配不透明随机 token，映射为 `http://kotone-media.localhost/<token>`；
//! - WebView2 通过 Tauri 自定义协议 `register_uri_scheme_protocol("kotone-media", ...)` 直接流式读取原生字节（支持动图 GIF/WebP，不走 base64 IPC，不暴露任意磁盘路径）。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// 单张贴图最大体积（8 MB，兼顾高清梗图与 GIF/WebP 动图）。
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// 内存允许表最多保留多少个 token（超出淘汰最旧的）。
const MAX_TOKENS: usize = 128;
/// 自定义协议名（Windows WebView2 上实际访问 `http://kotone-media.localhost/<token>`）。
pub const SCHEME: &str = "kotone-media";
const URL_PREFIX: &str = "http://kotone-media.localhost/";

#[derive(Debug, Clone)]
struct MediaEntry {
    path: PathBuf,
    mime: &'static str,
}

#[derive(Default)]
struct Registry {
    by_token: HashMap<String, MediaEntry>,
    order: VecDeque<String>,
    /// 源字符串（规范化后的 URL 或本地绝对路径 + mtime）→ token，重复贴同一张梗图零耗时命中。
    by_source: HashMap<String, String>,
}

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn registry() -> &'static Mutex<Registry> {
    REGISTRY.get_or_init(Default::default)
}

/// 严格按二进制魔数识别图片类型（拒绝 SVG、HTML、脚本与未知格式）。
pub fn detect_image_mime(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

/// FNV-1a 64 位哈希（生成稳定的缓存文件名，无需额外依赖）。
fn hash64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn cache_dir() -> Result<PathBuf, String> {
    let dir = kotone_core::settings::kotone_dir().join("overlay-media");
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建覆盖层图片缓存目录：{e}"))?;
    Ok(dir)
}

fn register_bytes(
    source_key: String,
    bytes: &[u8],
    mime: &'static str,
    ext: &'static str,
) -> Result<String, String> {
    let dir = cache_dir()?;
    let digest = hash64(bytes);
    let path = dir.join(format!("img-{digest:016x}-{}.{ext}", bytes.len()));
    if !path.exists() {
        std::fs::write(&path, bytes).map_err(|e| format!("保存覆盖层图片缓存失败：{e}"))?;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let token = format!("m-{seq:x}-{:x}", now ^ digest);

    let mut reg = registry().lock().unwrap();
    while reg.order.len() >= MAX_TOKENS {
        if let Some(old) = reg.order.pop_front() {
            reg.by_token.remove(&old);
            reg.by_source.retain(|_, v| v != &old);
        }
    }
    reg.by_token
        .insert(token.clone(), MediaEntry { path, mime });
    reg.order.push_back(token.clone());
    reg.by_source.insert(source_key, token.clone());
    Ok(format!("{URL_PREFIX}{token}"))
}

fn cached_url_for(source_key: &str) -> Option<String> {
    let reg = registry().lock().unwrap();
    let token = reg.by_source.get(source_key)?;
    let entry = reg.by_token.get(token)?;
    entry.path.exists().then(|| format!("{URL_PREFIX}{token}"))
}

/// 解析本地图片路径：支持绝对路径，也支持相对 Kotone 工作区文件区（`<KOTONE_HOME>/workspace/`）的路径。
fn resolve_local_path(raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        return p;
    }
    let workspace = kotone_core::settings::kotone_dir()
        .join("workspace")
        .join(&p);
    if workspace.exists() {
        return workspace;
    }
    let home = kotone_core::settings::kotone_dir().join(&p);
    if home.exists() {
        return home;
    }
    p
}

/// 把 `image.src`（本机路径或 `http(s)` 图片链接）解析并注册为安全的 `http://kotone-media.localhost/<token>`。
pub fn resolve_src(src: &str) -> Result<String, String> {
    let trimmed = src.trim();
    if let Some(token) = trimmed
        .strip_prefix(URL_PREFIX)
        .or_else(|| trimmed.strip_prefix("kotone-media://localhost/"))
        .or_else(|| trimmed.strip_prefix("kotone-media://"))
    {
        let token = token.trim_matches('/');
        let exists = registry().lock().unwrap().by_token.contains_key(token);
        if exists {
            return Ok(format!("{URL_PREFIX}{token}"));
        }
        return Err("贴图缓存令牌无效或已过期，请重新传入图片路径或链接".into());
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let key = format!("url:{trimmed}");
        if let Some(url) = cached_url_for(&key) {
            return Ok(url);
        }
        let url_owned = trimmed.to_string();
        // 在同步/异步上下文中安全执行下载：若已在 tokio 多线程运行时内则用 block_in_place。
        let bytes = match tokio::runtime::Handle::try_current() {
            Ok(handle) => tokio::task::block_in_place(|| {
                handle.block_on(kotone_ai::web::download_image_bytes(
                    &url_owned,
                    MAX_IMAGE_BYTES,
                ))
            }),
            Err(_) => tauri::async_runtime::block_on(kotone_ai::web::download_image_bytes(
                &url_owned,
                MAX_IMAGE_BYTES,
            )),
        }?;
        let (mime, ext) = detect_image_mime(&bytes).ok_or_else(|| {
            "下载到的内容不是支持的图片格式（仅支持 PNG / JPEG / WebP / GIF，不支持网页链接或 SVG）".to_string()
        })?;
        return register_bytes(key, &bytes, mime, ext);
    }

    let path = resolve_local_path(trimmed);
    let meta =
        std::fs::metadata(&path).map_err(|_| format!("找不到本地图片文件：{}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("路径不是图片文件：{}", path.display()));
    }
    if meta.len() as usize > MAX_IMAGE_BYTES {
        return Err(format!(
            "图片太大（超过 {} MB），请换一张小一点的图片",
            MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let key = format!("file:{}:{mtime}:{}", path.display(), meta.len());
    if let Some(url) = cached_url_for(&key) {
        return Ok(url);
    }
    let bytes =
        std::fs::read(&path).map_err(|e| format!("读取本地图片失败（{}）：{e}", path.display()))?;
    let (mime, ext) = detect_image_mime(&bytes).ok_or_else(|| {
        format!(
            "文件不是支持的图片格式（仅支持 PNG / JPEG / WebP / GIF，不支持 SVG）：{}",
            path.display()
        )
    })?;
    register_bytes(key, &bytes, mime, ext)
}

/// 解析 `DrawArgs` 中所有的 `Shape::Image`，把每个 `src` 安全注册为 `kotone-media` 协议地址。
pub fn resolve_draw_args(args: &mut kotone_core::overlay::draw::DrawArgs) -> Result<(), String> {
    for shape in &mut args.shapes {
        if let kotone_core::overlay::draw::Shape::Image { src, .. } = shape {
            *src = resolve_src(src)?;
        }
    }
    Ok(())
}

/// 供 Tauri `register_uri_scheme_protocol("kotone-media", ...)` 调用的响应处理器。
pub fn handle_protocol_request(uri: &str) -> tauri::http::Response<Vec<u8>> {
    let token = extract_token(uri);
    let entry = token.and_then(|t| registry().lock().unwrap().by_token.get(t).cloned());
    let Some(entry) = entry else {
        return tauri::http::Response::builder()
            .status(404)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(b"not found".to_vec())
            .unwrap();
    };
    match std::fs::read(&entry.path) {
        Ok(bytes) => tauri::http::Response::builder()
            .status(200)
            .header("Content-Type", entry.mime)
            .header("Cache-Control", "public, max-age=3600")
            .header("X-Content-Type-Options", "nosniff")
            .header("Access-Control-Allow-Origin", "*")
            .body(bytes)
            .unwrap(),
        Err(_) => tauri::http::Response::builder()
            .status(404)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(b"missing".to_vec())
            .unwrap(),
    }
}

fn extract_token(uri: &str) -> Option<&str> {
    let rest = uri
        .strip_prefix("kotone-media://localhost/")
        .or_else(|| uri.strip_prefix("kotone-media://"))
        .or_else(|| uri.strip_prefix(URL_PREFIX))
        .or_else(|| uri.strip_prefix("https://kotone-media.localhost/"))?;
    let token = rest.split(['?', '#']).next()?.trim_matches('/');
    (!token.is_empty() && !token.contains('/') && !token.contains('\\') && !token.contains(".."))
        .then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_only_raster_image_magic_bytes_and_rejects_svg() {
        assert_eq!(
            detect_image_mime(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]),
            Some(("image/png", "png"))
        );
        assert_eq!(
            detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(("image/jpeg", "jpg"))
        );
        assert_eq!(detect_image_mime(b"GIF89a...."), Some(("image/gif", "gif")));
        assert_eq!(
            detect_image_mime(b"RIFF\x00\x00\x00\x00WEBP"),
            Some(("image/webp", "webp"))
        );
        assert_eq!(
            detect_image_mime(b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
            None
        );
        assert_eq!(detect_image_mime(b"<html>not an image</html>"), None);
    }

    #[test]
    fn extracts_safe_single_segment_token_only() {
        assert_eq!(
            extract_token("http://kotone-media.localhost/m-1-abc"),
            Some("m-1-abc")
        );
        assert_eq!(
            extract_token("kotone-media://localhost/m-1-abc?v=1"),
            Some("m-1-abc")
        );
        assert_eq!(
            extract_token("http://kotone-media.localhost/../secret"),
            None
        );
        assert_eq!(extract_token("http://kotone-media.localhost/a/b"), None);
    }
}
