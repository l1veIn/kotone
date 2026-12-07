//! 地基·听的外壳（ADR 056）：把 [`kotone_stt::hearing::Hearing`]（就绪、加载 / 卸下本地模型）接到桌面上——
//! 状态经总线上的 `hearing.status` 推给前端（`kotone://bus`）和外部 Agent，托盘、唤醒、插件跟着走；
//! 热键入场票据；没就绪时按要听的热键只提示、不吞键（D8，[`not_ready_hint`]）。
//!
//! - 在线识别：打开 Kotone 就就绪（有 Key），没有加载这一步；换了识别模型也自动跟上（[`after_asr_change`]）。
//! - 本地识别：要先加载（托盘「加载 / 卸下本地识别」、设置页、热键，或开了「打开 Kotone 时加载」）。加载只管模型在
//!   不在内存里：热键一直登记着（`hotkey.rs`，钩子在没就绪时放行要听的键）。
//!
//! 子模块：`wake`（唤醒词监听）、`app_audio`（录某个程序的声音，伙伴的 `hearing.listen_app`）、`commands`（Tauri 命令）。

pub mod app_audio;
pub mod commands;
mod listen_core;
pub mod plugin_listen;
pub mod wake;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tauri::{AppHandle, Manager};

use kotone_core::settings::Settings;
use kotone_stt::hearing::local_model::LocalModelPhase;
use kotone_stt::hearing::{Hearing, HearingStatus, Stage};

pub use kotone_stt::hearing::asr_is_remote;

/// 录某个程序的声音、切句、识别，一句一句交给调用它的会话（`hearing.listen_app`，同传和伙伴的“耳朵”都用它）。
pub use app_audio::start as listen_app;

use crate::SharedState;

/// 热键入场：设置事务、Esc 取消期间暂停入场；加载 / 卸下、重注册以后排着队的旧事件凭票据作废。
/// 能不能入场还要看“听”就绪没有（调用方传进来：`Hearing` 缓存的那一份，和钩子读的是同一个原子量）。
pub struct InputAdmission {
    /// 拿票据和暂停互斥：票据和这次暂停 / 换代一起看，不会拿到暂停中途的新票据。
    lock: Mutex<()>,
    epoch: AtomicU64,
    pauses: Arc<AtomicUsize>,
}

/// Pause only input admission; no mutex is held while asynchronous cancellation runs.
pub struct InputPause(Arc<AtomicUsize>);

