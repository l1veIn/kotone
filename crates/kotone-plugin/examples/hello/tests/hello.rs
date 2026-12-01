//! hello 自己的测试：用假宿主（`kotone-plugin` 的 `testing` 特性），不起 Kotone。
//! 在真宿主里两种方式各跑一遍的测试在 `crates/kotone-plugin/tests/hello.rs`。

use kotone_plugin::bridge::KeyAction;
use kotone_plugin::testing::{Fake, FakeHost, Lent};
use serde_json::json;

async fn host() -> FakeHost {
    FakeHost::start_with(
        hello::server(),
        Fake {
            foreground: Some("hello-game.exe".into()),
            ..Fake::default()
        },
    )
    .await
    .expect("hello 装得上")
}

/// 打招呼：回一句话，发一件登记过的事，整块写状态；日志记一笔。
#[tokio::test]
async fn greet_emits_an_event_and_writes_state() {
    let host = host().await;
    let out = host
        .call_tool("hello.greet", json!({"name": "琴音"}))
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.text, "你好，琴音！", "招呼语取设置 greeting 的默认值");
    assert_eq!(out.structured.as_ref().unwrap()["count"], 1);
    host.call_tool("hello.greet", json!({"name": "玩家"}))
        .await
        .unwrap();
    let events = host.events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].event, "hello.greeted");
    assert_eq!(events[0].data, json!({"name": "琴音", "count": 1}));
    assert_eq!(events[1].data, json!({"name": "玩家", "count": 2}));
    assert_eq!(host.state(), Some(json!({"greetings": 2, "last": "玩家"})));
    // 打招呼的那条日志是 info：和 Kotone 一样只收 warning 以上，所以没有
    assert!(host.logs().is_empty(), "{:?}", host.logs());
    // 参数不对：SDK 先按 input_schema 查，插件说没做成
    let bad = host.call_tool("hello.greet", json!({})).await.unwrap();
    assert!(bad.is_error);
    assert!(host.refused().is_empty(), "{:?}", host.refused());
    host.close().await;
}

/// 卡片和侧栏小页面的资源读得到（MCP App 的 HTML）；清单也在 `kotone://manifest`。
#[tokio::test]
async fn the_card_and_the_manifest_are_readable() {
    let host = host().await;
    let card = host.read_resource(hello::CARD).await.unwrap();
    assert_eq!(card.mime_type.as_deref(), Some("text/html;profile=mcp-app"));
    assert!(card.text.contains("ui/notifications/tool-result"));
    assert!(!card.text.contains("http"), "卡片不连任何网址");
    // 侧栏小页面（清单 `[sidebar]`，ADR 066 第 3 期）
    let mini = host.read_resource(hello::SIDEBAR).await.unwrap();
    assert_eq!(mini.mime_type.as_deref(), Some("text/html;profile=mcp-app"));
    assert!(mini.text.contains("ui/initialize") && mini.text.contains("hello.greet"));
    assert!(!mini.text.contains("http"), "侧栏小页面不连任何网址");
    let manifest = host.read_resource("kotone://manifest").await.unwrap();
    let parsed = kotone_plugin::Manifest::from_json(&manifest.text).unwrap();
    assert_eq!(parsed.id, "hello");
    assert_eq!(
        parsed.sidebar.map(|s| s.uri).as_deref(),
        Some(hello::SIDEBAR)
    );
    assert!(host.read_resource("ui://hello/nope").await.is_err());
    host.close().await;
}

/// 入口方法：经入口回调借来的假原语打字、按键；回调外调它说不行。
#[tokio::test]
async fn the_chat_method_types_each_line_with_lent_primitives() {
    let host = host().await;
    let out = host
        .call_method(
            "hello.chat",
            json!({"text": "gg\nwp", "lines": ["gg", "wp"], "channel": "all", "send": true}),
        )
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.structured.as_ref().unwrap()["sentLines"], 2);
    let press = |keys: &str| Lent::Key {
        keys: keys.into(),
        action: KeyAction::Press,
    };
    let typed = |text: &str| Lent::Type { text: text.into() };
    assert_eq!(
        host.lent(),
        [
            Lent::Foreground,
            press("Enter"),
            typed("gg"),
            press("Enter"),
            press("Enter"),
            typed("wp"),
            press("Enter"),
        ]
    );
    // send = false：只打进聊天框
    host.clear();
    host.call_method("hello.chat", json!({"lines": ["gg"], "send": false}))
        .await
        .unwrap();
    assert_eq!(host.lent(), [Lent::Foreground, press("Enter"), typed("gg")]);
    // 不是入口回调：没有借出的原语
    let direct = host
        .call_tool("hello.send_chat", json!({"lines": ["gg"]}))
        .await
        .unwrap();
    assert!(direct.is_error);
    assert!(direct.text.contains("入口回调"), "{}", direct.text);
    host.close().await;
}

