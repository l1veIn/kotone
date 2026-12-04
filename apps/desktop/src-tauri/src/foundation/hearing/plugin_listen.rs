//! 地基的“听”给插件（第 4 步 6a；ADR 065 第 1 类 `listen_app`、ADR 056、ADR 071 两类工具的底子）：插件桥的
//! `kotone/listen.start`（放行在宿主：只给内置插件、只在工具调用里、声明了扬声器 / 麦克风、插件开着、权限表“只读”让）走到这里。
//!
//! - **听程序**（`speaker`）：和伙伴的 `hearing.listen_app`（[`super::app_audio`]）同一条路——只录这几个程序的声音（进程回环，
//!   不是麦克风）→ Silero VAD 切句（每个程序一个切句器，句子带着是哪个程序的）→ 识别（照现在的规则挑：[`super::app_audio`] 的
//!   `listen_model`，本地模型没加载就先加载）；
//! - **听麦克风**（`mic`）：玩家选的那个麦克风（普通采集，不开回声消除那一路，免得和通话抢）；照 ADR 056 让着呼叫和语音输入：
//!   玩家按着说话键、在通话里、她在出声时这几块不收，还没说完的那一句也扔掉（切句器重来）；
//! - 一句一句交给宿主（[`HeardSink`]），宿主发给开它的插件；不进伙伴的对话、不发 `voice.heard`（插件自己发它的事件）；
//! - 只在内存里处理，不存音频；插件停了 / 崩了 / 被关了宿主叫 [`stop`]；玩家停止本地语音识别时用本地模型的跟着停、告诉插件；
//!   在线识别的每一句上传给识别服务商、记进用量（算这个插件的，ADR 067）；
//! - 听程序的那一路要听的程序都退出了：收掉这一路、告诉插件（[`APPS_CHECK`] 看一次，只在这一路开着时看）；
//! - 有人在听时气泡显示（ADR 056“‘谁在听’一定显示在悬浮窗上”：写明哪个插件在听你的麦克风 / 哪几个程序，麦克风排最前，
//!   [`listening_line`]）、写进状态表 `kotone.hearing.listening`（`{by: plugin, …}`）。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use kotone_plugin::bridge::ListenSource;
use kotone_plugin::host::{HeardSink, Hearing, ListenInfo, ListenRequest};
use tauri::{AppHandle, Manager};

/// 多久看一次要听的程序还在不在（[`watch_apps`]）。
const APPS_CHECK: std::time::Duration = std::time::Duration::from_secs(2);

/// 她停掉了开这一路的那件后台的事（玩家跟她说“别听了”、停下整件停掉它）时告诉插件的话。
const STOPPED_WITH_TASK: &str = "开这一路的那件后台的事停了（玩家让停了）";

/// 本地语音识别停了，用本地模型的这一路跟着停时告诉插件的话。
const STOPPED_WITH_LOCAL: &str =
    "本地语音识别停了，这一路也停了（要接着听，先启动本地语音识别，再开一路）";

struct Session {
    /// 开它的插件的名字（气泡上写，例如“同传”）。
    name: String,
    source: ListenSource,
    /// 在听的程序（`mic` 是空的）。
    apps: Vec<String>,
    /// 用的是本地模型：停止本地语音识别时一起停。
    local: bool,
    /// 开它的是她的哪件后台的事（那段对话的 id，[`claim`]；第 4 步 6b）：停下时那件事算“名下有监听”，停掉那件事时一起停。
    owner: Option<String>,
    sink: HeardSink,
    /// 先停录音，再停线程（丢弃顺序即字段顺序；录音停了，切句、识别两个线程跟着收尾）。
    _capture: Capture,
    _workers: Vec<std::thread::JoinHandle<()>>,
}

#[allow(dead_code)] // 只为了被丢弃时停录音
enum Capture {
    Apps(Vec<kotone_platform_windows::app_audio::MultiCapture>),
    Mic(kotone_stt::hearing::audio::AudioHandle),
    /// 测试里不录音的一路。
    #[cfg(test)]
    None,
}

