//! ADR 062“怎么验收”整份（第 3 期）：一张表——每一种“正在碰玩家”的东西在停下以后都结束了；玩家自己开的（音乐在放、标了
//! “玩家开的”的同传在听）还在；外部 Agent 的 `event.read` 读到 `kotone.stopped`。
//!
//! 走完整个停下（`kotone_core::stop::stop` 经桌面的接线 `foundation::stop::Wiring`）。真的：说话队列、输入锁、运行中的程序
//! （按着 W 的 `key_down`、它 `chat()` 的那一次请求、它在等的 `ask_player`）、她这一轮和后台的事（伙伴的登记，后台的事用
//! 真的停法）、第 5 件（`plugins::stop_plugin_methods_in`：入口回调取消、`stop` 钩子和“玩家开的”标记）、第 6 件
//! （`foundation::stop::stop_external`：工具服务停掉外部 Agent 的一次 `game.act`，`kotone.stopped` 经 `bus::publish_kotone`
//! 发到进程里那一条总线，工具服务挂在它上面读）、第 7 件（`game_chat::stop_sends`）。要 `AppHandle` 的那几样（[`App`]）转给
//! 这些真东西；转不了的两件在 [`App`] 上写明由哪条测试承担。真机上“按停止热键松键”进手动验收清单。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use kotone_core::catalog::Caller;
use kotone_core::input_lock::{InputHolder, InputLock, InputUse, RevokeReason};
use kotone_core::output::{Offer, SpeechQueueConfig};
use kotone_core::speech::{SpeechOutput, SpeechRequest};
use kotone_core::stop::{PlayerStarted, StartedBy};
use kotone_plugin_api::{BoxFuture, Host, Manifest, Plugin, ToolResult, ToolSpec};
use kotone_tools::{EventReadArgs, ServiceDeps, ServiceLimits, ToolService};

use super::*;
use crate::automation::live::{Live, RunEnd};
use crate::automation::Programs;
use crate::foundation::computer::fakes::{self, FakeInject, FakeWindow, Log};
use crate::foundation::computer::session::GameSession;
use crate::foundation::output::speech::fakes::PlayingSpeaker;
use crate::foundation::output::speech::{SpeechRuntime, Unspoken};
use crate::foundation::stop::{AppSide, Wiring};

/// 一个有 `stop` 钩子的插件（记下被调了几次）。
struct Stoppable {
    manifest: Manifest,
    stopped: AtomicUsize,
}

impl Plugin for Stoppable {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn tools(&self) -> Vec<ToolSpec> {
        Vec::new()
    }
    fn call<'a>(
        &'a self,
        _: Arc<dyn Host>,
        _: &'a str,
        _: &'a Value,
    ) -> BoxFuture<'a, Result<ToolResult, String>> {
        Box::pin(async { Err("没有工具".to_string()) })
    }
    fn stop(&self) {
        self.stopped.fetch_add(1, Ordering::SeqCst);
    }
}

fn stoppable(id: &str) -> Arc<Stoppable> {
    // 网易云音乐第 4 步 4a 搬上了插件桥：内置插件两种一起找
    let mut manifest = crate::plugins::plugins::builtins()
        .find(|p| p.manifest().id == "music")
        .unwrap()
        .manifest()
        .clone();
    manifest.id = id.to_string();
    Arc::new(Stoppable {
        manifest,
        stopped: AtomicUsize::new(0),
    })
}

/// 外部 Agent 那边的桌面宿主：`game.act` 一直做不完（停下时它正在进行），权限一律允许。宿主那一次调用的 future 被丢掉时
/// （工具服务真的停了宿主这边）设上 `dropped`。
struct SlowHost {
    dropped: Arc<AtomicBool>,
}

