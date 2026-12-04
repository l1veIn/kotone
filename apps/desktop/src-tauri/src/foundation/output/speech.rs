//! 一个说话队列的桌面那一半（ADR 061）：照 `kotone_core::output::SpeechQueue` 排，轮到谁就把“这一轮”交给谁。
//! 所有出声都经过这里：她的回答（整段念、边生成边念）、填充话、唤醒应答和通话里的追问、插件的话、推送的语音、
//! 自动化的 `say()`、外部 Agent 的话、Kotone 自己的提示、试听。以前的“播报锁”和插件推送单独的语音仲裁
//! 都并进来了。
//!
//! - **一轮**（[`Turn`]）：轮到了才拿得到；拿着它念（念一句 [`Turn::speak`]，或者边生成边念的那一路自己放），念完放开
//!   （丢掉它就放开）。合并了的几条只有领头的那条拿到一轮（念合并后的那句），别的等它念完（[`Granted::Merged`]）。
//! - **玩家在说话时不开口**只在这里判断（[`SpeechRuntime::player_talking`]：麦克风在收音，`before_capture` /
//!   `after_capture` 记着），以前五处各查一次。最后开口前（领语音票据之后）还在 [`queue_speech`] 里再看一眼，
//!   免得刚好开麦时把她的声音录进去。
//! - **掐掉**：别人的高紧急度话掐掉正在念的低紧急度话、唤醒应答掐掉正在念的话。只停被掐的那一轮自己用的扬声器
//!   （[`Turn::speak`] 开口时记下；别的引擎、她排着的那一路不动），停好了下一句才开口；唤醒应答另由调用方先停她的回答
//!   和所有语音引擎（以前的样子）。被掐掉的那一轮 [`Turn::was_cut`] 为真，持有方照 `fallback` 改弹幕，自己不再去停语音
//!   （不然会把下一句也停掉）。
//! - **停下**（[`SpeechRuntime::stop_current`]）：停掉正在念的那一轮（没人在念时停掉轮到的那一句——以前拿着播报锁在等
//!   麦克风的那条），停语音期间下一句不开口；“停下”（ADR 062）另外清空整个队列（[`SpeechRuntime::clear`]），停下做完以前
//!   新排的不说（[`SpeechRuntime::close`]）。
//!
//! 时间要往前走的几件事（凑合并的窗口、过时、玩家一直在说话）由排着的那几条自己每 [`TICK`] 推一下（它们在等，就有人推）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kotone_core::cancel::CancellationToken;
use kotone_core::catalog::Caller;
use kotone_core::output::{
    Dropped, Event, Finish, Offer, Recent, Refused, SharedOutputs, SpeechQueue, SpeechQueueConfig,
    Ticket, Who,
};
use kotone_core::speech::{SpeechOutput, SpeechRequest};
use tokio::sync::{oneshot, watch};

/// 排着的多久推一下队列（凑合并、过时、玩家松开呼叫键以后开口）。
pub const TICK: Duration = Duration::from_millis(50);
/// 一句最多念多久（以前提醒、插件的话都是 60 秒）。
const SPEAK_LIMIT: Duration = Duration::from_secs(60);
/// 语音队列满了最多等这么久。
const QUEUE_FULL_WAIT: Duration = Duration::from_secs(3);
/// 唤醒应答、通话追问碰到正在掐掉别人（停语音）时最多等这么久再拿这一轮。
const CUT_IN_WAIT: Duration = Duration::from_secs(3);

/// 一轮开口时用的扬声器（掐掉它时只停这一个）。
type SpeakerSlot = Arc<Mutex<Option<Arc<dyn SpeechOutput>>>>;

/// 被掐掉、要先停语音的那一轮。
struct CutTurn {
    ticket: Ticket,
    speaker: Option<SpeakerSlot>,
}

impl CutTurn {
    /// 停掉被掐掉那一轮自己用的扬声器（还没开口的什么都不用停：开口前会看到被掐了）。阻塞（停播最多等语音服务 2 秒）。
    fn silence(&self) {
        let speaker = self
            .speaker
            .as_ref()
            .and_then(|slot| slot.lock().unwrap().clone());
        if let Some(speaker) = speaker {
            let _ = speaker.cancel();
        }
    }
}

