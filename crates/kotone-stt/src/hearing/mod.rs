//! 地基·听（ADR 056）：麦克风、识别引擎注册表、识别会话（编排器）都在这里。
//!
//! - `audio`：麦克风端口（`AudioBackend`，实现在 kotone-platform-windows）
//! - `stt`：识别端口（`SttEngine` / `SttSession`）+ 引擎注册表（引擎实例由本 crate 注入）
//! - `vad`：语音活动检测端口 + 静音判停
//! - `interaction`：会话的开始 / 结束 / 收尾策略
//! - `orchestrator`：识别会话的唯一状态所有者（呼叫、唤醒、追问、语音提问都走它）
//! - `local_model`：本地模型的加载相位（`LocalModelPhase`）
//! - `eval`：会话录档、语料回放、多引擎对比
//!
//! 对外的 [`Hearing`] 只有两件事：
//! 1. **就绪**（[`Hearing::ready`]）：在线识别有 Key 就一直就绪，不用“启动”；本地模型加载以后就绪。加载 / 卸下
//!    （[`Hearing::load`] / [`Hearing::unload`]）只管模型在不在内存里：不注册热键（热键一直登记着）、不显示输入条、
//!    没有入口开关——呼叫、唤醒、追问、语音提问、同传都只问 `ready()`。
//!    就绪只有一份、读起来很便宜：设置 / 连接 / 凭据变了（宿主调 [`Hearing::refresh_ready`]）、加载 / 卸下时算一次，
//!    存进一个原子量；`ready()`、编排器的 [`ReadyProbe`]、外壳的热键钩子和入场票据都读这一个，热路径上不读盘。
//! 2. **听**：识别会话（[`Hearing::sessions`]，编排器）。录某个程序的声音（`listen_app`）和唤醒词监听要桌面端的
//!    窗口、进程和事件，在外壳的 `foundation/hearing/`（`app_audio.rs`、`wake.rs`），用的是这里的注册表和就绪。

pub mod audio;
pub mod eval;
pub mod interaction;
pub mod local_model;
pub mod orchestrator;
pub mod streams;
pub mod stt;
pub mod vad;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use kotone_core::settings::Settings;

use kotone_core::listen_once::Heard;

use self::audio::AudioBackend;
use self::local_model::LocalModelPhase;
use self::orchestrator::{ListenRequest, Orchestrator, NOT_READY_BEGIN};
use self::stt::{EngineRegistry, SessionConfig};
use crate::model;

/// “听”就绪没有（编排器开始会话、确认发送前问它；[`Hearing::ready_probe`]）。
pub type ReadyProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// 本地模型加载时的快照：加载以后与当前配置比对，推导要不要重新加载。
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedModel {
    pub engine_id: String,
    pub model_id: String,
    /// 真正用于预热共享 recognizer 的配置。加载期间不可偷换；
    /// 当前设置与它不同时提示重新加载。
    pub session_config: SessionConfig,
}

/// 加载 / 卸下的进度（[`Hearing::load`]、[`Hearing::unload`] 的回调；外壳拿它推送状态的 `stage`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// 模型进内存
    Warmup,
    /// 取消会话、释放模型
    Unload,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warmup => "warmup",
            Self::Unload => "unload",
        }
    }
}

/// “听”的全量状态（外壳 `hearing_status`、总线上的 `hearing.status`（界面经 `kotone://bus` 收、外部 Agent 从对外事件流读）、工具 `hearing.status`）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HearingStatus {
    /// 现在能听：在线识别有 Key / 本地模型加载了。
    pub ready: bool,
    /// 本地模型的加载相位：unloaded / loading / loaded / unloading（在线识别没有这一步，跟着本地模型走）。
    pub phase: String,
    /// 本地模型加载以后换了模型或会话设置：要重新加载才生效。
    pub restart_needed: bool,
    /// 当前配置的引擎/模型（restartNeeded 时 ≠ 加载着的快照）
    pub engine_id: Option<String>,
    pub engine_name: Option<String>,
    pub model_id: Option<String>,
    /// 过渡阶段提示（warmup / unload），稳态为 null
    pub stage: Option<String>,
    /// 当前识别模型是本地模型（只有本地识别有“加载”的概念）
    pub asr_local: bool,
    /// 没就绪的原因：本地模型最近一次加载失败的原因（再次加载、加载成功、卸下或换识别模型时清掉）；
    /// 在线识别没就绪时是“填好 Key”的说明。
    pub error: Option<String>,
    /// 同传用的识别（`crate::listen`：你选的识别听得懂外语就用它，否则本地 SenseVoice）：模型 id。
    /// 现在用不了时 None，原因在 `listen_error`（例如还没下载 SenseVoice）。同传页面照这个显示。
    pub listen_model_id: Option<String>,
    /// 同传用的是在线识别（队友的声音会发给识别服务商，每句计费）。
    pub listen_online: bool,
    pub listen_error: Option<String>,
}

