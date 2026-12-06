//! 桌面端的 OCR 后端集合：统一模型清单里的每个 OCR 条目对应一个后端实例。
//!
//! - 本地包按 `(模型 ID, 包目录)` 缓存实例，已加载的 ONNX 会话在陪玩流程与工具服务之间复用；
//!   模型目录迁移后按新目录创建新实例，不会读到旧目录。
//! - DeepSeek 在线后端每次识别时从当前设置解析所绑定的连接（`modelConfigs` 优先，
//!   其次旧的 `toolService.ocr.deepseekConnectionId`），密钥来自凭据库。
//! - “只用本地识别”的功能（插件的 `Host::screen_text(.., local_only = true)`，海斗三选一，ADR 043 D7）固定用本地包，
//!   和全局的选择无关（[`pick_local`]）：全局选的是本地包就用它，否则用装好的第一个本地包；一个都没有时插件问玩家要不要
//!   下载推荐的那个（[`local_status`]，下载走「设置 → 模型 → 文字识别」同一套，不改全局的选择）。
//! - 本地包交出去的后端都套着地基的本地识别队（[`super::ocr_queue`]，收尾小修 11g）：不管谁调（她、自动化、插件、
//!   外部 Agent 的 `ocr.recognize`），同一时间只跑一次本地识别、低优先级；在线的不排。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use kotone_core::ocr::{
    OcrBackend, OcrBackendInfo, OcrBackendKind, OcrCancel, OcrError, OcrInput, OcrOutput, OcrParams,
};
use kotone_core::settings::Settings;
use kotone_ocr::manifest::{self, ModelPackage};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::SharedState;

/// 本地 OCR 闲置多久且队列空闲时自动释放已加载的 ONNX 会话（默认 5 分钟）。
pub const DEFAULT_IDLE_UNLOAD: Duration = Duration::from_secs(5 * 60);

/// 手动卸载本地 OCR 模型的结果（`unload_ocr` 命令返回）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrUnloadResult {
    /// 是否已立即卸载（`true` = 已释放；`false` = 本就未加载或正在识别、已标记待卸）
    pub unloaded: bool,
    /// 正在识别中，已标记待当前识别结束后自动释放
    pub deferred: bool,
}

/// 本地 OCR 模型当前加载状态与内存增量快照（供资源占用明细卡片展示）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalOcrSnapshot {
    pub loaded: bool,
    pub detail: Option<String>,
    pub delta_bytes: Option<u64>,
}

/// 本地 OCR 后端的最小加载状态抽象（生产为 [`kotone_ocr::local::LocalPpOcr`]，单测可用假引擎）。
trait LocalOcrHandle: OcrBackend {
    fn is_loaded(&self) -> bool;
}

impl LocalOcrHandle for kotone_ocr::local::LocalPpOcr {
    fn is_loaded(&self) -> bool {
        kotone_ocr::local::LocalPpOcr::is_loaded(self)
    }
}

/// 闲置自动卸载的纯状态判断（方便无睡眠单测精确覆盖 5 分钟边界）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdleDecision {
    /// 没有已加载的本地模型，监视线程可以退出
    Exit,
    /// 正在识别或还有排队请求，等待片刻后再复查
    BusyWait(Duration),
    /// 尚未达到闲置时长，继续等待剩余时间
    Wait(Duration),
    /// 已超过闲置时长且队列空闲，立即释放
    UnloadNow,
}

pub(crate) fn evaluate_idle(
    loaded: bool,
    in_flight: usize,
    queue_idle: bool,
    last_used: Option<Instant>,
    now: Instant,
    idle_timeout: Duration,
) -> IdleDecision {
    if !loaded {
        return IdleDecision::Exit;
    }
    if in_flight > 0 || !queue_idle {
        return IdleDecision::BusyWait(idle_timeout.min(Duration::from_secs(1)));
    }
    let Some(last) = last_used else {
        return IdleDecision::Wait(idle_timeout);
    };
    let elapsed = now.saturating_duration_since(last);
    if elapsed >= idle_timeout {
        IdleDecision::UnloadNow
    } else {
        IdleDecision::Wait(idle_timeout - elapsed)
    }
}

#[derive(Debug, Clone)]
struct LoadedOcrEntry {
    id: &'static str,
    display_name: &'static str,
    delta_bytes: Option<u64>,
}

#[derive(Default)]
struct LifecycleState {
    in_flight: usize,
    pending_unload: bool,
    last_used: Option<Instant>,
    loaded_models: Vec<LoadedOcrEntry>,
    janitor_running: bool,
    shutdown: bool,
}

