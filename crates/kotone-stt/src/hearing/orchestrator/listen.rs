//! 自动化的“听一句”（ADR 056 第 4 期，[`Orchestrator::listen_once`]）：和她的会话用同一个麦克风、同一套收音、识别、静音判停和
//! 边说边出字，听到的一句交回给调用方，不交给她。
//!
//! - **怎么结束**（`kotone_core::listen_once::Until`）：`release` 热键松开；`silence` 说完静音判停（和“说一句就走”同一套）；
//!   `again` 同一个键再按一次；`auto` 照呼叫键“自动”的判断原样搬来——按着的时候静音判停不算数，松开时（从开始听算起）按了
//!   `hotkeys.holdMs` 以上就当场结束（[`kotone_core::listen_once::auto_release_ends`]），短于它照说一句就走等说完。有键时
//!   不管哪种，再按一次都算“说完了”（每 20ms 看一眼键的 `held()` / 按了几次）。`silence` / `auto` 一直没开口照
//!   `assistant.wake.noSpeechTimeoutMs` 提前收起（返回空的 `text`）。`timeout` 到点照听到的返回（也是最多等麦克风多久）。
//! - **和呼叫抢麦克风**（ADR 056 第 4 期审查后）：麦克风只有一个，同一时间只有一个会话。
//!   - “听一句”来的时候她的会话在进行，就等它结束；有呼叫占着“呼叫要开始”的位置（[`Orchestrator::hold_call`]、
//!     [`Orchestrator::reserve_call`]）时也等，不开麦；判断没人占位以后登记“正在开麦”，开麦期间新来的占位等它开完（锁只在判断、
//!     登记的那一下拿着，中毒了照样用）。
//!   - 呼叫优先：呼叫键 / 呼叫按钮来的时候“听一句”在听，取消它（返回 cancelled，reason“玩家按了呼叫键”），照常开她的会话；
//!     唤醒（[`Orchestrator::begin_assistant_wake`]）不接，直接返回 Err；追问、语音提问（[`Orchestrator::begin_assistant_answer`]）
//!     等它结束再听。
//!   - 玩家按着呼叫键（自动 / 按住说话按下开始了她的会话、还没松开）时“听一句”直接返回 cancelled。
//!   - 没有键的“听一句”（定时、游戏事件、她或外部 Agent 运行的）先等说话队列空了再开麦（调用方给的
//!     [`ListenRequest::with_quiet`]，等的时间算进 timeout），免得开麦时掐掉她正在说的话和排着的 `say()`；有键的照呼叫键那样
//!     开麦就掐（玩家按了键就是要说话）。
//! - **取消**：调用方停下（“停下”、程序被停）、Esc、卸下本地模型、录音设备出错都返回 cancelled（带原因）。
//! - **显示**：状态事件带 `purpose: "automation"` 和 `who`（“自动化：名字”），外壳照它画在伙伴的悬浮窗上（谁在听都显示在同
//!   一个地方）；边说边出字、音量走同样的 `kotone://hearing/*`，不经过脚本。

use std::sync::PoisonError;
use std::time::Instant;

use super::*;
use kotone_core::hotkey_hold::{Press, ThisKey};
use kotone_core::listen_once::auto_release_ends;
use kotone_core::listen_once::{
    needs_key_error, Heard, ListenArgs, Until, REASON_CALL_KEY_HELD, REASON_CANCELLED,
    REASON_MIC_BUSY, REASON_STOPPED, RELEASE_NEEDS_HOLD,
};

/// 自动化的“听一句”在听时唤醒不接（[`Orchestrator::begin_assistant_wake`] 的 Err）。
pub const LISTEN_IN_PROGRESS: &str = "自动化正在听一句，这次唤醒不接";

/// 等麦克风、等松开 / 再按时多久看一眼。
const POLL: Duration = Duration::from_millis(20);
/// 每个“听一句”一个编号（取消时认准是不是自己那一次）。
static NEXT_LISTEN: AtomicU64 = AtomicU64::new(1);

/// 调用方停下了没有（程序被停、“停下”）。
pub type Stopped = Arc<dyn Fn() -> bool + Send + Sync>;
/// 现在能开麦了吗（没有键的“听一句”问：说话队列空了没有）。
pub type Quiet = Arc<dyn Fn() -> bool + Send + Sync>;

