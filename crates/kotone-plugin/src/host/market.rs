//! 插件市场引擎（纯 Rust 多源安装：npm / 国内镜像 + Git 仓库直装 + 本地包 + 完整生命周期）。
//!
//! 零 Node.js 运行时依赖：全部使用 `reqwest` (`rustls-tls`) + `flate2` + `tar` + `sha2` + `base64` + `zip`。
//! - npm 源默认 `https://registry.npmmirror.com`，失败或缺少版本/标签时自动回退 `https://registry.npmjs.org`；
//!   严格校验 `dist.integrity` 的 SHA-512 SRI（缺失或不匹配直接拒绝）。
//! - 插件目录包 `@kotone-plugins/registry`：下载并校验后读取 `registry.json`，对比本地已装版本（`install.json` /
//!   `package/plugin.toml`）。普通插件可查 npm 的 latest，迁出的官方插件只按目录指定版本更新。
//! - Git 仓库直装：调 GitHub Releases API 取最新（或指定 tag）的 `.zip` 与 `.zip.sha256` 资产（支持镜像前缀），
//!   校验 SHA-256 后安装。
//! - 升级回滚：先备份 `package/` 到 `.backup-<ts>`，任何校验、解包或写入失败时自动恢复，并保留 `data/`、
//!   `logs/` 与用户插件设置。

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha512};

use crate::host::package::{
    self, check_dir, copy_dir, finish_with_backup, sha256_of, sidecar, staging_dir, unzip,
    MAX_UNPACKED_BYTES, PACKAGE_DIR,
};
use crate::host::third_party::{check_id, McpFile, ServerSpec, CACHE_FILE};
use crate::Manifest;

mod official;
pub use official::{
    is_migrated_plugin, migration_for, verify_migrated_install, Migration, MIGRATIONS,
};
pub(crate) use official::{verify_payload, VerifiedAssets};

pub const DEFAULT_NPM_REGISTRY: &str = "https://registry.npmmirror.com";
pub const FALLBACK_NPM_REGISTRY: &str = "https://registry.npmjs.org";
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
pub const CATALOG_PACKAGE: &str = "@kotone-plugins/registry";
pub const DEFAULT_CATALOG_FALLBACK_URL: &str =
    "https://raw.githubusercontent.com/l1veIn/kotone-plugins-registry/main/registry.json";
pub const INSTALL_META_FILE: &str = "install.json";
const MAX_TARBALL_BYTES: usize = 256 * 1024 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);
const VERSION_CHECK_TIMEOUT: Duration = Duration::from_secs(6);
const VERSION_CHECK_CONCURRENCY: usize = 6;

/// 安装/更新进度阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressStage {
    FetchingMetadata,
    Downloading,
    Verifying,
    Extracting,
    Validating,
    Configuring,
    Done,
}

/// 进度事件载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketProgress {
    pub stage: ProgressStage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
}

pub type ProgressSink<'a> = &'a (dyn Fn(MarketProgress) + Send + Sync);

fn emit(
    sink: Option<ProgressSink<'_>>,
    stage: ProgressStage,
    plugin_id: Option<&str>,
    message: impl Into<String>,
    percent: Option<u8>,
) {
    if let Some(cb) = sink {
        cb(MarketProgress {
            stage,
            plugin_id: plugin_id.map(str::to_string),
            message: message.into(),
            percent,
        });
    }
}

/// 安装来源类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallSourceKind {
    Market,
    Npm,
    Git,
    Local,
}

/// 市场索引 `@kotone-plugins/registry` 中的 `registry.json` 结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RegistryWire")]
pub struct RegistryIndex {
    pub version: u32,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub plugins: Vec<MarketPluginEntry>,
}

// 0.2.3 及以前只认识 plugins。两个索引来源共用同一反序列化入口。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryWire {
    version: u32,
    #[serde(default)]
    updated: String,
    #[serde(default)]
    plugins: Vec<MarketPluginEntry>,
    #[serde(default)]
    official_plugins: Vec<MarketPluginEntry>,
}

impl From<RegistryWire> for RegistryIndex {
    fn from(wire: RegistryWire) -> Self {
        let mut seen = std::collections::HashSet::new();
        let plugins = wire
            .plugins
            .into_iter()
            .filter(|entry| !is_migrated_plugin(&entry.id))
            .chain(
                wire.official_plugins
                    .into_iter()
                    .filter(|entry| is_migrated_plugin(&entry.id)),
            )
            .filter(|entry| seen.insert(entry.id.clone()))
            .collect();
        Self {
            version: wire.version,
            updated: wire.updated,
            plugins,
        }
    }
}

/// 市场索引中的单条插件元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketPluginEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub npm: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub kotone: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default, alias = "latest_zip_url")]
    pub latest_zip_url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// 结合本地安装状态后的市场插件展示项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketPluginStatus {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kotone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_zip_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    pub update_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<InstallSourceKind>,
}

/// `list_market` 的完整返回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketListResult {
    pub version: u32,
    pub updated: String,
    pub registry: String,
    pub plugins: Vec<MarketPluginStatus>,
}

/// 写入 `<KOTONE_HOME>/plugins/<id>/install.json` 的安装来源元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecord {
    pub id: String,
    pub source: InstallSourceKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npm_package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    pub installed_at: String,
}

/// 市场查询与安装选项。
#[derive(Debug, Clone, Default)]
pub struct MarketOptions {
    /// 实际运行的桌面版本。独立打包工具没有桌面上下文，不能拿 SDK 的版本代替。
    pub kotone_version: Option<String>,
    pub registry: Option<String>,
    pub fallback_registry: Option<String>,
    pub github_api_base: Option<String>,
    pub github_mirror: Option<String>,
    pub catalog_package: Option<String>,
    pub catalog_fallback_url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub sha256: Option<String>,
    /// 指定强制来源类型（如从市场安装时记录为 `Market`）。
    pub source_override: Option<InstallSourceKind>,
}

fn check_compatibility(id: &str, requirement: &str, options: &MarketOptions) -> Result<(), String> {
    if let Some(host) = options.kotone_version.as_deref() {
        if !crate::kotone_satisfies(requirement, host)? {
            return Err(format!(
                "插件 {id} 需要 Kotone {requirement}，当前版本为 {host}。请先更新 Kotone。"
            ));
        }
    }
    Ok(())
}

fn check_package(dir: &Path, options: &MarketOptions) -> Result<Manifest, String> {
    let manifest = check_dir(dir)?;
    check_compatibility(&manifest.id, &manifest.kotone, options)?;
    Ok(manifest)
}

impl MarketPluginEntry {
    fn check_compatibility(&self, options: &MarketOptions) -> Result<(), String> {
        if let Some(req) = self
            .kotone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            check_compatibility(&self.id, req, options)?;
        }
        if is_migrated_plugin(&self.id) {
            semver::Version::parse(&self.version)
                .map_err(|_| format!("市场没有指定 {} 的确切版本", self.id))?;
        }
        Ok(())
    }
}

/// 已解包并校验通过、等待原子切换进 `plugins/<id>/package` 的暂存安装结果。
pub struct PreparedInstall {
    pub manifest: Manifest,
    pub staging: PathBuf,
    pub source: InstallSourceKind,
    pub npm_package: Option<String>,
    pub registry: Option<String>,
    pub repo_url: Option<String>,
    pub integrity: Option<String>,
    pub sha256: Option<String>,
    pub command_override: Option<String>,
    pub args_override: Vec<String>,
}

impl Drop for PreparedInstall {
    fn drop(&mut self) {
        if self.staging.exists() {
            let _ = std::fs::remove_dir_all(&self.staging);
        }
    }
}

/// 安装或更新的最终结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketInstallOutcome {
    pub id: String,
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    pub source: InstallSourceKind,
    pub upgraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,
}

enum FetchError {
    Fetch(String),
    Verify(String),
}

impl From<FetchError> for String {
    fn from(err: FetchError) -> Self {
        match err {
            FetchError::Fetch(s) | FetchError::Verify(s) => s,
        }
    }
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("kotone-plugin-market/0.2")
        .timeout(HTTP_TIMEOUT)
        .build()
        .map_err(|e| format!("建不了 HTTP 客户端：{e}"))
}

fn clean_url_base(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

fn registry_candidates(options: &MarketOptions) -> Vec<String> {
    let primary = options
        .registry
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean_url_base)
        .unwrap_or_else(|| DEFAULT_NPM_REGISTRY.to_string());
    let mut list = vec![primary.clone()];
    if let Some(fb) = options
        .fallback_registry
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean_url_base)
    {
        if !list.contains(&fb) {
            list.push(fb);
        }
    } else if (primary != FALLBACK_NPM_REGISTRY && options.registry.is_none())
        || primary == DEFAULT_NPM_REGISTRY
    {
        list.push(FALLBACK_NPM_REGISTRY.to_string());
    }
    list
}

/// 将 npm 包名（含 `@scope/name`）编码为 registry URL 路径段。
pub fn encode_npm_name(name: &str) -> String {
    name.trim().replace('/', "%2F")
}

/// 解析 `@scope/name@version`、`name@version` 或 `npm:...`。
pub fn parse_npm_spec(spec: &str) -> Result<(String, Option<String>), String> {
    let raw = spec
        .trim()
        .strip_prefix("npm:")
        .unwrap_or(spec.trim())
        .trim();
    if raw.is_empty() {
        return Err("npm 包名不能为空".into());
    }
    if let Some(after_at) = raw.strip_prefix('@') {
        let Some((scope, rest)) = after_at.split_once('/') else {
            return Err(format!("npm 包名写法不对：{raw}"));
        };
        if scope.is_empty() || rest.is_empty() {
            return Err(format!("npm 包名写法不对：{raw}"));
        }
        if let Some((pkg, ver)) = rest.split_once('@') {
            if pkg.is_empty() || ver.trim().is_empty() {
                return Err(format!("npm 包名写法不对：{raw}"));
            }
            return Ok((format!("@{scope}/{pkg}"), Some(ver.trim().to_string())));
        }
        Ok((raw.to_string(), None))
    } else if let Some((pkg, ver)) = raw.split_once('@') {
        if pkg.is_empty() || ver.trim().is_empty() {
            return Err(format!("npm 包名写法不对：{raw}"));
        }
        Ok((pkg.to_string(), Some(ver.trim().to_string())))
    } else {
        Ok((raw.to_string(), None))
    }
}

/// 解析 GitHub 仓库地址（支持 `https://github.com/owner/repo`、`github:owner/repo`、`owner/repo`，可选 `@tag` 或 `/releases/tag/<tag>`）。
pub fn parse_github_repo(input: &str) -> Result<(String, String, Option<String>), String> {
    let mut s = input.trim();
    if let Some(rest) = s.strip_prefix("github:") {
        s = rest.trim();
    }
    if let Some(rest) = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
    {
        s = rest;
    } else if s.contains("://") {
        return Err(format!("只支持 GitHub 仓库地址：{input}"));
    }
    let s = s.trim_matches('/');
    let mut tag = None;
    let path_part = if let Some((repo_part, release_tag)) = s.split_once("/releases/tag/") {
        if !release_tag.trim().is_empty() {
            tag = Some(release_tag.trim().trim_end_matches('/').to_string());
        }
        repo_part
    } else if let Some((repo_part, at_tag)) = s.split_once('@') {
        if !at_tag.trim().is_empty() {
            tag = Some(at_tag.trim().to_string());
        }
        repo_part
    } else {
        s
    };
    let parts: Vec<&str> = path_part.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return Err(format!(
            "GitHub 地址要写成 https://github.com/<作者>/<仓库> 或 <作者>/<仓库>：{input}"
        ));
    }
    let owner = parts[0].trim();
    let repo = parts[1]
        .trim()
        .strip_suffix(".git")
        .unwrap_or(parts[1].trim());
    if owner.is_empty()
        || repo.is_empty()
        || owner.contains("..")
        || repo.contains("..")
        || owner.contains('\\')
        || repo.contains('\\')
    {
        return Err(format!("GitHub 仓库地址不合法：{input}"));
    }
    Ok((owner.to_string(), repo.to_string(), tag))
}

fn apply_mirror(url: &str, mirror: Option<&str>) -> String {
    let Some(prefix) = mirror.map(str::trim).filter(|m| !m.is_empty()) else {
        return url.to_string();
    };
    if url.starts_with(prefix) {
        return url.to_string();
    }
    if prefix.ends_with('/') {
        format!("{prefix}{url}")
    } else {
        format!("{prefix}/{url}")
    }
}

