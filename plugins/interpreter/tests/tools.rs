//! 同传插件（第 4 步 6a 走插件桥）经假宿主调：假宿主不录音，测试替声音“说一句”（`FakeHost::hear`）。
//!
//! - 听程序：`speaker.start` → `speaker.read` 拿到原文、语种、程序，每句发 `interpreter.heard`（清单里标不可信、不给外部 Agent）；
//! - 听麦克风：`mic.start` → `mic.read`；玩家按着呼叫键 / 说话键时这几句不收；
//! - `read` 长轮询：一有新句子马上返回，没有就等到 `waitMs`；`stop` 以后不再收、宿主那边也停了（不写 `session` 停全部）；
//!   插件被关了录音停；
//! - 宿主停了一路（本地语音识别停了）读到 `ended`；没人读的一路过一会儿自己停；
//! - 在听什么写进状态表，`interpreter.status` 回的就是它；
//! - 旧的：`interpreter.show` 交出要外壳推的那一条和要外壳报的 `interpreter.line`（搬上桥以前 `src/pushes.rs` 的
//!   `the_show_tool_pushes_reports_and_answers` 插件这一半），页面的开始 / 停止交出要外壳替玩家说的那一句。

use std::time::{Duration, Instant};

use kotone_plugin::bridge::ListenSource;
use kotone_plugin::testing::{Fake, FakeHost};
use kotone_plugin_interpreter as interpreter;
use serde_json::{json, Value};

/// 内置插件；宿主照外壳给同传的副作用标记放行开始听：`speaker.start` 标 `listens-to-game-audio`、`mic.start` 标
/// `listens-to-microphone`（外壳 `plugins/host/builtin.rs` 的同传那一行，`interpreter_tests.rs` 锁着）。
fn builtin() -> Fake {
    Fake {
        builtin: true,
        listen_tools: vec![
            (
                interpreter::TOOL_SPEAKER_START.into(),
                ListenSource::Speaker,
            ),
            (interpreter::TOOL_MIC_START.into(), ListenSource::Mic),
        ],
        ..Fake::default()
    }
}

async fn start() -> FakeHost {
    FakeHost::start_with(interpreter::server(), builtin())
        .await
        .unwrap()
}

async fn call(host: &FakeHost, tool: &str, args: Value) -> Value {
    let out = host.call_tool(tool, args).await.unwrap();
    assert!(!out.is_error, "{tool}: {}", out.text);
    out.structured.unwrap()
}

async fn call_err(host: &FakeHost, tool: &str, args: Value) -> String {
    let out = host.call_tool(tool, args).await.unwrap();
    assert!(out.is_error, "{tool} 应该没做成：{:?}", out.structured);
    out.text
}