/// 占着“呼叫要开始”的位置（[`Orchestrator::reserve_call`]，唤醒线程从命中到会话开始拿着）：拿着的时候“听一句”不开麦。丢掉就放开。
pub struct CallReservation(Arc<Orchestrator>);

impl Drop for CallReservation {
    fn drop(&mut self) {
        self.0.release_call();
    }
}

/// “呼叫要开始”的位置（[`Orchestrator::reserve_call`] / `hold_call`）和“听一句”是不是正在开麦。
#[derive(Debug, Default)]
pub(super) struct Calls {
    /// 有几个呼叫占着位置。
    pub(super) waiting: usize,
    /// “听一句”正在开麦（判断过没人占位、还没开完）。
    pub(super) opening: bool,
}

/// “听一句”正在开麦的登记：丢掉（开完、开失败、开麦里 panic）就撤掉，叫醒等着占位的呼叫。`Drop` 里绝不 panic。
pub(super) struct Opening<'a>(&'a Orchestrator);

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.0.calls().opening = false;
        self.0.calls_changed.notify_all();
    }
}

/// 同 [`CallReservation`]，借着编排器（呼叫的入口里用）。
pub(super) struct CallHold<'a>(&'a Orchestrator);

impl Drop for CallHold<'_> {
    fn drop(&mut self) {
        self.0.release_call();
    }
}

/// 一次“听一句”。
pub struct ListenRequest {
    pub until: Until,
    /// 最多听多久（到点照听到的返回）；也是最多等麦克风多久。
    pub timeout: Duration,
    /// 这一句额外的热词（接在当前游戏的热词后面）。
    pub hotwords: Vec<String>,
    /// 谁在听（悬浮窗上照写，例如“自动化：语音输入”）。
    pub who: String,
    /// 谁在听（ADR 057 的调用方）：这一句的在线识别费用记给它（ADR 067）。None = 没说（记成她的会话）。
    pub source: Option<kotone_core::catalog::Caller>,
    /// 热键触发的那一次带的“这个键”（ADR 063）；`release` / `again` / `auto` 要它。
    pub key: Option<ThisKey>,
    /// 调用方停下了没有。
    pub stopped: Stopped,
    /// 没有键时：现在能开麦了吗（说话队列空了没有）；None = 不用等。
    pub quiet: Option<Quiet>,
    /// 这一句录进评测录档（[`ListenArgs::eval`]；设置 `evalRecording` 开着时才录）。
    pub eval: bool,
    /// 一直没开口也不提前收起（[`ListenArgs::keep_waiting`]）。
    pub keep_waiting: bool,
}

impl ListenRequest {
    /// 照程序给的参数组一次；没有键、不会被停（调用方再填 `key` / `stopped`）。
    pub fn new(args: &ListenArgs, who: impl Into<String>) -> Self {
        Self {
            until: args.until,
            timeout: Duration::from_secs(args.timeout_secs),
            hotwords: args.hotwords.clone(),
            who: who.into(),
            source: None,
            key: None,
            stopped: Arc::new(|| false),
            quiet: None,
            eval: args.eval,
            keep_waiting: args.keep_waiting,
        }
    }

    /// 谁在听（识别费用记给它，ADR 067）。
    pub fn with_source(mut self, source: kotone_core::catalog::Caller) -> Self {
        self.source = Some(source);
        self
    }

    /// 没有键的“听一句”开麦前要等到它说可以（说话队列空了）。有键的不看它。
    pub fn with_quiet(mut self, quiet: Quiet) -> Self {
        self.quiet = Some(quiet);
        self
    }

    pub fn with_key(mut self, key: Option<ThisKey>) -> Self {
        self.key = key;
        self
    }

    pub fn with_stopped(mut self, stopped: Stopped) -> Self {
        self.stopped = stopped;
        self
    }
}

/// 方式要的键有没有：`release` / `again` / `auto` 要热键触发的那一次（保守：没有键就报错，不猜成别的方式）；`release` 还要
/// 按住的热键（按一下的不报松开）。
pub fn check_key(until: Until, key: Option<&ThisKey>) -> Result<(), String> {
    match key {
        None if until.needs_key() => Err(needs_key_error(until)),
        Some(key) if until == Until::Release && key.press() == Press::Tap => {
            Err(RELEASE_NEEDS_HOLD.into())
        }
        _ => Ok(()),
    }
}