fn verify_sri_sha512(bytes: &[u8], expected_integrity: &str) -> Result<(), FetchError> {
    let trimmed = expected_integrity.trim();
    let Some(expected_b64) = trimmed.strip_prefix("sha512-") else {
        return Err(FetchError::Verify(format!(
            "npm dist.integrity 必须是 sha512-...，收到：{trimmed}"
        )));
    };
    let expected_raw = base64::engine::general_purpose::STANDARD
        .decode(expected_b64.trim())
        .map_err(|_| FetchError::Verify("npm dist.integrity 的 base64 编码不合法".into()))?;
    let actual_raw = Sha512::digest(bytes);
    if actual_raw.as_slice() != expected_raw.as_slice() {
        let actual_b64 = base64::engine::general_purpose::STANDARD.encode(actual_raw);
        return Err(FetchError::Verify(format!(
            "npm 包 SHA-512 校验失败：期望 {trimmed}，实际 sha512-{actual_b64}"
        )));
    }
    Ok(())
}

fn resolve_npm_version<'a>(
    packument: &'a Value,
    requested: Option<&str>,
) -> Result<(String, &'a Value), FetchError> {
    let versions = packument
        .get("versions")
        .and_then(Value::as_object)
        .ok_or_else(|| FetchError::Fetch("npm packument 缺少 versions 字段".into()))?;
    let dist_tags = packument.get("dist-tags").and_then(Value::as_object);

    let req = requested.map(str::trim).filter(|s| !s.is_empty());
    match req {
        None | Some("latest") => {
            let latest = dist_tags
                .and_then(|t| t.get("latest"))
                .and_then(Value::as_str)
                .ok_or_else(|| FetchError::Fetch("npm registry 缺少 dist-tags.latest".into()))?;
            let info = versions.get(latest).ok_or_else(|| {
                FetchError::Fetch(format!("npm registry 的 versions 里找不到 {latest}"))
            })?;
            Ok((latest.to_string(), info))
        }
        Some(target) => {
            if let Some(info) = versions.get(target) {
                return Ok((target.to_string(), info));
            }
            // 不能把精确版本当成 semver 的隐式 ^ 范围。镜像少了这一版就换源。
            if semver::Version::parse(target).is_ok() {
                return Err(FetchError::Fetch(format!(
                    "npm registry 里找不到版本 {target}"
                )));
            }
            if let Some(tagged) = dist_tags
                .and_then(|t| t.get(target))
                .and_then(Value::as_str)
            {
                if let Some(info) = versions.get(tagged) {
                    return Ok((tagged.to_string(), info));
                }
            }
            let ver_req = semver::VersionReq::parse(target)
                .map_err(|_| FetchError::Fetch(format!("npm registry 里找不到版本 {target}")))?;
            let mut matched: Vec<(semver::Version, &String, &Value)> = versions
                .iter()
                .filter_map(|(k, v)| {
                    let parsed = semver::Version::parse(k).ok()?;
                    ver_req.matches(&parsed).then_some((parsed, k, v))
                })
                .collect();
            matched.sort_by(|a, b| a.0.cmp(&b.0));
            matched
                .pop()
                .map(|(_, k, v)| (k.clone(), v))
                .ok_or_else(|| FetchError::Fetch(format!("没有满足 {target} 的版本")))
        }
    }
}

async fn download_bytes(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, FetchError> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| FetchError::Fetch(format!("请求失败（{url}）：{e}")))?;
    if !resp.status().is_success() {
        return Err(FetchError::Fetch(format!(
            "HTTP {}（{url}）",
            resp.status()
        )));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > max_bytes {
            return Err(FetchError::Verify(format!(
                "下载文件太大（{len} 字节，上限 {max_bytes}）"
            )));
        }
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| FetchError::Fetch(format!("读取响应失败（{url}）：{e}")))?;
    if bytes.len() > max_bytes {
        return Err(FetchError::Verify(format!(
            "下载文件太大（{} 字节，上限 {max_bytes}）",
            bytes.len()
        )));
    }
    Ok(bytes.to_vec())
}

struct NpmTarball {
    version: String,
    registry_used: String,
    integrity: String,
    bytes: Vec<u8>,
}

async fn fetch_npm_tarball_from(
    client: &reqwest::Client,
    registry: &str,
    package: &str,
    requested_version: Option<&str>,
    progress: Option<ProgressSink<'_>>,
    plugin_id: Option<&str>,
) -> Result<NpmTarball, FetchError> {
    let encoded = encode_npm_name(package);
    let url = format!("{registry}/{encoded}");
    emit(
        progress,
        ProgressStage::FetchingMetadata,
        plugin_id,
        format!("正在从 {registry} 获取 {package} 元数据…"),
        Some(15),
    );
    let resp = client
        .get(&url)
        .header(
            reqwest::header::ACCEPT,
            "application/vnd.npm.install-v1+json, application/json",
        )
        .send()
        .await
        .map_err(|e| FetchError::Fetch(format!("连不上 {registry}：{e}")))?;
    if !resp.status().is_success() {
        return Err(FetchError::Fetch(format!(
            "{registry} 返回 HTTP {}（{package}）",
            resp.status()
        )));
    }
    let packument: Value = resp
        .json()
        .await
        .map_err(|e| FetchError::Fetch(format!("解析 {registry} 的返回失败：{e}")))?;

    let (resolved_ver, ver_info) = resolve_npm_version(&packument, requested_version)?;
    let dist = ver_info
        .get("dist")
        .ok_or_else(|| FetchError::Fetch(format!("{package}@{resolved_ver} 缺少 dist 字段")))?;
    let tarball_url = dist
        .get("tarball")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| FetchError::Fetch(format!("{package}@{resolved_ver} 缺少 dist.tarball")))?;
    let integrity = dist
        .get("integrity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            FetchError::Verify(format!(
                "{package}@{resolved_ver} 缺少 dist.integrity（必须带 sha512 校验）"
            ))
        })?
        .to_string();

    emit(
        progress,
        ProgressStage::Downloading,
        plugin_id,
        format!("正在下载 {package}@{resolved_ver}…"),
        Some(40),
    );
    let bytes = download_bytes(client, tarball_url, MAX_TARBALL_BYTES).await?;

    emit(
        progress,
        ProgressStage::Verifying,
        plugin_id,
        "正在校验 SHA-512 完整性…",
        Some(60),
    );
    verify_sri_sha512(&bytes, &integrity)?;

    Ok(NpmTarball {
        version: resolved_ver,
        registry_used: registry.to_string(),
        integrity,
        bytes,
    })
}

async fn fetch_npm_tarball(
    package: &str,
    requested_version: Option<&str>,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
    plugin_id: Option<&str>,
) -> Result<NpmTarball, FetchError> {
    let client = http_client().map_err(FetchError::Fetch)?;
    let candidates = registry_candidates(options);
    let mut last_err = String::new();
    for reg in &candidates {
        match fetch_npm_tarball_from(
            &client,
            reg,
            package,
            requested_version,
            progress,
            plugin_id,
        )
        .await
        {
            Ok(tarball) => return Ok(tarball),
            Err(FetchError::Verify(why)) => return Err(FetchError::Verify(why)),
            Err(FetchError::Fetch(why)) => {
                last_err = why;
            }
        }
    }
    Err(FetchError::Fetch(if last_err.is_empty() {
        format!("下载 npm 包 {package} 失败")
    } else {
        last_err
    }))
}

fn sanitize_tar_rel_path(path: &Path) -> Result<PathBuf, String> {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.contains('\\') || s.contains('\0') {
                    return Err(format!("包内路径不合法：{}", path.display()));
                }
                parts.push(s.into_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("包内路径 {} 跳出了插件目录，不装", path.display()));
            }
        }
    }
    if parts.first().is_some_and(|p| p == "package") {
        parts.remove(0);
    }
    let mut rel = PathBuf::new();
    for p in parts {
        rel.push(p);
    }
    Ok(rel)
}

/// 解压 `.tgz`（去除顶层 `package/` 前缀，拦截路径穿越、符号链接与超大包）。
pub fn unpack_tgz_bytes(bytes: &[u8], dest_dir: &Path) -> Result<(), String> {
    let gz = GzDecoder::new(std::io::Cursor::new(bytes));
    let mut archive = tar::Archive::new(gz);
    let mut total: u64 = 0;
    let entries = archive.entries().map_err(|e| format!("解不开 .tgz：{e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("解不开 .tgz 条目：{e}"))?;
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            return Err("包里不允许符号链接或硬链接，不装".into());
        }
        let raw_path = entry
            .path()
            .map_err(|e| format!("读不了 .tgz 路径：{e}"))?
            .into_owned();
        let rel = sanitize_tar_rel_path(&raw_path)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dest_dir.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let size = entry.header().size().unwrap_or(0);
        total = total.saturating_add(size);
        if total > MAX_UNPACKED_BYTES {
            return Err("包解开太大了（超过 512 MB），不装".into());
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&target)
            .map_err(|e| format!("写不了 {}：{e}", target.display()))?;
        let written = std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("解出 {} 失败：{e}", target.display()))?;
        if written > MAX_UNPACKED_BYTES {
            return Err("包解开太大了（超过 512 MB），不装".into());
        }
    }
    Ok(())
}

fn read_registry_json_from_tgz(bytes: &[u8]) -> Result<RegistryIndex, String> {
    let gz = GzDecoder::new(std::io::Cursor::new(bytes));
    let mut archive = tar::Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|e| format!("解不开市场索引包：{e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("读市场索引条目失败：{e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let raw_path = entry
            .path()
            .map_err(|e| format!("读市场索引路径失败：{e}"))?
            .into_owned();
        let rel = sanitize_tar_rel_path(&raw_path)?;
        if rel == Path::new("registry.json") {
            let mut buf = String::new();
            entry
                .read_to_string(&mut buf)
                .map_err(|e| format!("读 registry.json 失败：{e}"))?;
            return serde_json::from_str::<RegistryIndex>(&buf)
                .map_err(|e| format!("registry.json 格式不对：{e}"));
        }
    }
    Err("市场索引包里没有 registry.json".into())
}

/// 从 `@kotone-plugins/registry` 拉取插件市场索引（支持国内镜像、回退 npmjs 及可选 GitHub raw 备用地址）。
pub async fn fetch_catalog(options: &MarketOptions) -> Result<(RegistryIndex, String), String> {
    let pkg = options
        .catalog_package
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(CATALOG_PACKAGE);
    match fetch_npm_tarball(pkg, None, options, None, None).await {
        Ok(tarball) => {
            let index = read_registry_json_from_tgz(&tarball.bytes)?;
            Ok((index, tarball.registry_used))
        }
        Err(FetchError::Verify(why)) => Err(why),
        Err(FetchError::Fetch(npm_err)) => {
            let fallback_url = options
                .catalog_fallback_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (options.catalog_fallback_url.is_none()
                        && options.registry.is_none()
                        && options.catalog_package.is_none())
                    .then_some(DEFAULT_CATALOG_FALLBACK_URL)
                });
            if let Some(fallback_url) = fallback_url {
                let client = http_client()?;
                let bytes = download_bytes(&client, fallback_url, 16 * 1024 * 1024)
                    .await
                    .map_err(String::from)?;
                let index: RegistryIndex = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("备用市场索引格式不对：{e}"))?;
                return Ok((index, fallback_url.to_string()));
            }
            Err(npm_err)
        }
    }
}

/// 读取 `<KOTONE_HOME>/plugins/<id>/install.json`。
pub fn read_install_record(home: &Path, id: &str) -> Option<InstallRecord> {
    let path = home.join("plugins").join(id).join(INSTALL_META_FILE);
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 读取本地已安装的插件版本（优先 `install.json`，其次 `package/plugin.toml`）。
pub fn installed_version_of(home: &Path, id: &str) -> Option<String> {
    if let Some(record) = read_install_record(home, id) {
        if !record.version.trim().is_empty() {
            return Some(record.version);
        }
    }
    let toml_path = home
        .join("plugins")
        .join(id)
        .join(PACKAGE_DIR)
        .join(crate::MANIFEST_FILE);
    let text = std::fs::read_to_string(toml_path).ok()?;
    let manifest = Manifest::from_toml(&text).ok()?;
    Some(manifest.version)
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    let l = latest.trim().trim_start_matches('v');
    let c = current.trim().trim_start_matches('v');
    match (semver::Version::parse(l), semver::Version::parse(c)) {
        (Ok(lv), Ok(cv)) => lv > cv,
        _ => l != c && !l.is_empty(),
    }
}

fn version_check_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("kotone-plugin-market/0.2")
        .timeout(VERSION_CHECK_TIMEOUT)
        .build()
        .map_err(|e| format!("建不了 HTTP 客户端：{e}"))
}