/// 等插件把事件发到 `n` 个（插件收到一句和发事件之间隔着一次桥调用）。
async fn events_at_least(host: &FakeHost, n: usize) -> Vec<kotone_plugin::testing::Emitted> {
    let start = Instant::now();
    loop {
        let events = host.events();
        if events.len() >= n {
            return events;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等不到第 {n} 件事：{events:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 听程序：开始 → 说两句 → 读到两句（原文、语种、程序，按先后）→ 每句一件 `interpreter.heard`；再读没有新的就等到 waitMs 回空的；
/// 没在听的程序的不收。
#[tokio::test]
async fn speaker_start_then_read_gets_what_was_heard() {
    let host = start().await;
    let started = call(
        &host,
        interpreter::TOOL_SPEAKER_START,
        json!({"apps": ["Discord.exe", "KOOK.exe"], "language": "en"}),
    )
    .await;
    let session = started["session"].as_str().unwrap().to_string();
    assert_eq!(started["source"], "speaker");
    assert_eq!(started["apps"], json!(["Discord.exe", "KOOK.exe"]));
    assert_eq!(started["recognizer"], "sensevoice");
    assert_eq!(started["online"], false);
    assert!(started.get("note").is_none(), "本地识别不说计费");
    assert_eq!(
        host.listening(),
        [(
            session.clone(),
            kotone_plugin::bridge::ListenSource::Speaker,
            vec!["Discord.exe".to_string(), "KOOK.exe".to_string()]
        )]
    );
    assert!(
        host.hear(&session, Some("Discord.exe"), "push mid", Some("en"))
            .await
    );
    assert!(
        host.hear(&session, Some("KOOK.exe"), "back off", None)
            .await
    );
    assert!(
        !host
            .hear(&session, Some("Steam.exe"), "not this", None)
            .await,
        "没在听的程序"
    );
    let events = events_at_least(&host, 2).await;
    let read = call(
        &host,
        interpreter::TOOL_SPEAKER_READ,
        json!({"session": session}),
    )
    .await;
    let lines = read["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 2, "{read}");
    assert_eq!(lines[0]["text"], "push mid");
    assert_eq!(lines[0]["language"], "en");
    assert_eq!(lines[0]["app"], "Discord.exe");
    assert!(lines[0]["atMs"].as_u64().unwrap() > 0);
    assert_eq!(lines[1]["text"], "back off");
    assert!(lines[1].get("language").is_none());
    assert_eq!(lines[1]["app"], "KOOK.exe");
    // 每句一件事：原文、哪一路、哪个程序、语种
    let heard: Vec<&kotone_plugin::testing::Emitted> = events
        .iter()
        .filter(|e| e.event == interpreter::EVENT_HEARD)
        .collect();
    assert_eq!(heard.len(), 2);
    assert_eq!(
        heard[0].data,
        json!({"text": "push mid", "source": "speaker", "session": session, "app": "Discord.exe", "language": "en"})
    );
    assert_eq!(
        heard[1].data,
        json!({"text": "back off", "source": "speaker", "session": session, "app": "KOOK.exe"})
    );
    assert!(heard[0].game.is_none());
    // 清单：不可信、不给外部 Agent
    let manifest = kotone_plugin::Manifest::from_toml(interpreter::MANIFEST).unwrap();
    let declared = manifest
        .events
        .iter()
        .find(|e| e.name == interpreter::EVENT_HEARD)
        .unwrap();
    assert!(declared.untrusted && !declared.external);
    // 读过了：再读没有新的，等到 waitMs 回空的
    let begun = Instant::now();
    let read = call(
        &host,
        interpreter::TOOL_SPEAKER_READ,
        json!({"session": session, "waitMs": 300}),
    )
    .await;
    assert_eq!(read["lines"], json!([]));
    assert!(begun.elapsed() >= Duration::from_millis(250), "等了 waitMs");
    // 用麦克风那个读程序的一路：说清楚用哪个
    let wrong = call_err(
        &host,
        interpreter::TOOL_MIC_READ,
        json!({"session": session}),
    )
    .await;
    assert!(wrong.contains(interpreter::TOOL_SPEAKER_READ), "{wrong}");
    host.close().await;
}

/// `read` 长轮询：没有新句子时在等，一有新的一句马上返回（不等到 waitMs）。
#[tokio::test]
async fn read_returns_as_soon_as_a_sentence_arrives() {
    let host = std::sync::Arc::new(start().await);
    let started = call(
        &host,
        interpreter::TOOL_SPEAKER_START,
        json!({"apps": ["Discord.exe"]}),
    )
    .await;
    let session = started["session"].as_str().unwrap().to_string();
    let speaker = {
        let (host, session) = (host.clone(), session.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(
                host.hear(&session, None, "they are coming", Some("en"))
                    .await
            );
        })
    };
    let begun = Instant::now();
    let read = call(
        &host,
        interpreter::TOOL_SPEAKER_READ,
        json!({"session": session, "waitMs": 8000}),
    )
    .await;
    speaker.await.unwrap();
    assert_eq!(read["lines"][0]["text"], "they are coming");
    assert_eq!(read["lines"][0]["app"], "Discord.exe", "没说程序：第一个");
    assert!(
        begun.elapsed() < Duration::from_secs(4),
        "一有新句子就返回：{:?}",
        begun.elapsed()
    );
}

/// 听麦克风：开始 → 读到玩家说的；玩家按着呼叫键 / 说话键时说的不收（麦克风让给它们，ADR 056）；麦克风的一路没有程序。
#[tokio::test]
async fn mic_start_then_read_and_the_talk_key_drops_sentences() {
    let host = start().await;
    let started = call(
        &host,
        interpreter::TOOL_MIC_START,
        json!({"language": "zh"}),
    )
    .await;
    let session = started["session"].as_str().unwrap().to_string();
    assert_eq!(started["source"], "mic");
    assert!(started.get("apps").is_none());
    host.set_player_talking(true);
    assert!(
        !host
            .hear(&session, None, "按着说话键说的", Some("zh"))
            .await,
        "按着呼叫键 / 说话键时不收"
    );
    host.set_player_talking(false);
    assert!(host.hear(&session, None, "我去拿龙", Some("zh")).await);
    events_at_least(&host, 1).await;
    let read = call(
        &host,
        interpreter::TOOL_MIC_READ,
        json!({"session": session, "waitMs": 0}),
    )
    .await;
    assert_eq!(
        read["lines"],
        json!([{"text": "我去拿龙", "language": "zh", "atMs": read["lines"][0]["atMs"]}])
    );
    let heard = host.events();
    assert_eq!(heard.len(), 1, "按着说话键的那句没有事件");
    assert_eq!(heard[0].data["source"], "mic");
    assert!(heard[0].data.get("app").is_none());
    host.close().await;
}

/// `stop` 以后宿主那边停了、再说的不收、读不到这一路；插件被玩家关了以后录音停、开不了新的。
#[tokio::test]
async fn nothing_is_heard_after_stop_or_after_the_plugin_is_turned_off() {
    let host = start().await;
    let speaker = call(
        &host,
        interpreter::TOOL_SPEAKER_START,
        json!({"apps": ["Discord.exe"]}),
    )
    .await["session"]
        .as_str()
        .unwrap()
        .to_string();
    let mic = call(&host, interpreter::TOOL_MIC_START, json!({})).await["session"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(host.listening().len(), 2);
    let stopped = call(&host, interpreter::TOOL_STOP, json!({"session": speaker})).await;
    assert_eq!(stopped, json!({"stopped": speaker}));
    assert_eq!(host.listening().len(), 1, "宿主那边停了");
    assert!(!host.hear(&speaker, None, "too late", None).await);
    let gone = call_err(
        &host,
        interpreter::TOOL_SPEAKER_READ,
        json!({"session": speaker}),
    )
    .await;
    assert!(gone.contains("没有"), "{gone}");
    let again = call_err(&host, interpreter::TOOL_STOP, json!({"session": speaker})).await;
    assert!(again.contains("没有"), "{again}");
    // 没写 session：开着的全停（自动化“游戏关了就停同传”用）
    let other = call(
        &host,
        interpreter::TOOL_SPEAKER_START,
        json!({"apps": ["KOOK.exe"]}),
    )
    .await["session"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(host.listening().len(), 2);
    let all = call(&host, interpreter::TOOL_STOP, json!({})).await;
    let mut stopped: Vec<String> = serde_json::from_value(all["stopped"].clone()).unwrap();
    stopped.sort();
    let mut expected = vec![mic.clone(), other];
    expected.sort();
    assert_eq!(stopped, expected);
    assert!(host.listening().is_empty(), "宿主那边全停了");
    assert_eq!(
        call(&host, interpreter::TOOL_STATUS, json!({})).await["sessions"],
        json!([])
    );
    assert_eq!(
        call(&host, interpreter::TOOL_STOP, json!({})).await,
        json!({"stopped": []}),
        "没有开着的也不算错"
    );
    // 玩家关了插件：录音全停，开不了新的
    let mic = call(&host, interpreter::TOOL_MIC_START, json!({})).await["session"]
        .as_str()
        .unwrap()
        .to_string();
    host.disable();
    assert!(host.listening().is_empty());
    assert!(!host.hear(&mic, None, "还在吗", None).await);
    let refused = call_err(&host, interpreter::TOOL_MIC_START, json!({})).await;
    assert!(refused.contains("开不了"), "{refused}");
    assert!(host.events().is_empty(), "停了以后一句都没收");
    host.close().await;
}

/// 宿主停了一路（本地语音识别停了）：读到 ended 和原因，之后这一路就没了；状态表里不再有它。
#[tokio::test]
async fn a_session_the_host_ended_reports_why() {
    let host = start().await;
    let session = call(&host, interpreter::TOOL_MIC_START, json!({})).await["session"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(host.end_listen(&session, "本地语音识别停了").await);
    let start = Instant::now();
    loop {
        let read = call(
            &host,
            interpreter::TOOL_MIC_READ,
            json!({"session": session, "waitMs": 500}),
        )
        .await;
        if read.get("ended").is_some() {
            assert_eq!(read["ended"], "本地语音识别停了");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "等不到 ended");
    }
    let gone = call_err(
        &host,
        interpreter::TOOL_MIC_READ,
        json!({"session": session}),
    )
    .await;
    assert!(gone.contains("没有"), "{gone}");
    assert_eq!(
        call(&host, interpreter::TOOL_STATUS, json!({})).await,
        json!({"sessions": [], "listeningToMic": false})
    );
    host.close().await;
}

/// 在听什么写进状态表，`interpreter.status` 回的就是它；停了跟着改。
#[tokio::test]
async fn the_state_table_says_what_is_being_listened_to() {
    let host = start().await;
    let speaker = call(
        &host,
        interpreter::TOOL_SPEAKER_START,
        json!({"apps": ["Discord.exe"], "language": "en"}),
    )
    .await["session"]
        .as_str()
        .unwrap()
        .to_string();
    let mic = call(&host, interpreter::TOOL_MIC_START, json!({})).await["session"]
        .as_str()
        .unwrap()
        .to_string();
    let status = call(&host, interpreter::TOOL_STATUS, json!({})).await;
    assert_eq!(
        status,
        json!({"sessions": [
            {"session": mic, "source": "mic", "apps": [], "recognizer": "sensevoice", "online": false},
            {"session": speaker, "source": "speaker", "apps": ["Discord.exe"], "language": "en", "recognizer": "sensevoice", "online": false}
        ], "listeningToMic": true})
    );
    assert_eq!(host.state(), Some(status));
    call(&host, interpreter::TOOL_STOP, json!({"session": mic})).await;
    let status = call(&host, interpreter::TOOL_STATUS, json!({})).await;
    assert_eq!(status["listeningToMic"], false);
    assert_eq!(status["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(host.state(), Some(status));
    host.close().await;
}

/// 没人用不一直开着：一路过了 idle 没人读就自己停（宿主那边也停了、状态表跟着改）；一直有人读的不停。
#[tokio::test]
async fn a_session_nobody_reads_stops_by_itself() {
    let host = FakeHost::start_with(
        interpreter::server_with(Duration::from_millis(400)),
        builtin(),
    )
    .await
    .unwrap();
    let forgotten = call(&host, interpreter::TOOL_MIC_START, json!({})).await["session"]
        .as_str()
        .unwrap()
        .to_string();
    let read = call(
        &host,
        interpreter::TOOL_SPEAKER_START,
        json!({"apps": ["Discord.exe"]}),
    )
    .await["session"]
        .as_str()
        .unwrap()
        .to_string();
    let start = Instant::now();
    while host.listening().len() == 2 {
        // 一直有人读的这一路
        call(
            &host,
            interpreter::TOOL_SPEAKER_READ,
            json!({"session": read, "waitMs": 100}),
        )
        .await;
        assert!(start.elapsed() < Duration::from_secs(10), "没人读的没停");
    }
    let left: Vec<String> = host.listening().into_iter().map(|(id, _, _)| id).collect();
    assert_eq!(left, std::slice::from_ref(&read), "停的是没人读的那一路");
    let gone = call_err(
        &host,
        interpreter::TOOL_MIC_READ,
        json!({"session": forgotten}),
    )
    .await;
    assert!(gone.contains("自己停了"), "{gone}");
    let status = call(&host, interpreter::TOOL_STATUS, json!({})).await;
    assert_eq!(status["listeningToMic"], false);
    host.close().await;
}

/// 权限表“只读”不让、插件关着：开不了，说清楚开不了，宿主那边一路都没开。（第三方插件开不了在 `kotone-plugin` 的
/// `tests/bridge.rs`、`tests/testing.rs` 测：同传的 id 是内置插件的，第三方装不进来。）
#[tokio::test]
async fn listening_is_refused_when_the_permission_table_says_no_or_the_plugin_is_off() {
    for fake in [
        Fake {
            read_denied: Some("权限表里“只读”关着".into()),
            ..builtin()
        },
        Fake {
            plugin_off: true,
            ..builtin()
        },
    ] {
        let host = FakeHost::start_with(interpreter::server(), fake)
            .await
            .unwrap();
        let refused = call_err(&host, interpreter::TOOL_MIC_START, json!({})).await;
        assert!(refused.contains("开不了"), "{refused}");
        let refused = call_err(
            &host,
            interpreter::TOOL_SPEAKER_START,
            json!({"apps": ["Discord.exe"]}),
        )
        .await;
        assert!(refused.contains("开不了"), "{refused}");
        assert!(host.listening().is_empty());
        assert_eq!(
            call(&host, interpreter::TOOL_STATUS, json!({})).await,
            json!({"sessions": [], "listeningToMic": false})
        );
        host.close().await;
    }
}

/// 旧的 `interpreter.show`：交出要外壳推的“这局的同传”（以前经老宿主推）和要报到在玩的游戏上的 `interpreter.line`（插件桥上插件
/// 不知道在玩什么，外壳报）；没有译文直接说。外壳推、回 shown、报事件、没写程序时补上正在听的那一个在外壳测
/// （`plugins/host/interpreter_tests.rs`）。以前 `src/pushes.rs` 的 `the_show_tool_pushes_reports_and_answers` 插件这一半。
#[tokio::test]
async fn show_hands_the_push_and_the_line_to_the_shell() {
    let host = FakeHost::start_with(
        interpreter::server(),
        Fake {
            settings: [("target".to_string(), json!("中文"))]
                .into_iter()
                .collect(),
            ..builtin()
        },
    )
    .await
    .unwrap();
    let first = call(
        &host,
        interpreter::TOOL_SHOW,
        json!({"text": " 我需要医疗包 ", "heard": "I need a medkit", "app": "Discord.exe"}),
    )
    .await;
    let second = call(&host, interpreter::TOOL_SHOW, json!({"text": "撤"})).await;
    let directive = |out: &Value| out[interpreter::legacy::DIRECTIVE].clone();
    let (a, b) = (directive(&first), directive(&second));
    assert_eq!(a["push"]["trigger"], interpreter::pushes::PUSH_LINES);
    assert_eq!(a["push"]["key"], b["push"]["key"], "同一张");
    let push = &b["push"];
    assert_eq!(push["card"]["title"], interpreter::pushes::TITLE_LINES);
    assert_eq!(push["card"]["uri"], interpreter::pushes::PAGE_LINES);
    let lines = push["card"]["data"]["lines"].clone();
    assert_eq!(lines[0]["text"], "我需要医疗包");
    assert_eq!(lines[0]["heard"], "I need a medkit");
    assert_eq!(lines[0]["app"], "Discord.exe");
    assert!(lines[1].get("heard").is_none());
    assert_eq!(push["line"]["cells"][0]["text"], "撤");
    assert!(push.get("tellHer").is_none() && push.get("alert").is_none());
    assert!(a["off"].as_str().unwrap().contains("danmaku"));
    assert!(a["failed"].as_str().unwrap().contains("{error}"));
    // 事件交给外壳报（插件自己不经桥发：桥上不知道在玩什么，以前没有在玩的游戏就不报）
    assert_eq!(
        a["event"],
        json!({"kind": "interpreter.line", "data": {"text": "我需要医疗包", "heard": "I need a medkit", "app": "Discord.exe"}})
    );
    assert_eq!(
        b["event"]["data"],
        json!({"text": "撤", "heard": "", "app": ""})
    );
    assert!(host.events().is_empty(), "插件自己不发");
    let empty = call_err(&host, interpreter::TOOL_SHOW, json!({"text": "  "})).await;
    assert!(empty.contains("text"), "{empty}");
    host.close().await;
    // 选了弹幕：只进卡片，不是推送的一行
    let host = FakeHost::start_with(
        interpreter::server(),
        Fake {
            settings: [("display".to_string(), json!("danmaku"))]
                .into_iter()
                .collect(),
            ..builtin()
        },
    )
    .await
    .unwrap();
    let out = call(&host, interpreter::TOOL_SHOW, json!({"text": "撤"})).await;
    assert!(directive(&out)["push"].get("line").is_none());
    host.close().await;
}

/// 旧页面的开始 / 停止：交出要外壳替玩家对她说的那一句（照页面上的设置）；状态带着设置和要外壳补“在听什么”的那一项，插件
/// 自己在听的程序也交出去（6a 过渡：她当同传时用了新工具，旧页面照样显示在听）。
#[tokio::test]
async fn the_old_page_buttons_ask_the_shell_to_speak_for_the_player() {
    let host = FakeHost::start_with(
        interpreter::server(),
        Fake {
            settings: [
                ("app".to_string(), json!("KOOK.exe")),
                ("target".to_string(), json!("日语")),
            ]
            .into_iter()
            .collect(),
            ..builtin()
        },
    )
    .await
    .unwrap();
    let directive = interpreter::legacy::DIRECTIVE;
    let start = call(&host, interpreter::TOOL_PAGE_START, json!({})).await;
    assert_eq!(
        start[directive]["say"],
        "帮我盯着队友说的话，当同传：听 KOOK.exe，每句外语翻成日语，用气泡显示。"
    );
    let stop = call(&host, interpreter::TOOL_PAGE_STOP, json!({})).await;
    assert_eq!(stop[directive]["say"], interpreter::STOP_TEXT);
    let status = call(&host, interpreter::TOOL_PAGE_STATUS, json!({})).await;
    assert_eq!(status["app"], "KOOK.exe");
    assert_eq!(status["target"], "日语");
    assert_eq!(status["display"], "bubble");
    assert_eq!(status["recent"], Value::Null);
    assert_eq!(
        status[directive],
        json!({"listeners": "tongchuan", "pluginApps": []})
    );
    // 插件自己在听程序（她当同传时用了新工具）：状态里交给外壳并进“正在听”；interpreter.show 没写程序时补上它
    call(
        &host,
        interpreter::TOOL_SPEAKER_START,
        json!({"apps": ["Discord.exe"]}),
    )
    .await;
    let status = call(&host, interpreter::TOOL_PAGE_STATUS, json!({})).await;
    assert_eq!(status[directive]["pluginApps"], json!(["Discord.exe"]));
    let shown = call(&host, interpreter::TOOL_SHOW, json!({"text": "撤"})).await;
    assert_eq!(shown[directive]["event"]["data"]["app"], "Discord.exe");
    let shown = call(
        &host,
        interpreter::TOOL_SHOW,
        json!({"text": "撤", "app": "KOOK.exe"}),
    )
    .await;
    assert_eq!(
        shown[directive]["event"]["data"]["app"], "KOOK.exe",
        "写了的照写的"
    );
    host.close().await;
}

/// 清单里给玩家看的字（名字、说明、工具名、事件名、共享资源的说明、设置的名字 / 说明 / 选项）都有英文；英文里没有用不到的条目；
/// “怎么显示”的两个选项在中文界面上是气泡、弹幕。
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let parse =
        |text: &str| -> serde_json::Map<String, Value> { serde_json::from_str(text).unwrap() };
    let en = parse(include_str!("../messages/bridge/en.json"));
    let zh = parse(include_str!("../messages/bridge/zh.json"));
    let manifest = kotone_plugin::Manifest::from_toml(interpreter::MANIFEST).unwrap();
    let mut wanted = vec![manifest.name.clone(), manifest.description.clone()];
    wanted.extend(manifest.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(manifest.events.iter().map(|e| e.label.clone()));
    wanted.extend(manifest.resources.iter().map(|r| r.description.clone()));
    for field in &manifest.settings.as_ref().unwrap().fields {
        wanted.push(field.label.clone());
        wanted.push(field.description.clone());
        wanted.extend(field.options.iter().cloned());
    }
    for text in &wanted {
        assert!(en.contains_key(text), "en 缺：{text}");
    }
    for key in en.keys() {
        assert!(wanted.contains(key), "en 里用不到：{key}");
    }
    assert_eq!(
        Value::Object(zh),
        json!({"bubble": "气泡", "danmaku": "弹幕"})
    );
    assert_eq!(
        interpreter::MESSAGES
            .iter()
            .map(|(l, _)| *l)
            .collect::<Vec<_>>(),
        ["en", "zh"]
    );
}
