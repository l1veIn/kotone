//! ADR 059 第 2 期验收：外部 Agent 经工具服务（真实 loopback HTTP + 客户端 + 假宿主、假玩家）先问。
//! - 调 `game.act` 弹确认，拒绝后返回 `PERMISSION_DENIED`；60 秒（测试里注入短超时）没回答算拒绝；
//! - “这次连接都允许”只对这条连接有效；
//! - `settings.update` 改权限表 / 插件信任被拒（不问）；
//! - 设成完全信任后不再弹，换一条连接冒用同名不继承；
//! - 只读的、“说一句”不问；她（进程里 `call_as`）不经这里问。

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::client::AgentIdentity;
use crate::permission::AskAnswer;
use crate::protocol::{Envelope, ToolCallRequest};
use crate::testing::{FakeAppHost, FakeDesktop, FakeHost, FakePlayer, ManualClock};
use crate::{RunningToolService, ServiceDeps, ServiceLimits, ToolClient};

struct H {
    running: RunningToolService,
    host: Arc<FakeAppHost>,
    tool_host: Arc<FakeHost>,
    dir: tempfile::TempDir,
}

impl H {
    async fn new(limits: ServiceLimits) -> Self {
        let desktop = FakeDesktop::new();
        desktop.add_window(0x1001, 4242, "Game", "game.exe", 0, 0, 64, 48);
        desktop.set_foreground(Some(0x1001));
        let host = FakeAppHost::new();
        let tool_host = FakeHost::new(Some(5));
        let dir = tempfile::tempdir().unwrap();
        let deps = ServiceDeps {
            instance_id: crate::ids::new_id("inst"),
            app_version: "0.0.0-permission".into(),
            observer: desktop.clone(),
            capturer: desktop,
            local_model_phase: Arc::new(|| "unloaded".into()),
            limits,
            clock: ManualClock::at(1_700_000_000_000),
            ocr_backends: vec![],
            host: host.clone(),
        };
        let running = RunningToolService::start(deps, tool_host.clone(), dir.path())
            .await
            .unwrap();
        Self {
            running,
            host,
            tool_host,
            dir,
        }
    }

    /// 一条连接（一个 `kotone.exe mcp` 进程）。
    fn connection(&self, name: &str) -> (ToolClient, AgentIdentity) {
        let me = AgentIdentity::new(Some(name.to_string()));
        let client = ToolClient::discover(self.dir.path(), self.tool_host.as_ref())
            .unwrap()
            .with_identity(me.clone());
        (client, me)
    }

    fn invoked(&self, tool: &str) -> usize {
        self.host
            .invocations()
            .iter()
            .filter(|(t, _)| t == tool)
            .count()
    }
}

async fn call(client: &ToolClient, tool: &str, arguments: Value) -> Envelope {
    client
        .call(&ToolCallRequest {
            request_id: None,
            tool: tool.into(),
            arguments,
            timeout_ms: Some(5_000),
        })
        .await
        .unwrap()
}

fn act_args() -> Value {
    json!({"observationId": "obs-1", "actions": [{"type": "click", "x": 0.5, "y": 0.5}]})
}

fn denied(envelope: &Envelope) -> (String, String) {
    assert!(!envelope.ok, "应该被拒：{envelope:?}");
    let error = envelope.error.clone().unwrap();
    assert_eq!(error.code, "PERMISSION_DENIED", "{error:?}");
    assert!(!error.retryable);
    let why = error.details.as_ref().unwrap()["why"]
        .as_str()
        .unwrap()
        .to_string();
    (why, error.message)
}

