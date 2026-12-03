//! 同传（第 4 步 6a，ADR 068 / 071）从老插件表搬上插件桥：她、自动化、外部 Agent、插件页在老表里看到的同传——工具、副作用标记
//! （询问规则照它）、给谁、马上返回没有、可不可信——旧的那几个和以前逐格一样（页面的三个按钮改了名），新的“听”那六个照写明的；
//! 老清单的页面、推送、事件、给她的规矩照旧（[`Legacy`]）；`interpreter.show`、页面的开始 / 停止经真宿主调真插件、外壳照插件写明的
//! 替它推送、报事件、替玩家说一句，结果和以前一样。
//!
//! 以前在插件 crate 里（`src/lib.rs` 的 `manifest_and_tools_agree`、`messages_match_the_manifest`，`src/pushes.rs` 的
//! `the_show_tool_pushes_reports_and_answers`、`the_push_and_the_event_are_declared` 和
//! `the_line_is_the_translation_only_when_the_player_chose_the_bubble` 后一半）：它们要老插件契约（`kotone-plugin-api`）的清单和
//! 宿主，插件搬上桥以后只依赖 `kotone-plugin`，所以搬到外壳这边，断言一条不少；改了的写在旁边。

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use kotone_core::catalog::Caller;
use kotone_plugin::host::{HostConfig, PluginHost, Services};
use kotone_plugin_api::{Observation, Playing, Push, PushForm, PushOutcome, Visibility};
use kotone_plugin_interpreter as interpreter;
use serde_json::Map;

use super::*;
use crate::plugins::gate::{CallEnd, CallScope, HostGate, PageClicks};

fn json_of<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

fn adapter() -> &'static Arc<dyn Plugin> {
    adapters()
        .iter()
        .find(|p| p.manifest().id == interpreter::ID)
        .expect("同传包成了老插件")
}

/// 一个工具在老表里的一格一格：（名字，副作用标记，给谁，马上返回，不可信，要哪些数据开关）。
type Cells = (
    String,
    Vec<String>,
    Vec<Visibility>,
    bool,
    bool,
    Vec<String>,
);

fn cells(spec: &ToolSpec) -> Cells {
    (
        spec.name.clone(),
        spec.side_effects.clone(),
        spec.visibility.clone(),
        spec.instant,
        spec.untrusted,
        spec.needs.clone(),
    )
}

