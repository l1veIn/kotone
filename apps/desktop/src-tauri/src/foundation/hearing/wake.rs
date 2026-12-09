//! 语音唤醒（ADR 017）：常开一路麦克风，在本机检测唤醒词；命中后接一声，再用与呼叫键
//! 相同的助手会话收指令（识别、气泡、交给琴音都不变），只是由唤醒开始、说完即提交。
//!
//! - **一路麦克风**：唤醒线程用现有的 `CpalBackend` 开流并持续消费。唤醒后的那次会话
//!   不再另开一路，而是经 [`WakeAudioBackend`] 从这里转发（先补上唤醒词之后已经说的话），
//!   所以“琴音琴音帮我看看……”连着说也不丢开头。热键会话照旧自己开流（WASAPI 共享模式）。
//! - **互斥**：任何会话进行中（游戏语音输入、呼叫键、预览、发送）都不判唤醒。
//! - **应答**：命中后看 300 ms，还在说话就不应答、直接收音；否则说一声“嗯？/我在”，
//!   说完再收音（不把应答录进去）。
//! - 只在本机处理；音频不落盘。设置 `assistant.wake.enabled` 与语音运行时同时开着才监听。

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::assistant::{
    ChannelSharePermissionMode, ChannelShareWakeConfig, WakeAck, WakeConfig,
};
use kotone_core::log;
use kotone_stt::hearing::audio::{AudioBackend, AudioHandle};
use kotone_stt::hearing::orchestrator::OrchestratorState;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use crate::SharedState;

/// 唤醒后看多久来判断“是不是连着在说”。
const CONTINUE_PROBE: Duration = Duration::from_millis(300);
/// 一次唤醒会话结束后，多久内不再判唤醒（避免会话尾音再次触发）。
const COOLDOWN: Duration = Duration::from_millis(1_200);
/// 转发给会话的队列上限（50 ms 一块 → 约 6 秒）。
const HANDOFF_CAPACITY: usize = 120;
/// 估计环境底噪用最近多少块（50 ms 一块）。
const NOISE_WINDOW: usize = 40;
/// 唤醒应答（也在 [`crate::companion::fillers`] 里预先合成）。
pub(crate) const ACKS: &[&str] = &["嗯？", "我在"];
/// 频道共享监听多久重新扫一次目标语音进程（方便先开软件后开语音软件时自动挂上）。
const CHANNEL_SCAN_INTERVAL: Duration = Duration::from_secs(3);

