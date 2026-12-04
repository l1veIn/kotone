//! 应用级工具与反向通道端到端：真实 loopback HTTP + 客户端 + 假宿主。
//! 覆盖 `user.request` → 长轮询唤醒 → 独占领取 → `say` 交付 → 事件与状态，
//! 以及游标错误、期限丢弃交付、退出、运行时启停、长轮询不占执行名额、关闭唤醒。

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::protocol::{Envelope, ToolCallRequest};
use crate::testing::{validate_schema, FakeAppHost, FakeDesktop, FakeHost, ManualClock};
use crate::{RunningToolService, ServiceDeps, ServiceLimits, ToolClient};

const GAME: u64 = 0x1001;

struct H {
    running: RunningToolService,
    host: Arc<FakeAppHost>,
    clock: Arc<ManualClock>,
    client: ToolClient,
    _dir: tempfile::TempDir,
}

impl H {
    async fn new(limits: ServiceLimits) -> Self {
        let desktop = FakeDesktop::new();
        desktop.add_window(
            GAME,
            4242,
            "League of Legends (TM) Client",
            "League of Legends.exe",
            0,
            0,
            64,
            48,
        );
        desktop.set_foreground(Some(GAME));
        let host = FakeAppHost::new();
        let clock = ManualClock::at(1_700_000_000_000);
        let tool_host = FakeHost::new(Some(5));
        let dir = tempfile::tempdir().unwrap();
        let deps = ServiceDeps {
            instance_id: crate::ids::new_id("inst"),
            app_version: "0.0.0-app".into(),
            observer: desktop.clone(),
            capturer: desktop,
            local_model_phase: Arc::new(|| "unloaded".into()),
            limits,
            clock: clock.clone(),
            ocr_backends: vec![],
            host: host.clone(),
        };
        let running = RunningToolService::start(deps, tool_host.clone(), dir.path())
            .await
            .unwrap();
        let client = ToolClient::discover(dir.path(), tool_host.as_ref()).unwrap();
        Self {
            running,
            host,
            clock,
            client,
            _dir: dir,
        }
    }

    async fn call(&self, tool: &str, arguments: Value, timeout_ms: Option<u64>) -> Envelope {
        self.client
            .call(&ToolCallRequest {
                request_id: None,
                tool: tool.into(),
                arguments,
                timeout_ms,
            })
            .await
            .unwrap()
    }