/// 本地 OCR 生命周期协调器：记录首次加载内存增量、与队列安全协作的手动/延迟卸载、闲置自动卸载。
struct OcrLifecycle {
    idle_timeout: Duration,
    queue: super::ocr_queue::OcrQueue,
    sampler: Arc<dyn Fn() -> u64 + Send + Sync>,
    unloader: Arc<dyn Fn() -> bool + Send + Sync>,
    state: Mutex<LifecycleState>,
    condvar: Condvar,
}

impl OcrLifecycle {
    fn new(
        idle_timeout: Duration,
        queue: super::ocr_queue::OcrQueue,
        sampler: Arc<dyn Fn() -> u64 + Send + Sync>,
        unloader: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            idle_timeout,
            queue,
            sampler,
            unloader,
            state: Mutex::new(LifecycleState::default()),
            condvar: Condvar::new(),
        })
    }

    fn begin_run(&self) {
        let mut state = self.state.lock().unwrap();
        state.in_flight += 1;
    }

    fn finish_run(
        self: &Arc<Self>,
        id: &'static str,
        display_name: &'static str,
        now_loaded: bool,
        new_delta: Option<u64>,
    ) {
        let should_unload = {
            let mut state = self.state.lock().unwrap();
            state.in_flight = state.in_flight.saturating_sub(1);
            state.last_used = Some(Instant::now());
            if now_loaded {
                if let Some(existing) = state.loaded_models.iter_mut().find(|e| e.id == id) {
                    if new_delta.is_some() {
                        existing.delta_bytes = new_delta;
                    }
                } else {
                    state.loaded_models.push(LoadedOcrEntry {
                        id,
                        display_name,
                        delta_bytes: new_delta,
                    });
                }
            } else {
                state.loaded_models.retain(|e| e.id != id);
            }
            if state.pending_unload && state.in_flight == 0 {
                state.pending_unload = false;
                state.loaded_models.clear();
                state.last_used = None;
                self.condvar.notify_all();
                true
            } else {
                if !state.loaded_models.is_empty() && !state.shutdown {
                    self.ensure_janitor(&mut state);
                    self.condvar.notify_all();
                }
                false
            }
        };
        if should_unload {
            let _ = (self.unloader)();
            kotone_core::log::log("local OCR deferred unload completed");
        }
    }

    /// 手动卸载：空闲时立即释放并清零状态；正在识别时标记待卸，当前识别结束后立刻释放。
    fn request_unload(&self) -> OcrUnloadResult {
        let had_tracked = {
            let mut state = self.state.lock().unwrap();
            if state.in_flight > 0 {
                state.pending_unload = true;
                return OcrUnloadResult {
                    unloaded: false,
                    deferred: true,
                };
            }
            let had = !state.loaded_models.is_empty();
            state.pending_unload = false;
            state.loaded_models.clear();
            state.last_used = None;
            self.condvar.notify_all();
            had
        };
        let unloaded_any = (self.unloader)();
        let unloaded = unloaded_any || had_tracked;
        if unloaded {
            kotone_core::log::log("local OCR unloaded");
        }
        OcrUnloadResult {
            unloaded,
            deferred: false,
        }
    }

    fn snapshot(&self) -> LocalOcrSnapshot {
        let state = self.state.lock().unwrap();
        if state.loaded_models.is_empty() {
            return LocalOcrSnapshot::default();
        }
        let detail = state
            .loaded_models
            .iter()
            .map(|e| e.display_name)
            .collect::<Vec<_>>()
            .join("、");
        let mut sum: u64 = 0;
        let mut has_delta = false;
        for entry in &state.loaded_models {
            if let Some(bytes) = entry.delta_bytes {
                sum = sum.saturating_add(bytes);
                has_delta = true;
            }
        }
        LocalOcrSnapshot {
            loaded: true,
            detail: Some(detail),
            delta_bytes: (has_delta && sum > 0).then_some(sum),
        }
    }

    fn ensure_janitor(self: &Arc<Self>, state: &mut LifecycleState) {
        if state.janitor_running || state.shutdown {
            return;
        }
        state.janitor_running = true;
        let lifecycle = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("kotone-ocr-idle-unload".into())
            .spawn(move || lifecycle.janitor_loop());
        if spawned.is_err() {
            state.janitor_running = false;
        }
    }

    fn janitor_loop(self: Arc<Self>) {
        loop {
            let unload_now = {
                let mut state = self.state.lock().unwrap();
                if state.shutdown {
                    state.janitor_running = false;
                    return;
                }
                match evaluate_idle(
                    !state.loaded_models.is_empty(),
                    state.in_flight,
                    self.queue.is_idle(),
                    state.last_used,
                    Instant::now(),
                    self.idle_timeout,
                ) {
                    IdleDecision::Exit => {
                        state.janitor_running = false;
                        return;
                    }
                    IdleDecision::BusyWait(wait) | IdleDecision::Wait(wait) => {
                        let _ = self.condvar.wait_timeout(state, wait).unwrap();
                        false
                    }
                    IdleDecision::UnloadNow => {
                        state.loaded_models.clear();
                        state.last_used = None;
                        state.pending_unload = false;
                        state.janitor_running = false;
                        true
                    }
                }
            };
            if unload_now {
                let _ = (self.unloader)();
                kotone_core::log::log("local OCR idle timeout: unloaded");
                return;
            }
        }
    }

    fn shutdown(&self) {
        let mut state = self.state.lock().unwrap();
        state.shutdown = true;
        self.condvar.notify_all();
    }
}