/// 逐格：旧的四个和搬上桥以前 `kotone_plugin_interpreter::specs()`（`git show 7aa47084:plugins/interpreter/src/lib.rs`）一格一格
/// 对。不同的写在旁边：页面的三个按钮改了名（`interpreter.status / start / stop` → `interpreter.page.*`，名字让给“听”的新工具）；
/// 开始 / 停止以前没标副作用，现在标 `submits-assistant-request`（新清单 `effect = "external"`：替玩家对她说一句会发起她的一轮、
/// 调她的模型；档位要有标记对得上。只给页面：页面上玩家点的不进询问规则，她、自动化、外部 Agent 都调不了它们）。新的六个：
/// 给她（后台的事；在听什么也给自动化）、不马上返回，开始听带标记，读到的是别人 / 玩家说的话（不可信）。
#[test]
fn interpreter_tools_keep_their_old_cells() {
    let model = vec![Visibility::Model];
    let both = vec![Visibility::Model, Visibility::App];
    let page = vec![Visibility::App];
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let expected: Vec<Cells> = vec![
        (
            interpreter::TOOL_SPEAKER_START.into(),
            s(&["listens-to-game-audio"]),
            model.clone(),
            false,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_SPEAKER_READ.into(),
            vec![],
            model.clone(),
            false,
            true,
            vec![],
        ),
        (
            interpreter::TOOL_MIC_START.into(),
            s(&["listens-to-microphone"]),
            model.clone(),
            false,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_MIC_READ.into(),
            vec![],
            model.clone(),
            false,
            true,
            vec![],
        ),
        (
            interpreter::TOOL_STOP.into(),
            vec![],
            model.clone(),
            false,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_STATUS.into(),
            vec![],
            model.clone(),
            false,
            false,
            vec![],
        ),
        // 以前一样：给模型（她的后台、自动化、外部 Agent）和页面，不马上返回（主会话没有它），会在屏幕上显示字
        (
            "interpreter.show".into(),
            s(&["speaks-or-shows-text"]),
            both.clone(),
            false,
            false,
            vec![],
        ),
        // 以前叫 interpreter.status
        (
            "interpreter.page.status".into(),
            vec![],
            page.clone(),
            false,
            false,
            vec![],
        ),
        // 以前叫 interpreter.start，副作用以前：vec![]
        (
            "interpreter.page.start".into(),
            s(&["submits-assistant-request"]),
            page.clone(),
            false,
            false,
            vec![],
        ),
        // 以前叫 interpreter.stop，副作用以前：vec![]
        (
            "interpreter.page.stop".into(),
            s(&["submits-assistant-request"]),
            page.clone(),
            false,
            false,
            vec![],
        ),
    ];
    let now: Vec<Cells> = adapter().tools().iter().map(cells).collect();
    assert_eq!(now, expected);
    // 给谁：开始、读、停只给她（后台的事；程序本来就拿不到别人的话，自动化用每句的事件）；在听什么也给自动化；都不给外部
    // Agent（听到的是别人、玩家自己说的话）；interpreter.show 照旧三个都给；页面的只给页面
    let audiences = audiences();
    for tool in [
        interpreter::TOOL_SPEAKER_START,
        interpreter::TOOL_SPEAKER_READ,
        interpreter::TOOL_MIC_START,
        interpreter::TOOL_MIC_READ,
        interpreter::TOOL_STOP,
        interpreter::TOOL_STATUS,
    ] {
        assert!(audiences.sees(tool, Audience::Companion), "{tool}");
        assert_eq!(
            audiences.sees(tool, Audience::Automation),
            tool == interpreter::TOOL_STATUS || tool == interpreter::TOOL_STOP,
            "{tool}"
        );
        assert!(!audiences.sees(tool, Audience::External), "{tool}");
        assert!(!audiences.sees(tool, Audience::Page), "{tool}");
    }
    for audience in [
        Audience::Companion,
        Audience::Automation,
        Audience::External,
        Audience::Page,
    ] {
        assert!(
            audiences.sees(interpreter::TOOL_SHOW, audience),
            "{audience:?}"
        );
    }
    for tool in [
        interpreter::TOOL_PAGE_STATUS,
        interpreter::TOOL_PAGE_START,
        interpreter::TOOL_PAGE_STOP,
    ] {
        assert!(audiences.sees(tool, Audience::Page), "{tool}");
        assert!(!audiences.sees(tool, Audience::Companion), "{tool}");
        assert!(!audiences.sees(tool, Audience::External), "{tool}");
    }
    // 不在老插件表里了，内置插件里照样找得到（插件页、开关、她的清单这些路）
    assert!(crate::plugins::plugins::registry()
        .iter()
        .all(|p| p.manifest().id != interpreter::ID));
    assert!(crate::plugins::plugins::builtins().any(|p| Arc::ptr_eq(p, adapter())));
    assert_eq!(enabled_by_default(interpreter::ID), Some(true));
}