/// （插件，这一路的 id）→ 这一路。
fn sessions() -> &'static Mutex<HashMap<(String, String), Session>> {
    static SESSIONS: OnceLock<Mutex<HashMap<(String, String), Session>>> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<(String, String), Session>> {
    sessions().lock().unwrap_or_else(|p| p.into_inner())
}

/// 正在听的：（插件，id，哪一路，哪几个程序）。
pub fn active() -> Vec<(String, String, ListenSource, Vec<String>)> {
    let mut all: Vec<_> = lock()
        .iter()
        .map(|((plugin, session), s)| (plugin.clone(), session.clone(), s.source, s.apps.clone()))
        .collect();
    all.sort();
    all
}

/// 她的后台的事调插件的工具开了一路（工具结果里的 `session`，第 4 步 6b 同传）：记在那件事（`owner`，它那段对话的 id）名下。
/// 认的是调的那个工具所属插件（工具名以 `<插件>.` 开头）开着的那一路；不是这个插件的、没开着的不认。
pub fn claim(tool: &str, session: &str, owner: &str) -> bool {
    let mut sessions = lock();
    let Some((_, s)) = sessions
        .iter_mut()
        .find(|((plugin, id), _)| id == session && owner_tool(plugin, tool))
    else {
        return false;
    };
    s.owner = Some(owner.to_string());
    true
}

/// `tool` 是不是 `plugin` 的工具（`<插件>.…`）。
fn owner_tool(plugin: &str, tool: &str) -> bool {
    tool.strip_prefix(plugin)
        .is_some_and(|rest| rest.starts_with('.'))
}

/// 这件后台的事（`owner`）名下有没有插件开着的一路。
pub fn owned_by(owner: &str) -> bool {
    lock().values().any(|s| s.owner.as_deref() == Some(owner))
}

/// 停掉这件后台的事名下插件开的几路（她 `agent.stop` 它、停下整件停掉它）：录音停、告诉插件（读的时候是 `ended`）。返回停了没有。
pub fn stop_owned(app: &AppHandle, owner: &str) -> bool {
    if !take_owned(owner) {
        return false;
    }
    super::app_audio::refresh_bubble(app);
    crate::foundation::catalog::live_changed();
    true
}

/// [`stop_owned`] 不碰界面的那一半：拿掉这件事名下的几路（录音跟着停）、告诉插件。
fn take_owned(owner: &str) -> bool {
    let stopped: Vec<((String, String), Session)> = {
        let mut sessions = lock();
        let keys: Vec<(String, String)> = sessions
            .iter()
            .filter(|(_, s)| s.owner.as_deref() == Some(owner))
            .map(|(k, _)| k.clone())
            .collect();
        keys.into_iter()
            .filter_map(|k| sessions.remove(&k).map(|s| (k, s)))
            .collect()
    };
    let any = !stopped.is_empty();
    for ((plugin, session), s) in stopped {
        let sink = s.sink.clone();
        drop(s);
        kotone_core::log::log(&format!(
            "listen: plugin {plugin} {session} stopped with the background task {owner}"
        ));
        sink(Hearing::Ended(STOPPED_WITH_TASK.into()));
    }
    any
}

/// 测试里开一路不录音的（插件 `plugin` 的 `session`），像她的后台的事调工具开的那样记在 `owner` 名下（[`claim`]）。
#[cfg(test)]
pub(crate) fn open_owned_for_test(plugin: &str, session: &str, owner: &str) {
    lock().insert(
        (plugin.to_string(), session.to_string()),
        Session {
            name: plugin.to_string(),
            source: ListenSource::Speaker,
            apps: vec!["Discord.exe".into()],
            local: false,
            owner: None,
            sink: std::sync::Arc::new(|_| {}),
            _capture: Capture::None,
            _workers: Vec::new(),
        },
    );
    assert!(claim(&format!("{plugin}.speaker.start"), session, owner));
}