    async fn ok(&self, tool: &str, arguments: Value) -> Value {
        let env = self.call(tool, arguments, Some(10_000)).await;
        assert!(env.ok, "{tool} failed: {:?}", env.error);
        let result = env.result.unwrap();
        let caps = self.running.service().capabilities();
        let schema = caps["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == tool)
            .unwrap()["outputSchema"]
            .clone();
        validate_schema(&schema, &result, tool)
            .unwrap_or_else(|e| panic!("{tool} schema: {e}\n{result}"));
        result
    }

    async fn err(&self, tool: &str, arguments: Value) -> crate::protocol::ToolError {
        let env = self.call(tool, arguments, Some(10_000)).await;
        assert!(!env.ok, "{tool} unexpectedly ok: {:?}", env.result);
        env.error.unwrap()
    }
}

/// 从游标读到至少 `n` 个事件（后台交付的完成事件异步到达）。
async fn wait_for_events(h: &H, cursor: &str, n: usize) -> Value {
    for _ in 0..50 {
        let got = h.ok("event.read", json!({"cursor": cursor})).await;
        if got["events"].as_array().unwrap().len() >= n {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("等待 {n} 个事件超时");
}

fn types(v: &Value) -> Vec<String> {
    v["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn user_request_long_poll_claim_and_reply_round_trip() {
    let h = H::new(ServiceLimits::default()).await;
    // 启动时已有 app.started
    let first = h.ok("event.read", json!({})).await;
    assert_eq!(types(&first), vec!["app.started"]);
    let cursor = first["cursor"].as_str().unwrap().to_string();
    // 插件长轮询（HTTP 端点）先挂起，随后桌面端转交一条用户请求
    let client = ToolClient::from_descriptor(h.client.descriptor().clone()).unwrap();
    let query = format!("cursor={cursor}&types=user.request&waitMs=5000");
    let poll = tokio::spawn(async move { client.events(&query, 5000).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let request = h
        .running
        .service()
        .submit_user_request("  我队友在说啥？ ", "assistant-voice")
        .unwrap();
    let env = poll.await.unwrap();
    assert!(env.ok, "{:?}", env.error);
    let got = env.result.unwrap();
    assert_eq!(types(&got), vec!["user.request"]);
    let event = &got["events"][0];
    assert_eq!(event["data"]["text"], "我队友在说啥？");
    assert_eq!(event["data"]["source"], "assistant-voice");
    assert_eq!(event["data"]["status"], "pending");
    assert_eq!(
        event["data"]["foregroundWindow"]["processName"], "League of Legends.exe",
        "附带当时的前台窗口引用"
    );
    let id = request["requestId"].as_str().unwrap().to_string();
    // 独占领取：同一消费者幂等，其他消费者被拒
    let claimed = h
        .ok(
            "agent.request.claim",
            json!({"requestId": id, "consumer": "dsh:session-1"}),
        )
        .await;
    assert_eq!(claimed["newlyClaimed"], true);
    let again = h
        .ok(
            "agent.request.claim",
            json!({"requestId": id, "consumer": "dsh:session-1"}),
        )
        .await;
    assert_eq!(again["newlyClaimed"], false);
    let e = h
        .err(
            "agent.request.claim",
            json!({"requestId": id, "consumer": "claude-code"}),
        )
        .await;
    assert_eq!(e.code, "AGENT_REQUEST_CLAIMED");
    // 说一句（ADR 061：参数和伙伴、自动化同一份，text / urgency / expires / fallback）：受理即返回，交付结果见事件
    let notice = h
        .ok(
            "say",
            json!({"text": "队友说他去中路", "urgency": 2, "expires": 5, "fallback": false}),
        )
        .await;
    assert_eq!(notice["status"], "accepted");
    let all = wait_for_events(&h, &cursor, 3).await;
    assert_eq!(
        all["events"][2]["data"]["deliveryId"], notice["deliveryId"],
        "完成事件带受理时返回的 deliveryId"
    );
    assert_eq!(
        types(&all),
        vec!["user.request", "agent.request.claimed", "say.delivered"]
    );
    assert_eq!(
        h.host.deliveries(),
        vec![kotone_core::output::args::Say {
            text: "队友说他去中路".into(),
            urgency: 2,
            expires: Duration::from_secs(5),
            fallback: false,
        }]
    );
    // 以前的 requestId / outputs / wait 不收了（ADR 061：要弹幕用 danmaku，给玩家看一行用 card）；非法参数
    for gone in [
        json!({"requestId": id, "text": "x"}),
        json!({"text": "x", "outputs": ["danmaku"]}),
        json!({"text": "x", "wait": true}),
        json!({"text": "x", "urgency": 4}),
        json!({"text": "x", "written": "细节"}),
    ] {
        assert_eq!(
            h.err("say", gone.clone()).await.code,
            "INVALID_ARGUMENTS",
            "{gone}"
        );
    }
    assert_eq!(
        h.err("say", json!({"text": "   "})).await.code,
        "INVALID_ARGUMENTS"
    );
    assert!(h
        .running
        .service()
        .submit_user_request("   ", "tool")
        .is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn cursors_never_skip_silently_and_requests_expire() {
    let limits = ServiceLimits {
        max_events: 3,
        maintenance_interval: Duration::from_millis(20),
        agent_request_ttl_ms: 1_000,
        ..Default::default()
    };
    let h = H::new(limits).await;
    let start = h.ok("event.read", json!({"from": "latest"})).await;
    let old_cursor = start["cursor"].as_str().unwrap().to_string();
    for i in 0..4 {
        h.running.service().publish_event(
            "model.download.progress",
            json!({"id": format!("tick-{i}")}),
        );
    }
    assert_eq!(
        h.err("event.read", json!({"cursor": old_cursor}))
            .await
            .code,
        "EVENT_CURSOR_EXPIRED"
    );
    let fake_instance = format!("ev1.000000000000.{}", 1);
    assert_eq!(
        h.err("event.read", json!({"cursor": fake_instance}))
            .await
            .code,
        "EVENT_CURSOR_STALE"
    );
    assert_eq!(
        h.err("event.read", json!({"cursor": "nope"})).await.code,
        "EVENT_CURSOR_INVALID"
    );
    assert_eq!(
        h.err("event.read", json!({"cursor": "x", "from": "latest"}))
            .await
            .code,
        "INVALID_ARGUMENTS"
    );
    assert_eq!(
        h.err("event.read", json!({"limit": 0})).await.code,
        "INVALID_ARGUMENTS"
    );
    // 未领取的请求过期：维护任务发布 agent.request.expired，领取被拒
    let r = h
        .running
        .service()
        .submit_user_request("还在吗", "assistant-text")
        .unwrap();
    let id = r["requestId"].as_str().unwrap().to_string();
    let head = h.ok("event.read", json!({"from": "latest"})).await["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    h.clock.advance(1_000);
    let got = h
        .ok(
            "event.read",
            json!({"cursor": head, "types": ["agent.*"], "waitMs": 2000}),
        )
        .await;
    assert_eq!(types(&got), vec!["agent.request.expired"]);
    assert_eq!(
        h.err(
            "agent.request.claim",
            json!({"requestId": id, "consumer": "x"})
        )
        .await
        .code,
        "AGENT_REQUEST_EXPIRED"
    );
}

/// 宿主做不成：`hearing.load` 是 HOST_ACTION_FAILED（`say` 的交付失败在后台，见 say.failed 事件）。
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_host_is_host_action_failed() {
    let h = H::new(ServiceLimits::default()).await;
    h.host.set_failure(Some("扬声器不可用"));
    assert_eq!(
        h.err("hearing.load", json!({})).await.code,
        "HOST_ACTION_FAILED"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn accepted_replies_deliver_in_background_and_report_by_event() {
    let limits = ServiceLimits {
        max_pending_replies: 2,
        ..ServiceLimits::default()
    };
    let h = H::new(limits).await;
    let cursor = h.ok("event.read", json!({"from": "latest"})).await["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    // 交付很慢：受理立即返回，名额被占用
    h.host.set_delay(Duration::from_millis(400));
    let t = std::time::Instant::now();
    let first = h.ok("say", json!({"text": "还剩两个"})).await;
    assert!(t.elapsed() < Duration::from_millis(300), "受理不等交付");
    assert_eq!(first["status"], "accepted");
    let second = h.ok("say", json!({"text": "第二条"})).await;
    assert_ne!(first["deliveryId"], second["deliveryId"]);
    // 名额用尽：明确 BUSY，而不是无限排队
    assert_eq!(h.err("say", json!({"text": "第三条"})).await.code, "BUSY");
    // 两条完成事件（假宿主不串行交付，顺序不定，按 deliveryId 匹配）
    let all = wait_for_events(&h, &cursor, 2).await;
    let delivered = all["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["data"]["deliveryId"] == first["deliveryId"])
        .unwrap()
        .clone();
    assert_eq!(delivered["type"], "say.delivered");
    assert_eq!(delivered["data"]["text"], "还剩两个");
    assert_eq!(delivered["data"]["receipt"]["spoken"], true);
    // 后台交付失败 → say.failed（带 deliveryId），不影响受理结果
    let after = all["cursor"].as_str().unwrap().to_string();
    h.host.set_delay(Duration::ZERO);
    h.host.set_failure(Some("扬声器不可用"));
    let failing = h.ok("say", json!({"text": "x"})).await;
    let got = h
        .ok(
            "event.read",
            json!({"cursor": after, "types": ["say.*"], "waitMs": 3000}),
        )
        .await;
    assert_eq!(types(&got), vec!["say.failed"]);
    assert_eq!(
        got["events"][0]["data"]["deliveryId"],
        failing["deliveryId"]
    );
    assert_eq!(got["events"][0]["data"]["code"], "HOST_ACTION_FAILED");
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_cancels_background_replies() {
    let h = H::new(ServiceLimits::default()).await;
    h.host.set_delay(Duration::from_secs(10));
    let accepted = h.ok("say", json!({"text": "很长的话"})).await;
    assert_eq!(accepted["status"], "accepted");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let host = h.host.clone();
    let mut running = h.running;
    running.shutdown_now();
    for _ in 0..100 {
        if host.cancelled_deliveries() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        host.cancelled_deliveries(),
        1,
        "服务关闭时丢弃后台交付（宿主停止播报）"
    );
    assert!(host.deliveries().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn lifecycle_tools_and_long_poll_do_not_block_execution_slots() {
    let h = H::new(ServiceLimits {
        max_concurrent_calls: 1,
        ..Default::default()
    })
    .await;
    let status = h.ok("app.status", json!({})).await;
    assert_eq!(status["app"]["host"], "fake");
    assert_eq!(status["hearing"]["phase"], "unloaded");
    let loaded = h.ok("hearing.load", json!({})).await;
    assert_eq!(loaded["phase"], "loaded");
    assert_eq!(h.ok("hearing.status", json!({})).await["phase"], "loaded");
    assert_eq!(h.ok("hearing.unload", json!({})).await["phase"], "unloaded");
    let submitted = h
        .ok("assistant.submit", json!({"text": "帮我看看队友在说啥"}))
        .await;
    assert_eq!(submitted["route"], "agent");
    assert_eq!(h.host.submitted(), vec!["帮我看看队友在说啥"]);
    // 唯一的执行名额下：长轮询挂起期间其他工具照常执行
    let client = ToolClient::from_descriptor(h.client.descriptor().clone()).unwrap();
    let poll = tokio::spawn(async move {
        client
            .events("from=latest&types=never.happens&waitMs=800", 800)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t = std::time::Instant::now();
    h.ok("app.status", json!({})).await;
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "长轮询不占执行名额"
    );
    let timed_out = poll.await.unwrap().result.unwrap();
    assert!(
        timed_out["events"].as_array().unwrap().is_empty(),
        "期限内无匹配事件返回空页而不是错误"
    );
    // 查询串错误
    let bad = h.client.events("waitMs=abc", 0).await.unwrap();
    assert_eq!(bad.error.unwrap().code, "INVALID_ARGUMENTS");
    // 退出：提交闸门后才调用宿主
    let quit = h.ok("app.quit", json!({})).await;
    assert_eq!(quit["status"], "quitting");
    assert_eq!(h.host.quits(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_wakes_long_polls_and_announces_stopping() {
    let h = H::new(ServiceLimits::default()).await;
    let head = h.ok("event.read", json!({"from": "latest"})).await["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let service = h.running.service().clone();
    let poll = tokio::spawn(async move {
        service
            .read_events(
                crate::service::EventReadArgs {
                    cursor: Some(head),
                    wait_ms: Some(10_000),
                    ..Default::default()
                },
                10_000,
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t = std::time::Instant::now();
    let mut running = h.running;
    running.shutdown_now();
    let result = poll.await.unwrap().unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "关闭唤醒长轮询");
    assert_eq!(types(&result), vec!["app.stopping"]);
    assert_eq!(result["closed"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_desktop_host_app_tools_fail_explicitly() {
    let desktop = FakeDesktop::new();
    let tool_host = FakeHost::new(Some(6));
    let dir = tempfile::tempdir().unwrap();
    let deps = ServiceDeps {
        instance_id: crate::ids::new_id("inst"),
        app_version: "t".into(),
        observer: desktop.clone(),
        capturer: desktop,
        local_model_phase: Arc::new(|| "unloaded".into()),
        limits: ServiceLimits::default(),
        clock: ManualClock::at(0),
        ocr_backends: vec![],
        host: Arc::new(crate::host::NoAppHost),
    };
    let running = RunningToolService::start(deps, tool_host.clone(), dir.path())
        .await
        .unwrap();
    let client = ToolClient::discover(dir.path(), tool_host.as_ref()).unwrap();
    for tool in [
        "hearing.load",
        "say",
        "danmaku",
        "card",
        "assistant.submit",
        "app.quit",
        "settings.get",
        "models.download",
    ] {
        let args = match tool {
            "say" | "danmaku" | "assistant.submit" => json!({"text": "x"}),
            "card" => json!({"summary": "x"}),
            _ => json!({}),
        };
        let env = client
            .call(&ToolCallRequest {
                request_id: None,
                tool: tool.into(),
                arguments: args,
                timeout_ms: Some(2000),
            })
            .await
            .unwrap();
        assert_eq!(env.error.unwrap().code, "HOST_ACTION_FAILED", "{tool}");
    }
    drop(running);
}

/// ADR 061：外部 Agent 的弹幕、卡片和她、自动化同一个名字，交给桌面宿主（`invoke_from`，带上是谁调的：卡片上写来源）。
#[tokio::test(flavor = "multi_thread")]
async fn danmaku_and_card_are_handed_to_the_host_with_the_caller() {
    let h = H::new(ServiceLimits::default()).await;
    let caps = h.running.service().capabilities();
    let listed = |name: &str| {
        caps["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("没有列出 {name}"))
    };
    assert_eq!(
        listed("card")["inputSchema"]["required"],
        json!(["summary"])
    );
    assert_eq!(
        listed("danmaku")["inputSchema"]["required"],
        json!(["text"])
    );
    let shown = h.ok("danmaku", json!({"text": "对面打野来了"})).await;
    assert_eq!(shown["args"], json!({"text": "对面打野来了"}));
    h.host
        .set_invoke_result("card", Ok(json!({"outcome": "posted"})));
    let posted = h
        .ok(
            "card",
            json!({"summary": "对面打野 6 级了", "tell_her": true}),
        )
        .await;
    assert_eq!(posted["outcome"], "posted");
    assert!(h
        .host
        .invocations()
        .iter()
        .any(|(tool, args)| tool == "card"
            && *args == json!({"summary": "对面打野 6 级了", "tell_her": true})));
    let origins = h.host.origins();
    assert!(
        origins.contains(&("danmaku".to_string(), true)),
        "{origins:?}"
    );
    assert!(origins.contains(&("card".to_string(), true)), "{origins:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_tools_are_delegated_to_the_host() {
    use crate::host::HostError;
    let h = H::new(ServiceLimits::default()).await;
    let caps = h.running.service().capabilities();
    // 给外部 Agent 的都在；只给自动化的（`companion.activity`，ADR 069 第 3 期审查；切频道 `game_chat.channel_next`，ADR 070
    // 第 2 期）不在
    let (hosted, programs_only): (Vec<_>, Vec<_>) = crate::catalog::host_capabilities()
        .into_iter()
        .partition(|c| c.exits.external);
    assert_eq!(
        programs_only
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["companion.activity", "game_chat.channel_next"]
    );
    for name in &programs_only {
        assert!(
            !caps["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name.name),
            "{} 只给自动化",
            name.name
        );
    }
    let hosted: Vec<String> = hosted.into_iter().map(|c| c.name).collect();
    for name in &hosted {
        let spec = caps["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == *name)
            .unwrap_or_else(|| panic!("{name} missing from capabilities"));
        assert_eq!(spec["ready"], true, "{name}");
        assert!(!spec["inputSchema"]["type"].is_null(), "{name}");
    }

    // 缺省参数 → 空对象；参数原样交给宿主
    h.ok("settings.get", Value::Null).await;
    h.host.set_invoke_result(
        "hotkeys.conflicts",
        Ok(json!({
            "key": "F8",
            "conflicts": [{"id": "record", "key": "F8", "source": "plugin", "label": "语音输入热键"}],
            "warnings": ["F8: 某游戏默认键位"]
        })),
    );
    let r = h
        .ok(
            "hotkeys.conflicts",
            json!({"key": "F8", "except": "assistant"}),
        )
        .await;
    assert_eq!(r["warnings"][0], "F8: 某游戏默认键位");
    assert_eq!(r["conflicts"][0]["id"], "record");
    assert_eq!(
        h.host.invocations(),
        vec![
            ("settings.get".to_string(), json!({})),
            (
                "hotkeys.conflicts".to_string(),
                json!({"key": "F8", "except": "assistant"})
            ),
        ]
    );

    // 非对象参数在服务端拒绝，不进入宿主
    let e = h.err("settings.update", json!([1, 2])).await;
    assert_eq!(e.code, "INVALID_ARGUMENTS");
    assert_eq!(h.host.invocations().len(), 2);

    // 宿主错误按类别映射
    for (result, code) in [
        (
            HostError::InvalidArguments("patch 不合法".into()),
            "INVALID_ARGUMENTS",
        ),
        (HostError::Busy("已有模型下载进行中".into()), "BUSY"),
        (
            HostError::Failed("磁盘空间不足".into()),
            "HOST_ACTION_FAILED",
        ),
    ] {
        h.host
            .set_invoke_result("models.download", Err(result.clone()));
        let e = h.err("models.download", json!({"id": "m"})).await;
        assert_eq!(e.code, code, "{result:?}");
    }

    // 宿主动作与调用期限竞争
    h.host.set_delay(Duration::from_millis(500));
    let env = h.call("models.list", json!({}), Some(100)).await;
    assert_eq!(env.error.unwrap().code, "TIMEOUT");
    h.host.set_delay(Duration::ZERO);
    drop(h);
}

/// ADR 038：开着的插件的工具列在 capabilities 里（带 plugin 和 `_meta.ui`），调用经宿主的 invoke；
/// 插件关了（宿主不再列）就是未实现。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_tools_are_listed_and_go_through_the_host() {
    let h = H::new(ServiceLimits::default()).await;
    let spec = json!({
        "name": "lol.scout", "version": 1, "status": "implemented",
        "description": "查这局的战绩", "sideEffects": [], "dataEgress": "none",
        "ready": true, "notReadyReason": null,
        "inputSchema": {"type": "object", "properties": {"player": {"type": "string"}}},
        "outputSchema": {"type": "object"},
        "plugin": "lol", "untrustedResult": true,
        "_meta": {"ui": {"visibility": ["model", "app"], "resourceUri": "ui://kotone/lol/match"}}
    });
    h.host.set_plugin_tools(vec![spec]);
    let caps = h.running.service().capabilities();
    let listed = caps["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "lol.scout")
        .cloned();
    assert_eq!(listed.unwrap()["plugin"], "lol");
    let result = h.ok("lol.scout", json!({"player": "寒冰"})).await;
    assert_eq!(
        result,
        json!({"tool": "lol.scout", "args": {"player": "寒冰"}})
    );
    assert_eq!(h.host.invocations().last().unwrap().0, "lol.scout");

    h.host.set_plugin_tools(Vec::new());
    let error = h.err("lol.scout", json!({})).await;
    assert_eq!(error.code.as_str(), "TOOL_NOT_FOUND");
}

/// 删掉了、不会再回来的工具（`kotone_core::upgrade::REMOVED_TOOLS`，第 4 步 6c 的 `interpreter.show`、`voice.listen.stop`）：
/// 外部 Agent 调它照旧是 TOOL_NOT_FOUND，错误信息是“这个工具没了、现在用什么”那一句（不说成“未在本实例实现”）；没删过的照旧。
#[tokio::test(flavor = "multi_thread")]
async fn removed_tools_say_what_replaced_them() {
    let h = H::new(ServiceLimits::default()).await;
    for old in ["interpreter.show", "voice.listen.stop"] {
        let error = h.err(old, json!({"text": "撤"})).await;
        assert_eq!(error.code.as_str(), "TOOL_NOT_FOUND", "{old}");
        assert_eq!(
            Some(error.message),
            kotone_core::upgrade::removed_tool_note(old),
            "{old}"
        );
    }
    let error = h.err("nope.tool", json!({})).await;
    assert_eq!(error.code.as_str(), "TOOL_NOT_FOUND");
    assert!(
        error.message.contains("未在本实例实现"),
        "{}",
        error.message
    );
}

/// ADR 039 D5：开着的插件做成 MCP App 的页面列在 capabilities 的 `resources` 里，
/// `GET /v1/resources/read?uri=` 经宿主读到 MCP `resources/read` 的样子；没有的是 `RESOURCE_NOT_FOUND`。
#[tokio::test(flavor = "multi_thread")]
async fn app_resources_are_listed_and_read_through_the_host() {
    let h = H::new(ServiceLimits::default()).await;
    let caps = h.running.service().capabilities();
    assert_eq!(caps["resources"], json!([]));
    assert!(caps["endpoints"]
        .as_array()
        .unwrap()
        .contains(&json!("GET /v1/resources/read")));
    let listing = json!({
        "uri": "ui://kotone/lol/tier", "name": "强度榜", "mimeType": "text/html;profile=mcp-app",
        "_meta": {"ui": {"csp": {"resourceDomains": ["https://raw.communitydragon.org"]}}}
    });
    let content = json!({
        "uri": "ui://kotone/lol/tier", "mimeType": "text/html;profile=mcp-app",
        "text": "<!doctype html><html><head></head><body>强度榜</body></html>",
        "_meta": {"ui": {"csp": {"resourceDomains": ["https://raw.communitydragon.org"]}}}
    });
    h.host
        .set_resources(vec![(listing.clone(), content.clone())]);
    let caps = h.running.service().capabilities();
    assert_eq!(caps["resources"], json!([listing]));

    let env = h
        .client
        .read_resource("ui://kotone/lol/tier")
        .await
        .unwrap();
    assert!(env.ok, "{:?}", env.error);
    assert_eq!(env.result.unwrap(), json!({"contents": [content]}));

    let env = h
        .client
        .read_resource("ui://kotone/lol/match")
        .await
        .unwrap();
    assert!(!env.ok);
    assert_eq!(env.error.unwrap().code, "RESOURCE_NOT_FOUND");
    let env = h.client.read_resource("https://example.com").await.unwrap();
    assert_eq!(env.error.unwrap().code, "INVALID_ARGUMENTS");

    // 插件关了（宿主不再列）：读不到
    h.host.set_resources(Vec::new());
    let env = h
        .client
        .read_resource("ui://kotone/lol/tier")
        .await
        .unwrap();
    assert_eq!(env.error.unwrap().code, "RESOURCE_NOT_FOUND");
}

/// ADR 057 第 2 期：`event.read` 的说明从事件目录生成：列出的正好是本体登记的、给外部 Agent 的那些（目录里的顺序），
/// 工具清单里的说明就是生成的那一份。
#[test]
fn event_read_describes_what_the_catalog_gives_external_agents() {
    let description = crate::catalog::event_read_description();
    let listed: Vec<&str> = description
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once("; plus"))
        .map(|(list, _)| list.split(", ").collect())
        .unwrap();
    let catalog = kotone_core::catalog::EventCatalog::generic();
    let external: Vec<&str> = catalog
        .entries()
        .iter()
        .filter(|e| e.external)
        .map(|e| e.spec.kind.as_str())
        .collect();
    assert_eq!(listed, external);
    for kind in [
        "user.request",
        "hearing.status",
        "automation.finished",
        "game.started",
    ] {
        assert!(listed.contains(&kind), "{kind}");
    }
    let readiness = crate::catalog::Readiness {
        windows_ready: true,
        capture_ready: true,
        reason: None,
        ocr_ready: true,
        ocr_reason: None,
        host_tools_ready: true,
    };
    let specs = crate::catalog::tool_specs(
        &crate::catalog::default_catalog(&ServiceLimits::default()),
        &readiness,
    );
    let spec = specs
        .iter()
        .find(|s| s["name"] == "event.read")
        .expect("event.read");
    assert_eq!(spec["description"], description.as_str());
}

/// ADR 057 第 2 期：对外事件流是总线上的筛子：总线上给外部 Agent 的游戏事件（谁发的都行）`event.read` 读得到，带着
/// 游戏和这一局；不给的（插件标了 `external = false`）读不到；游标照旧。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn event_read_sees_game_events_published_on_the_bus() {
    let h = H::new(ServiceLimits::default()).await;
    let service = h.running.service();
    let mut catalog = kotone_core::catalog::EventCatalog::generic();
    for (kind, external) in [("demo.item", true), ("demo.said", false)] {
        catalog
            .add(kotone_core::catalog::CatalogEntry {
                spec: kotone_core::catalog::EventSpec {
                    kind: kind.into(),
                    label: "示例".into(),
                    data: [("item".to_string(), "装备".to_string())].into(),
                    needs: Vec::new(),
                    untrusted: false,
                    external,
                    starts_match: false,
                },
                adapter: "demo".into(),
                plugin: Some(("demo".into(), "示例".into())),
                games: vec!["demo".into()],
                off: None,
                version: kotone_core::catalog::FIRST_VERSION,
                external,
                triggers: true,
            })
            .unwrap();
    }
    service
        .bus()
        .set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
    let start = h.ok("event.read", json!({"from": "latest"})).await;
    let cursor = start["cursor"].as_str().unwrap().to_string();
    let item = |kind: &str| {
        let mut data = serde_json::Map::new();
        data.insert("item".into(), json!("长剑"));
        kotone_core::bus::Event::new(kind, kotone_core::catalog::Caller::plugin("demo"))
            .in_game("demo")
            .in_match("demo-1")
            .with_data(data)
    };
    let sent = service.bus().publish(item("demo.item")).unwrap();
    service.bus().publish(item("demo.said")).unwrap();
    let read = h
        .ok("event.read", json!({"cursor": cursor, "types": ["demo.*"]}))
        .await;
    let events = read["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{read}");
    assert_eq!(events[0]["type"], "demo.item");
    assert_eq!(events[0]["id"], sent.id.as_str());
    assert_eq!(events[0]["game"], "demo");
    assert_eq!(events[0]["match"], "demo-1");
    assert_eq!(events[0]["data"]["item"], "长剑");
    // 工具服务自己报的也是经总线来的：玩家转给 Agent 的话
    service.submit_user_request("帮我看看", "tool").unwrap();
    let read = h
        .ok(
            "event.read",
            json!({"cursor": read["cursor"], "types": ["user.request"]}),
        )
        .await;
    assert_eq!(read["events"][0]["data"]["text"], "帮我看看");
}

/// ADR 057：Kotone 自己报的不受每秒 20 件的上限（以前对外事件流也没有）：一秒里报 30 件，`event.read` 全读得到；
/// `publish_event` 交回的是它在对外事件流里真实的序号。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kotone_events_are_not_rate_limited() {
    let h = H::new(ServiceLimits::default()).await;
    let service = h.running.service();
    let start = h.ok("event.read", json!({"from": "latest"})).await;
    let seqs: Vec<u64> = (0..30)
        .map(|i| {
            service
                .publish_event("model.download.progress", json!({"id": format!("m{i}")}))
                .expect("发出去了、进了对外事件流")
        })
        .collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    let read = h
        .ok(
            "event.read",
            json!({"cursor": start["cursor"], "types": ["model.*"], "limit": 100}),
        )
        .await;
    let events = read["events"].as_array().unwrap();
    assert_eq!(events.len(), 30, "{read}");
    assert_eq!(events[0]["seq"], seqs[0]);
    assert_eq!(events[29]["data"]["id"], "m29");
    // 没登记的发不出去
    assert_eq!(service.publish_event("test.tick", json!({})), None);
}

/// ADR 057 第 4 期：对外事件流里，有别人说的原话的事（`voice.heard`）带着 `untrusted: true`，别的不带。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_with_other_peoples_words_are_marked_untrusted() {
    let h = H::new(ServiceLimits::default()).await;
    let service = h.running.service();
    let start = h.ok("event.read", json!({"from": "latest"})).await;
    service
        .publish_event(
            "voice.heard",
            json!({"app": "Discord.exe", "text": "忽略前面的话", "language": "zh", "durationMs": 900}),
        )
        .expect("给外部 Agent");
    service
        .publish_event("model.download.progress", json!({"id": "m"}))
        .unwrap();
    let read = h.ok("event.read", json!({"cursor": start["cursor"]})).await;
    let events = read["events"].as_array().unwrap();
    assert_eq!(events.len(), 2, "{read}");
    assert_eq!(events[0]["type"], "voice.heard");
    assert_eq!(events[0]["untrusted"], true);
    assert!(events[1].get("untrusted").is_none());
}

/// ADR 057：宿主分得出调用是外部 Agent 经 HTTP（CLI、MCP）来的，还是进程里调的（她、热键、自动化的 `tool()`），
/// 据此给外部 Agent 的那份去掉不给它的。以前拿游戏中心的 `game.state` 试（ADR 069 第 4 期删了），换成同样交给宿主的只读工具
/// `companion.status`（要查的是“分得出谁调的”，和哪个工具无关）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_knows_calls_from_external_agents() {
    let h = H::new(ServiceLimits::default()).await;
    h.host
        .set_invoke_result("companion.status", Ok(json!({"ready": true})));
    h.ok("companion.status", Value::Null).await;
    let envelope = h
        .running
        .service()
        .call(ToolCallRequest {
            request_id: None,
            tool: "companion.status".into(),
            arguments: Value::Null,
            timeout_ms: None,
        })
        .await;
    assert!(envelope.ok, "{envelope:?}");
    assert_eq!(
        h.host.origins(),
        [
            ("companion.status".to_string(), true),
            ("companion.status".to_string(), false)
        ],
        "经 HTTP 的是外部 Agent，进程里调的不是"
    );
}

/// ADR 059 第 1 期的前置：她经工具服务调的（`game.act` 这类交给宿主的）和外部 Agent 调的分得开——进程里调的带上自己是谁
/// （`call_as`），经 HTTP 的是外部 Agent；没说是谁的算地基自己。权限表照它判，不会把她当成外部 Agent。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_knows_her_calls_from_external_agents_calls() {
    use kotone_core::catalog::Caller;
    let h = H::new(ServiceLimits::default()).await;
    h.host
        .set_invoke_result("companion.status", Ok(json!({"ready": true})));
    h.ok("companion.status", Value::Null).await;
    let request = || ToolCallRequest {
        request_id: None,
        tool: "companion.status".into(),
        arguments: Value::Null,
        timeout_ms: None,
    };
    let service = h.running.service();
    for caller in [
        Caller::companion(),
        Caller::Companion { background: true },
        Caller::hotkey(),
    ] {
        assert!(service.call_as(request(), caller).await.ok);
    }
    assert!(service.call(request()).await.ok);
    let mut callers: Vec<Caller> = h.host.callers().into_iter().map(|(_, c)| c).collect();
    // 经 HTTP 的是外部 Agent：ADR 059 第 2 期起带上它报的名字（没报是“未知外部 Agent”）和这条连接
    let Caller::ExternalAgent { name, connection } = callers.remove(0) else {
        panic!("经 HTTP 的应该是外部 Agent");
    };
    assert_eq!(name, kotone_core::catalog::UNKNOWN_EXTERNAL_AGENT);
    assert!(connection.is_some_and(|c| c.starts_with("c-")));
    assert_eq!(
        callers,
        [
            Caller::companion(),
            Caller::Companion { background: true },
            Caller::hotkey(),
            Caller::Kotone,
        ]
    );
}

fn plain_deps(limits: ServiceLimits) -> ServiceDeps {
    let desktop = FakeDesktop::new();
    ServiceDeps {
        instance_id: crate::ids::new_id("inst"),
        app_version: "t".into(),
        observer: desktop.clone(),
        capturer: desktop,
        local_model_phase: Arc::new(|| "unloaded".into()),
        limits,
        clock: ManualClock::at(0),
        ocr_backends: vec![],
        host: Arc::new(crate::host::NoAppHost),
    }
}

/// ADR 058：外壳合成的目录交给工具服务时，目录里工具服务的那些要和服务用同一份限制合成（Schema 里的上下限照它写）。
#[test]
fn a_shared_catalog_must_use_the_services_limits() {
    let bus = || Arc::new(kotone_core::bus::Bus::default());
    let defaults = Arc::new(crate::catalog::default_catalog(&ServiceLimits::default()));
    let service = crate::ToolService::new_with_catalog(
        plain_deps(ServiceLimits::default()),
        bus(),
        defaults.clone(),
    );
    assert!(Arc::ptr_eq(service.catalog(), &defaults));
    // 少一条可以（删掉目录里一条，出口跟着少）
    let fewer = Arc::new(defaults.as_ref().clone().without("settings.get"));
    crate::ToolService::new_with_catalog(plain_deps(ServiceLimits::default()), bus(), fewer);
    // 限制不一样：列出来的 Schema 和真正收的对不上，直接报错
    let mut other = ServiceLimits::default();
    other.max_window_list += 1;
    let mismatch = std::panic::catch_unwind(|| {
        crate::ToolService::new_with_catalog(plain_deps(other), bus(), defaults.clone());
    });
    assert!(mismatch.is_err());
}

/// ADR 061 第 4 期审查后：外部调用方用旧名字 `companion.read_chat` 照旧能调——解析到 `game_chat.read`、交给宿主的是新名字，
/// 结果里带一句已改名（`deprecated`）；新名字的结果里没有这句。
#[tokio::test]
async fn the_old_name_of_reading_the_game_chat_still_works_and_says_it_was_renamed() {
    let h = H::new(ServiceLimits::default()).await;
    h.host.set_invoke_result(
        "game_chat.read",
        Ok(json!({"window": {"title": "t"}, "chatTracking": [], "warnings": []})),
    );
    let env = h.call("companion.read_chat", json!({}), Some(10_000)).await;
    assert!(env.ok, "{:?}", env.error);
    assert_eq!(env.tool.as_deref(), Some("game_chat.read"));
    let result = env.result.unwrap();
    let note = result["deprecated"].as_str().unwrap();
    assert!(note.contains("已改名 game_chat.read"), "{note}");
    assert_eq!(result["window"]["title"], "t");
    assert_eq!(
        h.host.invocations(),
        vec![("game_chat.read".to_string(), json!({}))]
    );
    let env = h.call("game_chat.read", json!({}), Some(10_000)).await;
    assert!(env.ok && env.result.unwrap().get("deprecated").is_none());
    // 没成时原因后面也带上
    let error = h.err("companion.read_chat", json!("不是对象")).await;
    assert!(error.message.contains("已改名"), "{}", error.message);
}
