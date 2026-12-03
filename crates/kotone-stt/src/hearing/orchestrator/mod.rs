//! orchestrator：识别会话的唯一状态所有者。串联 呼叫 / 唤醒 → audio → stt → 她（助手处理器），
//! partial 转发、取消与超时（docs/development.md §4、§4.1、§5.1）
//!
//! 状态迁移全部在 Rust 侧完成，UI 只渲染 emit 的状态事件。听到的一句交给她（ADR 056 第 2 期删掉了
//! 语音输入的“听到以后”）；自动化的“听一句”（[`Orchestrator::listen_once`]，ADR 056 第 4 期）听到的一句交回给它，
//! 不交给她。麦克风只有一个：两种会话同一时间只有一个，后来的等前一个结束。
//!
//! 并发模型：
//! - `inner`（std Mutex）只存状态与句柄，**绝不跨 await 持有**；
//! - `op`（tokio Mutex）串行化 begin/end/cancel 的状态切换临界区；
//! - `gen` 代际计数：每次 begin/cancel 自增，async 空隙后（finalize、她处理）校验 gen，
//!   期间被取消则丢弃过期结果，保证「任意状态 Esc 取消 → Idle」不错乱。

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use crate::hearing::audio::{AudioBackend, AudioHandle};
use crate::hearing::interaction::{EndTrigger, InteractionPolicy};
use crate::hearing::stt::{EngineRegistry, SessionConfig, SttEvent, SttSession};
use kotone_core::assistant::{AssistantHandler, AssistantRequest, ReminderScheduler};
use kotone_core::cancel::CancellationToken;
use kotone_core::settings::Settings;

mod assistant_input;
mod capture;
mod finalize;
mod hotkeys;
mod lifecycle;
mod listen;

use self::capture::ActiveSession;
use self::listen::ListenSlot;
pub use self::listen::{
    check_key as check_listen_key, CallReservation, ListenRequest, Quiet, Stopped,
    LISTEN_IN_PROGRESS,
};

#[cfg(test)]
use self::capture::build_session_config;

/// finalize 超时（docs/development.md §6：finalize 设置 10s 超时）
const DEFAULT_FINALIZE_TIMEOUT: Duration = Duration::from_secs(10);
/// 时间戳仅用于可读性；同一毫秒内取消/重开也必须获得不同的操作凭证。
static NEXT_PROCESS_SESSION_ID: AtomicU64 = AtomicU64::new(1);
/// 单次持续收音硬上限。除了避免误触后长时间占用麦克风，也给
/// 离线引擎设置明确的内存上界。
const DEFAULT_MAX_SESSION_DURATION: Duration = Duration::from_secs(10 * 60);
/// Success toast 停留时长，之后自动回 Idle；Error 必须由用户关闭或重试
const DEFAULT_TOAST_DWELL: Duration = Duration::from_millis(1500);

/// 核心状态机（§4.1）
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrchestratorState {
    Idle,
    Listening,
    Transcribing,
    Processing,
    Success,
    Error,
}

/// “听”没就绪（本地模型没加载 / 正在卸下、在线识别没 Key）时拒绝的原因都以这句开头（ADR 056）。
pub const NOT_READY_PREFIX: &str = "语音识别还没准备好";
/// 拒绝开始会话的原因。
pub const NOT_READY_BEGIN: &str = "语音识别还没准备好，不能开始新会话";

const VAD_FALLBACK_WARNING: &str = "自动静音检测暂时不可用；本次录音请再按一次热键结束并发送";

/// Rust → UI 事件出口（生产实现发 Tauri 事件，测试用 Vec 收集）
pub trait Emitter: Send + Sync {
    fn emit(&self, event: &str, payload: serde_json::Value);
}

struct Inner {
    state: OrchestratorState,
    gen: u64,
    active: Option<ActiveSession>,
    /// Processing 状态的取消令牌；Esc/cancel 可立即打断她的处理。
    processing_cancel: Option<CancellationToken>,
    /// 本地诊断流程的 case id；每次 begin 都生成。
    process_case_id: Option<String>,
    /// 正在进行的会话是自动化的“听一句”（Listening / Transcribing 期间都在）：听到的一句交回给它、不交给她；状态事件写明
    /// 是谁在听。取消时丢掉（等着的那一头拿到“取消了”）。
    listen: Option<ListenSlot>,
}