/// 一句为什么没念出来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unspoken {
    /// 玩家让她停下了（停止、呼叫键打断、“停下”清空队列）。
    Stopped,
    /// 过了 `expires` 还没轮到（过时了）。
    TooLate,
    /// 念到一半被掐掉了（更紧急的话、她的应答）。
    Cut,
    /// 排着时不说了：排得太多、被同一条的更新换掉、玩家一直在说话。
    Dropped(Dropped),
    /// 不收：玩家正在说话时的唤醒应答、正忙时的试听。
    Refused(Refused),
    /// 合并进别的一句里一起念，那句没念完（那句由领头的那条改弹幕）。
    WithOthers(Box<Unspoken>),
    /// 轮到时调用方不说了（例如插件排着时被关掉了，ADR 061 第 3 期）：没开口、也不改弹幕。
    Withdrawn(String),
    /// “停下”正在做（ADR 062，门只关几毫秒）：没排上，照 `fallback` 改弹幕（插件的提醒不整句没了）。
    WhileStopping,
    /// 别的原因：语音出错、超时、麦克风一直开着。
    Failed(String),
}

impl Unspoken {
    /// 给人看的原因。
    pub fn reason(&self) -> String {
        match self {
            Unspoken::Stopped => Dropped::Stopped.reason().to_string(),
            Unspoken::TooLate => Dropped::Expired.reason().to_string(),
            Unspoken::Cut => "被更要紧的话打断了".into(),
            Unspoken::WhileStopping => "正在停下，没排上".into(),
            Unspoken::Dropped(why) => why.reason().to_string(),
            Unspoken::Refused(why) => why.reason().to_string(),
            Unspoken::WithOthers(inner) => inner.reason(),
            Unspoken::Withdrawn(why) | Unspoken::Failed(why) => why.clone(),
        }
    }

    /// 调用方标了 `fallback` 时要不要改弹幕：过时、被掐掉、排不下、玩家一直在说话、正在停下（没排上）、出错改；停下、被更新换掉、不收、
    /// 合并在别的一句里（那句改）、调用方撤回了不改。
    pub fn falls_back(&self) -> bool {
        match self {
            Unspoken::TooLate | Unspoken::Cut | Unspoken::WhileStopping | Unspoken::Failed(_) => {
                true
            }
            Unspoken::Dropped(why) => matches!(why, Dropped::Overflow | Dropped::PlayerKeptTalking),
            Unspoken::Stopped
            | Unspoken::Refused(_)
            | Unspoken::WithOthers(_)
            | Unspoken::Withdrawn(_) => false,
        }
    }

    fn from_drop(why: Dropped) -> Self {
        match why {
            Dropped::Expired => Unspoken::TooLate,
            Dropped::Stopped => Unspoken::Stopped,
            other => Unspoken::Dropped(other),
        }
    }
}

type Outcome = Option<Result<(), Unspoken>>;

/// 轮到时交给排着的那条的东西。
enum Grant {
    /// 轮到你了：念 `text`。
    Go {
        text: String,
        /// 这一句里有谁、各说了哪句（合成费用按它认领，ADR 067）。
        by: Vec<(Caller, String)>,
        stop: CancellationToken,
        cut: Arc<AtomicBool>,
        speaker: SpeakerSlot,
        outcome: watch::Sender<Outcome>,
    },
    /// 合并进别的一句里了：等那句念完。
    Follow(watch::Receiver<Outcome>),
    /// 不说了。
    Dropped(Unspoken),
}

/// 排上以后拿到的。
pub enum Granted {
    /// 这一轮归你。
    Turn(Turn),
    /// 合并进别的一句里一起念：[`Granted::wait_merged`] 等那句念完。
    Merged(watch::Receiver<Outcome>),
}

impl Granted {
    /// 合并进去的那句念完了没有（这一轮归自己的直接返回自己）。
    pub async fn wait_merged(mut rx: watch::Receiver<Outcome>) -> Result<(), Unspoken> {
        match rx.wait_for(|o| o.is_some()).await {
            Ok(outcome) => match outcome.clone().expect("waited for it") {
                Ok(()) => Ok(()),
                Err(e) => Err(Unspoken::WithOthers(Box::new(e))),
            },
            Err(_) => Err(Unspoken::WithOthers(Box::new(Unspoken::Failed(
                "那句没有放完".into(),
            )))),
        }
    }
}

/// 正在念的那一轮。
struct Current {
    ticket: Ticket,
    stop: CancellationToken,
    cut: Arc<AtomicBool>,
    speaker: SpeakerSlot,
}