/// 合成的老清单：名字、说明、默认开照新清单（和老清单一样）；页面、推送、事件、给她的规矩照老清单（`legacy.toml`）。以前
/// `manifest_and_tools_agree` 查的都在：默认开、工具对得上清单、她的做法（交给后台、标“玩家开的”、用耳朵听、每句用
/// interpreter.show 显示、要弹幕时再用 danmaku、停下时 agent.stop）。以前 `the_push_and_the_event_are_declared` 查的推送和事件
/// 也在，事件在新清单（事件目录照它）里和老清单一样。
#[test]
fn the_old_manifest_parts_carry_over() {
    let m = adapter().manifest();
    let old = kotone_plugin_api::Manifest::parse(interpreter::LEGACY_MANIFEST).unwrap();
    assert_eq!(m.id, "interpreter");
    assert_eq!((&m.name, &m.description), (&old.name, &old.description));
    assert!(m.enabled_by_default, "同传以前一直能用：默认开");
    assert_eq!(json_of(&m.pages), json_of(&old.pages));
    assert_eq!(json_of(&m.pushes), json_of(&old.pushes));
    assert_eq!(json_of(&m.events), json_of(&old.events));
    assert_eq!(json_of(&m.agent), json_of(&old.agent));
    m.check_tools(&adapter().tools()).unwrap();
    // 她的做法：交给后台（标“玩家开的”，ADR 062：玩家按“停下”时同传不停）、用耳朵听、每句用 interpreter.show 显示
    // （要弹幕时再用 danmaku）、玩家在页面上点“停止”或者说“别听了”时 agent.stop
    for word in [
        "agent.start",
        "playerStarted 填 true",
        "voice.listen.start",
        interpreter::TOOL_SHOW,
        "danmaku",
        "agent.stop",
        interpreter::STOP_TEXT,
        "别听了",
    ] {
        assert!(m.agent.rule.contains(word), "{word}");
    }
    assert!(m.agent.rule.ends_with('\n') && !m.agent.rule.contains('\\'));
    // 推送是卡片 + 一行、默认开、不要数据开关，卡片的页面在清单里
    let spec = m
        .push_spec(interpreter::pushes::PUSH_LINES)
        .expect("清单里要有推送 lines");
    assert_eq!(spec.title, interpreter::pushes::TITLE_LINES);
    assert_eq!(spec.forms, [PushForm::Card, PushForm::Line]);
    assert!(spec.enabled_by_default && spec.needs.is_empty() && !spec.until_done);
    assert!(m.page(interpreter::pushes::PAGE_LINES).is_some());
    assert!(m.page(interpreter::PAGE).is_some());
    assert!(m.adapter.is_none());
    // 事件：以插件 id 开头、不要数据开关、不属于哪个游戏，原话和译文只给自动化
    let kind = interpreter::pushes::event_kind(interpreter::pushes::EVENT_LINE);
    let entry = m
        .events
        .iter()
        .find(|e| e.kind == kind)
        .expect("清单里要有事件 line");
    assert_eq!(m.event_scope(), m.id);
    assert!(m.games.is_empty() && entry.needs.is_empty());
    for field in ["text", "heard", "app"] {
        assert!(entry.data.contains_key(field), "{field}");
    }
    assert!(entry.untrusted && !entry.external);
    // 新清单（事件目录、插件页照它）里的那一条和老清单的一样：名字、字段、不可信、不给外部 Agent
    let bridge = parse(find(interpreter::ID).unwrap());
    let now = bridge.events.iter().find(|e| e.name == kind).unwrap();
    assert_eq!(now.label, entry.label);
    let fields: Vec<&String> = now.schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    let mut old_fields: Vec<&String> = entry.data.keys().collect();
    old_fields.sort();
    let mut fields = fields;
    fields.sort();
    assert_eq!(fields, old_fields);
    assert!(now.untrusted && !now.external);
    // 新的“听到一句”：不可信、不给外部 Agent
    let heard = bridge
        .events
        .iter()
        .find(|e| e.name == interpreter::EVENT_HEARD)
        .unwrap();
    assert!(heard.untrusted && !heard.external);
    // 她的设置说明里写着推送的开关（以前 `plugins::tests::every_push_switch_is_in_her_settings_guide` 照老插件表查，同传搬上桥
    // 以后在这里查）
    let guide = kotone_core::config::foundation::FIELDS
        .iter()
        .find(|f| f.path == "plugins.*")
        .unwrap()
        .description;
    assert!(guide.contains(&format!("{}（{}", m.id, m.name)));
    for push in &m.pushes {
        assert!(guide.contains(&format!("pushes.{} {}", push.id, push.title)));
    }
}