/// 本地模型的相位、快照和最近一次失败（几把锁分开，构造状态时不长持锁）。
struct LocalModel {
    phase: Mutex<LocalModelPhase>,
    loaded: Mutex<Option<LoadedModel>>,
    error: Mutex<Option<String>>,
}

impl LocalModel {
    fn new() -> Self {
        Self {
            phase: Mutex::new(LocalModelPhase::Unloaded),
            loaded: Mutex::new(None),
            error: Mutex::new(None),
        }
    }

    fn phase(&self) -> LocalModelPhase {
        *self.phase.lock().unwrap()
    }
}

/// 当前活动识别模型是不是在线模型（在线识别没有“加载”）。
pub fn asr_is_remote(settings: &Settings) -> bool {
    model::is_remote_model(&model::active_model_from(settings, &settings.stt_engine))
}

/// 会话配置：语言、现在在玩的游戏的热词（经桥向插件要，ADR 069 第 2 期下半：[`kotone_core::hotwords`]）、热词加分、
/// 引擎专有项。
pub fn session_config_for(settings: &Settings, engine_id: &str) -> SessionConfig {
    SessionConfig {
        language: settings.language.clone(),
        hotwords: kotone_core::hotwords::current(),
        hotwords_score: settings.hotwords_score,
        options: settings.session_options(engine_id),
    }
}

/// 在线识别没就绪时说什么（以前启动在线识别失败时的原话）。
fn remote_not_ready(model_id: &str) -> String {
    format!(
        "在线模型「{model_id}」未就绪：请在「设置 → 模型 → 语音识别」填好它要的 Key（DeepSeek 用 DeepSeek 连接的 Key）后重试"
    )
}

/// 算一次就绪：在线识别照给定的设置看连接和 Key（`SttEngine::ready_with`，不读 config.json），本地看模型加载了没有。
fn ready_from(settings: &Settings, engines: &EngineRegistry, local: &LocalModel) -> bool {
    let engine_id = &settings.stt_engine;
    let model_id = model::active_model_from(settings, engine_id);
    if model::is_remote_model(&model_id) {
        engines
            .get(engine_id)
            .is_some_and(|engine| engine.ready_with(settings))
    } else {
        local.phase() == LocalModelPhase::Loaded
    }
}

/// 地基·听：拥有麦克风、识别引擎注册表和识别会话；对外只问就绪、只管加载 / 卸下本地模型。
pub struct Hearing {
    settings: Arc<RwLock<Settings>>,
    engines: Arc<EngineRegistry>,
    audio: Arc<dyn AudioBackend>,
    local: Arc<LocalModel>,
    sessions: OnceLock<Arc<Orchestrator>>,
    /// 就绪的那一份（[`Self::refresh_ready`] 写；[`Self::ready`]、[`ReadyProbe`]、外壳的钩子和入场票据读）。
    ready: &'static AtomicBool,
    /// 算就绪、写缓存串行：后算的一定看到更新的设置和相位，不会被先算的旧值盖掉。
    refresh: Mutex<()>,
}

impl Hearing {
    pub fn new(
        settings: Arc<RwLock<Settings>>,
        engines: Arc<EngineRegistry>,
        audio: Arc<dyn AudioBackend>,
    ) -> Self {
        Self::with_ready_cell(
            settings,
            engines,
            audio,
            Box::leak(Box::new(AtomicBool::new(false))),
        )
    }

    /// 同 [`Self::new`]，就绪写进给定的原子量：桌面端给的是热键钩子读的那一个
    /// （`kotone_core::hotkey_options::hearing_ready_cell()`），钩子、入场票据和这里就是同一份。
    pub fn with_ready_cell(
        settings: Arc<RwLock<Settings>>,
        engines: Arc<EngineRegistry>,
        audio: Arc<dyn AudioBackend>,
        ready: &'static AtomicBool,
    ) -> Self {
        let hearing = Self {
            settings,
            engines,
            audio,
            local: Arc::new(LocalModel::new()),
            sessions: OnceLock::new(),
            ready,
            refresh: Mutex::new(()),
        };
        hearing.refresh_ready();
        hearing
    }