/// 丢掉时设上标记。
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl kotone_tools::host::AppHost for SlowHost {
    fn app_info(&self) -> Value {
        json!({"host": "stop-acceptance"})
    }
    fn hearing_status(&self) -> Value {
        json!({"phase": "unloaded"})
    }
    fn hearing_load(&self) -> kotone_tools::host::HostFuture<'_, Value> {
        Box::pin(async { Err("不用".to_string()) })
    }
    fn hearing_unload(&self) -> kotone_tools::host::HostFuture<'_, Value> {
        Box::pin(async { Err("不用".to_string()) })
    }
    fn request_quit(&self) -> Result<(), String> {
        Err("不用".into())
    }
    fn say(
        &self,
        _: kotone_core::output::args::Say,
        _: &Caller,
    ) -> kotone_tools::host::HostFuture<'_, Value> {
        Box::pin(async { Err("不用".to_string()) })
    }
    fn assistant_submit(&self, _: String) -> kotone_tools::host::HostFuture<'_, Value> {
        Box::pin(async { Err("不用".to_string()) })
    }
    fn supports_invoke(&self) -> bool {
        true
    }
    fn invoke(&self, _: &str, _: Value) -> kotone_tools::host::HostInvokeFuture<'_> {
        let flag = DropFlag(self.dropped.clone());
        Box::pin(async move {
            let _flag = flag;
            std::future::pending().await
        })
    }
    fn permission(
        &self,
        _: &Caller,
        _: &kotone_core::permissions::Request,
    ) -> kotone_core::permissions::Decision {
        kotone_core::permissions::Decision::Allow
    }
}

/// 要 `AppHandle` 的那几样：能转给真东西的都转（后台的事、她这一轮、插件方法、外部 Agent、游戏聊天）。转不了的：
/// - `stop_acting`（`computer::stop_all` 置位正在 `game.act` 的那一批的停止标记，要 `ComputerUse` 状态）：这一批被停住在
///   这里由第 2 件的收回锁证明（`batch.revoked()`），标记那一半由 `foundation::computer::tests` 的
///   `esc_during_game_act_stops_the_batch_and_releases_what_is_held`、`revoking_the_lock_during_game_act_releases_and_drops_the_rest`
///   承担；
/// - `stop_scheduled`（`automation::stop` 走调度器、要 `AssistantRuntime`）：运行中的程序在这里由第 3 件的置位取消停下
///   （`Programs::cancel_all`，真的），调度器那一半（还没开始、要操作游戏窗口的取消，还没到点的提醒留着）由 kotone-core
///   的 `stop_all_stops_running_cancels_pending_window_programs_and_keeps_pending_reminders` 承担；
/// - 停语音、收弹幕（`silence`、`clear_transient`）要窗口和语音引擎：说话队列这一半是真的（排着的一句、她正在说的那句）。
struct App {
    /// 伙伴的登记（她这一轮、后台的事）。
    inner: Mutex<Inner>,
    /// 名下有监听的后台的事。
    listening: Mutex<HashSet<String>>,
    plugins: Vec<Arc<dyn Plugin>>,
    marks: PlayerStarted,
    /// 正在执行的入口回调（这张表自己的一份，不和别的测试共用全局那份）。
    entry_calls: crate::plugins::gate::EntryCalls,
    service: Arc<ToolService>,
}

impl AppSide for App {
    fn silence(&self) {}
    fn clear_transient(&self) -> usize {
        0
    }
    fn stop_acting(&self) -> bool {
        false
    }
    fn stop_scheduled(&self) -> usize {
        0
    }
    fn background(&self) -> usize {
        super::subagents::stop_children_in(
            &self.inner,
            |id| self.listening.lock().unwrap().contains(id),
            |target| {
                super::subagents::take_child(&mut self.inner.lock().unwrap(), &target.id);
                self.listening.lock().unwrap().remove(&target.id);
                true
            },
            "停下热键",
        )
    }
    fn companion_turn(&self) -> bool {
        super::commands::stop_turn_in(&self.inner.lock().unwrap())
    }
    fn plugin_methods(&self) -> usize {
        crate::plugins::plugins::stop_plugin_methods_in(
            &self.entry_calls,
            &self.plugins,
            &self.marks,
        )
    }
    fn external_agents(&self, reason: &str) -> usize {
        crate::foundation::stop::stop_external(Some(&self.service), reason)
    }
    fn game_chat(&self) -> usize {
        crate::foundation::game_chat::stop_sends()
    }
}