/// 旧页面（外壳里的 Svelte）的文字（Paraglide 的 `messages/zh-CN.json`、`en.json`）：名字、说明、推送、老清单的事件和清单里的
/// 一样；每一条都有英文。以前插件 crate 的 `messages_match_the_manifest`，断言照旧（清单换成合成的老清单）。
#[test]
fn old_page_messages_match_the_manifest() {
    let zh: Map<String, Value> = serde_json::from_str(include_str!(
        "../../../../../../plugins/interpreter/messages/zh-CN.json"
    ))
    .unwrap();
    let en: Map<String, Value> = serde_json::from_str(include_str!(
        "../../../../../../plugins/interpreter/messages/en.json"
    ))
    .unwrap();
    let m = adapter().manifest();
    assert_eq!(zh["plugin_interpreter_name"], m.name.as_str());
    assert_eq!(zh["plugin_interpreter_description"], m.description.as_str());
    for push in &m.pushes {
        let id = push.id.replace('-', "_");
        for (part, want) in [
            ("title", &push.title),
            ("when", &push.when),
            ("what", &push.what),
        ] {
            let key = format!("plugin_interpreter_push_{id}_{part}");
            assert_eq!(zh[&key], want.as_str(), "{key}");
        }
    }
    for event in &m.events {
        let name = event.kind.rsplit('.').next().unwrap();
        let key = format!("plugin_interpreter_event_{name}");
        assert_eq!(zh[&key], event.label.as_str(), "{key}");
    }
    for key in zh.keys() {
        assert!(key.starts_with("plugin_interpreter_"), "{key}");
        assert!(en.contains_key(key), "en 缺 {key}");
    }
}

/// 宿主给的服务：同传的设置（`plugins.interpreter.settings`）是测试给的。
struct Svc {
    settings: Map<String, Value>,
}

impl Services for Svc {
    fn plugin_settings(&self, _plugin: &str) -> kotone_plugin::host::settings::StoredSettings {
        kotone_plugin::host::settings::StoredSettings {
            version: interpreter::upgrade::SETTINGS_VERSION,
            values: self.settings.clone(),
        }
    }
}

/// 真宿主 + 真的同传插件（进程内）。
async fn plugin_host(settings: Value) -> (PluginHost, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let host = PluginHost::new(
        HostConfig::new(home.path(), "0.2.0-test"),
        Arc::new(Svc {
            settings: settings.as_object().unwrap().clone(),
        }),
        Arc::new(kotone_core::bus::Bus::default()),
    );
    let (manifest, launch) = launches()
        .into_iter()
        .find(|(m, _)| m.id == interpreter::ID)
        .expect("同传是内置插件");
    host.add(manifest, launch).expect("装得上");
    (host, home)
}

/// 一次调用的那份老宿主（`DesktopHost::for_call`）：替玩家说一句先问 [`HostGate`]（和 `DesktopHost` 一样）；推送、事件、她的耳朵
/// 在听什么、在玩什么是测试给的，记下来。
struct Scope {
    gate: HostGate,
    clicks: Arc<PageClicks>,
    listening: Vec<String>,
    playing: Option<Playing>,
    off: bool,
    said: Mutex<Vec<String>>,
    pushes: Mutex<Vec<Push>>,
    events: Mutex<Vec<Reported>>,
}

/// 报到游戏上的一件事：（游戏、事件名、数据）。
type Reported = (String, String, Map<String, Value>);

impl Scope {
    /// `caller` 调 `tool` 那一次；`page`：同传自己的页面调的（走插件桥以后记为玩家 + 是页面，`plugins::call_from_page`）。
    fn new(tool: &str, caller: &Caller, page: bool, clicks: &Arc<PageClicks>) -> (Self, CallEnd) {
        let (scope, end) = CallScope::open(interpreter::ID, tool, caller);
        let scope = scope.page_call(page);
        let host = Self {
            gate: HostGate::for_call(adapter().manifest(), scope),
            clicks: clicks.clone(),
            listening: Vec::new(),
            playing: None,
            off: false,
            said: Mutex::new(Vec::new()),
            pushes: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
        };
        (host, end)
    }
}