async fn fetch_npm_latest_version_from(
    client: &reqwest::Client,
    registry: &str,
    package: &str,
) -> Option<String> {
    let encoded = encode_npm_name(package);
    let url = format!("{registry}/{encoded}");
    let resp = client
        .get(&url)
        .header(
            reqwest::header::ACCEPT,
            "application/vnd.npm.install-v1+json, application/json",
        )
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let packument: Value = resp.json().await.ok()?;
    packument
        .get("dist-tags")
        .and_then(|t| t.get("latest"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn fetch_npm_latest_version(
    client: &reqwest::Client,
    package: &str,
    registries: &[String],
) -> Option<String> {
    for reg in registries {
        if let Some(ver) = fetch_npm_latest_version_from(client, reg, package).await {
            return Some(ver);
        }
    }
    None
}

fn version_check_registries(
    options: &MarketOptions,
    record: Option<&InstallRecord>,
) -> Vec<String> {
    let mut regs = registry_candidates(options);
    if options.registry.is_none() {
        if let Some(rec) = record {
            if let Some(rec_reg) = rec
                .registry
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(clean_url_base)
            {
                if rec.source == InstallSourceKind::Npm {
                    regs.retain(|r| r != &rec_reg);
                    regs.insert(0, rec_reg);
                } else if !regs.contains(&rec_reg) {
                    regs.push(rec_reg);
                }
            }
        }
    }
    regs
}

/// 列出插件市场条目；对已安装或目录未填版本号的插件直查 npm `dist-tags.latest`，再对比本地版本计算 `installed` / `installedVersion` / `updateAvailable`。
pub async fn list_market(home: &Path, options: &MarketOptions) -> Result<MarketListResult, String> {
    let (index, registry) = fetch_catalog(options).await?;

    struct LocalEntryMeta {
        entry: MarketPluginEntry,
        record: Option<InstallRecord>,
        installed_version: Option<String>,
        installed: bool,
    }

    let entries: Vec<LocalEntryMeta> = index
        .plugins
        .into_iter()
        .filter(|entry| entry.check_compatibility(options).is_ok())
        .map(|entry| {
            let record = read_install_record(home, &entry.id);
            let installed_version = record
                .as_ref()
                .map(|r| r.version.clone())
                .or_else(|| installed_version_of(home, &entry.id));
            let installed = installed_version.is_some();
            LocalEntryMeta {
                entry,
                record,
                installed_version,
                installed,
            }
        })
        .collect();

    let live_targets: Vec<(usize, String, Vec<String>)> = entries
        .iter()
        .enumerate()
        .filter_map(|(idx, meta)| {
            if is_migrated_plugin(&meta.entry.id)
                || (!meta.installed && !meta.entry.version.trim().is_empty())
            {
                return None;
            }
            let npm_pkg = meta
                .entry
                .npm
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    meta.record
                        .as_ref()
                        .and_then(|r| r.npm_package.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })?;
            let regs = version_check_registries(options, meta.record.as_ref());
            Some((idx, npm_pkg.to_string(), regs))
        })
        .collect();

    let mut live_versions: BTreeMap<usize, String> = BTreeMap::new();
    if !live_targets.is_empty() {
        if let Ok(client) = version_check_http_client() {
            let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(VERSION_CHECK_CONCURRENCY));
            let mut join_set = tokio::task::JoinSet::new();
            for (idx, pkg, regs) in live_targets {
                let client = client.clone();
                let sem = sem.clone();
                join_set.spawn(async move {
                    let _permit = sem.acquire_owned().await.ok()?;
                    let ver = fetch_npm_latest_version(&client, &pkg, &regs).await?;
                    Some((idx, ver))
                });
            }
            while let Some(joined) = join_set.join_next().await {
                if let Ok(Some((idx, ver))) = joined {
                    live_versions.insert(idx, ver);
                }
            }
        }
    }

    let plugins = entries
        .into_iter()
        .enumerate()
        .map(|(idx, meta)| {
            let version = match live_versions.get(&idx) {
                Some(live)
                    if meta.entry.version.trim().is_empty()
                        || is_newer_version(live, &meta.entry.version) =>
                {
                    live.clone()
                }
                _ => meta.entry.version,
            };
            let update_available = meta
                .installed_version
                .as_deref()
                .is_some_and(|cur| is_newer_version(&version, cur));
            let source = meta
                .record
                .map(|r| r.source)
                .or_else(|| meta.installed.then_some(InstallSourceKind::Local));
            MarketPluginStatus {
                id: meta.entry.id,
                name: meta.entry.name,
                description: meta.entry.description,
                author: meta.entry.author,
                npm: meta.entry.npm,
                repo: meta.entry.repo,
                version,
                kotone: meta.entry.kotone,
                icon: meta.entry.icon,
                tags: meta.entry.tags,
                homepage: meta.entry.homepage,
                latest_zip_url: meta.entry.latest_zip_url,
                sha256: meta.entry.sha256,
                installed: meta.installed,
                installed_version: meta.installed_version,
                update_available,
                source,
            }
        })
        .collect();
    Ok(MarketListResult {
        version: index.version,
        updated: index.updated,
        registry,
        plugins,
    })
}

/// 自动推断插件启动命令（显式覆盖 > `package.json` 的 `kotone.command`/`bin` > `<id>.exe` / `kotone-plugin-<id>.exe`）。
pub fn detect_startup_command(
    package_dir: &Path,
    id: &str,
    override_command: Option<&str>,
    override_args: &[String],
) -> Option<(String, Vec<String>)> {
    let resolve_cmd = |cmd: &str| -> String {
        let local = package_dir.join(cmd);
        if local.is_file() {
            local.to_string_lossy().into_owned()
        } else {
            cmd.to_string()
        }
    };

    if let Some(cmd) = override_command.map(str::trim).filter(|c| !c.is_empty()) {
        return Some((resolve_cmd(cmd), override_args.to_vec()));
    }

    let pkg_json_path = package_dir.join("package.json");
    if let Ok(text) = std::fs::read_to_string(&pkg_json_path) {
        if let Ok(pkg) = serde_json::from_str::<Value>(&text) {
            if let Some(kotone) = pkg.get("kotone").and_then(Value::as_object) {
                if let Some(cmd) = kotone
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let args: Vec<String> = kotone
                        .get("args")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    return Some((resolve_cmd(cmd), args));
                }
            }
            if let Some(bin) = pkg.get("bin") {
                let rel = match bin {
                    Value::String(s) => Some(s.trim().trim_start_matches("./").to_string()),
                    Value::Object(map) => map
                        .get(id)
                        .or_else(|| map.get(&format!("kotone-plugin-{id}")))
                        .or_else(|| map.values().next())
                        .and_then(Value::as_str)
                        .map(|s| s.trim().trim_start_matches("./").to_string()),
                    _ => None,
                };
                if let Some(rel) = rel.filter(|s| !s.is_empty()) {
                    let lower = rel.to_ascii_lowercase();
                    if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs")
                    {
                        return Some(("node".to_string(), vec![rel]));
                    }
                    return Some((resolve_cmd(&rel), Vec::new()));
                }
            }
        }
    }

    let candidates = [
        format!("{id}.exe"),
        format!("kotone-plugin-{id}.exe"),
        format!("bin/{id}.exe"),
        format!("bin/kotone-plugin-{id}.exe"),
        id.to_string(),
        format!("kotone-plugin-{id}"),
        format!("bin/{id}"),
        format!("bin/kotone-plugin-{id}"),
    ];
    for candidate in candidates {
        let full = package_dir.join(&candidate);
        if full.is_file() {
            return Some((full.to_string_lossy().into_owned(), Vec::new()));
        }
    }
    None
}

async fn prepare_npm_inner(
    package_spec: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, FetchError> {
    let (pkg_name, version_req) = parse_npm_spec(package_spec).map_err(FetchError::Verify)?;
    let tarball =
        fetch_npm_tarball(&pkg_name, version_req.as_deref(), options, progress, None).await?;

    let staging = staging_dir(&std::env::temp_dir().join("kotone-market-staging"))
        .map_err(FetchError::Verify)?;
    emit(
        progress,
        ProgressStage::Extracting,
        None,
        format!("正在解包 {pkg_name}@{}…", tarball.version),
        Some(72),
    );
    if let Err(why) = unpack_tgz_bytes(&tarball.bytes, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(FetchError::Verify(why));
    }
    emit(
        progress,
        ProgressStage::Validating,
        None,
        "正在按插件标准 0.2 检查插件包…",
        Some(84),
    );
    let manifest = match check_package(&staging, options) {
        Ok(m) => m,
        Err(why) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(FetchError::Verify(why));
        }
    };
    let sha256 = package::sha256_bytes(&tarball.bytes);
    Ok(PreparedInstall {
        manifest,
        staging,
        source: options.source_override.unwrap_or(InstallSourceKind::Npm),
        npm_package: Some(pkg_name),
        registry: Some(tarball.registry_used),
        repo_url: None,
        integrity: Some(tarball.integrity),
        sha256: Some(sha256),
        command_override: options.command.clone(),
        args_override: options.args.clone(),
    })
}

/// 准备从 npm 安装/更新（下载 + SHA-512 校验 + 解压 + `validate_path` 检查）。
pub async fn prepare_npm(
    package_spec: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, String> {
    prepare_npm_inner(package_spec, options, progress)
        .await
        .map_err(String::from)
}

/// 准备从 GitHub Releases 直装（解析仓库 -> 查 Release -> 下载 `.zip` 与 `.zip.sha256` -> 校验 -> 解包 -> 检查）。
pub async fn prepare_git(
    repo_input: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, String> {
    let (owner, repo, tag) = parse_github_repo(repo_input)?;
    let api_base = options
        .github_api_base
        .as_deref()
        .map(clean_url_base)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_API_BASE.to_string());
    let release_url = match &tag {
        Some(t) => format!("{api_base}/repos/{owner}/{repo}/releases/tags/{t}"),
        None => format!("{api_base}/repos/{owner}/{repo}/releases/latest"),
    };
    emit(
        progress,
        ProgressStage::FetchingMetadata,
        None,
        format!("正在获取 {owner}/{repo} 的 Release 信息…"),
        Some(15),
    );
    let client = http_client()?;
    let release_bytes = download_bytes(&client, &release_url, 4 * 1024 * 1024)
        .await
        .map_err(String::from)?;
    let release: Value = serde_json::from_slice(&release_bytes)
        .map_err(|e| format!("解析 GitHub Release 信息失败：{e}"))?;
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| "Release 里没有可下载的附件".to_string())?;

    let mut zip_assets: Vec<(&str, &str)> = assets
        .iter()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?;
            let url = a.get("browser_download_url")?.as_str()?;
            if name.to_ascii_lowercase().ends_with(".zip") {
                Some((name, url))
            } else {
                None
            }
        })
        .collect();
    if zip_assets.is_empty() {
        return Err(format!("{owner}/{repo} 的 Release 里没有 .zip 插件包"));
    }
    zip_assets.sort_by_key(|(name, _)| {
        let lower = name.to_ascii_lowercase();
        let repo_lower = repo.to_ascii_lowercase();
        if lower.starts_with(&format!("{repo_lower}-")) {
            0
        } else {
            1
        }
    });
    let (zip_name, zip_url) = zip_assets[0];
    let sha_name = format!("{zip_name}.sha256");
    let sha_url = assets
        .iter()
        .find_map(|a| {
            let name = a.get("name")?.as_str()?;
            (name == sha_name)
                .then(|| a.get("browser_download_url")?.as_str())
                .flatten()
        })
        .ok_or_else(|| {
            format!("Release 缺少校验文件 {sha_name}（按插件标准必须同时发布 .zip.sha256）")
        })?;

    let mirror = options.github_mirror.as_deref();
    let mirrored_sha_url = apply_mirror(sha_url, mirror);
    let mirrored_zip_url = apply_mirror(zip_url, mirror);

    emit(
        progress,
        ProgressStage::Downloading,
        None,
        format!("正在下载 {zip_name}…"),
        Some(40),
    );
    let sha_bytes = download_bytes(&client, &mirrored_sha_url, 64 * 1024)
        .await
        .map_err(String::from)?;
    let sha_text =
        String::from_utf8(sha_bytes).map_err(|_| format!("{sha_name} 不是有效的文本"))?;
    let expected_sha = sha_text
        .split_whitespace()
        .next()
        .map(str::to_ascii_lowercase)
        .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| format!("{sha_name} 里的 sha256 格式不对"))?;

    let zip_bytes = download_bytes(&client, &mirrored_zip_url, MAX_TARBALL_BYTES)
        .await
        .map_err(String::from)?;

    let mut prepared = prepare_zip_bytes(
        &zip_bytes,
        &expected_sha,
        options.source_override.unwrap_or(InstallSourceKind::Git),
        options,
        progress,
    )?;
    prepared.repo_url = Some(format!("https://github.com/{owner}/{repo}"));
    Ok(prepared)
}