struct Inner {
    queue: SpeechQueue,
    waiters: HashMap<Ticket, oneshot::Sender<Grant>>,
    current: Option<Current>,
    /// 被掐掉、正在停语音的那一轮：停好了（[`SpeechRuntime::cut_done`]）下一句才开口。
    cutting: Option<Ticket>,
}

/// 全进程一份的说话队列。
pub struct SpeechRuntime {
    inner: Mutex<Inner>,
    /// 麦克风正在收音的会话数（一个会话的采集线程收尾时，下一个可能已经开了）。
    captures: AtomicUsize,
    /// “停下”正在停语音：期间拿到一轮的先等它停好（不然刚排进语音引擎的会被这次停下清掉）。
    stopping: Mutex<()>,
    /// “停下”（ADR 062）正在做：新排的一律不说（[`SpeechRuntime::close`]）。改它、读它都在 `inner` 锁里。
    closed: AtomicUsize,
}

impl SpeechRuntime {
    /// 一个自己记最近输出的队列（测试）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(config: SpeechQueueConfig) -> Arc<Self> {
        Self::with_outputs(config, SharedOutputs::default())
    }

    /// 最近的输出写进 `outputs`（地基共用的那一份，[`super::Output::outputs`]）。
    pub fn with_outputs(config: SpeechQueueConfig, outputs: SharedOutputs) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                queue: SpeechQueue::new(config).with_outputs(outputs),
                waiters: HashMap::new(),
                current: None,
                cutting: None,
            }),
            captures: AtomicUsize::new(0),
            stopping: Mutex::new(()),
            closed: AtomicUsize::new(0),
        })
    }

    /// 换参数（设置里 `kotone.output.speech.*` 改了，ADR 073）：排着的、正在念的不动，之后照新的排；换完看一眼排着的
    /// （窗口调小了可能现在就该说了）。
    pub fn set_config(&self, config: SpeechQueueConfig) {
        self.inner.lock().unwrap().queue.set_config(config);
        self.pump();
    }

    /// 现在的参数。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn config(&self) -> SpeechQueueConfig {
        self.inner.lock().unwrap().queue.config().clone()
    }

    /// 玩家在说话吗（麦克风正在收音）——“玩家在说话时不插嘴”只看这一处。
    pub fn player_talking(&self) -> bool {
        self.captures.load(Ordering::SeqCst) != 0
    }

    /// 正在收音的会话数。
    pub fn captures(&self) -> usize {
        self.captures.load(Ordering::SeqCst)
    }

    /// 开始收音（`before_capture`）。
    pub fn capture_started(&self) {
        self.captures.fetch_add(1, Ordering::SeqCst);
    }

    /// 收音结束（`after_capture`）：排着的可以开口了。
    pub fn capture_ended(&self) {
        self.captures.fetch_sub(1, Ordering::SeqCst);
        self.pump();
    }

    /// 有一句在念、或者有排着的。
    pub fn busy(&self) -> bool {
        self.inner.lock().unwrap().queue.busy()
    }

    /// 正在念的是谁的话。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn speaking(&self) -> Option<Who> {
        self.inner.lock().unwrap().queue.speaking()
    }

    /// 最近的输出（给 ADR 073 的 `output.recent`；这一期不对外，只有测试读）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn recent(&self) -> Vec<Recent> {
        self.inner.lock().unwrap().queue.recent().cloned().collect()
    }

    /// 最近的输出写到的那一份（带来源和结果；地基建好时交进来的是 [`super::Output::outputs`]）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn outputs(&self) -> SharedOutputs {
        self.inner.lock().unwrap().queue.outputs().clone()
    }

    /// 排上一句，等轮到（或者不说了）。调用方不等了（future 被丢掉）就从队里拿掉。
    pub async fn take_turn(self: &Arc<Self>, offer: Offer) -> Result<Granted, Unspoken> {
        let (ticket, rx, cut) = self.enter(offer)?;
        let mut waiting = Waiting {
            runtime: self.clone(),
            ticket,
            rx: Some(rx),
        };
        if let Some(cut) = cut {
            // 先停掉被掐掉的那句（停语音要等语音服务），停好了下一句才开口
            let runtime = self.clone();
            let _ = tokio::task::spawn_blocking(move || {
                cut.silence();
                runtime.cut_done(cut.ticket);
            })
            .await;
        }
        loop {
            let rx = waiting.rx.as_mut().expect("still waiting");
            tokio::select! {
                grant = rx => {
                    waiting.rx = None;
                    return self.granted(ticket, grant.ok());
                }
                _ = tokio::time::sleep(TICK) => self.pump(),
            }
        }
    }

    /// [`SpeechRuntime::take_turn`]，只要整轮（不能合并的：边生成边念、她整段念的话、试听）。
    pub async fn hold(self: &Arc<Self>, offer: Offer) -> Result<Turn, Unspoken> {
        debug_assert!(!offer.mergeable, "能合并的要用 take_turn");
        match self.take_turn(offer).await? {
            Granted::Turn(turn) => Ok(turn),
            Granted::Merged(_) => Err(Unspoken::Failed("这一句被合并进了别的话".into())),
        }
    }

    /// 马上要一轮，拿不到就算了：唤醒应答、通话追问（掐掉正在念的）、试听和换模型目录（只在空闲时）。正在掐掉别人
    /// （停语音）时等它停好再拿，最多 [`CUT_IN_WAIT`]。`before` 在让下一句开口以前跑（唤醒应答由调用方先停她边生成边念的
    /// 回答、再停所有语音引擎——以前的样子）。阻塞（`before` 可能要等语音服务），从普通线程调。
    pub fn take_now(
        self: &Arc<Self>,
        offer: Offer,
        before: impl FnOnce() -> Result<(), String>,
    ) -> Result<Turn, Unspoken> {
        let (ticket, rx, cut) = self.enter(offer)?;
        let mut waiting = Waiting {
            runtime: self.clone(),
            ticket,
            rx: Some(rx),
        };
        let before = before();
        if let Some(cut) = cut {
            cut.silence();
            self.cut_done(cut.ticket);
        }
        before.map_err(Unspoken::Failed)?;
        let mut rx = waiting.rx.take().expect("still waiting");
        let deadline = Instant::now() + CUT_IN_WAIT;
        loop {
            match rx.try_recv() {
                Ok(grant) => {
                    return match self.granted(ticket, Some(grant))? {
                        Granted::Turn(turn) => Ok(turn),
                        Granted::Merged(_) => {
                            Err(Unspoken::Failed("这一句被合并进了别的话".into()))
                        }
                    }
                }
                // 正在掐掉别人（停语音）：停好了就轮到这一句
                Err(oneshot::error::TryRecvError::Empty)
                    if self.cutting() && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                    self.pump();
                }
                Err(_) => {
                    // 没马上轮到（前面还有、玩家正在说话）：不等，放回去让守卫拿掉
                    waiting.rx = Some(rx);
                    return Err(Unspoken::Refused(Refused::Busy));
                }
            }
        }
    }

    /// 正在掐掉别人（停语音）。
    fn cutting(&self) -> bool {
        self.inner.lock().unwrap().cutting.is_some()
    }

    /// 排上一句，由队列念（插件的话、推送的语音）：轮到就念（合并了的念合并后的那句），合并在别的一句里的等那句念完。
    /// `spoken` 在开口前、念完后各调一次（她最近说过的话，通话里认回声用）。返回念的是哪句、是不是自己领头念的。
    /// 桌面端都经 [`SpeechRuntime::say_unless`]（`deliver::say_aloud_unless`）；这个不撤回的简写只给测试用。
    #[cfg(test)]
    pub async fn say(
        self: &Arc<Self>,
        offer: Offer,
        speaker: Arc<dyn SpeechOutput>,
        request: SpeechRequest,
        spoken: impl Fn(&str),
    ) -> Said {
        self.say_unless(offer, speaker, request, spoken, || None)
            .await
    }

    /// 同 [`SpeechRuntime::say`]，轮到开口前再问一次 `withdraw`：给了原因就不念了（[`Unspoken::Withdrawn`]，不改弹幕），
    /// 例如插件排着时被关掉了（ADR 061 第 3 期）。要撤回的话别让它合并进别人的句子（`mergeable(false)`），不然轮到的是
    /// 别人领头的那一句，问不到它。
    pub async fn say_unless(
        self: &Arc<Self>,
        offer: Offer,
        speaker: Arc<dyn SpeechOutput>,
        request: SpeechRequest,
        spoken: impl Fn(&str),
        withdraw: impl FnOnce() -> Option<String>,
    ) -> Said {
        let own = offer.text.clone();
        let granted = match self.take_turn(offer).await {
            Ok(Granted::Turn(turn)) => match withdraw() {
                Some(why) => {
                    let result = Err(Unspoken::Withdrawn(why));
                    turn.finish(&result);
                    return Said {
                        result,
                        text: own,
                        led: true,
                    };
                }
                None => Ok(Granted::Turn(turn)),
            },
            other => other,
        };
        match granted {
            Err(error) => Said {
                result: Err(error),
                text: own,
                led: true,
            },
            Ok(Granted::Merged(rx)) => Said {
                result: Granted::wait_merged(rx).await,
                text: own,
                led: false,
            },
            Ok(Granted::Turn(turn)) => {
                let request = SpeechRequest {
                    text: turn.text().to_string(),
                    ..request
                };
                spoken(&request.text);
                let result = turn.speak(speaker, request.clone()).await;
                if result.is_ok() {
                    // 念完的时刻再记一次（“最近”从念完算）
                    spoken(&request.text);
                }
                turn.finish(&result);
                Said {
                    result,
                    text: request.text,
                    led: true,
                }
            }
        }
    }

    /// 停掉正在念的那一轮（玩家让她停下）。没人在念时，停掉轮到的那一句（以前拿着播报锁在等麦克风的那条）。
    /// 返回的守卫拿到停好语音再放：期间拿到一轮的不开口。
    pub fn stop_current(&self) -> MutexGuard<'_, ()> {
        let stopping = self.stopping.lock().unwrap_or_else(|e| e.into_inner());
        let mut inner = self.inner.lock().unwrap();
        if let Some(current) = &inner.current {
            current.stop.cancel();
        } else if let Some(event) = inner.queue.drop_next(Instant::now()) {
            self.apply(&mut inner, vec![event]);
        }
        stopping
    }

    /// “停下”（ADR 062）期间关上门：守卫拿着时新排的一律不说（[`Unspoken::WhileStopping`]，照 `fallback` 改弹幕）。停下要做
    /// 七件事，第 1 件清空队列以后、后面几件停下她这一轮、自动化以前，它们新排的话不该接上。七件都发起了丢掉守卫就开门
    /// （只关几毫秒；panic 也开）。
    pub fn close(self: &Arc<Self>) -> Closed {
        let _inner = self.inner.lock().unwrap();
        self.closed.fetch_add(1, Ordering::SeqCst);
        Closed(self.clone())
    }

    /// “停下”：排着的全不说了。返回清掉了几条。
    pub fn clear(&self) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let events = inner.queue.clear(Instant::now());
        let n = events.len();
        self.apply(&mut inner, events);
        n
    }

    /// 推一下：过时的丢掉、轮到的开口。
    pub fn pump(&self) {
        let mut inner = self.inner.lock().unwrap();
        self.pump_locked(&mut inner);
    }

    fn enter(
        self: &Arc<Self>,
        offer: Offer,
    ) -> Result<(Ticket, oneshot::Receiver<Grant>, Option<CutTurn>), Unspoken> {
        let mut inner = self.inner.lock().unwrap();
        // 在锁里看门：和关门（也在锁里）分得清先后
        if self.closed.load(Ordering::SeqCst) != 0 {
            return Err(Unspoken::WhileStopping);
        }
        let (ticket, events) = inner
            .queue
            .offer(offer, Instant::now(), self.player_talking())
            .map_err(Unspoken::Refused)?;
        let (tx, rx) = oneshot::channel();
        inner.waiters.insert(ticket, tx);
        let cut = self.apply(&mut inner, events);
        if cut.is_none() {
            self.pump_locked(&mut inner);
        }
        Ok((ticket, rx, cut))
    }

    fn pump_locked(&self, inner: &mut Inner) {
        loop {
            let events = inner.queue.poll(Instant::now(), self.player_talking());
            if events.is_empty() {
                return;
            }
            let started_one = events.iter().any(|e| matches!(e, Event::Start { .. }));
            self.apply(inner, events);
            // 轮到的那条已经不等了（没开口就让出来了）：再看下一条
            if !(started_one && inner.current.is_none()) {
                return;
            }
        }
    }

    /// 照队列说的做；返回被掐掉的那一轮（要先停语音）。
    fn apply(&self, inner: &mut Inner, events: Vec<Event>) -> Option<CutTurn> {
        let mut cut = None;
        for event in events {
            match event {
                Event::Start {
                    ticket,
                    followers,
                    text,
                } => {
                    let by = inner.queue.speaking_by();
                    let stop = CancellationToken::default();
                    let cut_flag = Arc::new(AtomicBool::new(false));
                    let speaker: SpeakerSlot = Arc::default();
                    let (outcome, watching) = watch::channel(None);
                    for follower in followers {
                        if let Some(tx) = inner.waiters.remove(&follower) {
                            let _ = tx.send(Grant::Follow(watching.clone()));
                        }
                    }
                    let grant = Grant::Go {
                        text,
                        by,
                        stop: stop.clone(),
                        cut: cut_flag.clone(),
                        speaker: speaker.clone(),
                        outcome: outcome.clone(),
                    };
                    let sent = inner
                        .waiters
                        .remove(&ticket)
                        .is_some_and(|tx| tx.send(grant).is_ok());
                    if sent {
                        inner.current = Some(Current {
                            ticket,
                            stop,
                            cut: cut_flag,
                            speaker,
                        });
                    } else {
                        outcome.send_replace(Some(Err(Unspoken::Failed("调用方不等了".into()))));
                        // 轮到时调用方已经不等了：没开口，没念出来
                        inner
                            .queue
                            .finished(ticket, Instant::now(), Finish::Unspoken);
                    }
                }
                Event::Cut { ticket, .. } => {
                    let current = inner.current.as_ref().filter(|c| c.ticket == ticket);
                    if let Some(current) = current {
                        // 先记下被掐了（开口前会看到），再去停它的扬声器
                        current.cut.store(true, Ordering::SeqCst);
                    }
                    cut = Some(CutTurn {
                        ticket,
                        speaker: current.map(|c| c.speaker.clone()),
                    });
                    inner.cutting = Some(ticket);
                }
                Event::Drop { ticket, why, .. } => {
                    if let Some(tx) = inner.waiters.remove(&ticket) {
                        let _ = tx.send(Grant::Dropped(Unspoken::from_drop(why)));
                    }
                }
            }
        }
        cut
    }

    /// 被掐掉的那句停好了：下一句开口。
    fn cut_done(&self, ticket: Ticket) {
        let mut inner = self.inner.lock().unwrap();
        if inner.cutting == Some(ticket) {
            inner.cutting = None;
        }
        if inner.current.as_ref().is_some_and(|c| c.ticket == ticket) {
            inner.current = None;
        }
        // 被掐掉的队列已经记成“打断”，这里给的结果不再记
        inner
            .queue
            .finished(ticket, Instant::now(), Finish::Unspoken);
        self.pump_locked(&mut inner);
    }

    fn granted(
        self: &Arc<Self>,
        ticket: Ticket,
        grant: Option<Grant>,
    ) -> Result<Granted, Unspoken> {
        match grant {
            Some(Grant::Go {
                text,
                by,
                stop,
                cut,
                speaker,
                outcome,
            }) => {
                // “停下”正在停语音：等它停好再开口
                drop(self.stopping.lock().unwrap_or_else(|e| e.into_inner()));
                Ok(Granted::Turn(Turn {
                    runtime: self.clone(),
                    ticket,
                    text,
                    by,
                    stop,
                    cut,
                    speaker,
                    outcome,
                }))
            }
            Some(Grant::Follow(rx)) => Ok(Granted::Merged(rx)),
            Some(Grant::Dropped(why)) => Err(why),
            None => Err(Unspoken::Failed("说话队列关了".into())),
        }
    }

    /// 这一轮结束了（丢掉 [`Turn`]，或者轮到时调用方不等了）：照 `how` 记下怎么结束的，让出来，下一句开口。
    fn release(&self, ticket: Ticket, how: Finish) {
        let mut inner = self.inner.lock().unwrap();
        if inner.current.as_ref().is_some_and(|c| c.ticket == ticket) {
            inner.current = None;
        }
        if inner.cutting == Some(ticket) {
            // 被掐掉的：停好语音以后由 cut_done 让出来
            return;
        }
        inner.queue.finished(ticket, Instant::now(), how);
        self.pump_locked(&mut inner);
    }

    /// 边生成边念的那一路真念出来的字（[`Turn::set_spoken_text`]）。
    fn set_spoken_text(&self, ticket: Ticket, text: &str) {
        self.inner
            .lock()
            .unwrap()
            .queue
            .set_spoken_text(ticket, text);
    }

    /// 排着的不等了：拿掉。
    fn withdraw(&self, ticket: Ticket) {
        let mut inner = self.inner.lock().unwrap();
        inner.waiters.remove(&ticket);
        inner.queue.withdraw(ticket);
        self.pump_locked(&mut inner);
    }
}