impl Host for Scope {
    fn plugin(&self) -> &str {
        interpreter::ID
    }
    fn enabled(&self) -> bool {
        true
    }
    fn source_enabled(&self, _: &str) -> bool {
        true
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn data_dir(&self) -> PathBuf {
        PathBuf::new()
    }
    fn spawn(&self, _: BoxFuture<'static, ()>) {}
    fn process_ids(&self, _: &str) -> Vec<u32> {
        Vec::new()
    }
    fn process_command_line(&self, _: u32) -> Option<String> {
        None
    }
    fn game_observe(&self, _: &str, _: Observation) {}
    fn game_claim(&self, _: &str, _: bool) {}
    fn game_event(
        &self,
        game: &str,
        kind: &str,
        _source: &str,
        data: Map<String, Value>,
        _game_time: Option<f64>,
    ) {
        self.events
            .lock()
            .unwrap()
            .push((game.into(), kind.into(), data));
    }
    fn listening(&self) -> Vec<String> {
        self.listening.clone()
    }
    fn background_task_listeners(&self, name: &str) -> Option<Vec<String>> {
        (name == "tongchuan").then(|| self.listening.clone())
    }
    fn playing_game(&self) -> Option<Playing> {
        self.playing.clone()
    }
    fn push(&self, push: Push) -> Result<PushOutcome, String> {
        let first = !self
            .pushes
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.key == push.key);
        self.pushes.lock().unwrap().push(push);
        Ok(if self.off {
            PushOutcome::Off
        } else if first {
            PushOutcome::Posted
        } else {
            PushOutcome::Updated
        })
    }
    fn player_says(&self, text: &str) -> Result<(), String> {
        self.gate.player_says(&self.clicks, Instant::now())?;
        self.said.lock().unwrap().push(text.to_string());
        Ok(())
    }
}

async fn call(
    host: &PluginHost,
    scope: &Scope,
    tool: &str,
    args: Value,
) -> Result<ToolResult, String> {
    let legacy = find(interpreter::ID).unwrap().legacy;
    call_bridged(host, legacy.as_ref(), "同传", tool, args, scope).await
}

fn lol() -> Option<Playing> {
    Some(Playing {
        game: "lol".into(),
        match_id: String::new(),
    })
}

/// `interpreter.show`：推送这一句（没写程序时用正在听的那一个）、报事件（报到在玩的游戏上）、回 shown；推送关着时回
/// shown=false 让后台改用弹幕、没有在玩的游戏不报；没有译文直接说。结果和以前一样只有给她的那份（页面、她都读 `content`）。
/// 以前插件 crate 里 `the_show_tool_pushes_reports_and_answers`（老宿主），断言照旧；推送照老清单截字以后一整句的一行留得下
/// （以前 `the_line_is_the_translation_only_when_the_player_chose_the_bubble` 后一半）。
#[tokio::test]
async fn show_pushes_reports_and_answers_like_before() {
    let (host, _home) = plugin_host(json!({"target": "中文"})).await;
    let clicks = Arc::new(PageClicks::default());
    let (mut scope, _end) =
        Scope::new(interpreter::TOOL_SHOW, &Caller::companion(), false, &clicks);
    scope.listening = vec!["Discord.exe".into()];
    scope.playing = lol();
    let out = call(
        &host,
        &scope,
        interpreter::TOOL_SHOW,
        json!({"text": " 我需要医疗包 ", "heard": "I need a medkit"}),
    )
    .await
    .unwrap();
    assert_eq!(out.content, json!({"shown": true}));
    assert!(out.structured_content.is_none() && out.ui.is_none());
    let out = call(&host, &scope, interpreter::TOOL_SHOW, json!({"text": "撤"}))
        .await
        .unwrap();
    assert_eq!(out.content["shown"], true);
    let pushes = scope.pushes.lock().unwrap().clone();
    assert_eq!(pushes.len(), 2);
    assert_eq!(pushes[0].key, pushes[1].key, "同一局同一张");
    assert_eq!(pushes[0].trigger, interpreter::pushes::PUSH_LINES);
    let lines = pushes[1].card.as_ref().unwrap().data["lines"].clone();
    assert_eq!(lines[0]["text"], "我需要医疗包");
    assert_eq!(lines[0]["heard"], "I need a medkit");
    assert_eq!(lines[0]["app"], "Discord.exe", "没写程序：正在听的那一个");
    assert!(lines[1].get("heard").is_none());
    assert_eq!(pushes[1].line.as_ref().unwrap().cells[0].text, "撤");
    let events = scope.events.lock().unwrap().clone();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, "lol");
    assert_eq!(events[0].1, interpreter::pushes::EVENT_LINE_KIND);
    assert_eq!(events[0].2["text"], "我需要医疗包");
    assert_eq!(events[0].2["app"], "Discord.exe");
    // 宿主照老清单截字：一整句的一行留得下（搬上桥以前 `src/pushes.rs` 的
    // `the_line_is_the_translation_only_when_the_player_chose_the_bubble` 后半：同一句长句经 interpreter.show 推出去）
    let out = call(
        &host,
        &scope,
        interpreter::TOOL_SHOW,
        json!({"text": "他们三个人从左边绕过来了"}),
    )
    .await
    .unwrap();
    assert_eq!(out.content["shown"], true);
    let long = scope.pushes.lock().unwrap()[2].clone();
    let m = adapter().manifest();
    let spec = m.push_spec(interpreter::pushes::PUSH_LINES).unwrap();
    let shaped = long.shaped(spec);
    assert!(shaped.check(m).is_ok());
    assert_eq!(
        shaped.line.as_ref().unwrap().cells[0].text,
        "他们三个人从左边绕过来了"
    );
    assert!(shaped.card.is_some());