pub struct Orchestrator {
    /// Arc：schedule_idle 的延迟任务需要共享访问
    inner: Arc<Mutex<Inner>>,
    op: tokio::sync::Mutex<()>,
    /// 按住输入的 down/up 串行化；down 等待开麦时不能丢掉已到达的 up。
    hold_input: tokio::sync::Mutex<()>,
    /// 自动（ADR 054）：呼叫键还按着。按着的时候静音判停不算数（收音循环看它），松开才看按了多久。
    key_held: Arc<AtomicBool>,
    /// 自动 / 按住说话：这一下按下开始了哪一次会话（代际）、什么时候按下的。松开时对上了才算这一次的松开。
    key_press: Mutex<Option<(u64, std::time::Instant)>>,
    /// 热键队列代际独立于逐句会话代际；Esc / 重注册同步废弃旧票据。
    hotkey_epoch: AtomicU64,
    /// “呼叫要开始”的位置（ADR 056 第 4 期审查后）：有几个呼叫（呼叫键、呼叫按钮、唤醒、追问）占着（从进来到会话开始或放弃），
    /// 自动化的“听一句”是不是正在开麦。占着的时候“听一句”不开麦；“听一句”开麦期间新来的占位等它开完（[`listen::Calls`]）。
    /// 这把锁只在判断和登记的那一下拿着，开麦期间不拿；拿锁一律不怕中毒。
    calls: Mutex<listen::Calls>,
    /// [`Self::calls`] 的“开完麦了”通知。
    calls_changed: std::sync::Condvar,
    settings: Arc<RwLock<Settings>>,
    /// 本地模型加载时的 STT 配置快照（[`Self::lock_session_settings`]）。设置页在加载以后
    /// 仍可编辑下次加载的引擎/模型/参数，但会话必须继续使用已预热配置。
    /// None（在线识别、CLI、测试）：现场读设置。
    session_settings: RwLock<Option<Settings>>,
    /// “听”就绪没有（ADR 056：[`crate::hearing::Hearing::ready`]，接上 `Hearing` 时装好）。没装（CLI/测试）= 一直就绪。
    /// 开始会话时在 op 临界区里问它：卸下的第一步就让它变假，排着队的开始不能再入场。
    ready_probe: RwLock<Option<crate::hearing::ReadyProbe>>,
    engines: Arc<EngineRegistry>,
    assistant: Option<(Arc<dyn AssistantHandler>, Arc<dyn ReminderScheduler>)>,
    audio: Arc<dyn AudioBackend>,
    before_capture: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    after_capture: Option<Arc<dyn Fn() + Send + Sync>>,
    emitter: Arc<dyn Emitter>,
    /// 自引用（Weak）：VAD 判停时 pump 需要触发 end()（与热键结束同路径）
    me: RwLock<Option<std::sync::Weak<Orchestrator>>>,
    /// finalize 超时（测试可调小）
    pub finalize_timeout: Duration,
    /// 单次收音最长时间（测试可调小）。
    pub max_session_duration: Duration,
    /// 评测录档的目录（测试指向临时目录）；None = `~/.kotone/eval/`。
    pub eval_dir: Option<std::path::PathBuf>,
    /// Success 停留时长（测试可设为 0）；Error 不自动消失
    pub toast_dwell: Duration,
    secrets: Option<std::sync::Arc<dyn kotone_core::connection::SecretStore>>,
    /// VAD 工厂（ADR-007，B3 静音判停；None = 未接入——VAD 策略下 begin 报清晰错误）。
    /// 构造后注入（壳/CLI 按 feature 与模型就绪情况接线）
    pub vad_factory: Option<crate::hearing::vad::VadFactory>,
}