impl Drop for InputPause {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl InputAdmission {
    pub fn new() -> Self {
        Self {
            lock: Mutex::new(()),
            epoch: AtomicU64::new(0),
            pauses: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// `ready`：“听”现在就绪没有。没就绪、暂停中都不发票据。
    pub fn ticket(&self, ready: bool) -> Option<u64> {
        let _lock = self.lock.lock().unwrap();
        (ready && self.pauses.load(Ordering::SeqCst) == 0)
            .then(|| self.epoch.load(Ordering::SeqCst))
    }

    pub fn accepts(&self, ticket: u64, ready: bool) -> bool {
        self.ticket(ready) == Some(ticket)
    }

    /// Discard queued input and refuse new tickets until the last pause ends.
    pub fn pause(&self) -> InputPause {
        let _lock = self.lock.lock().unwrap();
        self.pauses.fetch_add(1, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst);
        InputPause(self.pauses.clone())
    }

    /// 加载 / 卸下以后：排着队的旧票据作废。
    pub fn renew(&self) {
        let _lock = self.lock.lock().unwrap();
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }
}

impl Default for InputAdmission {
    fn default() -> Self {
        Self::new()
    }
}

/// 外壳持有的“听”：`Hearing` + 热键入场 + 跟着识别模型走的那几样。
pub struct HearingManager {
    pub hearing: Arc<Hearing>,
    inputs: InputAdmission,
    /// 设置提交里的热键登记与启动时的登记串行。
    configuration: Mutex<()>,
    /// 上次推送状态时的识别引擎 / 模型：变化 = 玩家换了识别模型
    last_asr: Mutex<Option<(String, String)>>,
    /// 换模型以后的自动加载 / 卸下串行执行
    follow: Arc<tokio::sync::Mutex<()>>,
    /// 上次推送状态时的就绪：变了才重新登记 RegisterHotKey 后端的键、收放输入条（就绪本身在 `Hearing` 里，
    /// 加载 / 卸下时它自己先变，所以这里另记“推送过的”）。
    emitted_ready: AtomicBool,
    /// 最近一次加载本地 ASR 模型前后测得的主进程内存增量（字节）；未加载或卸载后为 None。
    loaded_delta_bytes: Mutex<Option<u64>>,
}

impl HearingManager {
    pub fn new(hearing: Arc<Hearing>) -> Self {
        Self {
            hearing,
            inputs: InputAdmission::new(),
            configuration: Mutex::new(()),
            last_asr: Mutex::new(None),
            follow: Arc::new(tokio::sync::Mutex::new(())),
            emitted_ready: AtomicBool::new(false),
            loaded_delta_bytes: Mutex::new(None),
        }
    }

    pub fn loaded_delta_bytes(&self) -> Option<u64> {
        *self.loaded_delta_bytes.lock().unwrap()
    }

    pub(crate) fn set_loaded_delta_bytes(&self, bytes: Option<u64>) {
        *self.loaded_delta_bytes.lock().unwrap() = bytes;
    }

    /// 设置提交与启动时的热键登记共用此锁；不跨异步持有。
    pub fn configuration_guard(&self) -> MutexGuard<'_, ()> {
        self.configuration.lock().unwrap()
    }

    /// 热键入场票据（“听”没就绪时没有）。
    pub fn input_ticket(&self) -> Option<u64> {
        self.inputs.ticket(ready_cached())
    }

    pub fn accepts_input(&self, ticket: u64) -> bool {
        self.inputs.accepts(ticket, ready_cached())
    }

    pub fn pause_inputs(&self) -> InputPause {
        self.inputs.pause()
    }

    pub fn status(&self, settings: &Settings, stage: Option<String>) -> HearingStatus {
        self.hearing.status(settings, stage)
    }
}

/// “听”就绪没有：`Hearing` 缓存的那一份（它建在 `kotone_core::hotkey_options::hearing_ready_cell()` 上，钩子读的
/// 也是这个原子量）。设置 / 连接 / 凭据变了经 [`snapshot_and_emit`] 重新算，加载 / 卸下时 `Hearing` 自己重新算。
pub fn ready_cached() -> bool {
    kotone_core::hotkey_options::hearing_ready()
}

/// 现在能听吗（在线识别有 Key / 本地模型加载了）。和 [`ready_cached`] 是同一份。
pub fn ready(app: &AppHandle) -> bool {
    app.try_state::<HearingManager>()
        .is_some_and(|manager| manager.hearing.ready())
}

/// 本地模型的加载相位（没有“听”时当没加载）。
pub fn phase(app: &AppHandle) -> LocalModelPhase {
    app.try_state::<HearingManager>()
        .map_or(LocalModelPhase::Unloaded, |manager| manager.hearing.phase())
}

/// 现在的全量状态。
pub fn current_status(app: &AppHandle, stage: Option<String>) -> Option<HearingStatus> {
    let state = app.try_state::<SharedState>()?;
    let manager = app.try_state::<HearingManager>()?;
    let settings = state.settings.read().unwrap().clone();
    Some(manager.status(&settings, stage))
}

/// 设置、连接、凭据（Key）变了以后都经过这里（设置提交、存 / 删连接、换识别模型、加载 / 卸下）：先重新算一次
/// “听”的就绪（钩子、入场票据、编排器读的就是这一份），再组装状态推送；托盘、唤醒、插件跟着走；对外事件 `hearing.status`。
pub fn snapshot_and_emit(app: &AppHandle, stage: Option<String>) -> Option<HearingStatus> {
    let manager = app.try_state::<HearingManager>()?;
    manager.hearing.refresh_ready();
    let status = current_status(app, stage)?;
    let was_ready = manager.emitted_ready.swap(status.ready, Ordering::SeqCst);
    if was_ready != status.ready {
        // RegisterHotKey 后端放行不了键：就绪变了重新登记（低层钩子自己读原子量，不用动）
        if let Some(hotkeys) = app.try_state::<super::hotkey::HotkeyManager>() {
            hotkeys.hearing_ready_changed(app);
        }
    }
    // 托盘「加载 / 卸下本地识别」：只在本地识别时出现，文案随相位变（加载、卸下完成都经过这里）
    crate::tray::sync(app, &status);
    // “听”就绪没有：写进状态表的 kotone 命名空间（ADR 075 第 3 期；和现在一样的不写）
    crate::foundation::catalog::live_changed();
    // 语音唤醒跟随“听”的就绪与设置（设置保存的最后一步也经过这里）。
    wake::sync(app);
    // 插件跟着设置启停（例如游戏语音的转发，ADR 020、038）。
    crate::plugins::plugins::settings_changed(app);
    // 全量状态发到总线上（ADR 057）：界面经 `kotone://bus` 收（前端启动时也会主动 hearing_status 对齐），外部 Agent
    // 从对外事件流读
    if let Ok(value) = serde_json::to_value(&status) {
        crate::foundation::bus::publish_kotone("hearing.status", value);
    }
    follow_asr(app, &manager, &status);
    Some(status)
}

/// 每次推送状态时检查：识别模型换了 → 跟着加载 / 卸下本地模型。只调度，不在这里等。
fn follow_asr(app: &AppHandle, manager: &HearingManager, status: &HearingStatus) {
    let current = (
        status.engine_id.clone().unwrap_or_default(),
        status.model_id.clone().unwrap_or_default(),
    );
    let previous = {
        let mut last = manager.last_asr.lock().unwrap();
        let previous = last.clone();
        *last = Some(current.clone());
        previous
    };
    if let Some(previous) = previous {
        if previous != current {
            manager.hearing.clear_error();
            let previous_was_remote = kotone_stt::model::is_remote_model(&previous.1);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                after_asr_change(&app, previous_was_remote).await;
            });
        }
    }
}