/// ADR 062 第 3 期（第 6 件）：玩家按了“停下”——外部 Agent 正在等玩家确认的、正在执行的调用都马上以 `STOPPED_BY_PLAYER`
/// 结束（不可重试）；读事件的长轮询不停，读得到 `kotone.stopped`；停下以后新来的调用照常。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_ends_external_calls_and_they_read_kotone_stopped() {
    // 只有一个执行名额：停下以后它要马上收回来，新调用才拿得到
    let h = H::new(ServiceLimits {
        max_concurrent_calls: 1,
        ..ServiceLimits::default()
    })
    .await;
    let service = h.running.service().clone();
    let claude = Arc::new(h.connection("Claude Code").0);
    let wait_for = |what: &'static str, done: &dyn Fn() -> bool| {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(5), "等不到{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // 读事件：先拿到游标，再挂一个长轮询
    let first = call(&claude, "event.read", json!({"from": "latest"})).await;
    let cursor = first.result.unwrap()["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let reading = {
        let client = claude.clone();
        let cursor = cursor.clone();
        tokio::spawn(async move {
            call(
                &client,
                "event.read",
                json!({"cursor": cursor, "waitMs": 4_000}),
            )
            .await
        })
    };
    // 一次在等玩家确认（game.act）
    h.host.set_player(FakePlayer::NeverAnswers);
    let asking = {
        let client = claude.clone();
        tokio::spawn(async move { call(&client, "game.act", act_args()).await })
    };
    wait_for("确认卡片", &|| h.host.asks().len() == 1);
    // 一次正在执行（只读的 models.list 不问，宿主要 0.8 秒做完，做完才记一笔）
    h.host.set_delay(Duration::from_millis(800));
    let running = {
        let client = claude.clone();
        tokio::spawn(async move { call(&client, "models.list", json!({})).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;

    let started = std::time::Instant::now();
    assert_eq!(
        service.stop_external_calls(),
        2,
        "在等确认的一次 + 在执行的一次"
    );
    // 地基发 kotone.stopped（桌面端由“停下”的第 6 件发）
    assert!(service
        .publish_event(
            "kotone.stopped",
            json!({"reason": "停下热键", "externalCalls": 2})
        )
        .is_some());
    for task in [asking, running] {
        let envelope = task.await.unwrap();
        assert!(!envelope.ok, "{envelope:?}");
        let error = envelope.error.unwrap();
        assert_eq!(error.code, "STOPPED_BY_PLAYER");
        assert!(!error.retryable);
        assert!(error.message.contains("停下"), "{}", error.message);
    }
    assert!(started.elapsed() < Duration::from_secs(3), "不等宿主做完");
    assert_eq!(h.invoked("game.act"), 0, "在等确认的那次没交给宿主");
    // 长轮询没被停，读到了 kotone.stopped
    let read = reading.await.unwrap();
    assert!(read.ok, "{read:?}");
    let events = read.result.unwrap()["events"].clone();
    let stopped = events
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "kotone.stopped")
        .unwrap_or_else(|| panic!("没读到 kotone.stopped：{events}"))
        .clone();
    assert_eq!(stopped["data"]["reason"], "停下热键");
    assert_eq!(stopped["data"]["externalCalls"], 2);
    // 宿主那一次真的取消了：过了它本该做完的时候也没做完（假宿主做完才记一笔）
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(h.invoked("models.list"), 0, "宿主那一次被取消了");
    // 执行名额收回了：停下以后新来的调用照常，马上拿到唯一的名额
    h.host.set_delay(Duration::ZERO);
    let again = std::time::Instant::now();
    assert!(call(&claude, "models.list", json!({})).await.ok);
    assert!(
        again.elapsed() < Duration::from_millis(500),
        "执行名额已经收回"
    );
    assert_eq!(h.invoked("models.list"), 1);
    assert_eq!(service.stop_external_calls(), 0, "没在进行的");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn game_act_asks_first_and_a_refusal_is_permission_denied() {
    let h = H::new(ServiceLimits::default()).await;
    h.host.set_player(FakePlayer::Answers(AskAnswer::Deny));
    let (claude, me) = h.connection("Claude Code");
    let (why, message) = denied(&call(&claude, "game.act", act_args()).await);
    assert_eq!(why, "denied");
    assert!(message.contains("玩家拒绝了"), "{message}");
    assert_eq!(h.invoked("game.act"), 0, "拒绝了就不交给宿主");
    // 卡片写明哪个外部 Agent、哪条连接、要做什么、参数
    let asks = h.host.asks();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].agent, "Claude Code");
    assert_eq!(asks[0].connection, me.connection_id());
    assert_eq!(asks[0].tool, "game.act");
    assert!(asks[0].title.contains("game.act"), "{}", asks[0].title);
    assert!(!asks[0].reason.is_empty());
    assert_eq!(asks[0].arguments, act_args());
    // 允许一次：照常交给宿主
    h.host.set_player(FakePlayer::Answers(AskAnswer::AllowOnce));
    assert!(call(&claude, "game.act", act_args()).await.ok);
    assert_eq!(h.invoked("game.act"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_answer_in_time_counts_as_a_refusal() {
    let limits = ServiceLimits {
        permission_ask_timeout: Duration::from_millis(300),
        ..ServiceLimits::default()
    };
    let h = H::new(limits).await;
    h.host.set_player(FakePlayer::NeverAnswers);
    let (claude, _) = h.connection("Claude Code");
    let started = std::time::Instant::now();
    let (why, message) = denied(&call(&claude, "game.act", act_args()).await);
    assert_eq!(why, "no-answer");
    assert!(message.contains("玩家没回答"), "{message}");
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(h.invoked("game.act"), 0);
    // 默认等 60 秒
    assert_eq!(
        ServiceLimits::default().permission_ask_timeout,
        Duration::from_secs(60)
    );
    assert_eq!(
        h.running.service().capabilities()["limits"]["permissionAskTimeoutMs"],
        300
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allow_for_this_connection_only_covers_this_connection() {
    let h = H::new(ServiceLimits::default()).await;
    h.host
        .set_player(FakePlayer::Answers(AskAnswer::AllowForConnection));
    let (first, _) = h.connection("Claude Code");
    assert!(call(&first, "game.act", act_args()).await.ok);
    assert!(call(&first, "game.act", act_args()).await.ok);
    assert_eq!(h.host.asks().len(), 1, "同一条连接、同一个工具不再问");
    // 别的工具照样问（按工具算，和她的“本段对话都允许”一样；以前拿游戏中心的 game.close 试，ADR 069 第 4 期删了；后来拿
    // 本体清空识别记录的工具试，ADR 070 第 1 期搬进语音输入插件，换成同样要问的清诊断记录）
    assert!(call(&first, "diagnostics.clear", json!({})).await.ok);
    assert_eq!(h.host.asks().len(), 2);
    // 另一条连接（同一个名字）要重新问
    h.host.set_player(FakePlayer::Answers(AskAnswer::AllowOnce));
    let (second, _) = h.connection("Claude Code");
    assert!(call(&second, "game.act", act_args()).await.ok);
    assert!(call(&second, "game.act", act_args()).await.ok);
    assert_eq!(h.host.asks().len(), 4, "允许一次只管这一次");
    assert_eq!(h.invoked("game.act"), 4);
    // 没带连接凭证的（一次性的命令行）每次都是新连接
    let plain = ToolClient::discover(h.dir.path(), h.tool_host.as_ref()).unwrap();
    h.host
        .set_player(FakePlayer::Answers(AskAnswer::AllowForConnection));
    assert!(call(&plain, "game.act", act_args()).await.ok);
    assert!(call(&plain, "game.act", act_args()).await.ok);
    assert_eq!(h.host.asks().len(), 6);
    assert_eq!(h.host.asks()[4].agent, "未知外部 Agent");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_player_may_change_permissions_and_trust() {
    let h = H::new(ServiceLimits::default()).await;
    let (claude, _) = h.connection("Claude Code");
    for patch in [
        json!({"agent": {"permissions": {"mode": "allow-all"}}}),
        json!({"agent": {"permissions": {"rules": {"game.act": "allow"}}}}),
        json!({"plugins": {"srv": {"settings": {"trusted": "abc"}}}}),
        json!({"agent": null}),
    ] {
        let (why, message) =
            denied(&call(&claude, "settings.update", json!({"patch": patch})).await);
        assert_eq!(why, "player-only", "{patch}");
        assert!(message.contains("只能由玩家"), "{message}");
    }
    assert!(h.host.asks().is_empty(), "只有玩家能改的不问，直接拒");
    assert_eq!(h.invoked("settings.update"), 0);
    // 别的设置照规矩先问（假玩家允许）
    assert!(
        call(
            &claude,
            "settings.update",
            json!({"patch": {"agent": {"progressSpeech": false}}})
        )
        .await
        .ok
    );
    assert_eq!(h.host.asks().len(), 1);
    // 自动化 / 热键（进程里的调用方）碰这几项也拒
    let hotkey = h
        .running
        .service()
        .call_as(
            ToolCallRequest {
                request_id: None,
                tool: "settings.update".into(),
                arguments: json!({"patch": {"agent": {"permissions": {}}}}),
                timeout_ms: None,
            },
            kotone_core::catalog::Caller::hotkey(),
        )
        .await;
    assert_eq!(denied(&hotkey).0, "player-only");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_trust_stops_asking_and_an_impostor_with_the_same_name_does_not_inherit_it() {
    let h = H::new(ServiceLimits::default()).await;
    h.host.set_player(FakePlayer::Answers(AskAnswer::Deny));
    let (trusted, me) = h.connection("Claude Code");
    let mut table = kotone_core::permissions::Table::default();
    table.external_agents.insert(
        me.connection_id(),
        kotone_core::permissions::ExternalAgentRow {
            name: "Claude Code".into(),
            full_trust: true,
        },
    );
    h.host.set_permissions(table);
    for _ in 0..2 {
        assert!(call(&trusted, "game.act", act_args()).await.ok);
    }
    assert!(h.host.asks().is_empty(), "完全信任：不再弹");
    assert_eq!(h.invoked("game.act"), 2);
    // 冒用同一个名字的另一条连接
    let (impostor, _) = h.connection("Claude Code");
    assert_eq!(
        denied(&call(&impostor, "game.act", act_args()).await).0,
        "denied"
    );
    assert_eq!(h.host.asks().len(), 1);
    assert_eq!(h.invoked("game.act"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_say_and_her_own_calls_are_not_asked() {
    let h = H::new(ServiceLimits::default()).await;
    h.host.set_player(FakePlayer::Answers(AskAnswer::Deny));
    let (claude, _) = h.connection("Claude Code");
    for (tool, args) in [
        ("window.list", json!({})),
        ("settings.get", json!({})),
        ("system.capabilities", json!({})),
        ("say", json!({"text": "好了"})),
        // ADR 061：说一句、弹幕、卡片对谁默认都允许（ADR 059）
        ("danmaku", json!({"text": "好了"})),
        ("card", json!({"summary": "好了"})),
    ] {
        let envelope = call(&claude, tool, args).await;
        assert!(envelope.ok, "{tool}: {:?}", envelope.error);
    }
    assert!(h.host.asks().is_empty());
    // 她经进程里调（她那边的端口已经照权限表问过了），工具服务不再问
    let hers = h
        .running
        .service()
        .call_as(
            ToolCallRequest {
                request_id: None,
                tool: "game.act".into(),
                arguments: act_args(),
                timeout_ms: None,
            },
            kotone_core::catalog::Caller::companion(),
        )
        .await;
    assert!(hers.ok, "{:?}", hers.error);
    assert!(h.host.asks().is_empty());
}

/// 只给插件页面用的工具（`visibility` 里没有 `model`），清单上的副作用常常是空的：外部 Agent 调它们按“不知道”算，先问
/// （以前能调的照样能调）；给她的插件工具照清单算（空的就是只读，不问）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn page_only_plugin_tools_are_asked_about_even_with_no_side_effects() {
    let h = H::new(ServiceLimits::default()).await;
    let spec = |name: &str, visibility: Value| {
        json!({
            "name": name, "version": 1, "status": "implemented", "description": format!("{name} 的说明"),
            "sideEffects": [], "dataEgress": "none", "ready": true, "notReadyReason": null,
            "inputSchema": {"type": "object", "properties": {}}, "outputSchema": {"type": "object"},
            "plugin": "music", "untrustedResult": false, "_meta": {"ui": {"visibility": visibility}}
        })
    };
    h.host.set_plugin_tools(vec![
        spec("music.play", json!(["app"])),
        spec("music.status", json!(["model", "app"])),
    ]);
    h.host.set_player(FakePlayer::Answers(AskAnswer::Deny));
    let (claude, _) = h.connection("Claude Code");
    let (why, _) = denied(&call(&claude, "music.play", json!({})).await);
    assert_eq!(why, "denied");
    assert_eq!(h.host.asks().len(), 1);
    assert_eq!(h.invoked("music.play"), 0);
    let status = call(&claude, "music.status", json!({})).await;
    assert!(status.ok, "{:?}", status.error);
    assert_eq!(h.host.asks().len(), 1, "给她的、没有副作用的不问");
    // 允许了照样能调
    h.host.set_player(FakePlayer::Answers(AskAnswer::AllowOnce));
    assert!(call(&claude, "music.play", json!({})).await.ok);
    assert_eq!(h.invoked("music.play"), 1);
}

/// 宿主说“只有玩家能改”：`PERMISSION_DENIED`（`player-only`）。以前拿游戏配置的 `profiles.save` / `profiles.delete` 试（游戏配置
/// 里的两个开关；ADR 069 第 4 期删了），换成同样交给宿主的 `settings.update` / `automation.delete`（要查的是宿主说了“只有
/// 玩家能改”以后的回法，和哪个工具无关）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_refusing_a_player_only_change_is_permission_denied() {
    let h = H::new(ServiceLimits::default()).await;
    h.host.set_invoke_result(
        "settings.update",
        Err(crate::host::HostError::PlayerOnly(
            "没有保存：只能由玩家改".into(),
        )),
    );
    let (claude, _) = h.connection("Claude Code");
    let envelope = call(&claude, "settings.update", json!({"patch": {}})).await;
    assert_eq!(denied(&envelope).0, "player-only");
    // 宿主在问之前就认得出来的：不弹卡片
    let asked = h.host.asks().len();
    h.host.set_player_only("automation.delete");
    let envelope = call(&claude, "automation.delete", json!({"id": "auto-1"})).await;
    assert_eq!(denied(&envelope).0, "player-only");
    assert_eq!(h.host.asks().len(), asked, "不问");
    assert_eq!(h.invoked("automation.delete"), 0);
}

/// 先查请求本身再问；一条连接同时最多挂 2 张卡片，再多的 `BUSY`；没法问玩家（还没准备好）算没回答。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bad_requests_are_refused_before_asking_and_a_connection_waits_on_at_most_two_cards() {
    let h = Arc::new(H::new(ServiceLimits::default()).await);
    h.host.set_player(FakePlayer::NeverAnswers);
    let (claude, _) = h.connection("Claude Code");
    // 期限不合法、参数不是对象：不问
    let bad = claude
        .call(&ToolCallRequest {
            request_id: None,
            tool: "game.act".into(),
            arguments: act_args(),
            timeout_ms: Some(999_999),
        })
        .await
        .unwrap();
    assert_eq!(bad.error.unwrap().code, "INVALID_ARGUMENTS");
    let bad = call(&claude, "game.act", json!([1, 2])).await;
    assert_eq!(bad.error.unwrap().code, "INVALID_ARGUMENTS");
    assert!(h.host.asks().is_empty());
    // 两张挂着
    let claude = Arc::new(claude);
    let mut waiting = Vec::new();
    for _ in 0..2 {
        let c = claude.clone();
        waiting.push(tokio::spawn(async move {
            call(&c, "game.act", act_args()).await
        }));
    }
    for _ in 0..100 {
        if h.host.asks().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(h.host.asks().len(), 2);
    let third = call(&claude, "game.act", act_args()).await;
    assert_eq!(third.error.unwrap().code, "BUSY");
    assert_eq!(h.host.asks().len(), 2, "第三张不弹");
    // 另一条连接不受影响
    let (other, _) = h.connection("Codex");
    let other_call = tokio::spawn(async move { call(&other, "game.act", act_args()).await });
    for _ in 0..100 {
        if h.host.asks().len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(h.host.asks().len(), 3);
    for task in waiting {
        task.abort();
    }
    other_call.abort();
    // 没法问玩家：按没回答算
    let h2 = H::new(ServiceLimits::default()).await;
    h2.host
        .set_player(FakePlayer::Answers(AskAnswer::NobodyToAsk));
    let (c2, _) = h2.connection("Claude Code");
    let (why, message) = denied(&call(&c2, "game.act", act_args()).await);
    assert_eq!(why, "no-answer");
    assert!(message.contains("没法问玩家"), "{message}");
}