impl Orchestrator {
    /// 构造（返回 Self 便于调用方先调整 pub 字段：超时/vad_factory）。
    /// **必须接 `.into_arc()` 收尾**：VAD 判停靠 Weak 自引用触发 end()，
    /// 不 into_arc 的实例在说一句就走时不会自动判停。
    pub fn new(
        settings: Arc<RwLock<Settings>>,
        engines: Arc<EngineRegistry>,
        audio: Arc<dyn AudioBackend>,
        emitter: Arc<dyn Emitter>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: OrchestratorState::Idle,
                gen: 0,
                active: None,
                processing_cancel: None,
                process_case_id: None,
                listen: None,
            })),
            op: tokio::sync::Mutex::new(()),
            hold_input: tokio::sync::Mutex::new(()),
            key_held: Arc::new(AtomicBool::new(false)),
            key_press: Mutex::new(None),
            hotkey_epoch: AtomicU64::new(0),
            calls: Mutex::new(listen::Calls::default()),
            calls_changed: std::sync::Condvar::new(),
            settings,
            session_settings: RwLock::new(None),
            ready_probe: RwLock::new(None),
            engines,
            assistant: None,
            audio,
            before_capture: None,
            after_capture: None,
            emitter,
            me: RwLock::new(None),
            finalize_timeout: DEFAULT_FINALIZE_TIMEOUT,
            max_session_duration: DEFAULT_MAX_SESSION_DURATION,
            eval_dir: None,
            toast_dwell: DEFAULT_TOAST_DWELL,
            secrets: None,
            vad_factory: None,
        }
    }

    pub fn with_secrets(mut self, store: Arc<dyn kotone_core::connection::SecretStore>) -> Self {
        self.secrets = Some(store);
        self
    }

    pub fn with_assistant(
        mut self,
        handler: Arc<dyn AssistantHandler>,
        reminders: Arc<dyn ReminderScheduler>,
    ) -> Self {
        self.assistant = Some((handler, reminders));
        self
    }

    /// 同步准备开麦：壳先停止并确认本机播报，失败时保持麦克风关闭。
    pub fn with_before_capture(
        mut self,
        callback: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    ) -> Self {
        self.before_capture = Some(callback);
        self
    }

    /// 与 before_capture 配对：准备/开麦失败或采集线程完全停止后恰好调用一次。
    /// 不依赖状态事件，因此 Transcribing、迟到的 UI 事件不会提前放行播报。
    pub fn with_after_capture(mut self, callback: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.after_capture = Some(callback);
        self
    }

    /// 包装为 Arc 并接线 Weak 自引用（VAD 判停 → end() 的回调通道）。
    pub fn into_arc(self) -> Arc<Self> {
        let orch = Arc::new(self);
        *orch.me.write().unwrap() = Some(Arc::downgrade(&orch));
        orch
    }

    pub fn state(&self) -> OrchestratorState {
        self.inner.lock().unwrap().state
    }

    /// settings 句柄（集成测试与壳需要改写引擎选择等运行时配置）
    pub fn settings(&self) -> &Arc<RwLock<Settings>> {
        &self.settings
    }

    /// 壳在同步重注册热键与发布配置期间持有，避免配置检查后又有会话入场。
    /// 活跃会话必须先完成或取消；此方法不等待，不会阻塞 Esc。
    pub fn try_input_configuration_guard(&self) -> Result<tokio::sync::MutexGuard<'_, ()>, String> {
        let guard = self
            .op
            .try_lock()
            .map_err(|_| "会话正在切换，请稍后修改热键或交互模式".to_string())?;
        let inner = self.inner.lock().unwrap();
        if !matches!(
            inner.state,
            OrchestratorState::Idle | OrchestratorState::Success | OrchestratorState::Error
        ) {
            return Err("请先完成或取消当前会话，再修改热键或交互模式".into());
        }
        Ok(guard)
    }

    /// 本地模型 warmup 成功后锁定会话用的 STT 配置（`Hearing` 加载时调）。
    pub fn lock_session_settings(&self, settings: Settings) {
        *self.session_settings.write().unwrap() = Some(settings);
    }

    /// 装上“听”的就绪判断（`Hearing::attach_sessions` 调；None = 一直就绪）。
    pub fn set_ready_probe(&self, probe: Option<crate::hearing::ReadyProbe>) {
        *self.ready_probe.write().unwrap() = probe;
    }

    /// “听”就绪没有（呼叫、追问、语音提问开始会话前都问它，ADR 056）。
    pub fn hearing_ready(&self) -> bool {
        self.ready_probe
            .read()
            .unwrap()
            .as_ref()
            .map_or(true, |probe| probe())
    }

    pub fn hotkey_input_ticket(&self) -> u64 {
        self.hotkey_epoch.load(Ordering::SeqCst)
    }

    pub fn invalidate_hotkey_inputs(&self) {
        self.hotkey_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// 热键排队的票据还有效吗（Esc / 重注册会让排着队的旧票据作废）；`None` = 不是热键来的。
    pub fn input_ticket_is_current(&self, ticket: Option<u64>) -> bool {
        ticket.map_or(true, |ticket| ticket == self.hotkey_input_ticket())
    }

    /// 卸下本地模型（或换成在线识别）以后解除快照：之后现场读设置；排着队的热键票据作废。
    pub fn unlock_session_settings(&self) {
        self.invalidate_hotkey_inputs();
        *self.session_settings.write().unwrap() = None;
    }

    // ---------- 内部 ----------

    /// 开始失败等场景：Error 保持到用户关闭/重试
    fn toast_error(&self, message: &str) {
        let gen = {
            let mut inner = self.inner.lock().unwrap();
            inner.processing_cancel = None;
            inner.state = OrchestratorState::Error;
            inner.gen
        };
        self.emit_state(
            OrchestratorState::Error,
            Some(json!({ "message": message })),
        );
        self.schedule_idle(gen);
    }

    /// 转写 / 她处理失败：Error toast
    fn fail(&self, gen: u64, message: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner.gen != gen {
            return;
        }
        inner.processing_cancel = None;
        inner.state = OrchestratorState::Error;
        drop(inner);
        self.emit_state(
            OrchestratorState::Error,
            Some(json!({ "message": message })),
        );
        self.schedule_idle(gen);
    }

    /// Success 在 toast_dwell 后自动回 Idle（期间有新会话/取消则不动作）。
    /// Error 一律保持到用户关闭/重试，确保核心链路失败不会在用户读到前消失。
    pub fn schedule_idle(&self, gen: u64) {
        let dwell = self.toast_dwell;
        let inner = self.inner.clone();
        let emitter = self.emitter.clone();
        tokio::spawn(async move {
            tokio::time::sleep(dwell).await;
            let should_idle = {
                let mut g = inner.lock().unwrap();
                let should_idle = g.gen == gen && g.state == OrchestratorState::Success;
                if should_idle {
                    g.state = OrchestratorState::Idle;
                }
                should_idle
            };
            if !should_idle {
                return;
            }
            emitter.emit(
                crate::hearing::streams::STATE,
                json!({ "state": OrchestratorState::Idle, "payload": null }),
            );
        });
    }

    /// 状态事件。不是 Idle 的都带 `purpose`：她的会话是 `"assistant"`（界面照它认出是呼叫）；自动化的“听一句”是
    /// `"automation"`，另带 `who`（悬浮窗上写明是谁在听，例如“自动化：语音输入”）。
    pub fn emit_state(&self, state: OrchestratorState, mut payload: Option<serde_json::Value>) {
        let (case_id, who, source) = {
            let inner = self.inner.lock().unwrap();
            (
                inner.process_case_id.clone(),
                inner.listen.as_ref().map(|slot| slot.who.clone()),
                inner.listen.as_ref().and_then(|slot| slot.source.clone()),
            )
        };
        match state {
            // 开始收音：这一句的在线识别记给谁（ADR 067）——自动化的“听一句”记给那条自动化；她的会话不在这里记（外壳开始
            // 收音时先扣住，交给对话时归那一轮，`usage::hold_asr`）
            OrchestratorState::Listening => kotone_core::usage::listening_for(source),
            // 回到空闲：“听一句”结束了（识别已经在这之前做完），之后的识别（同传、她的耳朵……）不再记给那条自动化
            OrchestratorState::Idle => kotone_core::usage::listening_for(None),
            _ => {}
        }
        if state != OrchestratorState::Idle {
            let data = payload.get_or_insert_with(|| json!({}));
            if let Some(data) = data.as_object_mut() {
                match who {
                    Some(who) => {
                        data.insert("purpose".into(), json!("automation"));
                        data.insert("who".into(), json!(who));
                    }
                    None => {
                        data.insert("purpose".into(), json!("assistant"));
                    }
                }
            }
        }
        self.emitter.emit(
            crate::hearing::streams::STATE,
            json!({ "state": state, "payload": payload, "caseId": case_id }),
        );
    }

    /// 本地诊断的流程事件（`kotone://hearing/process`，带本轮的 case id）。
    pub fn emit_process(&self, activity: &str, data: serde_json::Value) {
        let case_id = self.inner.lock().unwrap().process_case_id.clone();
        let Some(case_id) = case_id else {
            return;
        };
        self.emitter.emit(
            crate::hearing::streams::PROCESS,
            json!({ "caseId": case_id, "activity": activity, "data": data }),
        );
    }
}

#[cfg(test)]
mod tests;