/// 交回去的东西：听到的话和听了多久（毫秒），或者没听成的原因。
type Reply = Result<(String, u64), String>;

/// 正在进行的“听一句”（在 `Inner` 里，Listening / Transcribing 期间都在）。
pub(super) struct ListenSlot {
    id: u64,
    pub(super) who: String,
    /// 谁在听（识别费用记给它，ADR 067）。
    pub(super) source: Option<kotone_core::catalog::Caller>,
    pub(super) hotwords: Vec<String>,
    started: Instant,
    /// 停止收音的时候听了多久（结束那一刻记下，识别花的时间不算）。
    listened_ms: Option<u64>,
    reply: oneshot::Sender<Reply>,
    /// 调用方要这一句录进评测录档（[`ListenRequest::eval`]）。
    eval: bool,
    /// 一直没开口也不提前收起（[`ListenRequest::keep_waiting`]）。
    keep_waiting: bool,
    /// 评测录档（要录、设置开着时开麦那一刻建）：收音时喂音频和边说边出的字，听到了落盘，没听成丢掉。
    pub(super) recorder: Option<crate::hearing::eval::SessionRecorder>,
}

impl ListenSlot {
    fn new(
        who: String,
        source: Option<kotone_core::catalog::Caller>,
        hotwords: Vec<String>,
        reply: oneshot::Sender<Reply>,
    ) -> Self {
        Self {
            id: NEXT_LISTEN.fetch_add(1, Ordering::Relaxed),
            who,
            source,
            hotwords,
            started: Instant::now(),
            listened_ms: None,
            reply,
            eval: false,
            keep_waiting: false,
            recorder: None,
        }
    }

    /// 不再收音了（结束这一句、开始识别）：记下听了多久。
    pub(super) fn stop_listening(&mut self) {
        let elapsed = self.started.elapsed().as_millis() as u64;
        self.listened_ms.get_or_insert(elapsed);
    }

    /// 听到了。
    pub(super) fn heard(mut self, text: String) {
        self.stop_listening();
        let listened = self.listened_ms.unwrap_or_default();
        // 评测录档落盘（wav + 边说边出字的时间线）；没说话的不录。失败只记日志
        if let Some(recorder) = self.recorder.take().filter(|_| !text.is_empty()) {
            match recorder.finish(&text, listened) {
                Ok(saved) => kotone_core::log::log(&format!("eval 录档完成: {}", saved.session_id)),
                Err(e) => kotone_core::log::log(&format!("eval 录档失败（忽略）: {e}")),
            }
        }
        let _ = self.reply.send(Ok((text, listened)));
    }

    /// 没听成（识别出错、录音设备出错）。
    pub(super) fn fail(self, reason: &str) {
        let _ = self.reply.send(Err(reason.to_string()));
    }
}