    /// 接上识别会话（编排器建好以后调一次）：编排器开始会话、确认发送前改问这里的就绪。
    pub fn attach_sessions(&self, sessions: Arc<Orchestrator>) {
        sessions.set_ready_probe(Some(self.ready_probe()));
        let _ = self.sessions.set(sessions);
    }

    /// 识别会话（编排器）；还没接上时 None。
    pub fn sessions(&self) -> Option<&Arc<Orchestrator>> {
        self.sessions.get()
    }

    /// 听一句（ADR 056 第 4 期，自动化的 `listen`）：返回听到的话。方式要的键不对（`release` / `again` / `auto` 不是热键触发的、
    /// `release` 碰上按一下的热键）返回 Err（程序出错，说明要热键触发）；“听”没就绪（本地模型没加载、在线识别没 Key）时
    /// `cancelled = true`、`reason` 是没就绪的原因（和呼叫键一样：先加载）。别的见 [`Orchestrator::listen_once`]。
    pub async fn listen_once(&self, request: ListenRequest) -> Result<Heard, String> {
        orchestrator::check_listen_key(request.until, request.key.as_ref())?;
        let settings = self.settings.read().unwrap().clone();
        if !self.ready() {
            let reason = self
                .not_ready_reason(&settings)
                .unwrap_or_else(|| NOT_READY_BEGIN.to_string());
            return Ok(Heard::cancelled(reason));
        }
        let Some(sessions) = self.sessions() else {
            return Ok(Heard::cancelled(NOT_READY_BEGIN));
        };
        Ok(sessions.listen_once(request).await)
    }

    pub fn engines(&self) -> &Arc<EngineRegistry> {
        &self.engines
    }

    /// 麦克风。
    pub fn audio(&self) -> &Arc<dyn AudioBackend> {
        &self.audio
    }

    pub fn settings(&self) -> &Arc<RwLock<Settings>> {
        &self.settings
    }

    /// 当前生效的识别引擎是否支持热词。
    pub fn supports_hotwords(&self) -> bool {
        let engine_id = self.settings.read().unwrap().stt_engine.clone();
        self.engines
            .get(&engine_id)
            .is_some_and(|e| e.capabilities().hotwords)
    }

    /// 现在能听吗：在线识别有 Key 就一直就绪（不用启动）；本地模型加载以后就绪。读的是缓存的那一份
    /// （[`Self::refresh_ready`]），不读盘、不拿设置锁。
    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    /// 重新算一次就绪，写进缓存，返回新值。宿主在设置、连接、凭据（Key）变了以后调；加载 / 卸下时这里自己调。
    /// 在线识别用内存里的设置判断（`SttEngine::ready_with`），不读 config.json。
    pub fn refresh_ready(&self) -> bool {
        let _serial = self.refresh.lock().unwrap();
        let settings = self.settings.read().unwrap().clone();
        let ready = ready_from(&settings, &self.engines, &self.local);
        self.ready.store(ready, Ordering::SeqCst);
        ready
    }

    /// 给编排器的就绪判断（和 [`Self::ready`] 读同一个原子量）。
    pub fn ready_probe(&self) -> ReadyProbe {
        let ready = self.ready;
        Arc::new(move || ready.load(Ordering::SeqCst))
    }

    /// 本地模型的加载相位。
    pub fn phase(&self) -> LocalModelPhase {
        self.local.phase()
    }

    /// 本地模型最近一次加载失败的原因。
    pub fn error(&self) -> Option<String> {
        self.local.error.lock().unwrap().clone()
    }

    /// 换了识别模型以后旧的失败原因不算数。
    pub fn clear_error(&self) {
        self.set_error(None);
    }

    /// 加载着的本地模型（没加载为 None）。
    pub fn loaded(&self) -> Option<LoadedModel> {
        self.local.loaded.lock().unwrap().clone()
    }

    fn set_error(&self, error: Option<String>) {
        *self.local.error.lock().unwrap() = error;
    }

    /// 换相位，然后重新算就绪（加载中、卸下中都不就绪；加载完就绪）。
    fn transit(
        &self,
        f: fn(LocalModelPhase) -> Result<LocalModelPhase, String>,
    ) -> Result<(), String> {
        {
            let mut guard = self.local.phase.lock().unwrap();
            *guard = f(*guard)?;
        }
        self.refresh_ready();
        Ok(())
    }