/// 玩家按“停下”：hello 停掉手上的事，记一笔日志。
#[tokio::test]
async fn stop_reaches_the_plugin() {
    let host = host().await;
    host.stop("玩家按了停下").await;
    let start = std::time::Instant::now();
    while !host
        .logs()
        .iter()
        .any(|l| l.message == "停下了：玩家按了停下")
    {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            host.logs()
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    host.close().await;
}

/// 插件只依赖插件桥：hello 的依赖里没有 Kotone 本体（锚点文件夹规矩 2）。
#[test]
fn hello_depends_on_the_bridge_only() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    for line in text.lines() {
        let name = line.split(['=', '.', ' ']).next().unwrap_or_default();
        if name.starts_with("kotone") {
            assert_eq!(name, "kotone-plugin", "hello 只依赖 kotone-plugin：{line}");
        }
    }
    let lock = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../../Cargo.lock"
    ))
    .unwrap();
    // Cargo.lock 里 hello 的依赖表
    let entry = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"hello\""))
        .expect("Cargo.lock 里有 hello");
    assert!(entry.contains("\"kotone-plugin\""), "{entry}");
    assert!(!entry.contains("\"kotone-core\""), "{entry}");
}

/// 设置（ADR 066 第 2 期）：招呼语、语气取现在的设置；改了收到 `settings_changed`；保存前测试口令是 wrong 就不行；
/// 平时口令是 expired 报失效；第 1 版（布尔 formal）存着的先迁成第 2 版（tone）。
#[tokio::test]
async fn settings_are_read_tested_and_migrated() {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};
    let host = FakeHost::start_with(
        hello::server(),
        Fake {
            settings: json!({"formal": true, "greeting": "嗨"})
                .as_object()
                .cloned()
                .unwrap(),
            settings_version: 1,
            secrets: BTreeMap::from([("token".to_string(), "expired".to_string())]),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let (stored, version) = host.stored_settings();
    assert_eq!(version, 2);
    assert_eq!(
        stored,
        *json!({"tone": "正式", "greeting": "嗨"})
            .as_object()
            .unwrap()
    );
    let out = host
        .call_tool("hello.greet", json!({"name": "琴音"}))
        .await
        .unwrap();
    assert_eq!(out.text, "嗨，琴音。");

    // 保存前测试：wrong 不行，别的行（没改口令时看存着的）
    let values = json!({"greeting": "嗨", "tone": "随意"})
        .as_object()
        .cloned()
        .unwrap();
    let wrong = BTreeMap::from([("token".to_string(), Some("wrong".to_string()))]);
    assert!(
        host.test_settings(values.clone(), wrong)
            .await
            .unwrap()
            .is_error
    );
    assert!(
        !host
            .test_settings(values, BTreeMap::new())
            .await
            .unwrap()
            .is_error
    );

    // 平时调到、口令过期：报失效
    let checked = host
        .call_tool("hello.check_token", json!({}))
        .await
        .unwrap();
    assert!(checked.is_error);
    assert_eq!(
        host.invalid_settings().get("token"),
        Some(&Some("口令过期了".to_string()))
    );

    // 改了设置：插件读一遍、记进状态；存了新口令就不算失效
    host.set_settings(
        json!({"tone": "随意"}).as_object().cloned().unwrap(),
        BTreeMap::from([("token".to_string(), Some("fresh".to_string()))]),
    )
    .await;
    let start = Instant::now();
    while host
        .state()
        .and_then(|s| s.get("settings").cloned())
        .is_none()
    {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "没收到 settings_changed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        host.state().unwrap()["settings"],
        json!({"changed": ["tone", "token"], "greeting": "嗨", "tone": "随意"})
    );
    assert!(host.invalid_settings().is_empty());
    assert!(host.refused().is_empty(), "{:?}", host.refused());
    host.close().await;
}