/// 套在本地 OCR 后端外、位于 [`super::ocr_queue::Queued`] 内层：
/// 串行执行时采样首次加载内存增量、配合手动卸载和闲置自动卸载。
struct ManagedLocalOcr {
    id: &'static str,
    display_name: &'static str,
    inner: Arc<dyn LocalOcrHandle>,
    lifecycle: Arc<OcrLifecycle>,
}

struct RunGuard<'a> {
    managed: &'a ManagedLocalOcr,
    before_bytes: Option<u64>,
}

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        let now_loaded = self.managed.inner.is_loaded();
        let new_delta = match (self.before_bytes, now_loaded) {
            (Some(before), true) => (self.managed.lifecycle.sampler)()
                .checked_sub(before)
                .filter(|&d| d > 0),
            _ => None,
        };
        self.managed.lifecycle.finish_run(
            self.managed.id,
            self.managed.display_name,
            now_loaded,
            new_delta,
        );
    }
}

impl OcrBackend for ManagedLocalOcr {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn kind(&self) -> OcrBackendKind {
        self.inner.kind()
    }

    fn info(&self) -> OcrBackendInfo {
        self.inner.info()
    }

    fn recognize(
        &self,
        input: &OcrInput<'_>,
        params: &OcrParams,
        cancel: &OcrCancel,
        deadline: Instant,
    ) -> Result<OcrOutput, OcrError> {
        self.lifecycle.begin_run();
        let was_loaded = self.inner.is_loaded();
        let before_bytes = (!was_loaded).then(|| (self.lifecycle.sampler)());
        let _guard = RunGuard {
            managed: self,
            before_bytes,
        };
        self.inner.recognize(input, params, cancel, deadline)
    }
}