fn running(id: &str) -> Running {
    Running {
        conversation_id: id.to_string(),
        cancel: CancellationToken::default(),
        inbox: Arc::default(),
        moved_tool: false,
    }
}

fn child(name: &str, running_now: bool) -> Child {
    Child {
        spec: ChildSpec {
            parent: "c-main".into(),
            name: name.into(),
            label: name.into(),
            owner: kotone_core::usage::Owner::background("c-main", None),
        },
        running: running_now.then(|| running(&format!("c-{name}"))),
        waiters: HashMap::new(),
        ask: None,
        carried: Vec::new(),
    }
}

fn request(text: &str) -> SpeechRequest {
    SpeechRequest {
        text: text.into(),
        voice_id: None,
        volume: 80,
        rate: 0,
    }
}

/// 工具服务挂在进程里那一条总线上（和桌面端一样，`bus::publish_kotone` 发的 `kotone.stopped` 进它的对外事件流）。
fn tool_service(host: SlowHost) -> Arc<ToolService> {
    use kotone_platform_windows::window_tools::{GdiForegroundCapturer, WindowsWindowObserver};
    ToolService::new_on(
        ServiceDeps {
            instance_id: "inst-stop".into(),
            app_version: "0.0.0-test".into(),
            observer: Arc::new(WindowsWindowObserver),
            capturer: Arc::new(GdiForegroundCapturer),
            local_model_phase: Arc::new(|| "unloaded".into()),
            limits: ServiceLimits::default(),
            clock: Arc::new(kotone_tools::artifacts::SystemClock),
            ocr_backends: vec![],
            host: Arc::new(host),
        },
        kotone_core::bus::shared(),
    )
}