async fn prepare_zip_url_inner(
    zip_url: &str,
    expected_sha256: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, FetchError> {
    let client = http_client().map_err(FetchError::Fetch)?;
    let url = apply_mirror(zip_url, options.github_mirror.as_deref());
    emit(
        progress,
        ProgressStage::Downloading,
        None,
        "正在下载插件 zip 包…",
        Some(40),
    );
    let zip_bytes = download_bytes(&client, &url, MAX_TARBALL_BYTES).await?;
    prepare_zip_bytes(
        &zip_bytes,
        expected_sha256,
        options.source_override.unwrap_or(InstallSourceKind::Market),
        options,
        progress,
    )
    .map_err(FetchError::Verify)
}

/// 准备从直接的 `.zip` URL 安装（用于市场索引带 `latestZipUrl` + `sha256` 的条目）。
pub async fn prepare_zip_url(
    zip_url: &str,
    expected_sha256: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, String> {
    prepare_zip_url_inner(zip_url, expected_sha256, options, progress)
        .await
        .map_err(String::from)
}

fn prepare_zip_bytes(
    zip_bytes: &[u8],
    expected_sha256: &str,
    source: InstallSourceKind,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, String> {
    emit(
        progress,
        ProgressStage::Verifying,
        None,
        "正在校验 SHA-256…",
        Some(60),
    );
    let expected = expected_sha256.trim().to_ascii_lowercase();
    let actual = package::sha256_bytes(zip_bytes);
    if actual != expected {
        return Err(format!(
            "sha256 对不上：应该是 {expected}，下载到的是 {actual}"
        ));
    }

    let staging_root = std::env::temp_dir().join("kotone-market-staging");
    let tmp_zip_dir = staging_dir(&staging_root)?;
    let tmp_zip = tmp_zip_dir.join("plugin.zip");
    if let Err(e) = std::fs::write(&tmp_zip, zip_bytes) {
        let _ = std::fs::remove_dir_all(&tmp_zip_dir);
        return Err(format!("写入临时 zip 失败：{e}"));
    }
    let staging = staging_dir(&staging_root)?;
    emit(
        progress,
        ProgressStage::Extracting,
        None,
        "正在解压插件包…",
        Some(75),
    );
    let unzip_res = unzip(&tmp_zip, &staging);
    let _ = std::fs::remove_dir_all(&tmp_zip_dir);
    if let Err(why) = unzip_res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(why);
    }

    emit(
        progress,
        ProgressStage::Validating,
        None,
        "正在按插件标准 0.2 检查插件包…",
        Some(85),
    );
    let manifest = match check_package(&staging, options) {
        Ok(m) => m,
        Err(why) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(why);
        }
    };

    Ok(PreparedInstall {
        manifest,
        staging,
        source,
        npm_package: None,
        registry: None,
        repo_url: None,
        integrity: None,
        sha256: Some(actual),
        command_override: options.command.clone(),
        args_override: options.args.clone(),
    })
}

/// 准备从本地文件夹或 `.zip` 安装。
pub fn prepare_local(
    src: &Path,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, String> {
    let staging_root = std::env::temp_dir().join("kotone-market-staging");
    if src.is_dir() {
        emit(
            progress,
            ProgressStage::Validating,
            None,
            "正在检查本地插件目录…",
            Some(50),
        );
        let manifest = check_package(src, options)?;
        let staging = staging_dir(&staging_root)?;
        emit(
            progress,
            ProgressStage::Extracting,
            Some(&manifest.id),
            "正在复制插件文件…",
            Some(75),
        );
        if let Err(why) = copy_dir(src, &staging) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(why);
        }
        return Ok(PreparedInstall {
            manifest,
            staging,
            source: options.source_override.unwrap_or(InstallSourceKind::Local),
            npm_package: None,
            registry: None,
            repo_url: None,
            integrity: None,
            sha256: None,
            command_override: options.command.clone(),
            args_override: options.args.clone(),
        });
    }

    let is_zip = src
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if !src.is_file() || !is_zip {
        return Err(format!("{} 不是插件文件夹，也不是 .zip", src.display()));
    }
    let expected = options
        .sha256
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .or_else(|| sidecar(src))
        .ok_or_else(|| {
            format!(
                "装 zip 要校验 sha256：给出它的 sha256，或者在旁边放 {}.sha256",
                src.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
    emit(
        progress,
        ProgressStage::Verifying,
        None,
        "正在校验 SHA-256…",
        Some(40),
    );
    let actual = sha256_of(src)?;
    if actual != expected {
        return Err(format!(
            "sha256 对不上：应该是 {expected}，这个文件是 {actual}（下载坏了，或者不是那一个包）"
        ));
    }
    let staging = staging_dir(&staging_root)?;
    emit(
        progress,
        ProgressStage::Extracting,
        None,
        "正在解压插件包…",
        Some(70),
    );
    if let Err(why) = unzip(src, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(why);
    }
    emit(
        progress,
        ProgressStage::Validating,
        None,
        "正在按插件标准 0.2 检查插件包…",
        Some(85),
    );
    let manifest = match check_package(&staging, options) {
        Ok(m) => m,
        Err(why) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(why);
        }
    };
    Ok(PreparedInstall {
        manifest,
        staging,
        source: options.source_override.unwrap_or(InstallSourceKind::Local),
        npm_package: None,
        registry: None,
        repo_url: None,
        integrity: None,
        sha256: Some(actual),
        command_override: options.command.clone(),
        args_override: options.args.clone(),
    })
}

fn format_utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Howard Hinnant civil-from-days 算法：零额外依赖格式化 ISO-8601 UTC 时间戳
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// CLI 等无需验收运行状态的调用者直接提交。
pub fn commit_prepared(
    home: &Path,
    prepared: PreparedInstall,
    progress: Option<ProgressSink<'_>>,
) -> Result<MarketInstallOutcome, String> {
    Ok(begin_install(home, prepared, progress)?.commit(progress))
}

/// 供桌面端重载和握手。确认后才移除旧包；主动回滚可报告文件恢复错误。
#[must_use = "未确认的安装会自动回滚"]
pub struct PendingInstall {
    pub outcome: MarketInstallOutcome,
    guard: package::SwapGuard,
}

impl PendingInstall {
    pub fn commit(self, progress: Option<ProgressSink<'_>>) -> MarketInstallOutcome {
        self.guard.commit();
        emit(
            progress,
            ProgressStage::Done,
            Some(&self.outcome.id),
            format!("已安装 {} {}", self.outcome.name, self.outcome.version),
            Some(100),
        );
        self.outcome
    }

    pub fn rollback(self) -> Result<(), String> {
        self.guard.rollback()
    }
}

/// 切换同盘暂存包，保留旧包、启动配置、安装记录和工具缓存，直到调用者确认。
pub fn begin_install(
    home: &Path,
    mut prepared: PreparedInstall,
    progress: Option<ProgressSink<'_>>,
) -> Result<PendingInstall, String> {
    let id = prepared.manifest.id.clone();
    check_id(&id)?;
    let plugins_dir = home.join("plugins");
    let plugin_root = plugins_dir.join(&id);
    std::fs::create_dir_all(&plugin_root)
        .map_err(|e| format!("建不了 {}：{e}", plugin_root.display()))?;

    let previous_version = installed_version_of(home, &id);
    // 镜像滞后或重放旧目录不能让已安装的官方包被降级。显式从本地恢复签名包仍可用。
    if is_migrated_plugin(&id)
        && prepared.source != InstallSourceKind::Local
        && previous_version
            .as_deref()
            .is_some_and(|old| is_newer_version(old, &prepared.manifest.version))
    {
        return Err(format!(
            "市场里的 {id} 版本低于已安装版本，请稍后再检查更新"
        ));
    }
    let target = plugin_root.join(PACKAGE_DIR);
    let upgraded = target.exists();

    emit(
        progress,
        ProgressStage::Configuring,
        Some(&id),
        "正在写入插件包与启动配置…",
        Some(92),
    );

    // 先将暂存目录移到同盘 `plugins/` 下，避免跨盘 `rename` 失败
    let same_fs_staging = staging_dir(&plugins_dir)?;
    let staging = std::mem::replace(&mut prepared.staging, PathBuf::new());
    if std::fs::rename(&staging, &same_fs_staging).is_err() {
        if let Err(why) = copy_dir(&staging, &same_fs_staging) {
            let _ = std::fs::remove_dir_all(&staging);
            let _ = std::fs::remove_dir_all(&same_fs_staging);
            return Err(why);
        }
        let _ = std::fs::remove_dir_all(&staging);
    }

    let (installed, mut guard) = finish_with_backup(
        same_fs_staging,
        target,
        prepared.manifest.clone(),
        prepared.sha256.clone(),
    )?;

    let migrated = is_migrated_plugin(&id);
    let detected = if migrated {
        Some((
            official::executable(&installed.dir, &id)
                .to_string_lossy()
                .into_owned(),
            vec![],
        ))
    } else {
        detect_startup_command(
            &installed.dir,
            &id,
            prepared.command_override.as_deref(),
            &prepared.args_override,
        )
    };

    // 更新 mcp.json（保留已有条目里的 env / cwd；仅更新 command/args 或新增条目）
    let mcp_path = McpFile::path(home);
    let mut mcp_file = McpFile::load(&mcp_path)?;
    let original_mcp = mcp_file.clone();
    if migrated {
        // 不继承旧同名配置中的 cwd、env、参数等。
        mcp_file.remove(&id);
    }
    let existing_entry = mcp_file.entry(&id).cloned();
    let final_cmd_args = if let Some((cmd, args)) = detected {
        let spec = if let (Some(Value::Object(existing)), None) =
            (&existing_entry, prepared.command_override.as_deref())
        {
            let mut next = existing.clone();
            next.insert("command".into(), json!(cmd));
            if args.is_empty() {
                next.remove("args");
            } else {
                next.insert("args".into(), json!(args));
            }
            ServerSpec::parse(&Value::Object(next))?
        } else {
            let mut obj = serde_json::Map::new();
            obj.insert("command".into(), json!(cmd));
            if !args.is_empty() {
                obj.insert("args".into(), json!(args));
            }
            ServerSpec::parse(&Value::Object(obj))?
        };
        mcp_file.set(&id, &spec);
        if mcp_file != original_mcp {
            guard.remember_file(&mcp_path, Some(mcp_file.to_text().into_bytes()))?;
            mcp_file.save(&mcp_path)?;
        }
        Some((cmd, args))
    } else if let Some(existing) = existing_entry
        .as_ref()
        .and_then(|e| ServerSpec::parse(e).ok())
    {
        match existing.launch {
            crate::host::third_party::SpecLaunch::Stdio { command, args, .. } => {
                Some((command, args))
            }
            crate::host::third_party::SpecLaunch::Http { url, .. } => Some((url, Vec::new())),
        }
    } else {
        None
    };

    // 写 install.json
    let record = InstallRecord {
        id: id.clone(),
        source: prepared.source,
        npm_package: prepared.npm_package.clone(),
        registry: prepared.registry.clone(),
        repo_url: prepared.repo_url.clone(),
        version: installed.manifest.version.clone(),
        integrity: prepared.integrity.clone(),
        sha256: installed.sha256.clone(),
        command: final_cmd_args.as_ref().map(|(c, _)| c.clone()),
        args: final_cmd_args
            .as_ref()
            .map(|(_, a)| a.clone())
            .unwrap_or_default(),
        installed_at: format_utc_now(),
    };
    let meta_path = plugin_root.join(INSTALL_META_FILE);
    let meta_tmp = plugin_root.join(format!("{INSTALL_META_FILE}.tmp"));
    let meta_json = serde_json::to_string_pretty(&record)
        .map_err(|e| format!("序列化 install.json 失败：{e}"))?;
    let meta_bytes = format!("{meta_json}\n").into_bytes();
    guard.remember_file(&meta_path, Some(meta_bytes.clone()))?;
    std::fs::write(&meta_tmp, meta_bytes)
        .map_err(|e| format!("写不了 {}：{e}", meta_tmp.display()))?;
    std::fs::rename(&meta_tmp, &meta_path).map_err(|e| {
        let _ = std::fs::remove_file(&meta_tmp);
        format!("写不了 {}：{e}", meta_path.display())
    })?;

    if upgraded {
        let cache = plugin_root.join(CACHE_FILE);
        guard.remember_file(&cache, None)?;
        if cache.exists() {
            std::fs::remove_file(&cache).map_err(|e| format!("无法清除旧工具缓存：{e}"))?;
        }
    }

    let outcome = MarketInstallOutcome {
        id,
        name: installed.manifest.name,
        version: installed.manifest.version,
        dir: installed.dir,
        source: prepared.source,
        upgraded,
        previous_version,
        command: final_cmd_args.as_ref().map(|(c, _)| c.clone()),
        args: final_cmd_args.map(|(_, a)| a).unwrap_or_default(),
        sha256: installed.sha256,
        integrity: prepared.integrity.clone(),
    };
    Ok(PendingInstall { outcome, guard })
}

/// 从 npm 包安装或更新。
pub async fn install_from_npm(
    home: &Path,
    package_spec: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<MarketInstallOutcome, String> {
    let prepared = prepare_npm(package_spec, options, progress).await?;
    commit_prepared(home, prepared, progress)
}

/// 从 GitHub 仓库 Releases 直装或更新。
pub async fn install_from_git(
    home: &Path,
    repo_input: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<MarketInstallOutcome, String> {
    let prepared = prepare_git(repo_input, options, progress).await?;
    commit_prepared(home, prepared, progress)
}

/// 从本地文件夹或 `.zip` 安装或更新。
pub fn install_from_local(
    home: &Path,
    src: &Path,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<MarketInstallOutcome, String> {
    let prepared = prepare_local(src, options, progress)?;
    commit_prepared(home, prepared, progress)
}

/// 准备从插件市场索引中的某个插件安装/更新。
pub async fn prepare_from_market(
    id: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, String> {
    emit(
        progress,
        ProgressStage::FetchingMetadata,
        Some(id),
        format!("正在插件市场查找 {id}…"),
        Some(10),
    );
    let (index, _) = fetch_catalog(options).await?;
    let entry = index
        .plugins
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("插件市场里找不到 {id}"))?;
    entry.check_compatibility(options)?;
    let pinned = is_migrated_plugin(id);
    let checked = |prepared: PreparedInstall| {
        let manifest = &prepared.manifest;
        if manifest.id != id {
            return Err(format!("要安装的是 {id}，下载到的却是 {}", manifest.id));
        }
        if pinned && manifest.version != entry.version {
            return Err(format!(
                "市场指定 {id} {}，下载到的是 {}",
                entry.version, manifest.version
            ));
        }
        Ok(prepared)
    };

    let mut opts = options.clone();
    opts.source_override = Some(InstallSourceKind::Market);
    let repo_opt = entry
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut last_fetch_err: Option<String> = None;

    if let Some(npm_pkg) = entry
        .npm
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let spec = if pinned {
            format!("{}@{}", parse_npm_spec(npm_pkg)?.0, entry.version)
        } else {
            npm_pkg.to_string()
        };
        match prepare_npm_inner(&spec, &opts, progress).await {
            Ok(mut prepared) => {
                if prepared.repo_url.is_none() {
                    prepared.repo_url = repo_opt;
                }
                return checked(prepared);
            }
            Err(FetchError::Verify(why)) => return Err(why),
            Err(FetchError::Fetch(why)) => {
                last_fetch_err = Some(why);
            }
        }
    }
    if let (Some(zip_url), Some(sha)) = (
        entry
            .latest_zip_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        entry
            .sha256
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        match prepare_zip_url_inner(zip_url, sha, &opts, progress).await {
            Ok(mut prepared) => {
                if prepared.repo_url.is_none() {
                    prepared.repo_url = repo_opt;
                }
                return checked(prepared);
            }
            Err(FetchError::Verify(why)) => return Err(why),
            Err(FetchError::Fetch(why)) => {
                last_fetch_err = Some(why);
            }
        }
    }
    if let Some(repo) = repo_opt.as_deref() {
        let repo = if pinned {
            let (owner, name, _) = parse_github_repo(repo)?;
            format!("{owner}/{name}@v{}", entry.version)
        } else {
            repo.to_string()
        };
        return checked(prepare_git(&repo, &opts, progress).await?);
    }
    Err(last_fetch_err.unwrap_or_else(|| format!("插件 {id} 在市场索引里没有可用的下载来源")))
}

/// 从插件市场安装。
pub async fn install_from_market(
    home: &Path,
    id: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<MarketInstallOutcome, String> {
    let prepared = prepare_from_market(id, options, progress).await?;
    commit_prepared(home, prepared, progress)
}

/// 准备更新已安装插件（根据 `install.json` 的来源或回查市场索引）。
pub async fn prepare_upgrade(
    home: &Path,
    id: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<PreparedInstall, String> {
    if is_migrated_plugin(id) {
        // 从本地或 npm 直接装过也要服从官方目录，不能从 latest 越过该宿主支持的版本。
        return prepare_from_market(id, options, progress).await;
    }
    let mut opts = options.clone();
    if let Some(record) = read_install_record(home, id) {
        if opts.command.is_none() {
            opts.command = record.command.clone();
            opts.args = record.args.clone();
        }
        match record.source {
            InstallSourceKind::Market => {
                return prepare_from_market(id, &opts, progress).await;
            }
            InstallSourceKind::Npm => {
                if opts.registry.is_none() {
                    opts.registry = record.registry.clone();
                }
                let pkg = record
                    .npm_package
                    .as_deref()
                    .ok_or_else(|| format!("{id} 的 install.json 缺少 npmPackage"))?;
                opts.source_override = Some(InstallSourceKind::Npm);
                return prepare_npm(pkg, &opts, progress).await;
            }
            InstallSourceKind::Git => {
                let repo = record
                    .repo_url
                    .as_deref()
                    .ok_or_else(|| format!("{id} 的 install.json 缺少 repoUrl"))?;
                opts.source_override = Some(InstallSourceKind::Git);
                return prepare_git(repo, &opts, progress).await;
            }
            InstallSourceKind::Local => {
                return prepare_from_market(id, &opts, progress).await.map_err(|_| {
                    format!("插件 {id} 是从本地安装的，且不在插件市场里，请重新指定安装包路径")
                });
            }
        }
    }
    prepare_from_market(id, &opts, progress).await
}

/// 更新已安装插件（含备份与失败回滚）。
pub async fn upgrade_plugin(
    home: &Path,
    id: &str,
    options: &MarketOptions,
    progress: Option<ProgressSink<'_>>,
) -> Result<MarketInstallOutcome, String> {
    let prepared = prepare_upgrade(home, id, options, progress).await?;
    if prepared.manifest.id != id {
        return Err(format!(
            "更新包的插件 id（{}）和目标（{id}）对不上",
            prepared.manifest.id
        ));
    }
    commit_prepared(home, prepared, progress)
}

/// 卸载插件：清理 `package/`、`install.json`、`cache/`、`remote-cache.json`，并从 `mcp.json` 移除（保留 `data/` 和 `logs/`）。
pub fn uninstall_plugin(home: &Path, id: &str) -> Result<(), String> {
    check_id(id)?;
    let plugin_dir = home.join("plugins").join(id);
    let _ = std::fs::remove_dir_all(plugin_dir.join(PACKAGE_DIR));
    let _ = std::fs::remove_file(plugin_dir.join(INSTALL_META_FILE));
    let _ = std::fs::remove_dir_all(plugin_dir.join("cache"));
    let _ = std::fs::remove_file(plugin_dir.join(CACHE_FILE));

    let mcp_path = McpFile::path(home);
    let mut file = McpFile::load(&mcp_path)?;
    if file.remove(id) {
        file.save(&mcp_path)?;
    }
    Ok(())
}

/// 自动识别 CLI/通用来源字符串是市场插件 id、本地路径、npm 包还是 GitHub 仓库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectedSource {
    Market(String),
    Local(PathBuf),
    Npm(String),
    Git(String),
}

pub fn detect_source_kind(source: &str) -> DetectedSource {
    let trimmed = source.trim();
    if let Some(id) = trimmed.strip_prefix("market:") {
        return DetectedSource::Market(id.trim().to_string());
    }
    if trimmed.starts_with("npm:") {
        return DetectedSource::Npm(trimmed.to_string());
    }
    let path = Path::new(trimmed);
    if path.exists() {
        return DetectedSource::Local(path.to_path_buf());
    }
    if trimmed.starts_with('@') && trimmed.contains('/') {
        return DetectedSource::Npm(trimmed.to_string());
    }
    if trimmed.starts_with("https://github.com/")
        || trimmed.starts_with("http://github.com/")
        || trimmed.starts_with("github:")
    {
        return DetectedSource::Git(trimmed.to_string());
    }
    // `<owner>/<repo>` 简写（排除带扩展名如 .zip / .toml 或 Windows 盘符/反斜杠的路径）
    if !trimmed.contains('\\')
        && !trimmed.contains(':')
        && !trimmed.starts_with('.')
        && !trimmed.to_ascii_lowercase().ends_with(".zip")
        && !trimmed.to_ascii_lowercase().ends_with(".toml")
        && trimmed.split('/').filter(|p| !p.is_empty()).count() == 2
    {
        return DetectedSource::Git(trimmed.to_string());
    }
    if !trimmed.is_empty()
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return DetectedSource::Market(trimmed.to_string());
    }
    DetectedSource::Local(path.to_path_buf())
}

/// 为 `plugin pack` 生成或更新 `<dir>/package.json`。
pub fn ensure_npm_package_json(
    dir: &Path,
    manifest: &Manifest,
    scope: &str,
    command: Option<&str>,
) -> Result<PathBuf, String> {
    let scope = scope.trim().trim_end_matches('/');
    let pkg_name = if scope.is_empty() {
        manifest.id.clone()
    } else {
        format!("{scope}/{}", manifest.id)
    };
    let path = dir.join("package.json");
    let mut root: serde_json::Map<String, Value> = if path.is_file() {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("读不了 {}：{e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{} 不是合法 JSON：{e}", path.display()))?
    } else {
        serde_json::Map::new()
    };

    root.insert("name".into(), json!(pkg_name));
    root.insert("version".into(), json!(manifest.version));
    if !manifest.description.is_empty() {
        root.insert("description".into(), json!(manifest.description));
    } else {
        root.entry("description")
            .or_insert_with(|| json!(manifest.name));
    }
    root.entry("license").or_insert_with(|| json!("MIT"));
    let mut kotone = root
        .get("kotone")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    kotone.insert("id".into(), json!(manifest.id));
    if let Some(cmd) = command.map(str::trim).filter(|c| !c.is_empty()) {
        kotone.insert("command".into(), json!(cmd));
    } else if !kotone.contains_key("command") {
        let fallback_cmd = [
            format!("{}.exe", manifest.id),
            format!("kotone-plugin-{}.exe", manifest.id),
            format!("bin/{}.exe", manifest.id),
            format!("bin/kotone-plugin-{}.exe", manifest.id),
        ]
        .into_iter()
        .find(|rel| dir.join(rel).is_file());
        if let Some(cmd) = fallback_cmd {
            kotone.insert("command".into(), json!(cmd));
        }
    }
    kotone.entry("args").or_insert_with(|| json!([]));
    let resolved_cmd = kotone
        .get("command")
        .and_then(Value::as_str)
        .map(|s| s.trim().replace('\\', "/"))
        .filter(|s| !s.is_empty());
    root.insert("kotone".into(), Value::Object(kotone));

    root.entry("files").or_insert_with(|| {
        let mut files = vec![
            "plugin.toml".to_string(),
            "README.md".to_string(),
            "messages".to_string(),
            "skills".to_string(),
            "automations".to_string(),
            "app".to_string(),
            "bin".to_string(),
        ];
        if let Some(cmd) = resolved_cmd {
            let trimmed = cmd.trim_start_matches("./");
            let covered = files
                .iter()
                .any(|f| trimmed == f || trimmed.starts_with(&format!("{f}/")));
            if !covered && dir.join(trimmed).is_file() {
                files.push(trimmed.to_string());
            }
        }
        Value::Array(files.into_iter().map(Value::String).collect())
    });

    let mut text = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|e| format!("序列化 package.json 失败：{e}"))?;
    text.push('\n');
    std::fs::write(&path, text).map_err(|e| format!("写不了 {}：{e}", path.display()))?;
    Ok(path)
}

/// 兼容 `BTreeMap` 使用（保留导出用于内部检查）
#[allow(dead_code)]
fn _keep_btreemap(_: BTreeMap<String, String>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::convert::Infallible;
    use std::io::Write;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use tokio::net::TcpListener;

    struct BytesBody(Option<hyper::body::Bytes>);

    impl hyper::body::Body for BytesBody {
        type Data = hyper::body::Bytes;
        type Error = Infallible;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
            Poll::Ready(
                self.0
                    .take()
                    .filter(|b| !b.is_empty())
                    .map(|b| Ok(hyper::body::Frame::data(b))),
            )
        }
    }

    const SAMPLE_MANIFEST_V1: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "demo-market"
name = "示例市场插件"
version = "0.2.0"
description = "测试用"
"#;

    const SAMPLE_MANIFEST_V2: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "demo-market"
name = "示例市场插件"
version = "0.3.0"
description = "测试用 v2"
"#;

    fn make_tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut tar = tar::Builder::new(&mut gz);
            for (name, data) in files {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, *name, *data).unwrap();
            }
            tar.finish().unwrap();
        }
        gz.finish().unwrap()
    }

    fn make_zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            for (name, data) in files {
                zip.start_file(*name, options).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        buf.into_inner()
    }

    fn sri_sha512(bytes: &[u8]) -> String {
        let digest = Sha512::digest(bytes);
        format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode(digest)
        )
    }

    type MockRoutes = Arc<Mutex<BTreeMap<String, (u16, Vec<u8>, &'static str)>>>;

    async fn spawn_mock_server(routes: MockRoutes) -> String {
        spawn_mock_server_with_hits(routes, None).await
    }

    async fn spawn_mock_server_with_hits(
        routes: MockRoutes,
        hits: Option<Arc<Mutex<BTreeMap<String, usize>>>>,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let routes = routes.clone();
                let hits = hits.clone();
                tokio::spawn(async move {
                    let io = hyper_util::rt::TokioIo::new(stream);
                    let svc = hyper::service::service_fn(
                        move |req: hyper::Request<hyper::body::Incoming>| {
                            let routes = routes.clone();
                            let hits = hits.clone();
                            async move {
                                let path = req.uri().path().to_string();
                                if let Some(counter) = hits.as_ref() {
                                    *counter.lock().unwrap().entry(path.clone()).or_insert(0) += 1;
                                }
                                let hit = routes.lock().unwrap().get(&path).cloned();
                                let (status, body, ct) =
                                    hit.unwrap_or((404, b"not found".to_vec(), "text/plain"));
                                let resp = hyper::Response::builder()
                                    .status(status)
                                    .header("content-type", ct)
                                    .body(BytesBody(Some(hyper::body::Bytes::from(body))))
                                    .unwrap();
                                Ok::<_, Infallible>(resp)
                            }
                        },
                    );
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(io, svc)
                        .await;
                });
            }
        });
        format!("http://127.0.0.1:{}", addr.port())
    }

    #[test]
    fn desktop_checks_manifest_before_swapping_even_when_catalog_has_no_requirement() {
        let dir = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let opts = MarketOptions {
            kotone_version: Some("0.2.4-rc.1".into()),
            ..Default::default()
        };
        let manifest = dir.path().join("plugin.toml");
        std::fs::write(&manifest, SAMPLE_MANIFEST_V1.replace(">=0.2", ">=0.2.4")).unwrap();
        let installed = install_from_local(home.path(), dir.path(), &opts, None).unwrap();
        let incompatible = SAMPLE_MANIFEST_V2.replace(">=0.2", ">=0.2.5");
        std::fs::write(manifest, &incompatible).unwrap();
        let err = install_from_local(home.path(), dir.path(), &opts, None).unwrap_err();
        assert!(err.contains("0.2.5") && err.contains("0.2.4-rc.1"), "{err}");
        let zip = make_zip_bytes(&[("plugin.toml", incompatible.as_bytes())]);
        assert!(prepare_zip_bytes(
            &zip,
            &package::sha256_bytes(&zip),
            InstallSourceKind::Market,
            &opts,
            None
        )
        .is_err());
        assert_eq!(
            installed_version_of(home.path(), &installed.id).as_deref(),
            Some("0.2.0")
        );
    }

    #[test]
    fn failed_activation_restores_the_package_mcp_receipt_and_cache() {
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("plugin.toml");
        let mut opts = MarketOptions {
            command: Some("old.exe".into()),
            ..Default::default()
        };
        std::fs::write(&manifest, SAMPLE_MANIFEST_V1).unwrap();
        std::fs::write(dir.path().join("old.exe"), b"old").unwrap();
        install_from_local(home.path(), dir.path(), &opts, None).unwrap();
        let root = home.path().join("plugins/demo-market");
        let mcp = McpFile::path(home.path());
        let before = std::fs::read(&mcp).unwrap();
        let record = std::fs::read(root.join(INSTALL_META_FILE)).unwrap();
        std::fs::write(root.join(CACHE_FILE), b"old").unwrap();
        std::fs::write(manifest, SAMPLE_MANIFEST_V2).unwrap();
        std::fs::write(dir.path().join("new.exe"), b"new").unwrap();
        opts.command = Some("new.exe".into());
        let next = prepare_local(dir.path(), &opts, None).unwrap();
        let pending = begin_install(home.path(), next, None).unwrap();
        assert!(pending.outcome.upgraded);
        assert_ne!(std::fs::read(&mcp).unwrap(), before);
        assert!(root.join("package/new.exe").exists());
        std::fs::write(root.join(CACHE_FILE), b"new").unwrap();
        pending.rollback().unwrap();
        assert!(!root.join("package/new.exe").exists());
        assert_eq!(std::fs::read(&mcp).unwrap(), before);
        assert_eq!(std::fs::read(root.join(INSTALL_META_FILE)).unwrap(), record);
        assert_eq!(std::fs::read(root.join(CACHE_FILE)).unwrap(), b"old");
    }

    #[tokio::test]
    async fn official_index_is_deduplicated_compatible_and_pinned_even_when_npm_is_newer() {
        let routes = Arc::new(Mutex::new(BTreeMap::new()));
        let hits = Arc::new(Mutex::new(BTreeMap::new()));
        let base = spawn_mock_server_with_hits(routes.clone(), Some(hits.clone())).await;
        let home = tempfile::tempdir().unwrap();
        let installed = home.path().join("plugins/cs2/package");
        std::fs::create_dir_all(&installed).unwrap();
        let manifest = SAMPLE_MANIFEST_V1.replace("demo-market", "cs2");
        std::fs::write(installed.join("plugin.toml"), &manifest).unwrap();
        let catalog = json!({
            "version": 1,
            "plugins": [{"id":"cs2", "name":"shadow", "version":"9.9.9"}],
            "officialPlugins": [
                {"id":"cs2", "name":"CS2", "version":"0.2.0", "npm":"@kotone-plugins/cs2", "kotone":">=0.2.4"},
                {"id":"cs2", "name":"duplicate", "version":"9.9.9"},
                {"id":"other", "name":"unregistered", "version":"1.0.0"},
                {"id":"genshin", "name":"原神", "version":"0.2.1", "kotone":">=0.3.0"}
            ]
        }).to_string();
        let tgz = make_tgz(&[("package/registry.json", catalog.as_bytes())]);
        let tar_index = read_registry_json_from_tgz(&tgz).unwrap();
        assert_eq!(tar_index.plugins.len(), 2);
        let package = make_tgz(&[("package/plugin.toml", manifest.as_bytes())]);
        let packument = json!({
            "dist-tags": {"latest":"0.2.1"},
            "versions": {
                "0.2.0":{"dist":{"tarball":format!("{base}/pinned.tgz"),"integrity":sri_sha512(&package)}},
                "0.2.1":{"dist":{"tarball":format!("{base}/newer.tgz"),"integrity":sri_sha512(&package)}}
            }
        });
        let stale_mirror = json!({"versions": {"0.2.1": {}}});
        assert!(resolve_npm_version(&stale_mirror, Some("0.2.0")).is_err());
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/registry.json".into(),
                (200, catalog.into_bytes(), "application/json"),
            );
            map.insert(
                "/@kotone-plugins%2Fcs2".into(),
                (200, packument.to_string().into_bytes(), "application/json"),
            );
            map.insert(
                "/pinned.tgz".into(),
                (200, package, "application/octet-stream"),
            );
        }
        let opts = MarketOptions {
            registry: Some(base.clone()),
            fallback_registry: Some(base.clone()),
            catalog_fallback_url: Some(format!("{base}/registry.json")),
            kotone_version: Some("0.2.4-rc.1".into()),
            ..Default::default()
        };
        assert_eq!(fetch_catalog(&opts).await.unwrap().0, tar_index);
        let list = list_market(home.path(), &opts).await.unwrap();
        assert_eq!(list.plugins.len(), 1);
        assert_eq!(list.plugins[0].version, "0.2.0");
        assert!(list.plugins[0].installed && !list.plugins[0].update_available);
        assert!(!hits.lock().unwrap().contains_key("/@kotone-plugins%2Fcs2"));
        let prepared = prepare_upgrade(home.path(), "cs2", &opts, None)
            .await
            .unwrap();
        assert_eq!(prepared.manifest.version, "0.2.0");
        assert!(!hits.lock().unwrap().contains_key("/newer.tgz"));
        let err = prepare_from_market("genshin", &opts, None)
            .await
            .err()
            .unwrap();
        assert!(err.contains("0.3.0"));
    }

    #[test]
    fn parses_npm_and_github_specs() {
        assert_eq!(
            parse_npm_spec("@kotone-plugins/lol").unwrap(),
            ("@kotone-plugins/lol".into(), None)
        );
        assert_eq!(
            parse_npm_spec("npm:@kotone-plugins/lol@0.2.1").unwrap(),
            ("@kotone-plugins/lol".into(), Some("0.2.1".into()))
        );
        assert_eq!(
            parse_npm_spec("demo-pkg@1.0.0").unwrap(),
            ("demo-pkg".into(), Some("1.0.0".into()))
        );
        assert_eq!(
            parse_github_repo("https://github.com/l1veIn/kotone-demo.git").unwrap(),
            ("l1veIn".into(), "kotone-demo".into(), None)
        );
        assert_eq!(
            parse_github_repo("l1veIn/kotone-demo@v0.2.0").unwrap(),
            ("l1veIn".into(), "kotone-demo".into(), Some("v0.2.0".into()))
        );
        assert_eq!(
            detect_source_kind("@kotone-plugins/demo"),
            DetectedSource::Npm("@kotone-plugins/demo".into())
        );
        assert_eq!(
            detect_source_kind("https://github.com/a/b"),
            DetectedSource::Git("https://github.com/a/b".into())
        );
        assert_eq!(
            detect_source_kind("a/b.zip"),
            DetectedSource::Local(PathBuf::from("a/b.zip"))
        );
        assert_eq!(
            detect_source_kind("market:steam"),
            DetectedSource::Market("steam".into())
        );
        assert_eq!(
            detect_source_kind("steam-demo"),
            DetectedSource::Market("steam-demo".into())
        );
    }

    #[tokio::test]
    async fn npm_install_verifies_sha512_falls_back_on_mirror_miss_and_uninstalled() {
        let pkg_json = json!({
            "name": "@kotone-plugins/demo-market",
            "version": "0.2.0",
            "kotone": { "id": "demo-market", "command": "bin/demo.exe", "args": ["--stdio"] }
        });
        let tgz_v1 = make_tgz(&[
            ("package/plugin.toml", SAMPLE_MANIFEST_V1.as_bytes()),
            ("package/package.json", pkg_json.to_string().as_bytes()),
            ("package/bin/demo.exe", b"fake-exe-v1"),
        ]);
        let sri_v1 = sri_sha512(&tgz_v1);

        let registry_json = json!({
            "version": 1,
            "updated": "2026-12-07T00:00:00Z",
            "plugins": [{
                "id": "demo-market",
                "name": "示例市场插件",
                "description": "测试用",
                "author": "Kotone",
                "npm": "@kotone-plugins/demo-market",
                "version": "0.3.0",
                "kotone": ">=0.2",
                "tags": ["test"]
            }]
        });
        let cat_tgz = make_tgz(&[(
            "package/registry.json",
            registry_json.to_string().as_bytes(),
        )]);
        let cat_sri = sri_sha512(&cat_tgz);

        // 模拟：主镜像缺少包（404），备用官方源有包 -> 自动回退成功
        let mirror_routes = Arc::new(Mutex::new(BTreeMap::new()));
        let mirror_url = spawn_mock_server(mirror_routes).await;

        let official_routes = Arc::new(Mutex::new(BTreeMap::new()));
        let official_url = spawn_mock_server(official_routes.clone()).await;

        let packument = json!({
            "dist-tags": { "latest": "0.2.0" },
            "versions": {
                "0.2.0": {
                    "dist": {
                        "tarball": format!("{official_url}/tarballs/demo-0.2.0.tgz"),
                        "integrity": sri_v1,
                    }
                }
            }
        });
        let cat_packument = json!({
            "dist-tags": { "latest": "1.0.0" },
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": format!("{official_url}/tarballs/registry.tgz"),
                        "integrity": cat_sri,
                    }
                }
            }
        });
        {
            let mut map = official_routes.lock().unwrap();
            map.insert(
                "/@kotone-plugins%2Fdemo-market".into(),
                (200, packument.to_string().into_bytes(), "application/json"),
            );
            map.insert(
                "/tarballs/demo-0.2.0.tgz".into(),
                (200, tgz_v1.clone(), "application/octet-stream"),
            );
            map.insert(
                "/@kotone-plugins%2Fregistry".into(),
                (
                    200,
                    cat_packument.to_string().into_bytes(),
                    "application/json",
                ),
            );
            map.insert(
                "/tarballs/registry.tgz".into(),
                (200, cat_tgz, "application/octet-stream"),
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let opts = MarketOptions {
            registry: Some(mirror_url.clone()),
            fallback_registry: Some(official_url.clone()),
            ..Default::default()
        };

        let stages = Arc::new(Mutex::new(Vec::new()));
        let stages_cb = stages.clone();
        let sink = move |p: MarketProgress| {
            stages_cb.lock().unwrap().push(p.stage);
        };
        let outcome = install_from_npm(&home, "@kotone-plugins/demo-market", &opts, Some(&sink))
            .await
            .unwrap();
        assert_eq!(outcome.id, "demo-market");
        assert_eq!(outcome.version, "0.2.0");
        assert!(outcome.command.as_deref().unwrap().ends_with("demo.exe"));
        assert!(home.join("plugins/demo-market/install.json").is_file());
        assert!(McpFile::load(&McpFile::path(&home))
            .unwrap()
            .entry("demo-market")
            .is_some());
        assert!(stages.lock().unwrap().contains(&ProgressStage::Verifying));
        assert!(stages.lock().unwrap().contains(&ProgressStage::Done));

        // 市场列表对比版本：0.2.0 < 0.3.0 -> updateAvailable = true
        let list = list_market(&home, &opts).await.unwrap();
        assert_eq!(list.plugins.len(), 1);
        assert!(list.plugins[0].installed);
        assert_eq!(list.plugins[0].installed_version.as_deref(), Some("0.2.0"));
        assert!(list.plugins[0].update_available);

        // 篡改 integrity：必须严格拒绝，且不得回退或覆盖原包
        let bad_packument = json!({
            "dist-tags": { "latest": "0.3.0" },
            "versions": {
                "0.3.0": {
                    "dist": {
                        "tarball": format!("{official_url}/tarballs/demo-0.2.0.tgz"),
                        "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    }
                }
            }
        });
        official_routes.lock().unwrap().insert(
            "/@kotone-plugins%2Fdemo-market".into(),
            (
                200,
                bad_packument.to_string().into_bytes(),
                "application/json",
            ),
        );
        let err = install_from_npm(&home, "@kotone-plugins/demo-market", &opts, None)
            .await
            .unwrap_err();
        assert!(err.contains("SHA-512"), "{err}");

        // 保留数据目录与日志，卸载应清理 package/、install.json、cache/ 与 mcp.json
        std::fs::create_dir_all(home.join("plugins/demo-market/data")).unwrap();
        std::fs::write(home.join("plugins/demo-market/data/keep.txt"), "ok").unwrap();
        std::fs::create_dir_all(home.join("plugins/demo-market/cache")).unwrap();
        uninstall_plugin(&home, "demo-market").unwrap();
        assert!(!home.join("plugins/demo-market/package").exists());
        assert!(!home.join("plugins/demo-market/install.json").exists());
        assert!(!home.join("plugins/demo-market/cache").exists());
        assert!(home.join("plugins/demo-market/data/keep.txt").is_file());
        assert!(McpFile::load(&McpFile::path(&home))
            .unwrap()
            .entry("demo-market")
            .is_none());
    }

    #[tokio::test]
    async fn git_release_install_and_upgrade_rollback_on_failure() {
        let zip_v1 = make_zip_bytes(&[
            ("plugin.toml", SAMPLE_MANIFEST_V1.as_bytes()),
            ("demo-market.exe", b"exe-v1"),
        ]);
        let sha_v1 = package::sha256_bytes(&zip_v1);
        let zip_v2 = make_zip_bytes(&[
            ("plugin.toml", SAMPLE_MANIFEST_V2.as_bytes()),
            ("demo-market.exe", b"exe-v2"),
        ]);
        let sha_v2 = package::sha256_bytes(&zip_v2);
        // 损坏的 v3（用内置保留 id "lol" 触发 validate 失败）
        let bad_manifest = SAMPLE_MANIFEST_V2.replace("\"demo-market\"", "\"lol\"");
        let zip_bad = make_zip_bytes(&[("plugin.toml", bad_manifest.as_bytes())]);
        let sha_bad = package::sha256_bytes(&zip_bad);

        let routes = Arc::new(Mutex::new(BTreeMap::new()));
        let base = spawn_mock_server(routes.clone()).await;

        let release_v1 = json!({
            "tag_name": "v0.2.0",
            "assets": [
                { "name": "demo-market-0.2.0.zip", "browser_download_url": format!("{base}/dl/v1.zip") },
                { "name": "demo-market-0.2.0.zip.sha256", "browser_download_url": format!("{base}/dl/v1.zip.sha256") }
            ]
        });
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/repos/acme/demo-market/releases/latest".into(),
                (200, release_v1.to_string().into_bytes(), "application/json"),
            );
            map.insert("/dl/v1.zip".into(), (200, zip_v1, "application/zip"));
            map.insert(
                "/dl/v1.zip.sha256".into(),
                (
                    200,
                    format!("{sha_v1}  demo-market-0.2.0.zip\n").into_bytes(),
                    "text/plain",
                ),
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let opts = MarketOptions {
            github_api_base: Some(base.clone()),
            ..Default::default()
        };
        let installed = install_from_git(&home, "https://github.com/acme/demo-market", &opts, None)
            .await
            .unwrap();
        assert_eq!(installed.version, "0.2.0");
        assert!(installed
            .command
            .as_deref()
            .unwrap()
            .ends_with("demo-market.exe"));

        // 写一点用户数据与旧版工具清单缓存验证：升级后保留 data/ 且清掉过期 remote-cache.json
        std::fs::create_dir_all(home.join("plugins/demo-market/data")).unwrap();
        std::fs::write(home.join("plugins/demo-market/data/state.json"), "{}").unwrap();
        std::fs::write(home.join("plugins/demo-market").join(CACHE_FILE), "{}").unwrap();

        // 升级到 v2
        let release_v2 = json!({
            "tag_name": "v0.3.0",
            "assets": [
                { "name": "demo-market-0.3.0.zip", "browser_download_url": format!("{base}/dl/v2.zip") },
                { "name": "demo-market-0.3.0.zip.sha256", "browser_download_url": format!("{base}/dl/v2.zip.sha256") }
            ]
        });
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/repos/acme/demo-market/releases/latest".into(),
                (200, release_v2.to_string().into_bytes(), "application/json"),
            );
            map.insert("/dl/v2.zip".into(), (200, zip_v2, "application/zip"));
            map.insert(
                "/dl/v2.zip.sha256".into(),
                (
                    200,
                    format!("{sha_v2}  demo-market-0.3.0.zip\n").into_bytes(),
                    "text/plain",
                ),
            );
        }
        let upgraded = upgrade_plugin(&home, "demo-market", &opts, None)
            .await
            .unwrap();
        assert!(upgraded.upgraded);
        assert_eq!(upgraded.previous_version.as_deref(), Some("0.2.0"));
        assert_eq!(upgraded.version, "0.3.0");
        assert!(home.join("plugins/demo-market/data/state.json").is_file());
        assert!(!home.join("plugins/demo-market").join(CACHE_FILE).exists());

        // 若新包校验失败，旧包 0.3.0 完好保留，不留残留 .backup-* 目录
        let release_bad = json!({
            "tag_name": "v0.4.0",
            "assets": [
                { "name": "demo-market-0.4.0.zip", "browser_download_url": format!("{base}/dl/bad.zip") },
                { "name": "demo-market-0.4.0.zip.sha256", "browser_download_url": format!("{base}/dl/bad.zip.sha256") }
            ]
        });
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/repos/acme/demo-market/releases/latest".into(),
                (
                    200,
                    release_bad.to_string().into_bytes(),
                    "application/json",
                ),
            );
            map.insert("/dl/bad.zip".into(), (200, zip_bad, "application/zip"));
            map.insert(
                "/dl/bad.zip.sha256".into(),
                (
                    200,
                    format!("{sha_bad}  demo-market-0.4.0.zip\n").into_bytes(),
                    "text/plain",
                ),
            );
        }
        assert!(upgrade_plugin(&home, "demo-market", &opts, None)
            .await
            .is_err());
        assert_eq!(
            installed_version_of(&home, "demo-market").as_deref(),
            Some("0.3.0")
        );
        assert_eq!(
            std::fs::read(home.join("plugins/demo-market/package/demo-market.exe")).unwrap(),
            b"exe-v2"
        );
    }

    #[test]
    fn tgz_rejects_path_traversal() {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut tar = tar::Builder::new(&mut gz);
            let data = b"boom";
            let mut header = tar::Header::new_gnu();
            let name = b"package/../evil.txt";
            header.as_mut_bytes()[..name.len()].copy_from_slice(name);
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append(&header, &data[..]).unwrap();
            tar.finish().unwrap();
        }
        let tgz = gz.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = unpack_tgz_bytes(&tgz, dir.path()).unwrap_err();
        assert!(err.contains("跳出了插件目录"), "{err}");
    }

    #[test]
    fn ensure_npm_package_json_includes_app_and_root_command() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plugin.toml"), SAMPLE_MANIFEST_V1).unwrap();
        std::fs::write(dir.path().join("kotone-plugin-demo.exe"), b"exe").unwrap();
        std::fs::create_dir_all(dir.path().join("app")).unwrap();
        let manifest = Manifest::from_toml(SAMPLE_MANIFEST_V1).unwrap();
        let pkg_path = ensure_npm_package_json(
            dir.path(),
            &manifest,
            "@kotone-plugins",
            Some("kotone-plugin-demo.exe"),
        )
        .unwrap();
        let pkg: Value = serde_json::from_str(&std::fs::read_to_string(pkg_path).unwrap()).unwrap();
        let files: Vec<&str> = pkg["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(files.contains(&"app"), "{files:?}");
        assert!(files.contains(&"kotone-plugin-demo.exe"), "{files:?}");
        assert_eq!(pkg["kotone"]["command"], "kotone-plugin-demo.exe");
    }

    #[tokio::test]
    async fn prepare_from_market_falls_back_from_npm_404_to_zip_and_fails_hard_on_sha512_mismatch()
    {
        let zip_v1 = make_zip_bytes(&[
            ("plugin.toml", SAMPLE_MANIFEST_V1.as_bytes()),
            ("demo-market.exe", b"exe-v1"),
        ]);
        let sha_v1 = package::sha256_bytes(&zip_v1);

        let routes = Arc::new(Mutex::new(BTreeMap::new()));
        let base = spawn_mock_server(routes.clone()).await;

        let catalog = json!({
            "version": 1,
            "updated": "2026-12-08T00:00:00Z",
            "plugins": [{
                "id": "demo-market",
                "name": "示例市场插件",
                "description": "测试用",
                "author": "Kotone",
                "npm": "@kotone-plugins/demo-market",
                "repo": "https://github.com/acme/demo-market",
                "version": "0.2.0",
                "latestZipUrl": format!("{base}/dl/demo-market-0.2.0.zip"),
                "sha256": sha_v1,
            }]
        });
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/registry.json".into(),
                (200, catalog.to_string().into_bytes(), "application/json"),
            );
            map.insert(
                "/dl/demo-market-0.2.0.zip".into(),
                (200, zip_v1, "application/zip"),
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let opts = MarketOptions {
            registry: Some(base.clone()),
            catalog_fallback_url: Some(format!("{base}/registry.json")),
            ..Default::default()
        };

        // npm 404 时自动回退到 latestZipUrl + sha256，且 install.json 记录 repoUrl
        let outcome = install_from_market(&home, "demo-market", &opts, None)
            .await
            .unwrap();
        assert_eq!(outcome.id, "demo-market");
        assert_eq!(outcome.version, "0.2.0");
        assert_eq!(outcome.source, InstallSourceKind::Market);
        assert_eq!(outcome.sha256.as_deref(), Some(sha_v1.as_str()));
        let record = read_install_record(&home, "demo-market").unwrap();
        assert_eq!(
            record.repo_url.as_deref(),
            Some("https://github.com/acme/demo-market")
        );

        // npm 存在但 SHA-512 校验失败时，必须硬失败，不得回退到 zip
        let tgz_bytes = make_tgz(&[("package/plugin.toml", SAMPLE_MANIFEST_V1.as_bytes())]);
        let bad_packument = json!({
            "dist-tags": { "latest": "0.2.0" },
            "versions": {
                "0.2.0": {
                    "dist": {
                        "tarball": format!("{base}/tarballs/demo-market-0.2.0.tgz"),
                        "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    }
                }
            }
        });
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/@kotone-plugins%2Fdemo-market".into(),
                (
                    200,
                    bad_packument.to_string().into_bytes(),
                    "application/json",
                ),
            );
            map.insert(
                "/tarballs/demo-market-0.2.0.tgz".into(),
                (200, tgz_bytes, "application/octet-stream"),
            );
        }
        let err = prepare_from_market("demo-market", &opts, None)
            .await
            .err()
            .expect("SHA-512 mismatch must fail hard");
        assert!(err.contains("SHA-512"), "{err}");
    }

    #[tokio::test]
    async fn fetch_catalog_falls_back_to_catalog_fallback_url_on_npm_404() {
        let routes = Arc::new(Mutex::new(BTreeMap::new()));
        let base = spawn_mock_server(routes.clone()).await;
        let fallback_url = format!("{base}/fallback/registry.json");

        let catalog = json!({
            "version": 1,
            "updated": "2026-12-08T00:00:00Z",
            "plugins": [{
                "id": "steam",
                "name": "Steam",
                "description": "Steam plugin",
                "author": "l1veIn",
                "version": "0.2.0"
            }]
        });
        routes.lock().unwrap().insert(
            "/fallback/registry.json".into(),
            (200, catalog.to_string().into_bytes(), "application/json"),
        );

        let opts = MarketOptions {
            registry: Some(base),
            catalog_fallback_url: Some(fallback_url.clone()),
            ..Default::default()
        };
        let (index, used_source) = fetch_catalog(&opts).await.unwrap();
        assert_eq!(used_source, fallback_url);
        assert_eq!(index.plugins.len(), 1);
        assert_eq!(index.plugins[0].id, "steam");
    }

    #[tokio::test]
    async fn list_market_checks_live_npm_latest_for_installed_without_registry_bump() {
        let pkg_v1 = json!({
            "name": "@kotone-plugins/demo-market",
            "version": "0.2.0",
            "kotone": { "id": "demo-market", "command": "bin/demo.exe" }
        });
        let tgz_v1 = make_tgz(&[
            ("package/plugin.toml", SAMPLE_MANIFEST_V1.as_bytes()),
            ("package/package.json", pkg_v1.to_string().as_bytes()),
            ("package/bin/demo.exe", b"exe-v1"),
        ]);
        let sri_v1 = sri_sha512(&tgz_v1);

        let pkg_v2 = json!({
            "name": "@kotone-plugins/demo-market",
            "version": "0.3.0",
            "kotone": { "id": "demo-market", "command": "bin/demo.exe" }
        });
        let tgz_v2 = make_tgz(&[
            ("package/plugin.toml", SAMPLE_MANIFEST_V2.as_bytes()),
            ("package/package.json", pkg_v2.to_string().as_bytes()),
            ("package/bin/demo.exe", b"exe-v2"),
        ]);
        let sri_v2 = sri_sha512(&tgz_v2);

        let registry_json = json!({
            "version": 1,
            "updated": "2026-12-08T00:00:00Z",
            "plugins": [
                {
                    "id": "demo-market",
                    "name": "示例市场插件",
                    "description": "测试用",
                    "author": "Kotone",
                    "npm": "@kotone-plugins/demo-market",
                    "version": "0.2.0"
                },
                {
                    "id": "other-plugin",
                    "name": "未装插件",
                    "description": "无需额外查询",
                    "author": "Kotone",
                    "npm": "@kotone-plugins/other-plugin",
                    "version": "0.1.0"
                }
            ]
        });
        let cat_tgz = make_tgz(&[(
            "package/registry.json",
            registry_json.to_string().as_bytes(),
        )]);
        let cat_sri = sri_sha512(&cat_tgz);

        let routes = Arc::new(Mutex::new(BTreeMap::new()));
        let hits = Arc::new(Mutex::new(BTreeMap::new()));
        let base = spawn_mock_server_with_hits(routes.clone(), Some(hits.clone())).await;

        let cat_packument = json!({
            "dist-tags": { "latest": "1.0.0" },
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": format!("{base}/tarballs/registry.tgz"),
                        "integrity": cat_sri,
                    }
                }
            }
        });
        let packument_v1 = json!({
            "dist-tags": { "latest": "0.2.0" },
            "versions": {
                "0.2.0": {
                    "dist": {
                        "tarball": format!("{base}/tarballs/demo-0.2.0.tgz"),
                        "integrity": sri_v1,
                    }
                }
            }
        });
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/@kotone-plugins%2Fregistry".into(),
                (
                    200,
                    cat_packument.to_string().into_bytes(),
                    "application/json",
                ),
            );
            map.insert(
                "/tarballs/registry.tgz".into(),
                (200, cat_tgz, "application/octet-stream"),
            );
            map.insert(
                "/@kotone-plugins%2Fdemo-market".into(),
                (
                    200,
                    packument_v1.to_string().into_bytes(),
                    "application/json",
                ),
            );
            map.insert(
                "/tarballs/demo-0.2.0.tgz".into(),
                (200, tgz_v1, "application/octet-stream"),
            );
            map.insert(
                "/tarballs/demo-0.3.0.tgz".into(),
                (200, tgz_v2, "application/octet-stream"),
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let opts = MarketOptions {
            registry: Some(base.clone()),
            fallback_registry: Some(base.clone()),
            ..Default::default()
        };

        let installed = install_from_market(&home, "demo-market", &opts, None)
            .await
            .unwrap();
        assert_eq!(installed.version, "0.2.0");

        // npm 端已发布 0.3.0，但 registry.json 仍停留在 0.2.0
        let packument_v2 = json!({
            "dist-tags": { "latest": "0.3.0" },
            "versions": {
                "0.3.0": {
                    "dist": {
                        "tarball": format!("{base}/tarballs/demo-0.3.0.tgz"),
                        "integrity": sri_v2,
                    }
                }
            }
        });
        routes.lock().unwrap().insert(
            "/@kotone-plugins%2Fdemo-market".into(),
            (
                200,
                packument_v2.to_string().into_bytes(),
                "application/json",
            ),
        );
        hits.lock().unwrap().clear();

        let list = list_market(&home, &opts).await.unwrap();
        let demo = list.plugins.iter().find(|p| p.id == "demo-market").unwrap();
        assert!(demo.installed);
        assert_eq!(demo.installed_version.as_deref(), Some("0.2.0"));
        assert_eq!(demo.version, "0.3.0");
        assert!(demo.update_available);

        let other = list
            .plugins
            .iter()
            .find(|p| p.id == "other-plugin")
            .unwrap();
        assert!(!other.installed);
        assert_eq!(other.version, "0.1.0");
        assert!(!other.update_available);
        assert_eq!(
            hits.lock()
                .unwrap()
                .get("/@kotone-plugins%2Fother-plugin")
                .copied(),
            None
        );

        let upgraded = upgrade_plugin(&home, "demo-market", &opts, None)
            .await
            .unwrap();
        assert_eq!(upgraded.version, "0.3.0");

        let after = list_market(&home, &opts).await.unwrap();
        let demo_after = after
            .plugins
            .iter()
            .find(|p| p.id == "demo-market")
            .unwrap();
        assert_eq!(demo_after.installed_version.as_deref(), Some("0.3.0"));
        assert_eq!(demo_after.version, "0.3.0");
        assert!(!demo_after.update_available);
    }

    #[tokio::test]
    async fn list_market_degrades_gracefully_on_npm_error_and_populates_missing_catalog_version() {
        let pkg_v1 = json!({
            "name": "@kotone-plugins/demo-market",
            "version": "0.2.0",
            "kotone": { "id": "demo-market", "command": "bin/demo.exe" }
        });
        let tgz_v1 = make_tgz(&[
            ("package/plugin.toml", SAMPLE_MANIFEST_V1.as_bytes()),
            ("package/package.json", pkg_v1.to_string().as_bytes()),
            ("package/bin/demo.exe", b"exe-v1"),
        ]);
        let sri_v1 = sri_sha512(&tgz_v1);

        let registry_json = json!({
            "version": 1,
            "updated": "2026-12-08T00:00:00Z",
            "plugins": [
                {
                    "id": "demo-market",
                    "name": "示例市场插件",
                    "description": "测试用",
                    "author": "Kotone",
                    "npm": "@kotone-plugins/demo-market",
                    "version": "0.2.0"
                },
                {
                    "id": "versionless-plugin",
                    "name": "省略版本插件",
                    "description": "directory 未填 version",
                    "author": "Kotone",
                    "npm": "@kotone-plugins/versionless"
                }
            ]
        });
        let cat_tgz = make_tgz(&[(
            "package/registry.json",
            registry_json.to_string().as_bytes(),
        )]);
        let cat_sri = sri_sha512(&cat_tgz);

        let routes = Arc::new(Mutex::new(BTreeMap::new()));
        let base = spawn_mock_server(routes.clone()).await;

        let cat_packument = json!({
            "dist-tags": { "latest": "1.0.0" },
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": format!("{base}/tarballs/registry.tgz"),
                        "integrity": cat_sri,
                    }
                }
            }
        });
        let packument_v1 = json!({
            "dist-tags": { "latest": "0.2.0" },
            "versions": {
                "0.2.0": {
                    "dist": {
                        "tarball": format!("{base}/tarballs/demo-0.2.0.tgz"),
                        "integrity": sri_v1,
                    }
                }
            }
        });
        let versionless_packument = json!({
            "dist-tags": { "latest": "1.4.0" },
            "versions": {}
        });
        {
            let mut map = routes.lock().unwrap();
            map.insert(
                "/@kotone-plugins%2Fregistry".into(),
                (
                    200,
                    cat_packument.to_string().into_bytes(),
                    "application/json",
                ),
            );
            map.insert(
                "/tarballs/registry.tgz".into(),
                (200, cat_tgz, "application/octet-stream"),
            );
            map.insert(
                "/@kotone-plugins%2Fdemo-market".into(),
                (
                    200,
                    packument_v1.to_string().into_bytes(),
                    "application/json",
                ),
            );
            map.insert(
                "/tarballs/demo-0.2.0.tgz".into(),
                (200, tgz_v1, "application/octet-stream"),
            );
            map.insert(
                "/@kotone-plugins%2Fversionless".into(),
                (
                    200,
                    versionless_packument.to_string().into_bytes(),
                    "application/json",
                ),
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let opts = MarketOptions {
            registry: Some(base.clone()),
            fallback_registry: Some(base.clone()),
            ..Default::default()
        };

        install_from_market(&home, "demo-market", &opts, None)
            .await
            .unwrap();

        // npm 查询失败（HTTP 500）时平稳降级回 registry.json 的 0.2.0
        routes.lock().unwrap().insert(
            "/@kotone-plugins%2Fdemo-market".into(),
            (500, b"upstream error".to_vec(), "text/plain"),
        );

        let list = list_market(&home, &opts).await.unwrap();
        let demo = list.plugins.iter().find(|p| p.id == "demo-market").unwrap();
        assert_eq!(demo.version, "0.2.0");
        assert!(!demo.update_available);

        let versionless = list
            .plugins
            .iter()
            .find(|p| p.id == "versionless-plugin")
            .unwrap();
        assert_eq!(versionless.version, "1.4.0");
        assert!(!versionless.installed);
    }
}