/// 测试里那一路停了（玩家点了停止、要听的程序退出了：插件下一次读到 ended）。
#[cfg(test)]
pub(crate) fn end_for_test(plugin: &str, session: &str) {
    lock().remove(&(plugin.to_string(), session.to_string()));
}

/// 正在听的，给气泡：（插件的名字，哪一路，哪几个程序）。
pub fn for_bubble() -> Vec<(String, ListenSource, Vec<String>)> {
    let mut all: Vec<_> = lock()
        .iter()
        .map(|((plugin, session), s)| {
            (
                (plugin.clone(), session.clone()),
                (s.name.clone(), s.source, s.apps.clone()),
            )
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().map(|(_, v)| v).collect()
}

/// 有麦克风那一路时气泡的标签。
pub const MIC_LABEL: &str = "正在听你的麦克风";

/// 气泡上“谁在听”那一行（ADR 056“读麦克风算只读，不另加限制，但‘谁在听’一定显示在悬浮窗上”）：（标签，那一行）。几路一起列，
/// 用“；”隔开：插件听麦克风的排最前（“同传在听你的麦克风”，标签换成 [`MIC_LABEL`]），再是她听的程序（“在听 Discord.exe 里的
/// 声音”，和以前一样），再是插件听的程序（“同传在听 Discord.exe、KOOK.exe”）。都没人听是 None。`her`：她在听的程序；
/// `plugins`：（插件的名字，哪一路，哪几个程序）。
pub fn listening_line(
    her: &[String],
    plugins: &[(String, ListenSource, Vec<String>)],
) -> Option<(&'static str, String)> {
    let mut parts: Vec<String> = Vec::new();
    let mut mic_by: Vec<&str> = Vec::new();
    for (name, source, _) in plugins {
        if *source == ListenSource::Mic && !mic_by.contains(&name.as_str()) {
            mic_by.push(name);
            parts.push(format!("{name}在听你的麦克风"));
        }
    }
    for app in her {
        parts.push(format!("在听 {app} 里的声音"));
    }
    for (name, source, apps) in plugins {
        if *source == ListenSource::Speaker {
            parts.push(format!("{name}在听 {}", apps.join("、")));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let label = if mic_by.is_empty() {
        crate::bubble::LISTEN_LABEL
    } else {
        MIC_LABEL
    };
    Some((label, parts.join("；")))
}

/// 开始听（宿主已经放行）。程序都没在运行、识别挑不出来时回错（宿主回插件 `unavailable`）。
pub fn start(
    app: &AppHandle,
    plugin: &str,
    request: ListenRequest,
    sink: HeardSink,
) -> Result<ListenInfo, String> {
    let model = super::app_audio::listen_model(app)?;
    let name = crate::plugins::host::builtin::name_of(plugin);
    let info = start_session(app, plugin, &name, request, sink, model)?;
    super::app_audio::refresh_bubble(app);
    crate::foundation::catalog::live_changed();
    Ok(info)
}

/// 现在开始听的话用哪个识别、在不在线（插件桥 `kotone/listen.status`，第 4 步 6c：同传首页开始前写明识别能不能用）：和
/// [`start`] 同一条规则挑（`app_audio::listen_model`），不录音、不加载模型、不发请求。用不了回原因（去哪儿下载、配好）。
pub fn status(app: &AppHandle) -> Result<(String, bool), String> {
    let model = super::app_audio::listen_model(app)?;
    Ok((model.model_id, !model.local))
}

/// 停这一路（插件停的、宿主替它停的）。没有这一路什么都不做。
pub fn stop(app: &AppHandle, plugin: &str, session: &str) {
    let removed = lock().remove(&(plugin.to_string(), session.to_string()));
    if removed.is_none() {
        return;
    }
    drop(removed);
    kotone_core::log::log(&format!("listen: plugin {plugin} stopped {session}"));
    super::app_audio::refresh_bubble(app);
    crate::foundation::catalog::live_changed();
}

/// 玩家停止本地语音识别：用本地模型的那几路停掉、告诉插件（在线识别的不受影响）。
pub fn stop_local(app: &AppHandle) {
    let stopped: Vec<((String, String), Session)> = {
        let mut sessions = lock();
        let keys: Vec<(String, String)> = sessions
            .iter()
            .filter(|(_, s)| s.local)
            .map(|(k, _)| k.clone())
            .collect();
        keys.into_iter()
            .filter_map(|k| sessions.remove(&k).map(|s| (k, s)))
            .collect()
    };
    if stopped.is_empty() {
        return;
    }
    for ((plugin, session), s) in stopped {
        let sink = s.sink.clone();
        drop(s);
        kotone_core::log::log(&format!(
            "listen: plugin {plugin} {session} stopped with the local recognition"
        ));
        sink(Hearing::Ended(STOPPED_WITH_LOCAL.into()));
    }
    super::app_audio::refresh_bubble(app);
    crate::foundation::catalog::live_changed();
}

/// 全部停掉（Kotone 退出）。
pub fn stop_all() {
    let all: Vec<Session> = lock().drain().map(|(_, s)| s).collect();
    drop(all);
}

/// 宿主那边自己停了一路（识别起不来）：从表里去掉、告诉插件。
#[cfg(feature = "vad-silero")]
fn fail(app: &AppHandle, plugin: &str, session: &str, why: String) {
    kotone_core::log::log(&format!(
        "listen: plugin {plugin} {session} can't recognize: {why}"
    ));
    end(app, plugin, session, format!("听不了了：{why}"));
}

/// 宿主这边收掉一路（识别起不来、要听的程序都退出了）：从表里去掉、录音停掉、告诉插件（`reason`），气泡、状态表跟着变。
/// 已经没有这一路什么都不做。
#[cfg(feature = "vad-silero")]
fn end(app: &AppHandle, plugin: &str, session: &str, reason: String) {
    let removed = lock().remove(&(plugin.to_string(), session.to_string()));
    if let Some(s) = removed {
        let sink = s.sink.clone();
        drop(s);
        sink(Hearing::Ended(reason));
        super::app_audio::refresh_bubble(app);
        crate::foundation::catalog::live_changed();
    }
}

#[cfg_attr(not(feature = "vad-silero"), allow(dead_code))]
/// 听程序的那一路：每 `every` 看一次要听的程序还在不在（`alive`），都退出了回 true（该收掉这一路）；这一路先停了（`open` 回
/// false）回 false。只在这一路开着时看，停了就不看。
fn watch_apps(
    apps: &[String],
    alive: impl Fn(&str) -> bool,
    open: impl Fn() -> bool,
    every: std::time::Duration,
) -> bool {
    loop {
        std::thread::sleep(every);
        if !open() {
            return false;
        }
        if !apps.iter().any(|a| alive(a)) {
            return true;
        }
    }
}

/// 麦克风让着呼叫和语音输入（ADR 056）：玩家按着说话键（有收音会话）、在通话里、她在出声时不收。
#[cfg(feature = "vad-silero")]
fn microphone_busy(app: &AppHandle) -> bool {
    crate::foundation::output::speech_runtime(app).is_some_and(|s| s.player_talking())
        || crate::companion::call::active()
        || crate::companion::assistant::she_is_audible(app)
}

/// 麦克风这一路每一块怎么处理（[`microphone_busy`] 一块一问）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Feed {
    /// 交给切句器。
    Push,
    /// 不收（麦克风让给了呼叫、语音输入、她）。
    Skip,
    /// 刚让完：切句器重来（让之前没说完的那一句扔掉，免得和按着说话键说的接成一句），这一块交给新的。
    Restart,
}

/// 让着呼叫 / 语音输入的那道闸：忙的块不收，忙完第一块切句器重来。
#[derive(Default)]
struct MicGate {
    yielded: bool,
}

impl MicGate {
    fn feed(&mut self, busy: bool) -> Feed {
        if busy {
            self.yielded = true;
            return Feed::Skip;
        }
        if std::mem::take(&mut self.yielded) {
            return Feed::Restart;
        }
        Feed::Push
    }
}

/// 一块声音：哪个程序（`apps` 里的第几个；麦克风是 0）和 16 kHz 单声道 PCM。
#[cfg(feature = "vad-silero")]
type Chunk = (usize, Vec<f32>);

#[cfg(feature = "vad-silero")]
fn start_session(
    app: &AppHandle,
    plugin: &str,
    name: &str,
    request: ListenRequest,
    sink: HeardSink,
    model: kotone_stt::listen::ListenModel,
) -> Result<ListenInfo, String> {
    use kotone_platform_windows::app_audio::{self, MultiCapture};
    use kotone_stt::hearing::audio::AudioBackend;
    use std::sync::mpsc;

    let (tx, rx) = mpsc::sync_channel::<Chunk>(64);
    let (mut apps, mut not_running) = (Vec::new(), Vec::new());
    let capture = match request.source {
        ListenSource::Speaker => {
            let mut captures = Vec::new();
            for name in &request.apps {
                if app_audio::pids_by_name(name).is_empty() {
                    not_running.push(name.clone());
                    continue;
                }
                let tx = tx.clone();
                let index = apps.len();
                captures.push(MultiCapture::start(
                    name,
                    Box::new(move |chunk: &[f32]| {
                        // 切句跟不上时丢最新的块，不阻塞录音线程。
                        let _ = tx.try_send((index, chunk.to_vec()));
                    }),
                )?);
                apps.push(name.clone());
            }
            if captures.is_empty() {
                return Err(format!("{} 都没有在运行", request.apps.join("、")));
            }
            Capture::Apps(captures)
        }
        ListenSource::Mic => {
            let device = app
                .state::<crate::SharedState>()
                .settings
                .read()
                .unwrap()
                .audio_device_id
                .clone();
            let mut handle = kotone_platform_windows::audio::CpalBackend.start(&device)?;
            let mut pcm = handle.pcm_rx.take().ok_or("麦克风没有声音通道")?;
            let tx = tx.clone();
            std::thread::Builder::new()
                .name("kotone-plugin-mic".into())
                .spawn(move || {
                    // 麦克风停了（句柄被丢弃）通道关上，这里结束。
                    while let Some(chunk) = pcm.blocking_recv() {
                        // 切句跟不上时丢这一块；切句那边结束了（这一路停了）这里也结束
                        if let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send((0, chunk)) {
                            break;
                        }
                    }
                })
                .map_err(|e| format!("无法启动麦克风线程：{e}"))?;
            Capture::Mic(handle)
        }
    };
    drop(tx);
    let source = request.source;
    let session = request.session.clone();

    // 切好的句子；识别跟不上时最多攒 8 句，再多丢新的。
    let (segments_tx, segments_rx) = mpsc::sync_channel::<Chunk>(8);
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let mut segmenters = Vec::new();
    for _ in 0..apps.len().max(1) {
        segmenters.push(kotone_stt::transcriber::Segmenter::new()?);
    }
    let seg_app = app.clone();
    let seg_label = format!("{plugin} {session}");
    let segment_worker = std::thread::Builder::new()
        .name("kotone-plugin-listen-vad".into())
        .spawn(move || {
            let (mut samples, mut dropped, mut yielded) = (0usize, 0usize, 0usize);
            let mut gate = MicGate::default();
            let mut send = |index: usize, segment: Vec<f32>| {
                if segments_tx.try_send((index, segment)).is_err() {
                    dropped += 1;
                }
            };
            while let Ok((index, chunk)) = rx.recv() {
                if source == ListenSource::Mic {
                    match gate.feed(microphone_busy(&seg_app)) {
                        Feed::Skip => continue,
                        Feed::Restart => {
                            yielded += 1;
                            match kotone_stt::transcriber::Segmenter::new() {
                                Ok(fresh) => segmenters[0] = fresh,
                                Err(e) => {
                                    kotone_core::log::log(&format!("listen: {seg_label}: {e}"));
                                    break;
                                }
                            }
                        }
                        Feed::Push => {}
                    }
                }
                samples += chunk.len();
                let Some(segmenter) = segmenters.get_mut(index) else {
                    continue;
                };
                for segment in segmenter.push(&chunk) {
                    send(index, segment);
                }
            }
            for (index, segmenter) in segmenters.iter_mut().enumerate() {
                for segment in segmenter.flush() {
                    send(index, segment);
                }
            }
            kotone_core::log::log(&format!(
                "listen: {seg_label} heard {:.1}s of audio{}{}",
                samples as f32 / 16_000.0,
                if yielded > 0 {
                    format!(", yielded the microphone {yielded} times")
                } else {
                    String::new()
                },
                if dropped > 0 {
                    format!(", {dropped} sentences dropped (recognition too slow)")
                } else {
                    String::new()
                }
            ));
        })
        .map_err(|e| format!("无法启动切句线程：{e}"))?;

    let worker_app = app.clone();
    let worker_plugin = plugin.to_string();
    let worker_session = session.clone();
    let worker_apps = apps.clone();
    let worker_model = model.clone();
    let worker_sink = sink.clone();
    let by = kotone_core::catalog::Caller::plugin(plugin);
    let recognize_worker = std::thread::Builder::new()
        .name("kotone-plugin-listen".into())
        .spawn(move || {
            // 等登记好再开始（失败时要能把自己从表里摘掉）。
            if go_rx.recv().is_err() {
                return;
            }
            let model = worker_model;
            let fail = |why: String| fail(&worker_app, &worker_plugin, &worker_session, why);
            if model.local && model.follows_selected {
                if let Err(e) = super::app_audio::ensure_local_running(&worker_app) {
                    return fail(e);
                }
            }
            let engines = worker_app.state::<crate::SharedState>().engines.clone();
            let Some(engine) = engines.get(&model.engine_id) else {
                return fail(format!("这个版本没有 {} 这个识别", model.engine_id));
            };
            if model.local {
                if let Err(e) = engine.warmup(&model.config) {
                    return fail(e);
                }
            }
            let (mut sentences, mut errors) = (0usize, 0usize);
            while let Ok((index, segment)) = segments_rx.recv() {
                // 在线识别的费用记给开这一路的插件（ADR 067）
                let heard = kotone_core::usage::with_source(&by, || {
                    kotone_stt::listen::recognize(engine, &model.config, &segment)
                });
                match heard {
                    Ok(Some(heard)) => {
                        sentences += 1;
                        worker_sink(Hearing::Heard {
                            app: worker_apps.get(index).cloned(),
                            text: heard.text,
                            language: Some(heard.language)
                                .filter(|l| !l.is_empty())
                                .map(str::to_string),
                        });
                    }
                    Ok(None) => {}
                    Err(e) => {
                        errors += 1;
                        if errors == 1 || errors % 10 == 0 {
                            kotone_core::log::log(&format!(
                                "listen: plugin {worker_plugin} {worker_session} recognition failed ({errors}): {e}"
                            ));
                        }
                    }
                }
            }
            kotone_core::log::log(&format!(
                "listen: plugin {worker_plugin} {worker_session} {sentences} sentences with {}{}",
                model.model_id,
                if errors > 0 {
                    format!(", {errors} failed")
                } else {
                    String::new()
                }
            ));
        })
        .map_err(|e| format!("无法启动识别线程：{e}"))?;

    lock().insert(
        (plugin.to_string(), session.clone()),
        Session {
            name: name.to_string(),
            source,
            apps: apps.clone(),
            local: model.local,
            owner: None,
            sink,
            _capture: capture,
            _workers: vec![segment_worker, recognize_worker],
        },
    );
    let _ = go_tx.send(());
    // 听程序：要听的程序都退出了就收掉这一路、告诉插件（只在这一路开着时看）
    if source == ListenSource::Speaker {
        let (watch_app, watch_plugin, watch_session, watch_apps_list) = (
            app.clone(),
            plugin.to_string(),
            session.clone(),
            apps.clone(),
        );
        let key = (plugin.to_string(), session.clone());
        let spawned = std::thread::Builder::new()
            .name("kotone-plugin-listen-apps".into())
            .spawn(move || {
                let gone = watch_apps(
                    &watch_apps_list,
                    |name| !app_audio::pids_by_name(name).is_empty(),
                    || lock().contains_key(&key),
                    APPS_CHECK,
                );
                if gone {
                    kotone_core::log::log(&format!(
                        "listen: plugin {watch_plugin} {watch_session}: every program exited"
                    ));
                    end(
                        &watch_app,
                        &watch_plugin,
                        &watch_session,
                        format!("要听的程序都退出了（{}）", watch_apps_list.join("、")),
                    );
                }
            });
        if let Err(e) = spawned {
            kotone_core::log::log(&format!("listen: {plugin} {session}: {e}"));
        }
    }
    kotone_core::log::log(&format!(
        "listen: plugin {plugin} {session} listens to {} with {}{}",
        match source {
            ListenSource::Mic => "the microphone".to_string(),
            ListenSource::Speaker => apps.join(", "),
        },
        model.model_id,
        if model.local { "" } else { " (online)" }
    ));
    Ok(ListenInfo {
        recognizer: model.model_id,
        online: !model.local,
        not_running,
    })
}

#[cfg(not(feature = "vad-silero"))]
fn start_session(
    _app: &AppHandle,
    _plugin: &str,
    _name: &str,
    _request: ListenRequest,
    _sink: HeardSink,
    _model: kotone_stt::listen::ListenModel,
) -> Result<ListenInfo, String> {
    Err("这个版本没有带语音切句（silero VAD）".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 第 4 步 6b：她的后台的事经同传的工具开的一路记在那件事名下（[`claim`]：只认那个插件自己的工具开的、开着的）；名下有
    /// 这一路时停下把它算“名下有监听”（`subagents::has_listener`）；停掉那件事（“别听了”）时这一路一起停，插件收到 ended。
    #[test]
    fn a_background_task_owns_the_listening_it_opened_through_a_plugin() {
        let ended = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = ended.clone();
        let sink: HeardSink = std::sync::Arc::new(move |h: Hearing| {
            if let Hearing::Ended(why) = h {
                seen.lock().unwrap().push(why);
            }
        });
        let key = ("interpreter".to_string(), "s-owned-test".to_string());
        lock().insert(
            key.clone(),
            Session {
                name: "同传".into(),
                source: ListenSource::Speaker,
                apps: vec!["Discord.exe".into()],
                local: false,
                owner: None,
                sink,
                _capture: Capture::None,
                _workers: Vec::new(),
            },
        );
        let task = "c-owned-test";
        assert!(!owned_by(task));
        // 别的插件的工具、没有这一路：不认
        assert!(!claim("music.play", "s-owned-test", task));
        assert!(!claim("interpreterx.speaker.start", "s-owned-test", task));
        assert!(!claim("interpreter.speaker.start", "s-missing", task));
        assert!(!owned_by(task));
        assert!(claim("interpreter.speaker.start", "s-owned-test", task));
        assert!(owned_by(task));
        assert!(!owned_by("c-other"));
        // 停掉别的事：不动它
        assert!(!take_owned("c-other"));
        assert!(lock().contains_key(&key));
        // 停掉这件事：这一路一起停，插件收到 ended
        assert!(take_owned(task));
        assert!(!lock().contains_key(&key));
        assert!(!owned_by(task));
        assert_eq!(ended.lock().unwrap().as_slice(), [STOPPED_WITH_TASK]);
    }

    /// 气泡上“谁在听”（ADR 056）：插件听麦克风的排最前、写明是哪个插件，标签换成“正在听你的麦克风”；她听的程序照以前的说法；
    /// 插件听的程序写明插件和程序；几路一起列；都没人听不显示。
    #[test]
    fn the_bubble_says_which_plugin_listens_to_the_microphone_first() {
        let mic = ("同传".to_string(), ListenSource::Mic, Vec::new());
        let speaker = (
            "同传".to_string(),
            ListenSource::Speaker,
            vec!["Discord.exe".to_string(), "KOOK.exe".to_string()],
        );
        assert_eq!(listening_line(&[], &[]), None);
        assert_eq!(
            listening_line(&[], std::slice::from_ref(&mic)),
            Some((MIC_LABEL, "同传在听你的麦克风".to_string()))
        );
        assert_eq!(
            listening_line(&[], std::slice::from_ref(&speaker)),
            Some((
                crate::bubble::LISTEN_LABEL,
                "同传在听 Discord.exe、KOOK.exe".to_string()
            ))
        );
        // 她听的程序：和以前一样的说法
        assert_eq!(
            listening_line(&["TslGame.exe".to_string()], &[]),
            Some((
                crate::bubble::LISTEN_LABEL,
                "在听 TslGame.exe 里的声音".to_string()
            ))
        );
        // 几路一起：麦克风排最前（哪怕先开的是听程序的、她也在听）
        assert_eq!(
            listening_line(&["TslGame.exe".to_string()], &[speaker, mic.clone(), mic]),
            Some((
                MIC_LABEL,
                "同传在听你的麦克风；在听 TslGame.exe 里的声音；同传在听 Discord.exe、KOOK.exe"
                    .to_string()
            ))
        );
    }

    /// 要听的程序都退出了才收掉（还有一个在就接着听）；这一路先停了就不看了。
    #[test]
    fn a_session_ends_when_every_program_it_listens_to_has_exited() {
        let apps = vec!["Discord.exe".to_string(), "KOOK.exe".to_string()];
        let checks = AtomicUsize::new(0);
        // `open` 在每次看程序前数一次：第 1 次看两个都在，第 2 次只剩 KOOK，第 3 次都没了
        let alive = |name: &str| {
            let n = checks.load(Ordering::SeqCst);
            match name {
                "Discord.exe" => n <= 1,
                _ => n <= 2,
            }
        };
        let open = || {
            checks.fetch_add(1, Ordering::SeqCst);
            true
        };
        assert!(watch_apps(&apps, alive, open, std::time::Duration::ZERO));
        assert_eq!(checks.load(Ordering::SeqCst), 3, "第 3 次看时都没了");
        // 这一路先停了：不收（插件自己停的、宿主别的原因停的已经告诉过插件）
        assert!(!watch_apps(
            &apps,
            |_| true,
            || false,
            std::time::Duration::ZERO
        ));
    }

    /// 麦克风让着呼叫 / 语音输入（ADR 056）：忙的那几块不收；忙完第一块切句器重来（让之前没说完的不和后面的接上），之后照常。
    #[test]
    fn the_microphone_yields_and_restarts_the_sentence() {
        let mut gate = MicGate::default();
        let fed: Vec<Feed> = [false, false, true, true, false, false, true, false]
            .into_iter()
            .map(|busy| gate.feed(busy))
            .collect();
        assert_eq!(
            fed,
            [
                Feed::Push,
                Feed::Push,
                Feed::Skip,
                Feed::Skip,
                Feed::Restart,
                Feed::Push,
                Feed::Skip,
                Feed::Restart,
            ]
        );
    }
}