/// “停下”期间关着说话队列的门（[`SpeechRuntime::close`]）：丢掉就开门。
pub struct Closed(Arc<SpeechRuntime>);

impl Drop for Closed {
    fn drop(&mut self) {
        let _inner = self.0.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.0.closed.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 还在排着的那条：调用方不等了（future 被丢掉）就从队里拿掉；刚好已经轮到了就让出来。
struct Waiting {
    runtime: Arc<SpeechRuntime>,
    ticket: Ticket,
    rx: Option<oneshot::Receiver<Grant>>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let Some(mut rx) = self.rx.take() else {
            return;
        };
        rx.close();
        match rx.try_recv() {
            Ok(Grant::Go { outcome, .. }) => {
                outcome.send_replace(Some(Err(Unspoken::Failed("调用方不等了".into()))));
                self.runtime.release(self.ticket, Finish::Unspoken);
            }
            _ => self.runtime.withdraw(self.ticket),
        }
    }
}

/// [`SpeechRuntime::say`] 的结果。
#[derive(Debug)]
pub struct Said {
    pub result: Result<(), Unspoken>,
    /// 念的（或者要改弹幕的）那句：自己领头念的是合并后的那句。
    pub text: String,
    /// 自己领头（或者自己一条）：念不出来时由它改弹幕；合并在别的一句里的不改。
    pub led: bool,
}

impl std::fmt::Debug for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Turn")
            .field("ticket", &self.ticket)
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

/// 拿到的这一轮：念完丢掉就让出来。
pub struct Turn {
    runtime: Arc<SpeechRuntime>,
    ticket: Ticket,
    text: String,
    /// 这一句里有谁、各说了哪句（领头的在前；合并念的几条各一项）。
    by: Vec<(Caller, String)>,
    stop: CancellationToken,
    cut: Arc<AtomicBool>,
    /// 开口用的扬声器：被掐掉时队列只停它。
    speaker: SpeakerSlot,
    outcome: watch::Sender<Outcome>,
}

impl Turn {
    /// 要念的那句（合并了几条的是合并后的那句；边生成边念的那一路是空的）。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 玩家让她停下时取消。
    pub fn stop_token(&self) -> &CancellationToken {
        &self.stop
    }