    /// 本地模型加载以后换了模型 / 引擎或会话设置（语言、热词加分……）：要重新加载才生效。在线识别恒 false
    /// （它的会话现场读设置，下一句就用新设置）。热词列表变化不触发重载：`online_transducer` 按流动态注入热词，
    /// 其他引擎静默忽略热词。
    pub fn reload_needed(&self, settings: &Settings) -> bool {
        if asr_is_remote(settings) {
            return false;
        }
        let phase = self.phase();
        let engine_id = &settings.stt_engine;
        let model_id = model::active_model_from(settings, engine_id);
        let loaded = self.loaded();
        let engine_or_model_changed = local_model::reload_needed(
            phase,
            loaded
                .as_ref()
                .map(|l| (l.engine_id.as_str(), l.model_id.as_str())),
            (engine_id, &model_id),
        );
        // 热词列表变化不触发重载（online_transducer 每条流动态注入热词，其它引擎忽略热词）
        let session_config_changed = phase == LocalModelPhase::Loaded
            && loaded.as_ref().is_some_and(|loaded| {
                let now = SessionConfig {
                    language: settings.language.clone(),
                    hotwords: loaded.session_config.hotwords.clone(),
                    hotwords_score: settings.hotwords_score,
                    options: settings.session_options(engine_id),
                };
                loaded.session_config != now
            });
        engine_or_model_changed || session_config_changed
    }

    /// 没就绪的原因（就绪时 None）：在线识别是“填好 Key”，本地是最近一次加载失败的原因（没失败过也是 None）。
    pub fn not_ready_reason(&self, settings: &Settings) -> Option<String> {
        self.reason_given(settings, self.ready())
    }

    fn reason_given(&self, settings: &Settings, ready: bool) -> Option<String> {
        if ready {
            return None;
        }
        if asr_is_remote(settings) {
            return Some(remote_not_ready(&model::active_model_from(
                settings,
                &settings.stt_engine,
            )));
        }
        self.error()
    }

    /// 组装全量状态（restartNeeded 现场推导：快照 vs 当前配置）。
    pub fn status(&self, settings: &Settings, stage: Option<String>) -> HearingStatus {
        let engine_id = settings.stt_engine.clone();
        let model_id = model::active_model_from(settings, &engine_id);
        let asr_local = !model::is_remote_model(&model_id);
        let listen = crate::listen::listen_model(settings, &self.engines);
        let ready = self.ready();
        HearingStatus {
            ready,
            phase: self.phase().as_str().to_string(),
            restart_needed: self.reload_needed(settings),
            engine_name: self
                .engines
                .get(&engine_id)
                .map(|e| e.display_name().to_string()),
            engine_id: Some(engine_id),
            model_id: Some(model_id),
            stage,
            asr_local,
            error: self.reason_given(settings, ready),
            listen_online: listen.as_ref().is_ok_and(|m| !m.local),
            listen_model_id: listen.as_ref().ok().map(|m| m.model_id.clone()),
            listen_error: listen.err(),
        }
    }

    /// 加载本地模型（模型进内存）。在线识别没有这一步：就绪直接返回，没就绪（没 Key）返回原因。
    /// 已经加载了：配置没变就什么都不做；换了模型或会话设置就先卸下再加载（重新加载）。
    /// `on_stage` 在相位变成 Loading / Unloading 之后调（外壳据此推送进度）。
    pub async fn load(&self, on_stage: &(dyn Fn(Stage) + Send + Sync)) -> Result<(), String> {
        let settings = self.settings.read().unwrap().clone();
        if asr_is_remote(&settings) {
            return match self.not_ready_reason(&settings) {
                None => Ok(()),
                Some(reason) => Err(reason),
            };
        }
        match self.phase() {
            LocalModelPhase::Loaded => {
                if !self.reload_needed(&settings) {
                    return Ok(());
                }
                self.unload(on_stage).await?;
            }
            phase if local_model::can_load(phase) => {}
            LocalModelPhase::Loading => return Err("本地识别正在加载，请稍候".into()),
            _ => return Err("本地识别正在卸下，请稍候".into()),
        }
        self.transit(local_model::begin_load)?;
        self.set_error(None);
        on_stage(Stage::Warmup);
        let result = self.load_inner().await;
        if let Err(error) = &result {
            self.set_error(Some(error.clone()));
            let _ = self.transit(local_model::fail_load);
        }
        result
    }