type LocalOcrCache = HashMap<(&'static str, PathBuf), Arc<kotone_ocr::local::LocalPpOcr>>;

pub struct OcrEngines {
    local: Arc<Mutex<LocalOcrCache>>,
    deepseek: Arc<kotone_ocr::DeepSeekOcr>,
    /// 本地识别排的那一个队（[`super::ocr_queue`]）。
    queue: super::ocr_queue::OcrQueue,
    /// 本地 OCR 内存增量采样、手动卸载与闲置自动卸载协调器。
    lifecycle: Arc<OcrLifecycle>,
}

impl Drop for OcrEngines {
    fn drop(&mut self) {
        self.lifecycle.shutdown();
    }
}

fn package_dir(root: &std::path::Path, package: &ModelPackage) -> PathBuf {
    // 韩文包保留 M2 起的隔离冒烟覆盖（KOTONE_OCR_MODEL_DIR）。
    if package.id == manifest::KOREAN_MOBILE_ID {
        return kotone_ocr::local_model_dir(root);
    }
    manifest::package_dir(root, package)
}

impl OcrEngines {
    pub fn new(app: &AppHandle) -> Self {
        let source_app = app.clone();
        let source: kotone_ocr::deepseek::ConnectionSource = Arc::new(move || {
            let Some(shared) = source_app.try_state::<SharedState>() else {
                return Err("应用状态尚未就绪".into());
            };
            let id = kotone_ocr::catalog::deepseek_connection_id(&shared.settings.read().unwrap());
            match id {
                None => Ok(None),
                Some(id) => shared.connections.resolve(&id).map(Some),
            }
        });
        let local = Arc::new(Mutex::new(HashMap::new()));
        let queue = super::ocr_queue::OcrQueue::new();
        let local_for_unload = local.clone();
        let unloader: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            let instances: Vec<Arc<kotone_ocr::local::LocalPpOcr>> = {
                let cache = local_for_unload.lock().unwrap();
                cache.values().cloned().collect()
            };
            let mut any = false;
            for backend in instances {
                if backend.unload() {
                    any = true;
                }
            }
            any
        });
        let sampler: Arc<dyn Fn() -> u64 + Send + Sync> =
            Arc::new(super::diagnostics_cmd::current_process_memory_bytes);
        let lifecycle = OcrLifecycle::new(DEFAULT_IDLE_UNLOAD, queue.clone(), sampler, unloader);
        Self {
            local,
            deepseek: Arc::new(kotone_ocr::DeepSeekOcr::new(source)),
            queue,
            lifecycle,
        }
    }

    fn local(&self, root: &std::path::Path, package: &'static ModelPackage) -> Arc<dyn OcrBackend> {
        let dir = package_dir(root, package);
        let mut cache = self.local.lock().unwrap();
        cache.retain(|(id, cached), _| *id != package.id || *cached == dir);
        let inner: Arc<dyn LocalOcrHandle> = cache
            .entry((package.id, dir.clone()))
            .or_insert_with(|| Arc::new(kotone_ocr::local::LocalPpOcr::with_package(dir, *package)))
            .clone();
        let managed: Arc<dyn OcrBackend> = Arc::new(ManagedLocalOcr {
            id: package.id,
            display_name: package.display_name,
            inner,
            lifecycle: self.lifecycle.clone(),
        });
        // 排地基的本地识别队（收尾小修 11g）
        Arc::new(super::ocr_queue::Queued::new(managed, self.queue.clone()))
    }

    /// 当前本地 OCR 模型的加载状态与内存增量快照。
    pub fn local_snapshot(&self) -> LocalOcrSnapshot {
        self.lifecycle.snapshot()
    }

    /// 全部 OCR 后端（工具服务 `ocr.backends`），本地包目录按给定配置计算。
    pub fn all(&self, settings: &Settings) -> Vec<Arc<dyn OcrBackend>> {
        let root = kotone_stt::model::models_dir_from(settings);
        let mut out: Vec<Arc<dyn OcrBackend>> = manifest::PACKAGES
            .iter()
            .map(|p| self.local(&root, p))
            .collect();
        out.push(self.deepseek.clone());
        out
    }

    /// 清单 ID 对应的后端（陪玩流程按当前设置解析）。
    pub fn by_model(&self, settings: &Settings, model_id: &str) -> Option<Arc<dyn OcrBackend>> {
        if model_id == kotone_ocr::catalog::DEEPSEEK_MODEL_ID {
            return Some(self.deepseek.clone());
        }
        let package = manifest::package(model_id)?;
        Some(self.local(&kotone_stt::model::models_dir_from(settings), package))
    }
}

/// 手动卸载本地 OCR 模型（供右上角资源占用明细卡片「停止」按钮调用）。
#[tauri::command]
pub(crate) async fn unload_ocr(
    engines: tauri::State<'_, OcrEngines>,
) -> Result<OcrUnloadResult, String> {
    let lifecycle = engines.lifecycle.clone();
    tauri::async_runtime::spawn_blocking(move || lifecycle.request_unload())
        .await
        .map_err(|e| format!("卸载本地文字识别模型失败：{e}"))
}

/// 一行识别结果：文字与它在图里的比例框 `[x, y, w, h]`（识别器没给框时为 None）。
pub type OcrLine = (String, Option<[f64; 4]>);

fn settings_of(app: &AppHandle) -> Settings {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

/// “只用本地识别”用哪个本地包（ADR 043 D7，和全局的选择无关）：全局选的（`active`，`settings.ocr.activeModelId`）是
/// 本地包、而且装好了就用它；否则用清单顺序（推荐的在前）里装好的第一个；一个都没装好时 None。`ready` 核对一个包装好没有。
pub fn pick_local(
    active: &str,
    ready: impl Fn(&ModelPackage) -> bool,
) -> Option<&'static ModelPackage> {
    manifest::package(active.trim())
        .filter(|p| ready(p))
        .or_else(|| manifest::PACKAGES.iter().find(|p| ready(p)))
}