const CHANNEL_PRESET_APPS: &[(&str, &str)] = &[
    ("KOOK.exe", "KOOK"),
    ("Discord.exe", "Discord"),
    ("YY.exe", "YY"),
    ("ts3client_win64.exe", "TeamSpeak 3"),
    ("TeamSpeak.exe", "TeamSpeak 5"),
    ("OOPZ.exe", "OOPZ"),
    ("KaiHeiLa.exe", "开黑啦"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeOrigin {
    PlayerMic,
    ChannelShare {
        processes: Vec<String>,
        permission_mode: ChannelSharePermissionMode,
        mirror_device: Option<String>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelShareStatus {
    pub enabled: bool,
    pub active: bool,
    pub listening_processes: Vec<String>,
    pub mirror_device: Option<String>,
    pub mirror_ready: bool,
    pub permission_mode: ChannelSharePermissionMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelShareOutputOption {
    pub name: String,
    pub is_default: bool,
    pub is_virtual_cable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelSharePresetApp {
    pub process: String,
    pub label: String,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelShareOptions {
    pub outputs: Vec<ChannelShareOutputOption>,
    pub preset_apps: Vec<ChannelSharePresetApp>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum WakeState {
    /// 设置里没开。
    Off,
    /// 开了，但语音识别没在运行（唤醒依赖语音识别）。
    WaitingRuntime,
    /// 开了，但唤醒模型还没下载。
    ModelMissing,
    Listening,
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeStatus {
    #[serde(flatten)]
    pub state: WakeState,
    pub model_ready: bool,
    pub downloading: bool,
    /// 本次启动以来唤醒了几次（诊断误唤醒用）。
    pub detections: u64,
    pub channel_share: ChannelShareStatus,
}

struct Worker {
    stop: Arc<AtomicBool>,
    config: WakeConfig,
    device: String,
    /// 正在用的关键词行（当前角色的唤醒词）。
    keywords: String,
    /// 判唤醒词（开了唤醒、模型在）；false = 只为通话开着。
    kws: bool,
    /// 这一路麦克风做回声消除（ADR 033 第三节）。
    echo: bool,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct ChannelWorker {
    stop: Arc<AtomicBool>,
    config: ChannelShareWakeConfig,
    wake_config: WakeConfig,
    keywords: String,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ChannelWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ChannelRuntimeState {
    active: bool,
    listening_processes: Vec<String>,
    error: Option<String>,
}

/// 这一路麦克风怎么开、听什么。
struct Ears<'a> {
    kws: bool,
    echo: bool,
    keywords: &'a str,
    phrase: &'a str,
    device: &'a str,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Default)]
pub struct WakeRuntime {
    worker: Mutex<Option<Worker>>,
    channel_worker: Mutex<Option<ChannelWorker>>,
    state: Mutex<Option<WakeState>>,
    channel_state: Mutex<ChannelRuntimeState>,
    downloading: AtomicBool,
    detections: std::sync::atomic::AtomicU64,
    /// 唤醒线程交给下一次会话的音频（由 [`WakeAudioBackend::start`] 取走）。
    handoff: Arc<Mutex<Option<Receiver<Vec<f32>>>>>,
    /// 随 `handoff` 一起交接的唤醒来源（由 [`WakeAudioBackend::start`] 原子转入 `active_origin`）。
    pending_origin: Arc<Mutex<Option<WakeOrigin>>>,
    /// 已经由会话取走音频但还没进入主对话的那一次唤醒来源。
    active_origin: Arc<Mutex<Option<WakeOrigin>>>,
    /// 玩家麦克风唤醒或通话是否正在占着交接状态机。
    mic_busy: Arc<AtomicBool>,
    /// 互斥锁：确保玩家麦唤醒和频道共享唤醒不会同时往 `handoff` 写入。
    wake_claim: Arc<AtomicBool>,
}

impl WakeRuntime {
    pub fn handoff(&self) -> Arc<Mutex<Option<Receiver<Vec<f32>>>>> {
        self.handoff.clone()
    }

    pub fn pending_origin(&self) -> Arc<Mutex<Option<WakeOrigin>>> {
        self.pending_origin.clone()
    }

    pub fn active_origin(&self) -> Arc<Mutex<Option<WakeOrigin>>> {
        self.active_origin.clone()
    }
}

/// 取出这一次唤醒会话的来源（`RoutingHandler` 收到 `"assistant-wake-*"` 时调用）。
pub fn take_active_origin(app: &AppHandle) -> WakeOrigin {
    runtime(app)
        .and_then(|rt| rt.active_origin.lock().unwrap().take())
        .unwrap_or(WakeOrigin::PlayerMic)
}

/// 录音会话用的音频后端：有唤醒交接时用唤醒线程转来的音频，否则照常开麦克风。
pub struct WakeAudioBackend {
    pub inner: Arc<dyn AudioBackend>,
    pub handoff: Arc<Mutex<Option<Receiver<Vec<f32>>>>>,
    pub pending_origin: Arc<Mutex<Option<WakeOrigin>>>,
    pub active_origin: Arc<Mutex<Option<WakeOrigin>>>,
}

impl AudioBackend for WakeAudioBackend {
    fn start(&self, device_id: &str) -> Result<AudioHandle, String> {
        let Some(rx) = self.handoff.lock().unwrap().take() else {
            return self.inner.start(device_id);
        };
        let origin = self
            .pending_origin
            .lock()
            .unwrap()
            .take()
            .unwrap_or(WakeOrigin::PlayerMic);
        *self.active_origin.lock().unwrap() = Some(origin);
        let (pcm_tx, pcm_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<f32>>();
        let (level_tx, level_rx) = tokio::sync::mpsc::unbounded_channel::<f32>();
        let (err_tx, err_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("kotone-wake-handoff".into())
            .spawn(move || {
                let mut forwarded = 0usize;
                loop {
                    if stop_rx.try_recv().is_ok() {
                        break;
                    }
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(chunk) => {
                            forwarded += 1;
                            let _ = level_tx.send(rms(&chunk));
                            if pcm_tx.send(chunk).is_err() {
                                break;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            // 先让会话收到故障，再随采集句柄一同关闭 PCM 通道。
                            if err_tx.send("唤醒后的麦克风采集已中断".into()).is_ok() {
                                let _ = stop_rx.recv();
                            }
                            break;
                        }
                    }
                }
                log::log(&format!("wake: session audio forwarded {forwarded} chunks"));
            })
            .map_err(|e| format!("无法启动唤醒音频转发线程：{e}"))?;
        Ok(AudioHandle::with_thread(
            pcm_rx, level_rx, err_rx, stop_tx, thread,
        ))
    }
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// 交给识别前垫多少块静音。
const LEAD_SILENCE_CHUNKS: usize = 6;
/// 开始唤醒会话最多等多久。
const SESSION_START_LIMIT: Duration = Duration::from_secs(10);

/// 应答期间连续多少块（50 ms 一块）明显有声算玩家开口。
const BARGE_IN_CHUNKS: usize = 3;
/// 应答期间最多缓存多久的音频（块数）。
const ACK_BUFFER: usize = 60;
/// 找到话头后再往前留多少块（轻声开头的字不被截掉）。
const PRE_ROLL_CHUNKS: usize = 6;
/// 连续多少块安静算“话还没开始”。
const QUIET_GAP_CHUNKS: usize = 4;

/// 确认玩家开口后，在缓冲里往回找这段话的开头：最后一段连续安静之后，再往前留一点
/// （纯函数）。找不到安静段就从缓冲开头算。
fn speech_start(levels: &[f32], noise_floor: f32) -> usize {
    // 话头的声音常常比话中间轻：用一半的阈值判断“安静”
    let quiet = speech_threshold(noise_floor) * 0.5;
    let mut run = 0usize;
    for i in (0..levels.len()).rev() {
        if levels[i] <= quiet {
            run += 1;
            if run >= QUIET_GAP_CHUNKS {
                let first_sound = i + run;
                return first_sound.saturating_sub(PRE_ROLL_CHUNKS);
            }
        } else {
            run = 0;
        }
    }
    0
}

fn speech_threshold(noise_floor: f32) -> f32 {
    (noise_floor * 2.5).max(0.012)
}

/// 底噪之上多少算“还在说话”（纯函数，便于测试）。
fn still_speaking(probe: &[f32], noise_floor: f32) -> bool {
    let threshold = speech_threshold(noise_floor);
    let loud = probe.iter().filter(|&&r| r > threshold).count();
    // 300 ms 里至少一半的块明显高于底噪
    !probe.is_empty() && loud * 2 >= probe.len()
}

fn median(values: &VecDeque<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v: Vec<f32> = values.iter().copied().collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

fn runtime(app: &AppHandle) -> Option<tauri::State<'_, WakeRuntime>> {
    app.try_state::<WakeRuntime>()
}

fn set_state(app: &AppHandle, state: WakeState) {
    if let Some(rt) = runtime(app) {
        let changed = rt.state.lock().unwrap().replace(state.clone()) != Some(state);
        if changed {
            let _ = app.emit("kotone://wake-status", status(app));
            // 唤醒词在不在听：写进状态表的 kotone 命名空间（ADR 075 第 3 期）
            crate::foundation::catalog::live_changed();
        }
    }
}

fn set_channel_state(
    app: &AppHandle,
    active: bool,
    listening_processes: Vec<String>,
    error: Option<String>,
) {
    if let Some(rt) = runtime(app) {
        let next = ChannelRuntimeState {
            active,
            listening_processes,
            error,
        };
        let mut guard = rt.channel_state.lock().unwrap();
        if *guard != next {
            *guard = next;
            drop(guard);
            let _ = app.emit("kotone://wake-status", status(app));
            crate::foundation::catalog::live_changed();
        }
    }
}

pub(crate) fn resolve_configured_mirror_device(config: &ChannelShareWakeConfig) -> Option<String> {
    let available = kotone_tts::list_output_device_names();
    kotone_tts::resolve_mirror_device(&config.mirror_output_device, &available)
}

pub(crate) fn channel_wake_suppressed(
    she_audible: bool,
    last_audible: Option<Instant>,
    now: Instant,
    orchestrator_busy: bool,
    mic_wake_busy: bool,
) -> bool {
    she_audible
        || orchestrator_busy
        || mic_wake_busy
        || last_audible.is_some_and(|at| now.saturating_duration_since(at) < COOLDOWN)
}

pub fn status(app: &AppHandle) -> WakeStatus {
    let rt = runtime(app);
    let wake_cfg = app
        .state::<SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .wake
        .clone();
    let enabled = wake_cfg.enabled;
    let state = rt
        .as_ref()
        .and_then(|rt| rt.state.lock().unwrap().clone())
        .unwrap_or(if enabled {
            WakeState::WaitingRuntime
        } else {
            WakeState::Off
        });
    let ch = rt
        .as_ref()
        .map(|rt| rt.channel_state.lock().unwrap().clone())
        .unwrap_or_default();
    let mirror_device = resolve_configured_mirror_device(&wake_cfg.channel_share);
    let mirror_ready = mirror_device.is_some();
    WakeStatus {
        state,
        model_ready: kotone_stt::wake::kws_model_ready(),
        downloading: rt
            .as_ref()
            .is_some_and(|rt| rt.downloading.load(Ordering::SeqCst)),
        detections: rt
            .as_ref()
            .map(|rt| rt.detections.load(Ordering::SeqCst))
            .unwrap_or(0),
        channel_share: ChannelShareStatus {
            enabled: wake_cfg.channel_share.enabled,
            active: ch.active,
            listening_processes: ch.listening_processes,
            mirror_device,
            mirror_ready,
            permission_mode: wake_cfg.channel_share.permission_mode,
            error: ch.error,
        },
    }
}

/// “听”就绪没有（ADR 056：唤醒、通话只问它；以前是“运行时 Running”）。
fn voice_running(app: &AppHandle) -> bool {
    super::ready(app)
}

/// 按设置与“听”的就绪启停唤醒监听。设置保存、“听”的状态推送后调用；幂等。
pub fn sync(app: &AppHandle) {
    // 通话中“听”不就绪了（本地识别被卸下）：听不了，挂断（挂断时会再进来一次）
    if crate::companion::call::active() && !voice_running(app) {
        crate::companion::call::end(app, "语音识别停了");
        return;
    }
    let Some(rt) = runtime(app) else { return };
    let settings = app.state::<SharedState>().settings.read().unwrap().clone();
    let config = settings.assistant.wake.clone();
    let device = settings.audio_device_id.clone();
    let echo = settings.assistant.echo_cancellation;
    let mut worker = rt.worker.lock().unwrap();
    // 唤醒词要模型；通话（ADR 033）不要，只要语音识别在运行。
    let kws_ready = kotone_stt::wake::kws_model_ready();
    let kws = config.enabled && kws_ready;
    let channel_kws =
        config.channel_share.enabled && kws_ready && !config.channel_share.processes.is_empty();
    let call = crate::companion::call::active();
    let wanted = voice_running(app) && (kws || call);
    let channel_wanted = voice_running(app) && channel_kws;
    // 没启用唤醒的旧用户不会在启动时建立角色工作区。
    let (keywords, keyword_label, keyword_warning) = if kws || channel_kws {
        crate::companion::roles::wake_keywords(app)
    } else {
        (String::new(), String::new(), None)
    };
    let mic_unchanged = worker.as_ref().is_some_and(|w| {
        wanted
            && w.kws == kws
            && w.echo == echo
            && w.config == config
            && w.device == device
            && w.keywords == keywords
    });
    if !mic_unchanged {
        if let Some(warning) = &keyword_warning {
            log::log(&format!("wake: {warning}"));
        }
        // 先停旧的，再按需开新的。旧线程在后台退出（它可能正等着开始一次会话），
        // 调用方不必等它；两路共享模式的采集短暂重叠没有问题。
        if let Some(old) = worker.take() {
            old.stop.store(true, Ordering::SeqCst);
            std::thread::spawn(move || drop(old));
        }
        if !wanted {
            rt.mic_busy.store(false, Ordering::SeqCst);
        }
        // 唤醒的状态只说唤醒词这件事；只为通话开着时唤醒仍显示“关”。
        let wake_state = if !config.enabled {
            Some(WakeState::Off)
        } else if !kws_ready {
            Some(WakeState::ModelMissing)
        } else if !voice_running(app) {
            Some(WakeState::WaitingRuntime)
        } else {
            None
        };
        if !wanted {
            drop(worker);
            set_state(app, wake_state.unwrap_or(WakeState::Off));
        } else {
            if let Some(state) = wake_state {
                set_state(app, state);
            }
            let stop = Arc::new(AtomicBool::new(false));
            let thread = {
                let app = app.clone();
                let stop = stop.clone();
                let config = config.clone();
                let device = device.clone();
                let keywords = keywords.clone();
                let keyword_label = keyword_label.clone();
                std::thread::Builder::new()
                    .name("kotone-wake".into())
                    .spawn(move || {
                        let ears = Ears {
                            kws,
                            echo,
                            keywords: &keywords,
                            phrase: &keyword_label,
                            device: &device,
                        };
                        if let Err(error) = listen(&app, &config, &ears, &stop) {
                            log::log(&format!("wake: stopped with error: {error}"));
                            if kws {
                                set_state(&app, WakeState::Error { message: error });
                            }
                            // 通话的耳朵坏了：挂断，免得玩家以为她还在听
                            crate::companion::call::end(&app, "麦克风出错");
                        }
                    })
            };
            match thread {
                Ok(thread) => {
                    *worker = Some(Worker {
                        stop,
                        config: config.clone(),
                        device,
                        keywords: keywords.clone(),
                        kws,
                        echo,
                        thread: Some(thread),
                    });
                    drop(worker);
                }
                Err(e) => {
                    drop(worker);
                    set_state(
                        app,
                        WakeState::Error {
                            message: format!("无法启动唤醒线程：{e}"),
                        },
                    );
                }
            }
        }
    } else {
        drop(worker);
    }

    sync_channel_worker(app, &rt, channel_wanted, &config, &keywords);
}

fn sync_channel_worker(
    app: &AppHandle,
    rt: &WakeRuntime,
    wanted: bool,
    wake_config: &WakeConfig,
    keywords: &str,
) {
    let mut cworker = rt.channel_worker.lock().unwrap();
    let unchanged = cworker.as_ref().is_some_and(|w| {
        wanted
            && w.config == wake_config.channel_share
            && w.wake_config.sensitivity == wake_config.sensitivity
            && w.wake_config.ack == wake_config.ack
            && w.wake_config.no_speech_timeout_ms == wake_config.no_speech_timeout_ms
            && w.keywords == keywords
    });
    if unchanged {
        return;
    }
    if let Some(old) = cworker.take() {
        old.stop.store(true, Ordering::SeqCst);
        std::thread::spawn(move || drop(old));
    }
    if !wanted {
        drop(cworker);
        set_channel_state(app, false, Vec::new(), None);
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let app = app.clone();
        let stop = stop.clone();
        let wake_config = wake_config.clone();
        let keywords = keywords.to_string();
        std::thread::Builder::new()
            .name("kotone-wake-channel".into())
            .spawn(move || {
                if let Err(error) = channel_listen(&app, &wake_config, &keywords, &stop) {
                    log::log(&format!("wake(channel-share): stopped with error: {error}"));
                    set_channel_state(&app, false, Vec::new(), Some(error));
                }
            })
    };
    match thread {
        Ok(thread) => {
            *cworker = Some(ChannelWorker {
                stop,
                config: wake_config.channel_share.clone(),
                wake_config: wake_config.clone(),
                keywords: keywords.to_string(),
                thread: Some(thread),
            });
        }
        Err(e) => {
            drop(cworker);
            set_channel_state(
                app,
                false,
                Vec::new(),
                Some(format!("无法启动频道共享唤醒线程：{e}")),
            );
        }
    }
}

/// 停止监听（应用退出）。
pub fn shutdown(app: &AppHandle) {
    if let Some(rt) = runtime(app) {
        drop(rt.worker.lock().unwrap().take());
        drop(rt.channel_worker.lock().unwrap().take());
        rt.handoff.lock().unwrap().take();
        rt.pending_origin.lock().unwrap().take();
        rt.active_origin.lock().unwrap().take();
        rt.mic_busy.store(false, Ordering::SeqCst);
        rt.wake_claim.store(false, Ordering::SeqCst);
    }
}

enum Phase {
    Listening,
    /// 命中后观察 300 ms：收集这段音频，判断是否连着在说。
    Probing {
        until: Instant,
        chunks: Vec<Vec<f32>>,
    },
    /// 正在说应答；说完开始收音。期间也在听：玩家开口就停掉应答，从开口处开始收音。
    Acking {
        done: Receiver<()>,
        buffer: VecDeque<Vec<f32>>,
        loud: usize,
        floor: f32,
    },
    /// 正在开始唤醒会话（在后台进行）：这期间照常读麦克风，音频继续交给即将开始的会话。
    /// 不在这个线程上等：采集端只能缓存约 2 秒，等久了会报“处理不过来”并让唤醒停掉。
    Starting {
        tx: SyncSender<Vec<f32>>,
        done: Receiver<Result<(), String>>,
        started: Instant,
        prefilled: usize,
    },
    /// 音频转给唤醒会话；会话结束（接收端关闭）后回到监听。
    Handoff {
        tx: SyncSender<Vec<f32>>,
    },
    Cooldown {
        until: Instant,
    },
}

#[cfg(feature = "engine-sherpa")]
fn listen(
    app: &AppHandle,
    config: &WakeConfig,
    ears: &Ears<'_>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let sensitivity = serde_json::to_value(config.sensitivity)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let mut detector = if ears.kws {
        Some(kotone_stt::wake::WakeDetector::new(
            &kotone_stt::wake::kws_model_dir(),
            ears.keywords,
            &sensitivity,
        )?)
    } else {
        None
    };
    let (mut handle, echo) = open_microphone(ears)?;
    let mut pcm = handle.pcm_rx.take().ok_or("麦克风通道不可用")?;
    let mut errors = handle.error_rx.take();
    log::log(&format!(
        "wake: listening (wake={}, phrase={}, sensitivity={sensitivity}, device={}, echo-cancel={echo})",
        ears.kws, ears.phrase, ears.device
    ));
    if ears.kws {
        set_state(app, WakeState::Listening);
    }
    let mut call = CallEars::new(echo);
    if config.ack == WakeAck::Voice && ears.kws {
        // 应答先合成好：在线语音现场合成要一两秒，玩家会觉得她反应慢。
        let prefetch_app = app.clone();
        std::thread::spawn(move || crate::foundation::output::voice::prefetch(&prefetch_app, ACKS));
    }
    let orchestrator = app.state::<SharedState>().orchestrator.clone();
    let rt = runtime(app).ok_or("唤醒状态不可用")?;
    let handoff = rt.handoff();
    let pending_origin = rt.pending_origin();
    let wake_claim = rt.wake_claim.clone();
    let mic_busy = rt.mic_busy.clone();
    let mut mic_claim_held = false;
    let mut noise: VecDeque<f32> = VecDeque::with_capacity(NOISE_WINDOW);
    let mut phase = Phase::Listening;
    // 从命中唤醒词（或通话里开口）到会话开始，在编排器上占着“呼叫要开始”的位置：这期间自动化的“听一句”不开麦，不会拿走交接
    // 给会话的那段音频（ADR 056 第 4 期审查后）。“听一句”已经在听时会话开始会被拒（走出错那一路：收回交接、进冷却）。
    let mut reservation: Option<kotone_stt::hearing::orchestrator::CallReservation> = None;
    let mut beat = Instant::now();
    let mut chunks_seen = 0u64;
    let mut ack_index = 0usize;
    while !stop.load(Ordering::SeqCst) {
        if let Some(rx) = errors.as_mut() {
            if let Ok(message) = rx.try_recv() {
                if mic_claim_held {
                    wake_claim.store(false, Ordering::SeqCst);
                }
                mic_busy.store(false, Ordering::SeqCst);
                return Err(format!("麦克风出错：{message}"));
            }
        }
        // 50 ms 一块；没有数据时短暂等待再检查停止标记
        let chunk = match pcm.try_recv() {
            Ok(chunk) => chunk,
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                if mic_claim_held {
                    wake_claim.store(false, Ordering::SeqCst);
                }
                mic_busy.store(false, Ordering::SeqCst);
                return Err("麦克风已关闭".into());
            }
        };
        let level = rms(&chunk);
        chunks_seen += 1;
        if std::env::var_os("KOTONE_WAKE_DEBUG").is_some()
            && beat.elapsed() >= Duration::from_secs(5)
        {
            beat = Instant::now();
            let name = match &phase {
                Phase::Listening => "listening",
                Phase::Probing { .. } => "probing",
                Phase::Acking { .. } => "acking",
                Phase::Starting { .. } => "starting",
                Phase::Handoff { .. } => "handoff",
                Phase::Cooldown { .. } => "cooldown",
            };
            log::log(&format!(
                "wake debug: phase={name} orchestrator={:?} chunks={chunks_seen} level={level:.4}",
                orchestrator.state()
            ));
        }
        phase = match phase {
            Phase::Listening => {
                if noise.len() == NOISE_WINDOW {
                    noise.pop_front();
                }
                noise.push_back(level);
                if !matches!(
                    orchestrator.state(),
                    OrchestratorState::Idle | OrchestratorState::Success | OrchestratorState::Error
                ) {
                    // 有会话在进行：不判唤醒，也不让会话里的话残留在检测器里
                    if let Some(detector) = detector.as_mut() {
                        detector.reset();
                    }
                    call.reset();
                    Phase::Listening
                } else if crate::companion::call::active() {
                    // 通话（ADR 033）：开口就把这句交给收音会话，不判唤醒词
                    if let Some(detector) = detector.as_mut() {
                        detector.reset();
                    }
                    match call.accept(app, chunk) {
                        Some(prefill)
                            if wake_claim
                                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                                .is_ok() =>
                        {
                            mic_claim_held = true;
                            mic_busy.store(true, Ordering::SeqCst);
                            crate::companion::call::touch();
                            reservation.get_or_insert_with(|| orchestrator.reserve_call());
                            begin_session_with_origin(
                                app,
                                &handoff,
                                &pending_origin,
                                WakeOrigin::PlayerMic,
                                prefill,
                                config,
                            )
                        }
                        _ => Phase::Listening,
                    }
                } else if let Some(keyword) = detector.as_mut().and_then(|d| d.accept(&chunk)) {
                    if wake_claim
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        if let Some(detector) = detector.as_mut() {
                            detector.reset();
                        }
                        Phase::Listening
                    } else {
                        mic_claim_held = true;
                        mic_busy.store(true, Ordering::SeqCst);
                        let n = rt.detections.fetch_add(1, Ordering::SeqCst) + 1;
                        log::log(&format!("wake: detected {keyword} (#{n})"));
                        crate::foundation::catalog::companion_record_user_message(
                            kotone_core::clock::now_ms(),
                        );
                        reservation.get_or_insert_with(|| orchestrator.reserve_call());
                        crate::bubble::woke(app);
                        // 喊唤醒词：选了通话就接通（ADR 033）；说一句就走、录音笔照说一句就走听这一句
                        crate::companion::call::start(app);
                        Phase::Probing {
                            until: Instant::now() + CONTINUE_PROBE,
                            chunks: Vec::new(),
                        }
                    }
                } else {
                    Phase::Listening
                }
            }
            Phase::Probing { until, mut chunks } => {
                chunks.push(chunk);
                if Instant::now() < until {
                    Phase::Probing { until, chunks }
                } else {
                    let levels: Vec<f32> = chunks.iter().map(|c| rms(c)).collect();
                    let continuing = still_speaking(&levels, median(&noise));
                    if continuing || config.ack != WakeAck::Voice {
                        begin_session_with_origin(
                            app,
                            &handoff,
                            &pending_origin,
                            WakeOrigin::PlayerMic,
                            chunks,
                            config,
                        )
                    } else {
                        let text = ACKS[ack_index % ACKS.len()].to_string();
                        log::log(&format!("wake: answering {text}"));
                        ack_index += 1;
                        let (done_tx, done_rx) = mpsc::channel();
                        let ack_app = app.clone();
                        std::thread::spawn(move || {
                            match crate::foundation::output::deliver::cut_in(
                                &ack_app,
                                &text,
                                || crate::companion::assistant::before_cut_in(&ack_app),
                            ) {
                                Ok(()) => {}
                                Err(e) if e.contains("取消") => {
                                    log::log("wake: answer stopped because the player spoke")
                                }
                                Err(e) => log::log(&format!("wake: answer failed: {e}")),
                            }
                            let _ = done_tx.send(());
                        });
                        Phase::Acking {
                            done: done_rx,
                            // 判断窗口里的音频也留着：玩家停顿很短就接着说时，开头在这里
                            buffer: chunks.into_iter().collect(),
                            // 窗口末尾已经开口的块也算进去
                            loud: levels
                                .iter()
                                .rev()
                                .take_while(|&&r| r > speech_threshold(median(&noise)))
                                .count(),
                            floor: median(&noise),
                        }
                    }
                }
            }
            Phase::Acking {
                done,
                mut buffer,
                loud,
                floor,
            } => {
                let loud = if level > speech_threshold(floor) {
                    loud + 1
                } else {
                    0
                };
                if buffer.len() == ACK_BUFFER {
                    buffer.pop_front();
                }
                buffer.push_back(chunk);
                if loud >= BARGE_IN_CHUNKS {
                    // 玩家没等应答说完就开口了：停掉应答，从开口前一点开始收音
                    log::log("wake: player spoke during the answer, listening now");
                    // 停播可能要等语音服务最多 2 秒：不在这个线程上等，免得漏收音频
                    let silence_app = app.clone();
                    std::thread::spawn(move || {
                        crate::foundation::output::voice::silence(&silence_app)
                    });
                    let levels: Vec<f32> = buffer.iter().map(|c| rms(c)).collect();
                    let start = speech_start(&levels, floor);
                    let prefill: Vec<Vec<f32>> = buffer.drain(start..).collect();
                    begin_session_with_origin(
                        app,
                        &handoff,
                        &pending_origin,
                        WakeOrigin::PlayerMic,
                        prefill,
                        config,
                    )
                } else {
                    match done.try_recv() {
                        // 应答说完：从现在开始收音，应答本身不进会话
                        Ok(()) | Err(TryRecvError::Disconnected) => {
                            let last = buffer.pop_back().into_iter().collect();
                            begin_session_with_origin(
                                app,
                                &handoff,
                                &pending_origin,
                                WakeOrigin::PlayerMic,
                                last,
                                config,
                            )
                        }
                        Err(TryRecvError::Empty) => Phase::Acking {
                            done,
                            buffer,
                            loud,
                            floor,
                        },
                    }
                }
            }
            Phase::Starting {
                tx,
                done,
                started,
                prefilled,
            } => {
                // 会话还没开始也照收：它开始后会把这些一起读走
                let _ = tx.try_send(chunk);
                match done.try_recv() {
                    Ok(result) => session_started_with_origin(
                        &handoff,
                        &pending_origin,
                        result,
                        tx,
                        started,
                        prefilled,
                    ),
                    Err(TryRecvError::Disconnected) => session_started_with_origin(
                        &handoff,
                        &pending_origin,
                        Err("开始收音的任务意外结束".into()),
                        tx,
                        started,
                        prefilled,
                    ),
                    Err(TryRecvError::Empty) if started.elapsed() >= SESSION_START_LIMIT => {
                        session_started_with_origin(
                            &handoff,
                            &pending_origin,
                            Err(format!(
                                "开始收音超过 {} 秒没有完成",
                                SESSION_START_LIMIT.as_secs()
                            )),
                            tx,
                            started,
                            prefilled,
                        )
                    }
                    Err(TryRecvError::Empty) => Phase::Starting {
                        tx,
                        done,
                        started,
                        prefilled,
                    },
                }
            }
            Phase::Handoff { tx } => match tx.try_send(chunk) {
                Ok(()) | Err(TrySendError::Full(_)) => Phase::Handoff { tx },
                Err(TrySendError::Disconnected(_)) => {
                    if let Some(detector) = detector.as_mut() {
                        detector.reset();
                    }
                    call.reset();
                    if crate::companion::call::active() {
                        // 通话里这句收完马上接着听（玩家可能接着说第二句）
                        Phase::Listening
                    } else {
                        Phase::Cooldown {
                            until: Instant::now() + COOLDOWN,
                        }
                    }
                }
            },
            Phase::Cooldown { until } => {
                if Instant::now() >= until || crate::companion::call::active() {
                    if let Some(detector) = detector.as_mut() {
                        detector.reset();
                    }
                    Phase::Listening
                } else {
                    Phase::Cooldown { until }
                }
            }
        };
        // 会话开始了（交接中）、没开成（冷却）或回到监听：放开“呼叫要开始”的位置
        if !matches!(
            phase,
            Phase::Probing { .. } | Phase::Acking { .. } | Phase::Starting { .. }
        ) {
            reservation = None;
        }
        if matches!(phase, Phase::Listening | Phase::Cooldown { .. }) {
            if mic_claim_held {
                mic_claim_held = false;
                wake_claim.store(false, Ordering::SeqCst);
            }
            mic_busy.store(false, Ordering::SeqCst);
        }
    }
    if mic_claim_held {
        wake_claim.store(false, Ordering::SeqCst);
    }
    mic_busy.store(false, Ordering::SeqCst);
    drop(handle);
    Ok(())
}

#[cfg(not(feature = "engine-sherpa"))]
fn listen(
    _app: &AppHandle,
    _config: &WakeConfig,
    _ears: &Ears<'_>,
    _stop: &AtomicBool,
) -> Result<(), String> {
    Err("这个版本没有编译语音唤醒".into())
}

#[cfg(feature = "engine-sherpa")]
/// 打开这一路麦克风：要回声消除就用回声消除的那一路（ADR 033 第三节），打不开退回普通采集。
/// 返回采集句柄和是否真的在做回声消除。
fn open_microphone(ears: &Ears<'_>) -> Result<(AudioHandle, bool), String> {
    if ears.echo {
        match kotone_platform_windows::echo_cancel::EchoCancelledBackend.start(ears.device) {
            Ok(handle) => return Ok((handle, true)),
            Err(e) => log::log(&format!(
                "wake: echo cancellation unavailable, she won't hear you while she talks: {e}"
            )),
        }
    }
    Ok((
        kotone_platform_windows::audio::CpalBackend.start(ears.device)?,
        false,
    ))
}

#[cfg(feature = "engine-sherpa")]
/// 通话里开口前留多少块（50 ms 一块）：这句话的开头不被截掉（照 voice-call 的预录，取 0.6 秒）。
const CALL_PRE_ROLL_CHUNKS: usize = 12;
#[cfg(feature = "engine-sherpa")]
/// 连续多少毫秒是人声算玩家开口（照 voice-call `minSpeechMs` 200 ms）。
const CALL_ONSET_MS: u32 = 210;
#[cfg(feature = "engine-sherpa")]
/// 她不说话以后多久才开始听（没有回声消除时，房间里的尾音不当成玩家开口；照 orb 自己的声音后预录取 0）。
const CALL_AFTER_SPEECH: Duration = Duration::from_millis(300);

#[cfg(feature = "engine-sherpa")]
/// 通话里的“耳朵”：silero 判开口，留着开口前的一小段。
struct CallEars {
    vad: Option<Box<dyn kotone_stt::hearing::vad::Vad>>,
    vad_error: bool,
    splitter: kotone_stt::hearing::vad::FrameSplitter,
    ring: VecDeque<Vec<f32>>,
    voiced_ms: u32,
    echo: bool,
    /// 她最近一次在说话的时刻（没有回声消除时用）。
    her_voice_at: Option<Instant>,
}

#[cfg(feature = "engine-sherpa")]
impl CallEars {
    fn new(echo: bool) -> Self {
        Self {
            vad: None,
            vad_error: false,
            splitter: kotone_stt::hearing::vad::FrameSplitter::new(),
            ring: VecDeque::with_capacity(CALL_PRE_ROLL_CHUNKS + 1),
            voiced_ms: 0,
            echo,
            her_voice_at: None,
        }
    }

    fn reset(&mut self) {
        if let Some(vad) = self.vad.as_mut() {
            vad.reset();
        }
        self.splitter = kotone_stt::hearing::vad::FrameSplitter::new();
        self.ring.clear();
        self.voiced_ms = 0;
    }

    /// 喂一块；玩家开口了就返回要交给收音会话的音频（开口前的一小段 + 这一块）。
    fn accept(&mut self, app: &AppHandle, chunk: Vec<f32>) -> Option<Vec<Vec<f32>>> {
        // 她在出声（和音乐压低同一个判断，含插件用她的声音说的话）
        let speaking = crate::companion::assistant::she_is_audible(app);
        if speaking {
            self.her_voice_at = Some(Instant::now());
        }
        // 没有回声消除：她说话时（和刚说完那一下）麦克风里是她自己，不听（半双工）
        if !self.echo
            && (speaking
                || self
                    .her_voice_at
                    .is_some_and(|at| at.elapsed() < CALL_AFTER_SPEECH))
        {
            self.reset();
            return None;
        }
        if self.vad.is_none() && !self.vad_error {
            let state = app.state::<SharedState>();
            let factory = state.orchestrator.vad_factory.clone();
            let settings = state.settings.read().unwrap().vad;
            match factory.map(|f| f(&settings)) {
                Some(Ok(vad)) => self.vad = Some(vad),
                Some(Err(e)) => {
                    log::log(&format!("call: voice detection unavailable: {e}"));
                    self.vad_error = true;
                }
                None => {
                    log::log("call: voice detection not compiled in");
                    self.vad_error = true;
                }
            }
        }
        let vad = self.vad.as_mut()?;
        let mut voiced = false;
        for frame in self.splitter.push(&chunk) {
            match vad.push_frame(&frame) {
                Ok(true) => voiced = true,
                Ok(false) => {}
                Err(e) => {
                    log::log(&format!("call: voice detection failed: {e}"));
                    self.vad_error = true;
                    self.vad = None;
                    return None;
                }
            }
        }
        if self.ring.len() == CALL_PRE_ROLL_CHUNKS {
            self.ring.pop_front();
        }
        self.ring.push_back(chunk);
        self.voiced_ms = if voiced {
            self.voiced_ms + (kotone_stt::hearing::audio::CHUNK_SAMPLES as u32 * 1000 / 16_000)
        } else {
            0
        };
        if self.voiced_ms < CALL_ONSET_MS {
            return None;
        }
        log::log(&format!(
            "call: player started speaking{}",
            if speaking {
                " while she was talking"
            } else {
                ""
            }
        ));
        if speaking {
            // 开口打断（ADR 033 第三节）：先把她的声音压低，识别出来再决定停还是接着说
            crate::companion::voice_reply::duck();
        }
        let prefill: Vec<Vec<f32>> = self.ring.drain(..).collect();
        self.reset();
        Some(prefill)
    }
}

/// 把已收集的音频交给新的唤醒会话并开始它；失败就回到冷却。
#[cfg(feature = "engine-sherpa")]
fn begin_session_with_origin(
    app: &AppHandle,
    handoff: &Arc<Mutex<Option<Receiver<Vec<f32>>>>>,
    pending_origin: &Arc<Mutex<Option<WakeOrigin>>>,
    origin: WakeOrigin,
    prefill: Vec<Vec<f32>>,
    config: &WakeConfig,
) -> Phase {
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(HANDOFF_CAPACITY);
    let prefilled = prefill.len();
    // 先垫一小段静音：流式识别第一个字更稳（话头紧贴开头时会把“我”认成“或”）
    for _ in 0..LEAD_SILENCE_CHUNKS {
        let _ = tx.try_send(vec![0.0; kotone_stt::hearing::audio::CHUNK_SAMPLES]);
    }
    for chunk in prefill {
        let _ = tx.try_send(chunk);
    }
    log::log(&format!(
        "wake: starting a session (prefill {prefilled} chunks, origin={origin:?})"
    ));
    *pending_origin.lock().unwrap() = Some(origin);
    *handoff.lock().unwrap() = Some(rx);
    let orchestrator = app.state::<SharedState>().orchestrator.clone();
    let timeout = config.no_speech_timeout_ms;
    let (done_tx, done) = mpsc::channel();
    tauri::async_runtime::spawn(async move {
        let _ = done_tx.send(orchestrator.begin_assistant_wake(timeout).await);
    });
    Phase::Starting {
        tx,
        done,
        started: Instant::now(),
        prefilled,
    }
}

/// 开始会话的结果（或超时）出来以后转到哪个阶段。
#[cfg(feature = "engine-sherpa")]
fn session_started_with_origin(
    handoff: &Arc<Mutex<Option<Receiver<Vec<f32>>>>>,
    pending_origin: &Arc<Mutex<Option<WakeOrigin>>>,
    result: Result<(), String>,
    tx: SyncSender<Vec<f32>>,
    started: Instant,
    prefilled: usize,
) -> Phase {
    log::log(&format!(
        "wake: session start took {} ms (prefill {prefilled} chunks)",
        started.elapsed().as_millis()
    ));
    match result {
        Ok(()) if handoff.lock().unwrap().is_none() => Phase::Handoff { tx },
        Ok(()) => {
            // 会话没有用到唤醒音频（不应发生）：收回，正常监听
            handoff.lock().unwrap().take();
            pending_origin.lock().unwrap().take();
            Phase::Cooldown {
                until: Instant::now() + COOLDOWN,
            }
        }
        Err(error) => {
            handoff.lock().unwrap().take();
            pending_origin.lock().unwrap().take();
            log::log(&format!("wake: session did not start: {error}"));
            Phase::Cooldown {
                until: Instant::now() + COOLDOWN,
            }
        }
    }
}

#[cfg(feature = "engine-sherpa")]
type SharedChannelSink = Arc<
    Mutex<(
        kotone_platform_windows::app_audio::Follower,
        SyncSender<Vec<f32>>,
    )>,
>;

#[cfg(feature = "engine-sherpa")]
fn refresh_channel_captures(
    processes: &[String],
    captures: &mut HashMap<u32, (String, kotone_platform_windows::app_audio::AppCapture)>,
    sink: &SharedChannelSink,
    started: Instant,
) -> Vec<String> {
    captures.retain(|_, (_, cap)| cap.running() && cap.error().is_none());

    let mut desired: Vec<(u32, String)> = Vec::new();
    let mut seen_pids = BTreeSet::new();
    for proc_name in processes {
        for pid in kotone_platform_windows::app_audio::pids_by_name(proc_name) {
            if seen_pids.insert(pid) {
                desired.push((pid, proc_name.clone()));
            }
        }
    }
    captures.retain(|pid, _| seen_pids.contains(pid));

    for (pid, proc_name) in desired {
        if captures.contains_key(&pid) {
            continue;
        }
        let shared = sink.clone();
        match kotone_platform_windows::app_audio::AppCapture::start(
            pid,
            Box::new(move |chunk: &[f32]| {
                let now = started.elapsed().as_millis() as u64;
                let mut guard = shared.lock().unwrap();
                let (follower, tx) = &mut *guard;
                if follower.accept(pid, chunk, now) {
                    let _ = tx.try_send(chunk.to_vec());
                }
            }),
        ) {
            Ok(cap) => {
                captures.insert(pid, (proc_name, cap));
            }
            Err(e) => {
                log::log(&format!(
                    "wake(channel-share): skip {proc_name} pid={pid}: {e}"
                ));
            }
        }
    }

    let mut listening = Vec::new();
    for proc_name in processes {
        let active = captures
            .values()
            .any(|(name, _)| name.eq_ignore_ascii_case(proc_name));
        if active
            && !listening
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(proc_name))
        {
            listening.push(proc_name.clone());
        }
    }
    listening
}

#[cfg(feature = "engine-sherpa")]
fn channel_listen(
    app: &AppHandle,
    config: &WakeConfig,
    keywords: &str,
    stop: &AtomicBool,
) -> Result<(), String> {
    let sensitivity = serde_json::to_value(config.sensitivity)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let mut detector = kotone_stt::wake::WakeDetector::new(
        &kotone_stt::wake::kws_model_dir(),
        keywords,
        &sensitivity,
    )?;
    if config.ack == WakeAck::Voice {
        let prefetch_app = app.clone();
        std::thread::spawn(move || crate::foundation::output::voice::prefetch(&prefetch_app, ACKS));
    }

    let orchestrator = app.state::<SharedState>().orchestrator.clone();
    let rt = runtime(app).ok_or("唤醒状态不可用")?;
    let handoff = rt.handoff();
    let pending_origin = rt.pending_origin();
    let wake_claim = rt.wake_claim.clone();
    let mic_busy = rt.mic_busy.clone();
    let mut channel_claim_held = false;

    let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<f32>>(128);
    let sink: SharedChannelSink = Arc::new(Mutex::new((
        kotone_platform_windows::app_audio::Follower::default(),
        pcm_tx,
    )));
    let started = Instant::now();
    let mut captures: HashMap<u32, (String, kotone_platform_windows::app_audio::AppCapture)> =
        HashMap::new();
    let mut listening_processes = refresh_channel_captures(
        &config.channel_share.processes,
        &mut captures,
        &sink,
        started,
    );
    set_channel_state(
        app,
        !listening_processes.is_empty(),
        listening_processes.clone(),
        None,
    );
    let mut last_scan = Instant::now();
    let mut last_audible: Option<Instant> = None;
    let mut noise: VecDeque<f32> = VecDeque::with_capacity(NOISE_WINDOW);
    let mut phase = Phase::Listening;
    let mut reservation: Option<kotone_stt::hearing::orchestrator::CallReservation> = None;
    let mut ack_index = 0usize;

    log::log(&format!(
        "wake(channel-share): started for {:?} (active={:?})",
        config.channel_share.processes, listening_processes
    ));

    while !stop.load(Ordering::SeqCst) {
        if last_scan.elapsed() >= CHANNEL_SCAN_INTERVAL {
            listening_processes = refresh_channel_captures(
                &config.channel_share.processes,
                &mut captures,
                &sink,
                started,
            );
            set_channel_state(
                app,
                !listening_processes.is_empty(),
                listening_processes.clone(),
                None,
            );
            last_scan = Instant::now();
        }
        let chunk = match pcm_rx.try_recv() {
            Ok(chunk) => chunk,
            Err(TryRecvError::Empty) => {
                // 没有音频进来时也要让 Probing / Acking / Cooldown 到点前进。
                let silence = vec![0.0; kotone_stt::hearing::audio::CHUNK_SAMPLES];
                if matches!(phase, Phase::Listening) {
                    if crate::companion::assistant::she_is_audible(app) {
                        last_audible = Some(Instant::now());
                        detector.reset();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                silence
            }
            Err(TryRecvError::Disconnected) => break,
        };

        let she_audible = crate::companion::assistant::she_is_audible(app);
        if she_audible {
            last_audible = Some(Instant::now());
        }
        let level = rms(&chunk);
        phase = match phase {
            Phase::Listening => {
                if noise.len() == NOISE_WINDOW {
                    noise.pop_front();
                }
                noise.push_back(level);
                let orchestrator_busy = !matches!(
                    orchestrator.state(),
                    OrchestratorState::Idle | OrchestratorState::Success | OrchestratorState::Error
                );
                let suppressed = channel_wake_suppressed(
                    she_audible,
                    last_audible,
                    Instant::now(),
                    orchestrator_busy,
                    mic_busy.load(Ordering::SeqCst) || wake_claim.load(Ordering::SeqCst),
                );
                if suppressed {
                    detector.reset();
                    Phase::Listening
                } else if let Some(keyword) = detector.accept(&chunk) {
                    if wake_claim
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        detector.reset();
                        Phase::Listening
                    } else {
                        channel_claim_held = true;
                        let n = rt.detections.fetch_add(1, Ordering::SeqCst) + 1;
                        log::log(&format!(
                            "wake(channel-share): detected {keyword} (#{n}) from {:?}",
                            listening_processes
                        ));
                        reservation.get_or_insert_with(|| orchestrator.reserve_call());
                        crate::bubble::woke(app);
                        Phase::Probing {
                            until: Instant::now() + CONTINUE_PROBE,
                            chunks: Vec::new(),
                        }
                    }
                } else {
                    Phase::Listening
                }
            }
            Phase::Probing { until, mut chunks } => {
                chunks.push(chunk);
                if Instant::now() < until {
                    Phase::Probing { until, chunks }
                } else {
                    let levels: Vec<f32> = chunks.iter().map(|c| rms(c)).collect();
                    let continuing = still_speaking(&levels, median(&noise));
                    let mirror_device = resolve_configured_mirror_device(&config.channel_share);
                    let origin = WakeOrigin::ChannelShare {
                        processes: if listening_processes.is_empty() {
                            config.channel_share.processes.clone()
                        } else {
                            listening_processes.clone()
                        },
                        permission_mode: config.channel_share.permission_mode,
                        mirror_device: mirror_device.clone(),
                    };
                    if continuing || config.ack != WakeAck::Voice {
                        begin_session_with_origin(
                            app,
                            &handoff,
                            &pending_origin,
                            origin,
                            chunks,
                            config,
                        )
                    } else {
                        let text = ACKS[ack_index % ACKS.len()].to_string();
                        log::log(&format!("wake(channel-share): answering {text}"));
                        ack_index += 1;
                        let (done_tx, done_rx) = mpsc::channel();
                        let ack_app = app.clone();
                        std::thread::spawn(move || {
                            match crate::foundation::output::deliver::cut_in_mirrored(
                                &ack_app,
                                &text,
                                mirror_device,
                                || crate::companion::assistant::before_cut_in(&ack_app),
                            ) {
                                Ok(()) => {}
                                Err(e) if e.contains("取消") => log::log(
                                    "wake(channel-share): answer stopped because teammate spoke",
                                ),
                                Err(e) => {
                                    log::log(&format!("wake(channel-share): answer failed: {e}"))
                                }
                            }
                            let _ = done_tx.send(());
                        });
                        Phase::Acking {
                            done: done_rx,
                            buffer: chunks.into_iter().collect(),
                            loud: levels
                                .iter()
                                .rev()
                                .take_while(|&&r| r > speech_threshold(median(&noise)))
                                .count(),
                            floor: median(&noise),
                        }
                    }
                }
            }
            Phase::Acking {
                done,
                mut buffer,
                loud,
                floor,
            } => {
                let mirror_device = resolve_configured_mirror_device(&config.channel_share);
                let origin = WakeOrigin::ChannelShare {
                    processes: if listening_processes.is_empty() {
                        config.channel_share.processes.clone()
                    } else {
                        listening_processes.clone()
                    },
                    permission_mode: config.channel_share.permission_mode,
                    mirror_device,
                };
                let loud = if level > speech_threshold(floor) {
                    loud + 1
                } else {
                    0
                };
                if buffer.len() == ACK_BUFFER {
                    buffer.pop_front();
                }
                buffer.push_back(chunk);
                if loud >= BARGE_IN_CHUNKS {
                    log::log("wake(channel-share): teammate spoke during answer, listening now");
                    let silence_app = app.clone();
                    std::thread::spawn(move || {
                        crate::foundation::output::voice::silence(&silence_app)
                    });
                    let levels: Vec<f32> = buffer.iter().map(|c| rms(c)).collect();
                    let start = speech_start(&levels, floor);
                    let prefill: Vec<Vec<f32>> = buffer.drain(start..).collect();
                    begin_session_with_origin(
                        app,
                        &handoff,
                        &pending_origin,
                        origin,
                        prefill,
                        config,
                    )
                } else {
                    match done.try_recv() {
                        Ok(()) | Err(TryRecvError::Disconnected) => {
                            let last = buffer.pop_back().into_iter().collect();
                            begin_session_with_origin(
                                app,
                                &handoff,
                                &pending_origin,
                                origin,
                                last,
                                config,
                            )
                        }
                        Err(TryRecvError::Empty) => Phase::Acking {
                            done,
                            buffer,
                            loud,
                            floor,
                        },
                    }
                }
            }
            Phase::Starting {
                tx,
                done,
                started,
                prefilled,
            } => {
                let _ = tx.try_send(chunk);
                match done.try_recv() {
                    Ok(result) => session_started_with_origin(
                        &handoff,
                        &pending_origin,
                        result,
                        tx,
                        started,
                        prefilled,
                    ),
                    Err(TryRecvError::Disconnected) => session_started_with_origin(
                        &handoff,
                        &pending_origin,
                        Err("开始收音的任务意外结束".into()),
                        tx,
                        started,
                        prefilled,
                    ),
                    Err(TryRecvError::Empty) if started.elapsed() >= SESSION_START_LIMIT => {
                        session_started_with_origin(
                            &handoff,
                            &pending_origin,
                            Err(format!(
                                "开始收音超过 {} 秒没有完成",
                                SESSION_START_LIMIT.as_secs()
                            )),
                            tx,
                            started,
                            prefilled,
                        )
                    }
                    Err(TryRecvError::Empty) => Phase::Starting {
                        tx,
                        done,
                        started,
                        prefilled,
                    },
                }
            }
            Phase::Handoff { tx } => match tx.try_send(chunk) {
                Ok(()) | Err(TrySendError::Full(_)) => Phase::Handoff { tx },
                Err(TrySendError::Disconnected(_)) => {
                    detector.reset();
                    last_audible = Some(Instant::now());
                    Phase::Cooldown {
                        until: Instant::now() + COOLDOWN,
                    }
                }
            },
            Phase::Cooldown { until } => {
                if Instant::now() >= until {
                    detector.reset();
                    Phase::Listening
                } else {
                    Phase::Cooldown { until }
                }
            }
        };
        if !matches!(
            phase,
            Phase::Probing { .. } | Phase::Acking { .. } | Phase::Starting { .. }
        ) {
            reservation = None;
        }
        if matches!(phase, Phase::Listening | Phase::Cooldown { .. }) && channel_claim_held {
            channel_claim_held = false;
            wake_claim.store(false, Ordering::SeqCst);
        }
    }
    if channel_claim_held {
        wake_claim.store(false, Ordering::SeqCst);
    }
    drop(captures);
    Ok(())
}

#[cfg(not(feature = "engine-sherpa"))]
fn channel_listen(
    _app: &AppHandle,
    _config: &WakeConfig,
    _keywords: &str,
    _stop: &AtomicBool,
) -> Result<(), String> {
    Err("这个版本没有编译语音唤醒".into())
}

/// 下载唤醒模型（约 33 MB 整包，只解出约 5.5 MB）。进度经总线上的 `wake.model.progress` 推送（界面经 `kotone://bus` 收）。
#[tauri::command]
pub async fn wake_download_model(app: AppHandle) -> Result<WakeStatus, String> {
    download_model(&app).await?;
    Ok(status(&app))
}

pub async fn download_model(app: &AppHandle) -> Result<(), String> {
    let rt = runtime(app).ok_or("唤醒状态不可用")?;
    if rt.downloading.swap(true, Ordering::SeqCst) {
        return Err("唤醒模型正在下载".into());
    }
    let _ = app.emit("kotone://wake-status", status(app));
    let result = tauri::async_runtime::spawn_blocking(move || {
        // 进度最多每秒推送一次（与模型下载相同），完成时一定推送最后一次
        let last = Mutex::new(None::<Instant>);
        kotone_stt::wake::download_kws_model(&|done, total| {
            let mut last = last.lock().unwrap();
            let finished = total.is_some_and(|t| done >= t);
            if !finished && last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                return;
            }
            *last = Some(Instant::now());
            let progress = json!({"downloadedBytes": done, "totalBytes": total});
            // 界面和外部 Agent 都从总线上收（ADR 057 第 3 期：以前另发 `kotone://wake-model`）
            crate::foundation::bus::publish_kotone("wake.model.progress", progress);
        })
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    rt.downloading.store(false, Ordering::SeqCst);
    sync(app);
    let _ = app.emit("kotone://wake-status", status(app));
    result
}

#[tauri::command]
pub fn wake_status(app: AppHandle) -> WakeStatus {
    status(&app)
}

fn build_channel_share_options(
    default_name: Option<String>,
    device_names: Vec<String>,
) -> ChannelShareOptions {
    let outputs = device_names
        .into_iter()
        .map(|name| {
            let is_default = default_name
                .as_deref()
                .is_some_and(|def| def.eq_ignore_ascii_case(&name));
            let is_virtual_cable = kotone_tts::is_virtual_cable_output(&name);
            ChannelShareOutputOption {
                name,
                is_default,
                is_virtual_cable,
            }
        })
        .collect();
    let preset_apps = CHANNEL_PRESET_APPS
        .iter()
        .map(|(process, label)| ChannelSharePresetApp {
            process: (*process).to_string(),
            label: (*label).to_string(),
            running: !kotone_platform_windows::app_audio::pids_by_name(process).is_empty(),
        })
        .collect();
    ChannelShareOptions {
        outputs,
        preset_apps,
    }
}

#[tauri::command]
pub fn wake_channel_share_options() -> ChannelShareOptions {
    build_channel_share_options(
        kotone_tts::default_output_device_name(),
        kotone_tts::list_output_device_names(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disconnected_wake_handoff_reports_an_error_before_closing_pcm() {
        let (source, receiver) = mpsc::channel();
        let pending_origin = Arc::new(Mutex::new(Some(WakeOrigin::ChannelShare {
            processes: vec!["KOOK.exe".into()],
            permission_mode: ChannelSharePermissionMode::ChatOnly,
            mirror_device: Some("CABLE Input".into()),
        })));
        let active_origin = Arc::new(Mutex::new(None));
        let backend = WakeAudioBackend {
            inner: Arc::new(kotone_platform_windows::audio::CpalBackend),
            handoff: Arc::new(Mutex::new(Some(receiver))),
            pending_origin: pending_origin.clone(),
            active_origin: active_origin.clone(),
        };
        let mut capture = backend.start("default").unwrap();
        assert!(pending_origin.lock().unwrap().is_none());
        assert_eq!(
            active_origin.lock().unwrap().clone(),
            Some(WakeOrigin::ChannelShare {
                processes: vec!["KOOK.exe".into()],
                permission_mode: ChannelSharePermissionMode::ChatOnly,
                mirror_device: Some("CABLE Input".into()),
            })
        );
        let mut errors = capture.error_rx.take().unwrap();
        let mut pcm = capture.pcm_rx.take().unwrap();

        // Disconnect the test sender without touching a microphone.
        drop(source);
        let error = tokio::time::timeout(Duration::from_secs(2), errors.recv()).await;
        assert!(matches!(error, Ok(Some(_))));
        assert!(matches!(
            pcm.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        drop(capture);
        assert!(matches!(
            pcm.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn continuing_speech_needs_most_of_the_probe_above_noise() {
        // 安静环境：底噪 0.002，说话 0.05
        assert!(still_speaking(&[0.05, 0.06, 0.04, 0.05, 0.05, 0.03], 0.002));
        assert!(!still_speaking(
            &[0.002, 0.003, 0.002, 0.004, 0.002, 0.002],
            0.002
        ));
        // 只有尾音一两块：不算连着说
        assert!(!still_speaking(
            &[0.05, 0.02, 0.003, 0.002, 0.002, 0.002],
            0.002
        ));
        // 嘈杂环境：底噪高，阈值跟着抬高
        assert!(!still_speaking(&[0.05, 0.05, 0.05, 0.05, 0.05, 0.05], 0.03));
        assert!(!still_speaking(&[], 0.0));
    }

    #[test]
    fn speech_start_backs_up_to_the_last_quiet_gap() {
        let q = 0.001; // 安静
        let s = 0.05; // 说话
        let soft = 0.008; // 轻声开头（低于说话阈值、高于一半阈值）
                          // 应答期间：安静 10 块，然后轻声开头 2 块，再正常说话 3 块；话头在下标 10
        let mut levels = vec![q; 10];
        levels.extend([soft, soft, s, s, s]);
        assert_eq!(speech_start(&levels, 0.0), 10 - PRE_ROLL_CHUNKS);
        // 一直有声（没有安静段）：从头开始
        assert_eq!(speech_start(&[s, s, soft, s], 0.0), 0);
        // 话头之后的短暂停顿（不足 4 块）不算新的话头
        let mut levels = vec![q; 10];
        levels.extend([s, q, q, s, s]);
        assert_eq!(speech_start(&levels, 0.0), 10 - PRE_ROLL_CHUNKS);
    }

    #[test]
    fn median_of_levels() {
        let v: VecDeque<f32> = [0.3, 0.1, 0.2].into_iter().collect();
        assert_eq!(median(&v), 0.2);
        assert_eq!(median(&VecDeque::new()), 0.0);
    }

    #[test]
    fn channel_wake_suppressed_during_speech_and_cooldown() {
        let t0 = Instant::now();
        // Suppressed while she is audible
        assert!(channel_wake_suppressed(true, None, t0, false, false));
        // Suppressed within COOLDOWN after last audible speech
        assert!(channel_wake_suppressed(
            false,
            Some(t0),
            t0 + Duration::from_millis(500),
            false,
            false
        ));
        // Released after COOLDOWN expires
        assert!(!channel_wake_suppressed(
            false,
            Some(t0),
            t0 + COOLDOWN + Duration::from_millis(10),
            false,
            false
        ));
        // Suppressed while orchestrator or mic wake is busy
        assert!(channel_wake_suppressed(false, None, t0, true, false));
        assert!(channel_wake_suppressed(false, None, t0, false, true));
    }

    #[test]
    fn channel_share_options_includes_presets() {
        let opts = build_channel_share_options(
            Some("Speakers".into()),
            vec![
                "Speakers".into(),
                "CABLE Input (VB-Audio Virtual Cable)".into(),
            ],
        );
        assert!(opts.preset_apps.iter().any(|p| p.process == "KOOK.exe"));
        assert!(opts.preset_apps.iter().any(|p| p.process == "Discord.exe"));
        assert!(opts.outputs.iter().any(|o| o.is_default));
        assert!(opts.outputs.iter().any(|o| o.is_virtual_cable));
    }
}