    /// 被掐掉了（更紧急的话、她的应答）：语音已经由队列停了。
    pub fn was_cut(&self) -> bool {
        self.cut.load(Ordering::SeqCst)
    }

    /// 边生成边念的那一路（[`Turn::text`] 是空的）：把真念出来的字记下，这一轮结束时最近的输出里记的是它（ADR 073 第 2 期：
    /// `output.recent` 看得到她刚才说了什么）。
    pub fn set_spoken_text(&self, text: &str) {
        self.runtime.set_spoken_text(self.ticket, text);
    }

    /// 结果告诉合并在这一句里的几条（不说就按“没放完”）。
    pub fn finish(self, result: &Result<(), Unspoken>) {
        self.outcome.send_replace(Some(result.clone()));
    }

    /// 这一句里有谁、各说了哪句（测试看）。
    #[cfg(test)]
    pub(crate) fn by(&self) -> &[(Caller, String)] {
        &self.by
    }

    /// 在这一轮里念一句（`request.text` 由调用方定；合并了的用 [`Turn::text`]）：放完才返回。玩家让她停下、被掐掉、
    /// 调用方不等了（future 被丢掉）时这句也停。合成之前按说话的那一方认领合成费用（ADR 067，[`claim_turn_speech`]）。
    pub async fn speak(
        &self,
        speaker: Arc<dyn SpeechOutput>,
        request: SpeechRequest,
    ) -> Result<(), Unspoken> {
        claim_turn_speech(&self.by, &request.text);
        // 记下这一轮用哪个扬声器（先记再领票据：被掐掉时队列停的就是它，领过的票据一起作废）
        *self.speaker.lock().unwrap() = Some(speaker.clone());
        let result = until_output_stopped(&self.stop, async {
            let mut playing = StopOnDrop {
                speaker: Some(speaker.clone()),
                cut: self.cut.clone(),
            };
            let task = queue_speech(
                speaker,
                request,
                &self.runtime.captures,
                &self.stop,
                &self.cut,
            )?;
            match tokio::time::timeout(SPEAK_LIMIT, task).await {
                Ok(Ok(result)) => {
                    playing.speaker = None;
                    result
                }
                Ok(Err(_)) => Err("语音工作线程异常".into()),
                Err(_) => Err("语音播报超时".into()),
            }
        })
        .await;
        match result {
            Ok(()) => Ok(()),
            Err(_) if self.stop.is_cancelled() => Err(Unspoken::Stopped),
            Err(_) if self.was_cut() => Err(Unspoken::Cut),
            Err(error) => Err(Unspoken::Failed(error)),
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.outcome.send_if_modified(|o| {
            if o.is_some() {
                return false;
            }
            *o = Some(Err(Unspoken::Failed("这一句没有放完".into())));
            true
        });
        let how = self.how_it_ended();
        self.runtime.release(self.ticket, how);
    }
}

impl Turn {
    /// 这一轮怎么结束的（记进最近的输出）：念完了；玩家让她停下（念到一半、或者开口前）；别的（调用方不等了、合成或播放
    /// 出错、轮到时不说了）都是没念出来。被掐掉的队列自己记“打断”。
    fn how_it_ended(&self) -> Finish {
        match &*self.outcome.borrow() {
            Some(Ok(())) => Finish::Spoke,
            Some(Err(Unspoken::Stopped)) => Finish::Stopped,
            _ if self.stop.is_cancelled() => Finish::Stopped,
            _ => Finish::Unspoken,
        }
    }
}

/// 念这一轮之前认领合成费用（ADR 067“语音合成也按说话的那一方记”）：一条的按要念的字记给它；几条合并成一句的各句记给
/// 各自的一方（`kotone_core::usage` 按各句的字数分开记）。
pub fn claim_turn_speech(by: &[(Caller, String)], text: &str) {
    match by {
        [] => kotone_core::usage::claim_speech_by(text, Caller::Kotone),
        [(caller, _)] => kotone_core::usage::claim_speech_by(text, caller.clone()),
        members => {
            for (caller, said) in members {
                kotone_core::usage::claim_speech_by(said, caller.clone());
            }
        }
    }
}

/// 这句还没放完就被丢下（停下、超时、调用方不等了）：语音也停。被掐掉的不停（队列已经停了，再停会把下一句也停掉）。
struct StopOnDrop {
    speaker: Option<Arc<dyn SpeechOutput>>,
    cut: Arc<AtomicBool>,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(speaker) = self.speaker.take() {
            if !self.cut.load(Ordering::SeqCst) {
                let _ = speaker.cancel();
            }
        }
    }
}

/// 停下就马上结束（`output` 跟着被丢掉、收尾）。
pub async fn until_output_stopped<T>(
    cancel: &CancellationToken,
    output: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("提醒输出已停止".into()),
        result = output => result,
    }
}