impl Orchestrator {
    /// 听一句（ADR 056 第 4 期）。先等麦克风（她的会话在进行就等它结束；有呼叫在等就让它先），再听到结束（见模块说明），返回听到
    /// 的话。没听成时 `cancelled = true`、`reason` 写原因。方式要的键对不对由调用方先查（[`check_key`]，`Hearing::listen_once`）。
    pub async fn listen_once(&self, request: ListenRequest) -> Heard {
        let ListenRequest {
            until,
            timeout,
            hotwords,
            who,
            source,
            key,
            stopped,
            quiet,
            eval,
            keep_waiting,
        } = request;
        let waited = Instant::now();
        // 没有键的等说话队列空了再开麦；有键的照呼叫键（玩家按了键就是要说话）
        let quiet = quiet.filter(|_| key.is_none());
        let (id, gen, mut reply) = loop {
            if stopped() {
                return Heard::cancelled(REASON_STOPPED);
            }
            if self.call_key_held() {
                return Heard::cancelled(REASON_CALL_KEY_HELD);
            }
            if !self.hearing_ready() {
                return Heard::cancelled(NOT_READY_BEGIN);
            }
            if quiet.as_ref().map_or(true, |quiet| quiet()) {
                match self
                    .try_begin_listen(
                        &who,
                        source.as_ref(),
                        &hotwords,
                        until.uses_silence(),
                        (eval, keep_waiting),
                    )
                    .await
                {
                    Some(Ok(started)) => break started,
                    Some(Err(error)) => return Heard::cancelled(error),
                    None => {}
                }
            }
            if waited.elapsed() >= timeout {
                return Heard::cancelled(REASON_MIC_BUSY);
            }
            tokio::time::sleep(POLL).await;
        };
        let listening_since = Instant::now();
        // 自动：键还按着时静音判停不算数（和呼叫键“自动”同一个开关，收音循环看它）
        let mut auto_held = until == Until::Auto && key.as_ref().is_some_and(ThisKey::held);
        if auto_held {
            self.key_held.store(true, Ordering::SeqCst);
        }
        let hold_ms = self.settings.read().unwrap().hold_ms();
        let presses = key.as_ref().map(ThisKey::presses);
        let deadline = Instant::now() + timeout;
        let mut ending = false;
        loop {
            tokio::select! {
                biased;
                result = &mut reply => return heard_from(result),
                _ = tokio::time::sleep(POLL) => {}
            }
            if stopped() {
                self.cancel_listen_with(Some(id), REASON_STOPPED).await;
                return Heard::cancelled(REASON_STOPPED);
            }
            if ending {
                continue;
            }
            let mut end = Instant::now() >= deadline;
            if let Some(key) = &key {
                // 有键时再按一次都算“说完了”（呼叫键正在听时再按也是）
                end |= presses.is_some_and(|before| key.presses() > before);
                match until {
                    Until::Release => end |= !key.held(),
                    Until::Auto if auto_held && !key.held() => {
                        auto_held = false;
                        // 按了多久从开始听算（照呼叫路径：等完麦克风以后重新计）。长按：当场结束（开关留着，收尾时收掉，免得
                        // 结束以前静音判停抢先）；点一下：放开开关，照说一句就走等说完
                        if auto_release_ends(listening_since.elapsed(), hold_ms) {
                            end = true;
                        } else {
                            self.key_held.store(false, Ordering::SeqCst);
                        }
                    }
                    _ => {}
                }
            }
            if end {
                ending = true;
                self.end_listen(gen).await;
            }
        }
    }

    /// 她的会话正在听、玩家还按着呼叫键（自动 / 按住说话按下开始的那一句，还没松开）。
    pub fn call_key_held(&self) -> bool {
        if !self.key_held.load(Ordering::SeqCst) {
            return false;
        }
        let inner = self.inner.lock().unwrap();
        inner.listen.is_none() && inner.state == OrchestratorState::Listening
    }

    /// 正在听的是自动化的“听一句”：谁在听（例如“自动化：语音输入”）。
    pub fn listener(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .listen
            .as_ref()
            .map(|slot| slot.who.clone())
    }

    /// 正在听的是她的会话（不是自动化的“听一句”）。
    pub fn her_listening(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.listen.is_none() && inner.state == OrchestratorState::Listening
    }

    /// 占着“呼叫要开始”的位置（唤醒线程从命中唤醒词 / 通话里开口，到会话开始以前拿着）：拿着的时候“听一句”不开麦，免得它先开麦、
    /// 拿走唤醒交接的那段音频。“听一句”正在开麦就等它开完（那时它已经拿到自己的麦克风）再占（[`Self::try_begin_listen`]）。
    pub fn reserve_call(self: &Arc<Self>) -> CallReservation {
        self.take_call();
        CallReservation(self.clone())
    }