/// 等本地模型离开过渡态（最多约 30 秒），返回稳定后的相位。
async fn settled_phase(app: &AppHandle) -> LocalModelPhase {
    for _ in 0..150 {
        let phase = phase(app);
        if matches!(phase, LocalModelPhase::Unloaded | LocalModelPhase::Loaded) {
            return phase;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    phase(app)
}

/// 换了识别模型 / 引擎之后（设置页、工具、settings.update 等所有入口都经 snapshot_and_emit 到这里）：
/// - 新模型在线：直接就绪；本地模型还在内存里就卸下（以前换到在线识别会重启运行时、顺带卸掉本地模型）；
/// - 从在线换成本地：立即加载一次，热键不会突然失灵（D9）；
/// - 本地换本地：加载着就保持「重新加载生效」提示，没加载不动。
pub async fn after_asr_change(app: &AppHandle, previous_was_remote: bool) {
    let Some(follow) = app
        .try_state::<HearingManager>()
        .map(|manager| manager.follow.clone())
    else {
        return;
    };
    let _serial = follow.lock().await;
    let phase = settled_phase(app).await;
    let now_remote = {
        let state = app.state::<SharedState>();
        let settings = state.settings.read().unwrap();
        asr_is_remote(&settings)
    };
    if now_remote {
        if phase == LocalModelPhase::Loaded {
            kotone_core::log::log("识别模型换成在线识别：卸下本地模型");
            if let Err(e) = unload_inner(app, false).await {
                kotone_core::log::log(&format!("换成在线识别后卸下本地模型失败: {e}"));
            }
        }
        return;
    }
    if !previous_was_remote || phase != LocalModelPhase::Unloaded {
        return;
    }
    kotone_core::log::log("识别模型从在线换成本地，自动加载");
    if let Err(e) = load(app).await {
        kotone_core::log::log(&format!("切换识别模型后自动加载失败: {e}"));
    }
}

/// 启动时（lib.rs setup）：在线识别打开就就绪，不用加载；本地识别看「打开 Kotone 时加载」（`ui.autoStart`）。
pub fn should_load_on_launch(settings: &Settings) -> bool {
    settings.ui.auto_start && !asr_is_remote(settings)
}

/// 语音识别没准备好时的提示文案：(标题, 说明)。Loaded（就绪）返回 None。
/// 在线识别没有加载这一步：就绪当 Loaded、没就绪当 Unloaded（原因在 `error`）。
pub fn not_ready_text(
    phase: LocalModelPhase,
    remote: bool,
    error: Option<&str>,
    toggle_hotkey: &str,
) -> Option<(String, String)> {
    let what = if remote {
        "语音识别"
    } else {
        "本地语音识别"
    };
    match phase {
        LocalModelPhase::Loaded => None,
        LocalModelPhase::Loading => Some((format!("{what}正在准备…"), "准备好就能用了".into())),
        LocalModelPhase::Unloading => Some((format!("{what}正在停止"), "稍后再试".into())),
        LocalModelPhase::Unloaded => {
            if let Some(error) = error.map(str::trim).filter(|e| !e.is_empty()) {
                let mut short: String = error.chars().take(60).collect();
                if error.chars().count() > 60 {
                    short.push('…');
                }
                return Some((format!("{what}出问题了"), short));
            }
            if remote {
                return Some((
                    "语音识别还没准备好".into(),
                    "打开 Kotone，看看「设置 → 模型 → 语音识别」".into(),
                ));
            }
            let toggle = toggle_hotkey.trim();
            let how = if toggle.is_empty() {
                "打开 Kotone，点「启动」".to_string()
            } else {
                format!("按 {toggle} 启动，或在 Kotone 里点「启动」")
            };
            Some(("本地语音识别未启动".into(), how))
        }
    }
}

/// 没就绪时按了要听的热键（键照常传给游戏）：在气泡里提示（呼叫键、快捷指令、插件登记的要听的命令）。
/// 气泡关着时就不提示。
pub fn not_ready_hint(app: &AppHandle) {
    let Some((title, detail)) = not_ready_message(app) else {
        return;
    };
    kotone_core::log::log(&format!("not-ready hint: {title}"));
    crate::bubble::hint(app, &title, &detail);
}

/// 没就绪时的提示：(标题, 说明)；就绪时 None。
fn not_ready_message(app: &AppHandle) -> Option<(String, String)> {
    let (Some(manager), Some(state)) = (
        app.try_state::<HearingManager>(),
        app.try_state::<SharedState>(),
    ) else {
        return None;
    };
    let settings = state.settings.read().unwrap().clone();
    let hearing = &manager.hearing;
    let remote = asr_is_remote(&settings);
    let ready = hearing.ready();
    let phase = if remote {
        if ready {
            LocalModelPhase::Loaded
        } else {
            LocalModelPhase::Unloaded
        }
    } else {
        hearing.phase()
    };
    let error = hearing.not_ready_reason(&settings);
    not_ready_text(
        phase,
        remote,
        error.as_deref(),
        // “启动 / 停止本地语音识别”的热键 ADR 063 第 2 期删了：提示只说托盘和模型页
        "",
    )
}

/// 自动化的“听一句”（ADR 056 第 4 期，程序里的 `listen`）：交给地基·听（[`Hearing::listen_once`]），阻塞到听完。
/// - 方式要的键不对（不是热键触发的那一次用 `release` / `again` / `auto`，`release` 碰上按一下的热键）：Err，程序出错；
/// - “听”没就绪：照呼叫键现在的做法在气泡里提示怎么加载，返回 cancelled、`reason` 是那句提示；
/// - 没有键的等说话队列空了再开麦（不掐她正在说的话）；有键的照呼叫键那样开麦就掐；
/// - 悬浮窗上写明是谁在听（`who`：调用方给，“自动化：名字”或插件带的自动化自己的名字，状态事件带它，`bubble.rs` 照它画）；程序被停（“停下”）时正在听的返回 cancelled。
/// - 在线识别的费用记给这条自动化（`caller`，ADR 067）。
pub fn listen_once(
    app: &AppHandle,
    args: &kotone_core::listen_once::ListenArgs,
    caller: &kotone_core::catalog::Caller,
    who: &str,
    key: Option<kotone_core::hotkey_hold::ThisKey>,
    stopped: kotone_stt::hearing::orchestrator::Stopped,
) -> Result<kotone_core::listen_once::Heard, String> {
    kotone_stt::hearing::orchestrator::check_listen_key(args.until, key.as_ref())?;
    let manager = app
        .try_state::<HearingManager>()
        .ok_or_else(|| "“听”还没准备好".to_string())?;
    if !manager.hearing.ready() {
        let reason = match not_ready_message(app) {
            Some((title, detail)) => format!("{title}：{detail}"),
            None => kotone_stt::hearing::orchestrator::NOT_READY_BEGIN.to_string(),
        };
        not_ready_hint(app);
        return Ok(kotone_core::listen_once::Heard::cancelled(reason));
    }
    // 没有键的（定时、游戏事件、她或外部 Agent 运行的）等说话队列空了再开麦：开麦会掐掉她正在说的话和排着的 `say()`
    let speech = app.clone();
    let request = kotone_stt::hearing::orchestrator::ListenRequest::new(args, who)
        .with_source(caller.clone())
        .with_key(key)
        .with_stopped(stopped)
        .with_quiet(std::sync::Arc::new(move || {
            !crate::foundation::output::speech_runtime(&speech).is_some_and(|s| s.busy())
        }));
    let hearing = manager.hearing.clone();
    tauri::async_runtime::block_on(async move { hearing.listen_once(request).await })
}

/// 悬浮窗上“谁在听”：自动化的名字（锚点：谁在听都显示在这同一个地方）。
pub fn who(automation: &str) -> String {
    let name = automation.trim();
    if name.is_empty() {
        "自动化".to_string()
    } else {
        format!("自动化：{name}")
    }
}

/// 在线识别不许手动卸下（工具 `hearing.unload`）：它没有加载这一步。
pub const ONLINE_HAS_NO_LOAD: &str = "在线识别没有加载 / 卸下：打开 Kotone 就能用";

/// 一条流程记录（发到总线上的 `kotone.process`，流程日志订阅）。
fn process_event(activity: &str, data: serde_json::Value) {
    crate::foundation::bus::publish_process(serde_json::json!({
        "caseId": kotone_core::process_log::app_session_id(),
        "activity": activity,
        "data": data
    }));
}

/// 本地语音识别模型当前的加载状态与内存增量快照（供右上角资源占用明细卡片展示）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalAsrSnapshot {
    pub loaded: bool,
    pub detail: Option<String>,
    pub delta_bytes: Option<u64>,
}

pub fn local_snapshot(app: &AppHandle) -> LocalAsrSnapshot {
    let Some(manager) = app.try_state::<HearingManager>() else {
        return LocalAsrSnapshot::default();
    };
    if manager.hearing.phase() != LocalModelPhase::Loaded {
        return LocalAsrSnapshot::default();
    }
    let detail = manager.hearing.loaded().map(|loaded| {
        kotone_stt::model::display_name(&loaded.model_id)
            .map(str::to_string)
            .unwrap_or(loaded.model_id)
    });
    LocalAsrSnapshot {
        loaded: true,
        detail,
        delta_bytes: manager.loaded_delta_bytes(),
    }
}

/// 加载本地模型（在线识别：就绪就直接返回状态，没就绪返回原因）。加载着、换了模型或会话设置时重新加载。
pub async fn load(app: &AppHandle) -> Result<HearingStatus, String> {
    let Some(hearing) = app
        .try_state::<HearingManager>()
        .map(|manager| manager.hearing.clone())
    else {
        return Err("“听”还没初始化".into());
    };
    process_event("hearing_load_requested", serde_json::json!({}));
    let started = std::time::Instant::now();
    let warmup_before: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
    let stage_app = app.clone();
    let stage_before = warmup_before.clone();
    let on_stage = move |stage: Stage| {
        match stage {
            Stage::Warmup => {
                process_event("model_warmup_started", serde_json::json!({}));
                *stage_before.lock().unwrap() =
                    Some(super::diagnostics_cmd::current_process_memory_bytes());
            }
            Stage::Unload => {
                *stage_before.lock().unwrap() = None;
                if let Some(manager) = stage_app.try_state::<HearingManager>() {
                    manager.set_loaded_delta_bytes(None);
                }
            }
        }
        if let Some(manager) = stage_app.try_state::<HearingManager>() {
            manager.inputs.renew();
        }
        snapshot_and_emit(&stage_app, Some(stage.as_str().to_string()));
    };
    let was_loaded = hearing.phase() == LocalModelPhase::Loaded;
    let result = hearing.load(&on_stage).await;
    if let Some(manager) = app.try_state::<HearingManager>() {
        manager.inputs.renew();
        if result.is_ok() && hearing.phase() == LocalModelPhase::Loaded {
            if let Some(before) = *warmup_before.lock().unwrap() {
                let after = super::diagnostics_cmd::current_process_memory_bytes();
                manager.set_loaded_delta_bytes(after.checked_sub(before).filter(|&d| d > 0));
            }
        } else if hearing.phase() != LocalModelPhase::Loaded {
            manager.set_loaded_delta_bytes(None);
        }
    }
    match &result {
        Ok(()) if hearing.phase() == LocalModelPhase::Loaded && !was_loaded => {
            kotone_core::log::log("local model loaded");
            process_event(
                "model_ready",
                serde_json::json!({
                    "outcome": "success",
                    "durationMs": started.elapsed().as_millis() as u64
                }),
            );
        }
        Ok(()) => {}
        Err(e) => {
            kotone_core::log::log(&format!("hearing load failed: {e}"));
            process_event(
                "hearing_load_failed",
                serde_json::json!({ "outcome": "error", "errorCode": "HEARING_LOAD_FAILED" }),
            );
        }
    }
    let status = snapshot_and_emit(app, None);
    match (result, status) {
        (Ok(()), Some(status)) => Ok(status),
        (Ok(()), None) => Err("“听”的状态未初始化".into()),
        (Err(e), _) => Err(e),
    }
}

/// 卸下本地模型（玩家点的：托盘、按钮、`hearing.unload`、切换热键）——取消进行中的会话、释放模型内存；
/// 用本地模型的同传一起停，它那段对话里收到一句说明。没加载时幂等返回。
pub async fn unload(app: &AppHandle) -> Result<HearingStatus, String> {
    unload_inner(app, true).await
}

/// `by_player = false`：换成在线识别时自动卸下（同传接着听，它的模型下一句从注册表重新拿）。
async fn unload_inner(app: &AppHandle, by_player: bool) -> Result<HearingStatus, String> {
    let Some(hearing) = app
        .try_state::<HearingManager>()
        .map(|manager| manager.hearing.clone())
    else {
        return Err("“听”还没初始化".into());
    };
    let stage_app = app.clone();
    let on_stage = move |stage: Stage| {
        if let Some(manager) = stage_app.try_state::<HearingManager>() {
            manager.inputs.renew();
            if stage == Stage::Unload {
                manager.set_loaded_delta_bytes(None);
            }
        }
        snapshot_and_emit(&stage_app, Some(stage.as_str().to_string()));
        if by_player {
            app_audio::stop_local(&stage_app);
        }
    };
    let unloaded = hearing.unload(&on_stage).await?;
    if let Some(manager) = app.try_state::<HearingManager>() {
        if hearing.phase() != LocalModelPhase::Loaded {
            manager.set_loaded_delta_bytes(None);
        }
    }
    if unloaded {
        kotone_core::log::log("local model unloaded");
        process_event(
            "local_model_unloaded",
            serde_json::json!({ "outcome": "success" }),
        );
    }
    snapshot_and_emit(app, None).ok_or_else(|| "“听”的状态未初始化".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconfiguration_discards_queued_input_and_resumes_after_rollback() {
        let inputs = InputAdmission::new();
        let queued = inputs.ticket(true).unwrap();
        let reconfigure = || -> Result<(), ()> {
            let _pause = inputs.pause();
            assert!(inputs.ticket(true).is_none());
            assert!(!inputs.accepts(queued, true));
            Err(()) // A failed settings transaction still releases its pause.
        };
        assert!(reconfigure().is_err());
        assert!(!inputs.accepts(queued, true));
        let fresh = inputs.ticket(true).unwrap();
        assert!(inputs.accepts(fresh, true));
    }

    #[tokio::test]
    async fn cancellation_pause_rejects_old_and_new_edges_until_completion() {
        let inputs = Arc::new(InputAdmission::new());
        let queued = inputs.ticket(true).unwrap();
        let pause = inputs.pause();
        let (done, finished) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _pause = pause;
            let _ = finished.await;
        });
        assert!(!inputs.accepts(queued, true));
        assert!(inputs.ticket(true).is_none());
        done.send(()).unwrap();
        task.await.unwrap();
        assert!(!inputs.accepts(queued, true));
        assert!(inputs.ticket(true).is_some());
    }

    #[test]
    fn not_ready_hint_text_follows_phase_error_and_toggle_hotkey() {
        assert_eq!(
            not_ready_text(LocalModelPhase::Loaded, false, None, ""),
            None
        );
        assert_eq!(
            not_ready_text(LocalModelPhase::Unloaded, false, None, "Ctrl+Alt+K"),
            Some((
                "本地语音识别未启动".into(),
                "按 Ctrl+Alt+K 启动，或在 Kotone 里点「启动」".into()
            ))
        );
        assert_eq!(
            not_ready_text(LocalModelPhase::Unloaded, false, None, " ")
                .unwrap()
                .1,
            "打开 Kotone，点「启动」"
        );
        assert_eq!(
            not_ready_text(LocalModelPhase::Loading, false, None, "")
                .unwrap()
                .0,
            "本地语音识别正在准备…"
        );
        assert_eq!(
            not_ready_text(LocalModelPhase::Loading, true, None, "")
                .unwrap()
                .0,
            "语音识别正在准备…"
        );
        let (title, detail) = not_ready_text(
            LocalModelPhase::Unloaded,
            false,
            Some("模型文件不齐备"),
            "F10",
        )
        .unwrap();
        assert_eq!(title, "本地语音识别出问题了");
        assert_eq!(detail, "模型文件不齐备");
        for (title, detail) in [
            not_ready_text(LocalModelPhase::Unloaded, false, None, "").unwrap(),
            not_ready_text(LocalModelPhase::Unloaded, true, None, "").unwrap(),
        ] {
            assert!(!title.contains("右上角") && !detail.contains("右上角"));
        }
    }

    /// 在线识别打开就能用，不用加载（就绪本身的测试在 kotone-stt 的 `hearing::tests`）；本地识别只有开了
    /// 「打开 Kotone 时加载」才在启动时加载。
    #[test]
    fn launch_loads_local_model_only_with_auto_start() {
        let mut settings = Settings::default();
        assert!(
            !should_load_on_launch(&settings),
            "默认是本地识别，且没开自动加载"
        );
        settings.ui.auto_start = true;
        assert!(should_load_on_launch(&settings));
        kotone_stt::model::set_active_in(&mut settings, "deepseek-asr", "deepseek-asr").unwrap();
        assert!(asr_is_remote(&settings));
        assert!(
            !should_load_on_launch(&settings),
            "在线识别打开就能用，没有加载这一步"
        );
    }

    #[test]
    fn overlapping_pauses_never_reopen_input_early() {
        let inputs = InputAdmission::new();
        let cancel = inputs.pause();
        let settings = inputs.pause();
        drop(cancel);
        assert!(inputs.ticket(true).is_none());
        drop(settings);
        assert!(inputs.ticket(true).is_some());
        let pause = inputs.pause();
        // 暂停期间卸下了本地模型：暂停结束也不发票据
        drop(pause);
        assert!(inputs.ticket(false).is_none());
    }

    #[test]
    fn loading_or_unloading_invalidates_queued_tickets() {
        let inputs = InputAdmission::new();
        let queued = inputs.ticket(true).unwrap();
        inputs.renew();
        assert!(!inputs.accepts(queued, true));
        assert!(inputs.ticket(true).is_some());
    }
}