    async fn load_inner(&self) -> Result<(), String> {
        let settings = self.settings.read().unwrap().clone();
        let engine_id = settings.stt_engine.clone();
        let model_id = model::active_model_from(&settings, &engine_id);
        let session_config = session_config_for(&settings, &engine_id);
        // 兼容旧配置或手工修改 config.json 的场景：在进入任何 sherpa 原生代码前
        // 拒绝非 ASCII 模型路径，避免词表读取失败后直接终止整个桌面进程。
        model::validate_models_dir_path(&model::models_dir_from(&settings))?;
        if self.engines.get(&engine_id).is_none() {
            return Err(format!(
                "未注册的 STT 引擎: {engine_id}（请在「设置 → 模型 → 语音识别」重新选择）"
            ));
        }
        // 就绪预检（warmup 前的快速布尔检查）：失败时先记录明细（缺哪个文件）并做
        // 短重试，吸收杀软扫描/文件锁造成的瞬时误判——0.1.5 用户遇到运行中
        // stop/start 后误报「模型未下载」，被迫重新下载，布尔检查无法定位原因。
        let engine_ready = || {
            self.engines
                .get(&engine_id)
                .is_some_and(|engine| engine.ready_with(&settings))
        };
        if !engine_ready() {
            let missing = model::multi_model_missing(&model_id);
            kotone_core::log::log(&format!(
                "hearing load: 模型就绪检查未通过（{model_id}）：{}；重试中",
                missing.join("、")
            ));
            let mut ready = false;
            for _ in 0..3 {
                tokio::time::sleep(Duration::from_millis(300)).await;
                if engine_ready() {
                    ready = true;
                    break;
                }
            }
            if !ready {
                let missing = model::multi_model_missing(&model_id);
                return Err(format!(
                    "模型「{model_id}」文件不齐备：{}。请在「设置 → 模型 → 语音识别」重新下载",
                    missing.join("、")
                ));
            }
            kotone_core::log::log("hearing load: 模型就绪检查重试后通过（前次为瞬时误判）");
        }

        // 模型入内存（sherpa 百毫秒级，放阻塞线程）
        let engines = self.engines.clone();
        let warm_engine = engine_id.clone();
        let warm_config = session_config.clone();
        tokio::task::spawn_blocking(move || {
            engines
                .get(&warm_engine)
                .ok_or_else(|| format!("未注册的 STT 引擎: {warm_engine}"))?
                .warmup(&warm_config)
        })
        .await
        .map_err(|e| format!("warmup 任务异常：{e}"))??;
        kotone_core::log::log(&format!("hearing warmup ok: {engine_id} ({model_id})"));

        // 会话从现在起用加载时的这一份设置（换了模型 / 会话设置要重新加载才生效）
        if let Some(sessions) = self.sessions.get() {
            sessions.lock_session_settings(settings);
        }
        *self.local.loaded.lock().unwrap() = Some(LoadedModel {
            engine_id: engine_id.clone(),
            model_id,
            session_config,
        });
        if let Err(error) = self.transit(local_model::finish_load) {
            self.release_after_failed_load(&engine_id).await;
            return Err(error);
        }
        Ok(())
    }

    async fn release_after_failed_load(&self, engine_id: &str) {
        if let Some(sessions) = self.sessions.get() {
            sessions.unlock_session_settings();
        }
        *self.local.loaded.lock().unwrap() = None;
        let engines = self.engines.clone();
        let engine_id = engine_id.to_string();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(engine) = engines.get(&engine_id) {
                engine.unload();
            }
        })
        .await;
    }

    /// 卸下本地模型：先让“听”不就绪（排着队的开始 / 发送不能再入场），取消进行中的会话，再释放注册表里全部
    /// 引擎的内存（同传可能另加载了一个；在线引擎的 unload 什么都不做）。没加载时幂等返回 `Ok(false)`。
    pub async fn unload(&self, on_stage: &(dyn Fn(Stage) + Send + Sync)) -> Result<bool, String> {
        match self.phase() {
            LocalModelPhase::Unloaded => return Ok(false),
            phase if local_model::can_unload(phase) => {}
            LocalModelPhase::Loading => return Err("本地识别正在加载，请稍候".into()),
            _ => return Err("本地识别正在卸下，请稍候".into()),
        }
        self.transit(local_model::begin_unload)?;
        if let Some(sessions) = self.sessions.get() {
            sessions.invalidate_hotkey_inputs();
        }
        on_stage(Stage::Unload);
        // 进行中的会话先取消（编排器是幂等的：Idle 时 cancel 无效果）
        if let Some(sessions) = self.sessions.get() {
            sessions.cancel().await;
        }
        self.release_engines().await;
        if let Some(sessions) = self.sessions.get() {
            sessions.unlock_session_settings();
        }
        *self.local.loaded.lock().unwrap() = None;
        self.set_error(None);
        self.transit(local_model::finish_unload)?;
        Ok(true)
    }

    /// 释放注册表里全部引擎的模型内存。
    async fn release_engines(&self) {
        let engines = self.engines.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for info in engines.list_info() {
                if let Some(engine) = engines.get(&info.id) {
                    engine.unload();
                }
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests;