/// 一个本地包都没装好时推荐下载的那个（清单里标了推荐的第一个：PP-OCRv5 mobile 中英日）。
pub fn recommended_local() -> &'static ModelPackage {
    manifest::PACKAGES
        .iter()
        .find(|p| p.recommended)
        .unwrap_or(&manifest::PACKAGES[0])
}

/// [`pick_local`] 的结果 → 给插件的状态：能用（用哪个）、没有（推荐下载哪个、多大）。
pub fn local_status_with(
    active: &str,
    ready: impl Fn(&ModelPackage) -> bool,
) -> kotone_plugin::bridge::LocalOcr {
    match pick_local(active, ready) {
        Some(p) => kotone_plugin::bridge::LocalOcr::Ready {
            model: p.id.to_string(),
            name: p.display_name.to_string(),
        },
        None => {
            let p = recommended_local();
            kotone_plugin::bridge::LocalOcr::Missing {
                model: p.id.to_string(),
                name: p.display_name.to_string(),
                bytes: p.total_bytes(),
            }
        }
    }
}

/// 这个本地包在当前模型目录里装好了没有（逐文件核对大小和 SHA-256，按大小和修改时间缓存）。
fn local_ready(root: &std::path::Path, package: &ModelPackage) -> bool {
    super::model_catalog::verifier()
        .check(&package_dir(root, package), package)
        .state
        == kotone_ocr::install::PackageState::Ready
}

/// 本地文字识别能不能用（插件的 `Host::local_ocr`）。
pub fn local_status(app: &AppHandle) -> kotone_plugin::bridge::LocalOcr {
    let settings = settings_of(app);
    let root = kotone_stt::model::models_dir_from(&settings);
    local_status_with(&settings.ocr.active_model_id, |p| local_ready(&root, p))
}

/// 固定用本地包识别一张图（插件的 `Host::screen_text(.., local_only = true)`），包按 [`pick_local`] 选。
pub fn ocr_image_local(
    app: &AppHandle,
    image: &kotone_tools::image::RgbaImage,
    cancel: &OcrCancel,
) -> Result<Vec<OcrLine>, String> {
    let settings = settings_of(app);
    let root = kotone_stt::model::models_dir_from(&settings);
    let package = pick_local(&settings.ocr.active_model_id, |p| local_ready(&root, p))
        .ok_or("没有装好的本地文字识别模型")?;
    let backend = app.state::<OcrEngines>().local(&root, package);
    recognize(backend.as_ref(), image, cancel)
}

/// 用陪玩选定的 OCR 模型识别一张图：返回每行文字与它在图里的比例框 `[x, y, w, h]`（0–1）。自动化的 `ocr()`（程序的停止，
/// [`OcrCancel::linked`]）、`game.look`（这次调用被丢下）、插件截字共用；调用方不等了就取消，排着的当场出队（收尾小修 11g，
/// 第三批审查后每一路都带自己的取消）。
pub fn ocr_image_with(
    app: &AppHandle,
    image: &kotone_tools::image::RgbaImage,
    cancel: &OcrCancel,
) -> Result<Vec<OcrLine>, String> {
    let settings = settings_of(app);
    let (_, backend) = ocr_backend(app, &settings)?;
    recognize(backend.as_ref(), image, cancel)
}