/// ADR 062“怎么验收”的表：停下以后，正在碰玩家的都结束了；玩家自己开的还在；外部 Agent 读到 `kotone.stopped`。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_stop_ends_everything_touching_the_player() {
    let speech = SpeechRuntime::new(SpeechQueueConfig::default());
    let lock = InputLock::new();
    let programs = Arc::new(Programs::default());
    let log = Arc::new(Log::default());
    let speaker = Arc::new(PlayingSpeaker::default());
    let host_dropped = Arc::new(AtomicBool::new(false));
    let service = tool_service(SlowHost {
        dropped: host_dropped.clone(),
    });
    let (music, voice) = (stoppable("music"), stoppable("game-voice"));
    let app = Arc::new(App {
        inner: Mutex::new(Inner::default()),
        listening: Mutex::new(HashSet::from(["c-tongchuan".into(), "c-ears".into()])),
        plugins: vec![music.clone(), voice.clone()],
        marks: PlayerStarted::default(),
        entry_calls: crate::plugins::gate::EntryCalls::default(),
        service: service.clone(),
    });

    // 1. 排着的一句（她在说，后面排着插件的一句）
    let hers = speech.hold(Offer::her("先出无尽")).await.unwrap();
    let queued = {
        let (speech, speaker) = (speech.clone(), speaker.clone());
        tokio::spawn(async move {
            let speaker: Arc<dyn SpeechOutput> = speaker;
            speech
                .say(
                    Offer::others(Caller::plugin("lol"), "插件 · lol", "大龙刷新了", 1),
                    speaker,
                    request("大龙刷新了"),
                    |_| {},
                )
                .await
                .result
        })
    };
    // 2. 拿着锁的一批（她在 game.act）
    let batch = lock
        .acquire(
            InputHolder::new(Caller::companion(), InputUse::GameAct { actions: 3 }),
            std::time::Instant::now() + Duration::from_secs(1),
            &|| false,
        )
        .unwrap();
    // 3. 跑着的自动化：按着 W（key_down），它 chat() 发到一半，它在等 ask_player
    let held = Arc::new(GameSession::with(
        fakes::target(),
        Arc::new(FakeWindow::new(i32::MAX)),
        Arc::new(FakeInject::new(&log)),
    ));
    held.key_down("W").unwrap();
    let released = Arc::new(AtomicBool::new(false));
    let live = Live::for_test(Some(held.clone()), &released);
    let program = live.cancel.clone();
    // 它 chat() 的那一次请求：取消是程序自己的。真的入口里“发完第一行、停下以后第二行不发”由
    // `foundation::game_chat::record` 的 `a_program_s_chat_stops_before_the_next_line_when_the_program_is_stopped` 承担
    // （假原语在入口里，这里拿不到）；这里证明停下置位了它看的那个取消。
    let chat = live.chat_request_for_test("第一行\n第二行");
    programs.start("run".into(), live).unwrap();
    let asking = {
        let program = program.clone();
        tokio::spawn(crate::foundation::output::ask_player::waiting_for_test(
            move || program.is_cancelled(),
        ))
    };
    let end = RunEnd {
        programs: programs.clone(),
        id: "run".into(),
        session: Some(held),
        released,
        on_panic: None,
    };
    let program_thread = {
        let program = program.clone();
        std::thread::spawn(move || {
            while !program.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(end);
        })
    };
    // 4. 伙伴这一轮；后台的事：一件在做的、一件只在听的、标了“玩家开的”的同传（正在翻一句）
    let turn = {
        let mut inner = app.inner.lock().unwrap();
        inner.running = Some(running("c-main"));
        inner
            .children
            .insert("c-research".into(), child("research", true));
        inner.children.insert("c-ears".into(), child("ears", false));
        inner
            .children
            .insert("c-tongchuan".into(), child("tongchuan", true));
        inner.player_started.insert("c-tongchuan".into());
        inner.running.as_ref().unwrap().cancel.clone()
    };
    let translating = app.inner.lock().unwrap().children["c-tongchuan"]
        .running
        .as_ref()
        .unwrap()
        .cancel
        .clone();
    // 音乐在放（玩家点了放）
    app.marks
        .mark("music", "playing", StartedBy::PageClick)
        .unwrap();
    // 插件方法：一个入口回调正在执行（例如 game_voice.say 的方法）
    let entry = {
        let app = app.clone();
        tokio::spawn(async move {
            app.entry_calls
                .run(std::future::pending::<Result<(), String>>())
                .await
        })
    };
    // 外部 Agent：一次 game.act 正在进行；一个读事件的长轮询
    let cursor = service
        .read_events(
            EventReadArgs {
                from: Some("latest".into()),
                ..EventReadArgs::default()
            },
            0,
        )
        .await
        .unwrap()["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let act = {
        let service = service.clone();
        tokio::spawn(async move {
            service
                .call_as(
                    kotone_tools::protocol::ToolCallRequest {
                        request_id: None,
                        tool: "game.act".into(),
                        arguments: json!({"observationId": "obs-1", "actions": [{"type": "click", "x": 0.5, "y": 0.5}]}),
                        timeout_ms: Some(20_000),
                    },
                    Caller::external_agent("Claude Code"),
                )
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;

    // 停下（停止热键）
    let stopped = {
        let (app, speech, lock, programs) =
            (app.clone(), speech.clone(), lock.clone(), programs.clone());
        tokio::task::spawn_blocking(move || {
            let wiring = Wiring::for_test(app.as_ref(), speech, lock, programs);
            kotone_core::stop::stop(&wiring)
        })
        .await
        .unwrap()
    };
    program_thread.join().unwrap();

    // —— 都结束了 ——
    // 排着的一句：不说了；她正在说的那句停了
    assert_eq!(queued.await.unwrap(), Err(Unspoken::Stopped), "排着的一句");
    assert!(hers.stop_token().is_cancelled());
    assert_eq!(speaker.started(), 0);
    // 拿着锁的一批：收回
    assert_eq!(batch.revoked(), Some(RevokeReason::Revoked), "拿着锁的一批");
    // 跑着的自动化：停了，按着的 W 松开，从运行中拿掉
    assert!(program.is_cancelled(), "跑着的自动化");
    assert_eq!(
        log.take(),
        ["key_down W", "key_up W"],
        "key_down 长按松开了"
    );
    assert_eq!(programs.len(), 0);
    // 它 chat() 发到一半的那次：取消（停在下一行之前，见 game_chat::record 的测试）
    assert!(chat.cancel.is_cancelled(), "自动化 chat() 发到一半");
    // 它在等的 ask_player：返回 nil
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), asking)
            .await
            .expect("ask_player 不再等")
            .unwrap(),
        None,
        "ask_player 在等"
    );
    // 伙伴这一轮：停了
    assert!(turn.is_cancelled(), "伙伴这一轮");
    // 后台的事：在做的、只在听的都整件停掉，监听关了
    {
        let inner = app.inner.lock().unwrap();
        assert!(!inner.children.contains_key("c-research"), "一件后台的事");
        assert!(!inner.children.contains_key("c-ears"));
        assert!(!app.listening.lock().unwrap().contains("c-ears"));
    }
    // 插件方法：入口回调取消、stop 钩子照调（没标的）
    assert_eq!(
        entry.await.unwrap(),
        Err(crate::plugins::gate::ENTRY_STOPPED.to_string()),
        "正在执行的入口回调"
    );
    assert_eq!(voice.stopped.load(Ordering::SeqCst), 1);
    // 外部 Agent 的一次 game.act：STOPPED_BY_PLAYER
    let envelope = tokio::time::timeout(Duration::from_secs(2), act)
        .await
        .expect("外部 Agent 的 game.act 马上结束")
        .unwrap();
    assert!(!envelope.ok);
    assert_eq!(
        envelope.error.unwrap().code,
        "STOPPED_BY_PLAYER",
        "外部 Agent 的一次 game.act"
    );
    // 宿主那一次调用真的停了（future 被丢掉），不只是给外部 Agent 回了个错
    let started = std::time::Instant::now();
    while !host_dropped.load(Ordering::SeqCst) {
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "停下以后 1 秒内宿主那一次调用被丢掉"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // 停到了什么：逐件
    assert_eq!(stopped.queued_lines, 1, "排着的一句");
    assert!(stopped.input_held, "拿着锁的一批");
    assert_eq!(stopped.automations, 1, "跑着的程序");
    assert_eq!(stopped.background, 3, "同传那一轮 + 两件没标的");
    assert!(stopped.companion_turn, "她这一轮");
    assert_eq!(stopped.plugin_methods, 1, "正在执行的入口回调");
    assert_eq!(stopped.external_calls, 1, "外部 Agent 的 game.act");
    assert!(stopped.any());

    // —— 玩家自己开的还在 ——
    // 同传：还在、还在听、标记在（正在翻的那一句停了）
    {
        let inner = app.inner.lock().unwrap();
        assert!(inner.children.contains_key("c-tongchuan"), "同传还在");
        assert!(inner.player_started.contains("c-tongchuan"));
        assert!(app.listening.lock().unwrap().contains("c-tongchuan"));
        assert!(translating.is_cancelled());
    }
    // 音乐：标记在，stop 钩子没调
    assert!(app.marks.any("music"), "音乐还在放");
    assert_eq!(music.stopped.load(Ordering::SeqCst), 0);

    // —— 外部 Agent 的 event.read 读到 kotone.stopped ——
    let read = service
        .read_events(
            EventReadArgs {
                cursor: Some(cursor),
                ..EventReadArgs::default()
            },
            0,
        )
        .await
        .unwrap();
    let event = read["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "kotone.stopped")
        .unwrap_or_else(|| panic!("没读到 kotone.stopped：{read}"))
        .clone();
    assert_eq!(event["data"]["reason"], "停下热键");
    assert_eq!(event["data"]["externalCalls"], 1);
    drop(hers);
}