    /// 同 [`Self::reserve_call`]，呼叫的入口里用（从进来到会话开始或放弃）。
    pub(super) fn hold_call(&self) -> CallHold<'_> {
        self.take_call();
        CallHold(self)
    }

    /// 占位计数的锁：中毒了照样用（里面只有两个数，没有一半改完的状态）。
    pub(super) fn calls(&self) -> std::sync::MutexGuard<'_, Calls> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_call(&self) {
        let mut calls = self.calls();
        while calls.opening {
            calls = self
                .calls_changed
                .wait(calls)
                .unwrap_or_else(PoisonError::into_inner);
        }
        calls.waiting += 1;
    }

    /// 放开占位（在 `Drop` 里调：绝不 panic）。
    fn release_call(&self) {
        let mut calls = self.calls();
        calls.waiting = calls.waiting.saturating_sub(1);
    }

    /// 追问、语音提问来的时候“听一句”在进行：等它结束（调用方占着“呼叫要开始”的位置，等的时候新的“听一句”不开麦）。
    pub(super) async fn wait_for_listen(&self) {
        while self.listener().is_some() {
            tokio::time::sleep(POLL).await;
        }
    }

    /// 取消正在进行的“听一句”（`id` 给了就只取消那一次），交回 `reason`。返回取消了没有。
    pub(super) async fn cancel_listen_with(&self, id: Option<u64>, reason: &str) -> bool {
        let _op = self.op.lock().await;
        let slot = {
            let mut inner = self.inner.lock().unwrap();
            let ours = inner
                .listen
                .as_ref()
                .is_some_and(|slot| id.map_or(true, |id| slot.id == id));
            if !ours {
                return false;
            }
            inner.listen.take()
        };
        // 自动按着时让静音判停不算数的那个开关跟着收掉
        self.key_held.store(false, Ordering::SeqCst);
        self.cancel_locked();
        if let Some(slot) = slot {
            slot.fail(reason);
        }
        true
    }

    /// 一直没开口（静音判停的“没说话”，`assistant.wake.noSpeechTimeoutMs`）：她的会话照旧安静取消；“听一句”收起，交回空的
    /// `text`（没取消，只是没听到话）。
    pub(super) async fn end_without_speech(&self, gen: u64) {
        let _op = self.op.lock().await;
        let slot = {
            let mut inner = self.inner.lock().unwrap();
            if inner.gen != gen {
                return;
            }
            inner.listen.take()
        };
        if slot.is_some() {
            self.key_held.store(false, Ordering::SeqCst);
        }
        self.cancel_locked();
        if let Some(slot) = slot {
            slot.heard(String::new());
        }
    }

    /// 空闲（或停在她的成功 / 出错提示上）就开始听；还有会话在进行返回 None（接着等）。
    async fn try_begin_listen(
        &self,
        who: &str,
        source: Option<&kotone_core::catalog::Caller>,
        hotwords: &[String],
        silence: bool,
        (eval, keep_waiting): (bool, bool),
    ) -> Option<Result<(u64, u64, oneshot::Receiver<Reply>), String>> {
        let _op = self.op.lock().await;
        // 有呼叫占着“呼叫要开始”的位置就不开麦。判断以后登记“正在开麦”（锁只拿这一下）：开麦期间新来的占位等它开完才占得上，那时
        // “听一句”已经拿到自己的麦克风，不会拿走唤醒交接的音频；开麦里 panic 了，登记也跟着撤掉（[`Opening`] 的 `Drop`）
        let _opening = self.start_opening()?;
        match self.state() {
            OrchestratorState::Idle => {}
            // 和呼叫一样：新会话先清掉上一次停在“成功 / 出错”的提示
            OrchestratorState::Success | OrchestratorState::Error => self.cancel_locked(),
            _ => return None,
        }
        let (tx, rx) = oneshot::channel();
        let mut slot = ListenSlot::new(who.to_string(), source.cloned(), hotwords.to_vec(), tx);
        slot.eval = eval;
        slot.keep_waiting = keep_waiting;
        let id = slot.id;
        let started = self
            .begin_listen_admitted(slot, silence)
            .map(|gen| (id, gen, rx));
        Some(started)
    }

    /// 没有呼叫占位就登记“正在开麦”，返回撤掉登记的守卫；有人占着返回 None。
    pub(super) fn start_opening(&self) -> Option<Opening<'_>> {
        let mut calls = self.calls();
        if calls.waiting > 0 || calls.opening {
            return None;
        }
        calls.opening = true;
        Some(Opening(self))
    }

    /// 调用方持有 op：开始一次“听一句”的收音（和她的会话同一套入场、开麦、收音），返回会话代际。开始失败不在她的气泡上报错，
    /// 原因交回给调用方。
    fn begin_listen_admitted(&self, mut slot: ListenSlot, silence: bool) -> Result<u64, String> {
        if !self.hearing_ready() {
            return Err(NOT_READY_BEGIN.into());
        }
        let settings = self.settings.read().unwrap().clone();
        self.key_held.store(false, Ordering::SeqCst);
        // 说完自动停 / 自动：和“说一句就走”同一套静音判停（没开口不另外判，到 timeout 为止）；松开 / 再按：不判停
        let policy = InteractionPolicy::from_preset(if silence {
            crate::hearing::interaction::InteractionMode::OneShot
        } else {
            crate::hearing::interaction::InteractionMode::Dictation
        });
        let case_id = format!(
            "listen-{}-{}",
            crate::hearing::eval::new_session_id(),
            NEXT_PROCESS_SESSION_ID.fetch_add(1, Ordering::Relaxed),
        );
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.state != OrchestratorState::Idle {
                return Err(format!("当前状态 {:?} 不能开始新会话", inner.state));
            }
            inner.process_case_id = Some(case_id.clone());
        }
        // 评测录档（ADR 070 第 2 期，0.1 的格式）：调用方要录（`eval`）、设置 evalRecording 开着才录；录档 id 和流程日志同一个
        if slot.eval && settings.eval_recording {
            let dir = self
                .eval_dir
                .clone()
                .unwrap_or_else(crate::hearing::eval::eval_dir);
            let engine = self
                .session_settings
                .read()
                .unwrap()
                .as_ref()
                .map_or_else(|| settings.stt_engine.clone(), |s| s.stt_engine.clone());
            slot.recorder = Some(crate::hearing::eval::SessionRecorder::new_with_id(
                dir, &engine, case_id,
            ));
        }
        // 一直没开口：和唤醒一样照 `assistant.wake.noSpeechTimeoutMs` 提前收起（自动按着的时候不算，收音循环看 `key_held`）；
        // 调用方说了一直等（`keep_waiting`）的不收起，到 timeout 或再按一下为止
        let no_speech =
            (silence && !slot.keep_waiting).then_some(settings.assistant.wake.no_speech_timeout_ms);
        match self.begin_locked(settings, policy, no_speech, false, Some(slot)) {
            Ok(()) => Ok(self.inner.lock().unwrap().gen),
            Err(e) => {
                self.emit_process(
                    "session_failed",
                    json!({ "outcome": "error", "errorCode": e.code }),
                );
                Err(e.message)
            }
        }
    }

    /// 结束这一句（松开、再按、自动的长按、到点）：和静音判停同一条路（`end_inner`），另起任务做，等着的这一头接着看停下。
    async fn end_listen(&self, gen: u64) {
        let me = self.me.read().unwrap().as_ref().and_then(|me| me.upgrade());
        match me {
            Some(me) => {
                tokio::spawn(async move {
                    let _ = me.end_inner(Some(gen), None).await;
                });
            }
            None => {
                let _ = self.end_inner(Some(gen), None).await;
            }
        }
    }

    /// 识别完了（或出错）：回空闲，把结果交回给“听一句”。期间被取消（代际变了）就什么都不做（取消时已经交回了“取消了”）。
    pub(super) async fn finish_listen(&self, gen: u64, result: Result<String, String>) {
        let slot = {
            let _op = self.op.lock().await;
            let mut inner = self.inner.lock().unwrap();
            if inner.gen != gen {
                return;
            }
            inner.state = OrchestratorState::Idle;
            // 自动按着时让静音判停不算数的那个开关跟着收掉（等着的呼叫在这之后才开始）
            self.key_held.store(false, Ordering::SeqCst);
            inner.listen.take()
        };
        let outcome = match &result {
            Ok(text) => {
                json!({ "outcome": if text.trim().is_empty() { "empty" } else { "ok" }, "textChars": text.trim().chars().count() as u64 })
            }
            Err(_) => json!({ "outcome": "error", "errorCode": "STT_FINALIZE_FAILED" }),
        };
        self.emit_process("listen_finished", outcome);
        self.emit_state(OrchestratorState::Idle, None);
        if let Some(slot) = slot {
            match result {
                Ok(text) => slot.heard(text.trim().to_string()),
                Err(error) => slot.fail(&error),
            }
        }
    }
}

fn heard_from(result: Result<Reply, oneshot::error::RecvError>) -> Heard {
    match result {
        Ok(Ok((text, duration_ms))) => Heard::said(text, duration_ms),
        Ok(Err(reason)) => Heard::cancelled(reason),
        Err(_) => Heard::cancelled(REASON_CANCELLED),
    }
}