fn recognize(
    backend: &dyn OcrBackend,
    image: &kotone_tools::image::RgbaImage,
    cancel: &OcrCancel,
) -> Result<Vec<OcrLine>, String> {
    let info = backend.info();
    if !info.ready {
        return Err(format!(
            "文字识别模型还不能用：{}",
            info.reason.unwrap_or(info.state)
        ));
    }
    let png = if backend.kind() == kotone_core::ocr::OcrBackendKind::Online {
        kotone_tools::image::encode_png(image).map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    let output = backend
        .recognize(
            &OcrInput {
                width: image.width(),
                height: image.height(),
                rgba: image.pixels(),
                png: &png,
            },
            &OcrParams {
                language: info.default_language,
                options: Value::Null,
            },
            cancel,
            Instant::now() + Duration::from_secs(20),
        )
        .map_err(|e| format!("文字识别失败：{e}"))?;
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    Ok(output
        .observations
        .into_iter()
        .map(|o| {
            let rect = o
                .bbox
                .map(|b| [b.x / w, b.y / h, b.width / w, b.height / h]);
            (o.text, rect)
        })
        .collect())
}

/// 当前 OCR 模型及其后端；没有可用模型时给出可操作的提示（以前在 `companion/companion.rs`，ADR 061 第 4 期读游戏聊天挪进地基时
/// 跟着挪过来）。
pub(crate) fn ocr_backend(
    app: &AppHandle,
    settings: &Settings,
) -> Result<(String, Arc<dyn OcrBackend>), String> {
    let root = kotone_stt::model::models_dir_from(settings);
    let model = kotone_ocr::catalog::resolve_active(
        settings,
        &root,
        crate::foundation::model_catalog::verifier(),
    )
    .ok_or("看游戏聊天需要文字识别模型：请在「设置 → 模型 → 文字识别」下载并选择一个")?;
    let backend = app
        .state::<OcrEngines>()
        .by_model(settings, &model)
        .ok_or_else(|| format!("所选文字识别模型 {model} 不在清单里，请重新选择"))?;
    Ok((model, backend))
}

/// 当前的文字识别后端能不能用；不能用时给出原因。
pub(crate) fn ready_ocr_backend(
    app: &AppHandle,
    settings: &Settings,
) -> Result<(String, Arc<dyn OcrBackend>), String> {
    let (ocr_model, backend) = ocr_backend(app, settings)?;
    let info = backend.info();
    if !info.ready {
        return Err(format!(
            "文字识别模型 {ocr_model} 还不能用：{}",
            info.reason.unwrap_or_else(|| info.state.clone())
        ));
    }
    Ok((ocr_model, backend))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR 043 D7：三选一固定用本地识别，和全局的选择无关。
    #[test]
    fn local_only_picks_a_local_package_whatever_the_global_choice() {
        let mobile = manifest::CH_MOBILE.id;
        let server = manifest::CH_SERVER.id;
        fn installed<'a>(ids: &'a [&'a str]) -> impl Fn(&ModelPackage) -> bool + 'a {
            move |p| ids.contains(&p.id)
        }
        // 全局选的是在线识别（DeepSeek）、装了一个本地包：用本地的
        let deepseek = kotone_ocr::catalog::DEEPSEEK_MODEL_ID;
        assert_eq!(
            pick_local(deepseek, installed(&[server])).map(|p| p.id),
            Some(server)
        );
        // 全局选的是装好的本地包：就用它（不换成清单里排前面的）
        assert_eq!(
            pick_local(server, installed(&[mobile, server])).map(|p| p.id),
            Some(server)
        );
        // 全局选的本地包没装好（删了、坏了）：用装好的第一个
        assert_eq!(
            pick_local(server, installed(&[mobile])).map(|p| p.id),
            Some(mobile)
        );
        // 没选：照清单顺序（推荐的在前）
        assert_eq!(
            pick_local("", installed(&[server, mobile])).map(|p| p.id),
            Some(mobile)
        );
        // 一个都没装：没有，状态里推荐下载 mobile（约 21 MB）
        assert!(pick_local(deepseek, installed(&[])).is_none());
        match local_status_with(deepseek, installed(&[])) {
            kotone_plugin::bridge::LocalOcr::Missing { model, bytes, .. } => {
                assert_eq!(model, mobile);
                assert_eq!(bytes, manifest::CH_MOBILE.total_bytes());
                assert!(bytes > 20_000_000 && bytes < 23_000_000, "{bytes}");
            }
            other => panic!("{other:?}"),
        }
        match local_status_with(deepseek, installed(&[mobile])) {
            kotone_plugin::bridge::LocalOcr::Ready { model, .. } => assert_eq!(model, mobile),
            other => panic!("{other:?}"),
        }
        assert!(recommended_local().recommended);
    }

    #[test]
    fn idle_evaluation_respects_timeout_and_queue_activity() {
        let t0 = Instant::now();
        let timeout = DEFAULT_IDLE_UNLOAD;
        assert_eq!(timeout, Duration::from_secs(300));
        // 未加载：退出监视
        assert_eq!(
            evaluate_idle(false, 0, true, Some(t0), t0 + timeout, timeout),
            IdleDecision::Exit
        );
        // 正在识别或队列不空闲：不卸载
        assert!(matches!(
            evaluate_idle(true, 1, true, Some(t0), t0 + timeout, timeout),
            IdleDecision::BusyWait(_)
        ));
        assert!(matches!(
            evaluate_idle(true, 0, false, Some(t0), t0 + timeout, timeout),
            IdleDecision::BusyWait(_)
        ));
        // 尚差 1 秒到 5 分钟：继续等待剩余 1 秒
        assert_eq!(
            evaluate_idle(
                true,
                0,
                true,
                Some(t0),
                t0 + Duration::from_secs(299),
                timeout
            ),
            IdleDecision::Wait(Duration::from_secs(1))
        );
        // 刚好满 5 分钟且队列空闲：立即卸载
        assert_eq!(
            evaluate_idle(true, 0, true, Some(t0), t0 + timeout, timeout),
            IdleDecision::UnloadNow
        );
        // 超过 5 分钟：同样立即卸载
        assert_eq!(
            evaluate_idle(
                true,
                0,
                true,
                Some(t0),
                t0 + Duration::from_secs(600),
                timeout
            ),
            IdleDecision::UnloadNow
        );
    }

    struct FakeLocalOcr {
        loaded: Mutex<bool>,
        loads: std::sync::atomic::AtomicUsize,
        unloads: std::sync::atomic::AtomicUsize,
        mem_bytes: Arc<std::sync::atomic::AtomicU64>,
        load_delta: u64,
        gate: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    }

    impl FakeLocalOcr {
        fn new(mem_bytes: Arc<std::sync::atomic::AtomicU64>, load_delta: u64) -> Self {
            Self {
                loaded: Mutex::new(false),
                loads: std::sync::atomic::AtomicUsize::new(0),
                unloads: std::sync::atomic::AtomicUsize::new(0),
                mem_bytes,
                load_delta,
                gate: Mutex::new(None),
            }
        }
    }

    impl OcrBackend for FakeLocalOcr {
        fn id(&self) -> &str {
            "fake-local-ocr"
        }
        fn kind(&self) -> OcrBackendKind {
            OcrBackendKind::Local
        }
        fn info(&self) -> OcrBackendInfo {
            unimplemented!()
        }
        fn recognize(
            &self,
            _: &OcrInput<'_>,
            _: &OcrParams,
            _: &OcrCancel,
            _: Instant,
        ) -> Result<OcrOutput, OcrError> {
            {
                let mut loaded = self.loaded.lock().unwrap();
                if !*loaded {
                    *loaded = true;
                    self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    self.mem_bytes
                        .fetch_add(self.load_delta, std::sync::atomic::Ordering::SeqCst);
                }
            }
            if let Some((entered, release)) = self.gate.lock().unwrap().take() {
                let _ = entered.send(());
                let _ = release.recv();
            }
            Ok(OcrOutput {
                observations: Vec::new(),
                raw_text: None,
                truncated: false,
                warnings: Vec::new(),
                model_version: "test".into(),
                cold_start: false,
                phases: Vec::new(),
                extra: Value::Null,
            })
        }
    }

    impl FakeLocalOcr {
        fn unload_session(&self) -> bool {
            let mut loaded = self.loaded.lock().unwrap();
            if *loaded {
                *loaded = false;
                self.unloads
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.mem_bytes
                    .fetch_sub(self.load_delta, std::sync::atomic::Ordering::SeqCst);
                true
            } else {
                false
            }
        }
    }

    impl LocalOcrHandle for FakeLocalOcr {
        fn is_loaded(&self) -> bool {
            *self.loaded.lock().unwrap()
        }
    }

    fn run_fake(backend: &dyn OcrBackend) {
        let px = [0u8; 4];
        backend
            .recognize(
                &OcrInput {
                    width: 1,
                    height: 1,
                    rgba: &px,
                    png: &[],
                },
                &OcrParams {
                    language: "zh".into(),
                    options: Value::Null,
                },
                &OcrCancel::new(),
                Instant::now() + Duration::from_secs(5),
            )
            .unwrap();
    }

    #[test]
    fn manual_unload_immediate_when_idle_and_records_memory_delta() {
        let mem = Arc::new(std::sync::atomic::AtomicU64::new(100 * 1024 * 1024));
        let delta = 84 * 1024 * 1024;
        let fake = Arc::new(FakeLocalOcr::new(mem.clone(), delta));
        let queue = super::super::ocr_queue::OcrQueue::new();
        let mem_sample = mem.clone();
        let fake_unload = fake.clone();
        let lifecycle = OcrLifecycle::new(
            DEFAULT_IDLE_UNLOAD,
            queue.clone(),
            Arc::new(move || mem_sample.load(std::sync::atomic::Ordering::SeqCst)),
            Arc::new(move || fake_unload.unload_session()),
        );
        let backend = super::super::ocr_queue::Queued::new(
            Arc::new(ManagedLocalOcr {
                id: "test-ocr",
                display_name: "测试本地识别",
                inner: fake.clone(),
                lifecycle: lifecycle.clone(),
            }),
            queue,
        );

        assert!(!lifecycle.snapshot().loaded);
        run_fake(&backend);
        assert_eq!(
            lifecycle.snapshot(),
            LocalOcrSnapshot {
                loaded: true,
                detail: Some("测试本地识别".into()),
                delta_bytes: Some(delta),
            }
        );

        // 空闲时手动卸载：立即释放并清零
        assert_eq!(
            lifecycle.request_unload(),
            OcrUnloadResult {
                unloaded: true,
                deferred: false,
            }
        );
        assert!(!fake.is_loaded());
        assert_eq!(lifecycle.snapshot(), LocalOcrSnapshot::default());
        // 再次卸载幂等
        assert_eq!(
            lifecycle.request_unload(),
            OcrUnloadResult {
                unloaded: false,
                deferred: false,
            }
        );
        lifecycle.shutdown();
    }

    #[test]
    fn manual_unload_while_recognizing_defers_until_completion() {
        let mem = Arc::new(std::sync::atomic::AtomicU64::new(100 * 1024 * 1024));
        let delta = 64 * 1024 * 1024;
        let fake = Arc::new(FakeLocalOcr::new(mem.clone(), delta));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *fake.gate.lock().unwrap() = Some((entered_tx, release_rx));
        let queue = super::super::ocr_queue::OcrQueue::new();
        let mem_sample = mem.clone();
        let fake_unload = fake.clone();
        let lifecycle = OcrLifecycle::new(
            DEFAULT_IDLE_UNLOAD,
            queue.clone(),
            Arc::new(move || mem_sample.load(std::sync::atomic::Ordering::SeqCst)),
            Arc::new(move || fake_unload.unload_session()),
        );
        let backend = Arc::new(super::super::ocr_queue::Queued::new(
            Arc::new(ManagedLocalOcr {
                id: "test-ocr",
                display_name: "测试本地识别",
                inner: fake.clone(),
                lifecycle: lifecycle.clone(),
            }),
            queue,
        ));

        let b = backend.clone();
        let worker = std::thread::spawn(move || run_fake(b.as_ref()));
        entered_rx.recv().unwrap();

        // 识别中请求卸载：标记待卸，不强行中断当前识别
        assert_eq!(
            lifecycle.request_unload(),
            OcrUnloadResult {
                unloaded: false,
                deferred: true,
            }
        );
        assert!(fake.is_loaded());

        // 当前识别结束 → 立刻释放
        release_tx.send(()).unwrap();
        worker.join().unwrap();
        assert!(!fake.is_loaded());
        assert_eq!(lifecycle.snapshot(), LocalOcrSnapshot::default());
        lifecycle.shutdown();
    }

    #[test]
    fn idle_auto_unload_releases_and_allows_subsequent_lazy_reload() {
        let mem = Arc::new(std::sync::atomic::AtomicU64::new(100 * 1024 * 1024));
        let delta = 50 * 1024 * 1024;
        let fake = Arc::new(FakeLocalOcr::new(mem.clone(), delta));
        let queue = super::super::ocr_queue::OcrQueue::new();
        let mem_sample = mem.clone();
        let fake_unload = fake.clone();
        let lifecycle = OcrLifecycle::new(
            Duration::from_millis(40),
            queue.clone(),
            Arc::new(move || mem_sample.load(std::sync::atomic::Ordering::SeqCst)),
            Arc::new(move || fake_unload.unload_session()),
        );
        let backend = super::super::ocr_queue::Queued::new(
            Arc::new(ManagedLocalOcr {
                id: "test-ocr",
                display_name: "测试本地识别",
                inner: fake.clone(),
                lifecycle: lifecycle.clone(),
            }),
            queue,
        );

        run_fake(&backend);
        assert!(fake.is_loaded());
        assert!(lifecycle.snapshot().loaded);

        // 等待短超时自动卸载
        let deadline = Instant::now() + Duration::from_secs(2);
        while fake.is_loaded() {
            assert!(Instant::now() < deadline, "闲置自动卸载超时未触发");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(lifecycle.snapshot(), LocalOcrSnapshot::default());
        assert_eq!(fake.unloads.load(std::sync::atomic::Ordering::SeqCst), 1);

        // 卸载后再次调用照常懒加载
        run_fake(&backend);
        assert!(fake.is_loaded());
        assert_eq!(fake.loads.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(lifecycle.snapshot().delta_bytes, Some(delta));
        lifecycle.shutdown();
    }
}