    let (mut off, _end) = Scope::new(interpreter::TOOL_SHOW, &Caller::companion(), false, &clicks);
    off.off = true;
    let out = call(&host, &off, interpreter::TOOL_SHOW, json!({"text": "撤"}))
        .await
        .unwrap();
    assert_eq!(out.content["shown"], false);
    assert!(out.content["note"].as_str().unwrap().contains("danmaku"));
    assert!(
        off.events.lock().unwrap().is_empty(),
        "没有在玩的游戏：不报"
    );
    // 没在听、没写程序：不补
    assert_eq!(
        off.pushes.lock().unwrap()[0].card.as_ref().unwrap().data["lines"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .get("app"),
        None
    );
    assert!(
        call(&host, &off, interpreter::TOOL_SHOW, json!({"text": "  "}))
            .await
            .is_err()
    );
    host.stop(interpreter::ID).await;
}

/// 同传页面点“开始 / 停止”（走插件桥以后页面调用记为玩家 + 是页面）：玩家刚点过的那一次替玩家对她说那句话（照页面上的设置），
/// 结果和以前一样是 `said`；没点过的被拒。页面的状态和以前一样带着她的耳朵在听哪些程序、那个后台任务在听什么、设置和能选的语言。
#[tokio::test]
async fn the_page_buttons_speak_for_the_player_after_a_click() {
    let (host, _home) = plugin_host(json!({"app": "KOOK.exe", "display": "danmaku"})).await;
    let clicks = Arc::new(PageClicks::default());
    let (scope, end) = Scope::new(interpreter::TOOL_PAGE_START, &Caller::Player, true, &clicks);
    assert!(
        call(&host, &scope, interpreter::TOOL_PAGE_START, json!({}))
            .await
            .is_err(),
        "没点过"
    );
    clicks.record(interpreter::ID, Instant::now());
    let out = call(&host, &scope, interpreter::TOOL_PAGE_START, json!({}))
        .await
        .unwrap();
    let said = scope.said.lock().unwrap().clone();
    assert_eq!(
        said,
        ["帮我盯着队友说的话，当同传：听 KOOK.exe，每句外语翻成中文，用弹幕显示。"]
    );
    assert_eq!(out.content, json!({"said": said[0]}));
    drop(end);
    clicks.record(interpreter::ID, Instant::now());
    let (scope, _end) = Scope::new(interpreter::TOOL_PAGE_STOP, &Caller::Player, true, &clicks);
    let out = call(&host, &scope, interpreter::TOOL_PAGE_STOP, json!({}))
        .await
        .unwrap();
    assert_eq!(out.content, json!({"said": interpreter::STOP_TEXT}));
    // 别人（她、外部 Agent）调：玩家点过也被拒（工具服务在问玩家之前就拒，`gate::click_only_refusal`）
    clicks.record(interpreter::ID, Instant::now());
    let (her, _end) = Scope::new(
        interpreter::TOOL_PAGE_START,
        &Caller::companion(),
        false,
        &clicks,
    );
    assert!(call(&host, &her, interpreter::TOOL_PAGE_START, json!({}))
        .await
        .is_err());
    let (mut scope, _end) = Scope::new(
        interpreter::TOOL_PAGE_STATUS,
        &Caller::Player,
        true,
        &clicks,
    );
    scope.listening = vec!["KOOK.exe".into()];
    let out = call(&host, &scope, interpreter::TOOL_PAGE_STATUS, json!({}))
        .await
        .unwrap();
    assert_eq!(
        out.content,
        json!({
            "listening": ["KOOK.exe"],
            "sessionListeners": ["KOOK.exe"],
            "recent": null,
            "app": "KOOK.exe",
            "target": "中文",
            "display": "danmaku",
            "targets": interpreter::TARGETS,
        })
    );
    host.stop(interpreter::ID).await;
}

/// 6a 过渡（审查 8）：她当同传的旧后台任务（`tongchuan`）要是用了新工具（`interpreter.speaker.start`），旧页面的“正在听”照样
/// 显示——插件在状态里交出自己在听的程序（`pluginApps`），外壳并进她的耳朵和那个后台任务（去重、不分大小写）；任务没在跑时
/// `sessionListeners` 照旧是 null（页面显示没在听）。
#[test]
fn the_old_page_also_shows_what_the_plugin_listens_to() {
    let legacy = find(interpreter::ID).unwrap().legacy.unwrap();
    let clicks = Arc::new(PageClicks::default());
    let (mut scope, _end) = Scope::new(
        interpreter::TOOL_PAGE_STATUS,
        &Caller::Player,
        true,
        &clicks,
    );
    let status = |apps: &[&str]| {
        let mut out = ToolResult::content(json!(null));
        out.structured_content = Some(json!({
            "app": "",
            interpreter::legacy::DIRECTIVE: {"listeners": interpreter::legacy::TASK, "pluginApps": apps},
        }));
        out
    };
    // 她的耳朵没在听、插件在听 Discord（她用的是新工具）：都显示 Discord
    scope.listening = Vec::new();
    let out = apply_legacy(&legacy, &scope, status(&["Discord.exe"])).unwrap();
    assert_eq!(out.content["listening"], json!(["Discord.exe"]));
    assert_eq!(out.content["sessionListeners"], json!(["Discord.exe"]));
    assert!(out.content.get(interpreter::legacy::DIRECTIVE).is_none());
    // 两边都在听：并在一起，同一个程序不重复
    scope.listening = vec!["discord.exe".into(), "KOOK.exe".into()];
    let out = apply_legacy(&legacy, &scope, status(&["Discord.exe", "TslGame.exe"])).unwrap();
    assert_eq!(
        out.content["listening"],
        json!(["discord.exe", "KOOK.exe", "TslGame.exe"])
    );
    // 插件没在听：和以前一样
    let out = apply_legacy(&legacy, &scope, status(&[])).unwrap();
    assert_eq!(out.content["listening"], json!(["discord.exe", "KOOK.exe"]));
}

/// 审查 2：插件只在调标了这一路副作用的工具时能经桥开始听——听程序认 `speaker.start`（`listens-to-game-audio`），听麦克风认
/// `mic.start`（`listens-to-microphone`）；别的工具（读、停、旧的）、标错了路的都不认。
#[test]
fn only_the_start_tools_may_open_their_own_kind_of_listening() {
    use kotone_plugin::bridge::ListenSource::{Mic, Speaker};
    assert!(listens(interpreter::TOOL_SPEAKER_START, Speaker));
    assert!(listens(interpreter::TOOL_MIC_START, Mic));
    assert!(!listens(interpreter::TOOL_SPEAKER_START, Mic));
    assert!(!listens(interpreter::TOOL_MIC_START, Speaker));
    for tool in [
        interpreter::TOOL_SPEAKER_READ,
        interpreter::TOOL_MIC_READ,
        interpreter::TOOL_STOP,
        interpreter::TOOL_STATUS,
        interpreter::TOOL_SHOW,
        interpreter::TOOL_PAGE_START,
    ] {
        assert!(!listens(tool, Speaker) && !listens(tool, Mic), "{tool}");
    }
}