/// 交给语音引擎念：先领票据，再看最后一眼玩家开没开麦、这一轮有没有被掐掉（顺序不能反：停语音会让领过的票据失效）。
/// 本地语音的工作线程队列满了稍等再试。
pub fn queue_speech(
    speaker: Arc<dyn SpeechOutput>,
    request: SpeechRequest,
    captures: &AtomicUsize,
    cancel: &CancellationToken,
    cut: &AtomicBool,
) -> Result<tokio::task::JoinHandle<Result<(), String>>, String> {
    cancel
        .run_if_active(|| {
            // Admit the ticket before Stop purges the engine. A worker starting
            // late must retain that older ticket, never fetch a post-Stop one.
            let generation = speaker.generation();
            if captures.load(Ordering::SeqCst) != 0 {
                return Err("录音已开始，已停止语音提醒".into());
            }
            if cut.load(Ordering::SeqCst) {
                return Err("被更要紧的话打断了".into());
            }
            Ok(tokio::task::spawn_blocking(move || {
                // 本地语音的工作线程队列只有 2 格（预取、合成填充话、边生成边念的合成也往里放）：
                // 满了稍等再试，不丢这句（同 `kotone_tts` 合成时的重试）。被停下时票据失效，马上返回。
                let deadline = Instant::now() + QUEUE_FULL_WAIT;
                loop {
                    match speaker.speak_if_current(request.clone(), generation) {
                        Err(error) if error.contains("队列已满") && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        other => return other,
                    }
                }
            }))
        })
        .ok_or_else(|| "提醒输出已停止".to_string())?
}

#[cfg(test)]
pub(crate) mod fakes;
#[cfg(test)]
mod tests;
