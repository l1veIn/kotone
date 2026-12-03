//! 同传（第 4 步 6a，ADR 068 / 071）从老插件表搬上插件桥：她、自动化、外部 Agent、插件页在老表里看到的同传——工具、副作用标记
//! （询问规则照它）、给谁、马上返回没有、可不可信——旧的 `interpreter.show` 和以前逐格一样（6b 起不给她），新的“听”那六个、
//! 首页的两个照写明的；老清单的旧卡片页面、推送、事件照旧（[`Legacy`]；首页和给她的规矩 6b 换成 MCP App 首页和技能）；
//! `interpreter.show` 经真宿主调真插件、外壳照插件写明的替它推送、报事件，结果和以前一样。6b 删了页面替玩家说一句
//! （`interpreter.page.*`、`Host::player_says`），首页的“开始”跑自带的自动化（`automation/interpreter_tests.rs`）。
//!
//! 以前在插件 crate 里（`src/lib.rs` 的 `manifest_and_tools_agree`、`messages_match_the_manifest`，`src/pushes.rs` 的
//! `the_show_tool_pushes_reports_and_answers`、`the_push_and_the_event_are_declared` 和
//! `the_line_is_the_translation_only_when_the_player_chose_the_bubble` 后一半）：它们要老插件契约（`kotone-plugin-api`）的清单和
//! 宿主，插件搬上桥以后只依赖 `kotone-plugin`，所以搬到外壳这边，断言一条不少；改了的写在旁边。

use std::path::PathBuf;
use std::sync::Mutex;

use kotone_core::catalog::Caller;
use kotone_plugin::host::{HostConfig, PluginHost, Services};
use kotone_plugin_api::{Observation, Playing, Push, PushForm, PushOutcome, Visibility};
use kotone_plugin_interpreter as interpreter;
use serde_json::Map;

use super::*;
use crate::plugins::gate::{CallEnd, CallScope};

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

/// 逐格：旧的 `interpreter.show` 和搬上桥以前 `kotone_plugin_interpreter::specs()`（`git show 7aa47084:plugins/interpreter/src/lib.rs`）
/// 一格一格对（6b 起不给她：老表里“给模型”这一格还在——自动化、外部 Agent 照旧调得到，她的清单不给，见下面）。新的六个：给她
/// （后台的事；在听什么、停也给自动化，停也给首页）、不马上返回，开始听带标记，读到的是别人 / 玩家说的话（不可信）。6b 删了页面的
/// 三个按钮 `interpreter.page.*`（6a 以前叫 `interpreter.status / start / stop`；开始 / 停止替玩家对她说一句），换成只给首页的
/// `interpreter.home`（状态）、`interpreter.home.save`（改设置，`writes-settings`），首页的“开始”跑自带的自动化。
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
        // 6b 起也给首页（“停止”）
        (
            interpreter::TOOL_STOP.into(),
            vec![],
            both.clone(),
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
        // 6b：只给首页
        (
            interpreter::TOOL_HOME.into(),
            vec![],
            page.clone(),
            false,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_HOME_SAVE.into(),
            s(&["writes-settings"]),
            page.clone(),
            false,
            false,
            vec![],
        ),
    ];
    let now: Vec<Cells> = adapter().tools().iter().map(cells).collect();
    assert_eq!(now, expected);
    // 给谁：开始、读、停只给她（后台的事；程序本来就拿不到别人的话，自动化用每句的事件）；在听什么也给自动化；都不给外部
    // Agent（听到的是别人、玩家自己说的话）；停也给首页；interpreter.show 6b 起不给她（技能教她用 card，两套都给她会两边都做），
    // 自动化、外部 Agent、页面照旧；首页的只给页面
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
        assert_eq!(
            audiences.sees(tool, Audience::Page),
            tool == interpreter::TOOL_STOP,
            "{tool}"
        );
    }
    for audience in [Audience::Automation, Audience::External, Audience::Page] {
        assert!(
            audiences.sees(interpreter::TOOL_SHOW, audience),
            "{audience:?}"
        );
    }
    assert!(!audiences.sees(interpreter::TOOL_SHOW, Audience::Companion));
    for tool in [interpreter::TOOL_HOME, interpreter::TOOL_HOME_SAVE] {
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

/// 合成的老清单：名字、说明、默认开照新清单（和老清单一样）；旧卡片页面、推送、事件照老清单（`legacy.toml`）。以前
/// `manifest_and_tools_agree` 查的都在：默认开、工具对得上清单。她的做法 6b 从老清单的 `[agent] rule` 并进技能
/// （`skills/interpreter/SKILL.md`，ADR 071“一个技能”）：同样的几条（交给后台、标“玩家开的”、停下时 agent.stop、“别听了”）
/// 改在技能里查，“用耳朵听（voice.listen.start）、每句用 interpreter.show 显示”换成新工具和 card（技能写明不要用旧的）。以前
/// `the_push_and_the_event_are_declared` 查的推送和事件也在，事件在新清单（事件目录照它）里和老清单一样。旧首页
/// （`ui://kotone/interpreter/home`）6b 换成 MCP App 首页，旧地址经 `OLD_PAGES` 改到新地址。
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
    assert!(m.agent.rule.is_empty(), "给她的规矩并进了技能");
    m.check_tools(&adapter().tools()).unwrap();
    // 她的做法（技能）：交给后台（标“玩家开的”，ADR 062：玩家按“停下”时同传不停）、用新的听的工具、每句用 card 原地更新
    // “这局的同传”（要弹幕时再用 danmaku）、玩家说“停止同传 / 别听了”时 agent.stop；写明不要用旧的 voice.listen.* 和
    // interpreter.show
    let (_, skill) = interpreter::SKILLS
        .iter()
        .find(|(n, _)| *n == "interpreter")
        .unwrap();
    for word in [
        "agent.start",
        "`playerStarted` 填 true",
        interpreter::TOOL_SPEAKER_START,
        interpreter::TOOL_SPEAKER_READ,
        "card {key: \"interpreter.match\"",
        "danmaku",
        "agent.stop",
        "停止同传",
        "别听了",
        "不要用 voice.listen.* 和 interpreter.show",
    ] {
        assert!(skill.contains(word), "{word}");
    }
    // 推送是卡片 + 一行、默认开、不要数据开关，卡片的页面在清单里
    let spec = m
        .push_spec(interpreter::pushes::PUSH_LINES)
        .expect("清单里要有推送 lines");
    assert_eq!(spec.title, interpreter::pushes::TITLE_LINES);
    assert_eq!(spec.forms, [PushForm::Card, PushForm::Line]);
    assert!(spec.enabled_by_default && spec.needs.is_empty() && !spec.until_done);
    assert!(m.page(interpreter::pushes::PAGE_LINES).is_some());
    assert!(
        m.page("ui://kotone/interpreter/home").is_none(),
        "旧首页换成 MCP App 首页"
    );
    assert_eq!(
        interpreter::OLD_PAGES,
        [("ui://kotone/interpreter/home", interpreter::HOME_PAGE)]
    );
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

/// 旧卡片（外壳里的 Svelte）的文字（Paraglide；6b 从插件的 `messages/zh-CN.json`、`en.json` 挪到外壳的
/// `messages/<语言>/interpreter.json`：插件的 `messages/en.json` 换成了首页的翻译）：名字、说明、推送、老清单的事件和清单里的
/// 一样；每一条都有英文。以前插件 crate 的 `messages_match_the_manifest`，断言照旧（清单换成合成的老清单）。6c 随旧卡片删。
#[test]
fn old_page_messages_match_the_manifest() {
    let zh: Map<String, Value> =
        serde_json::from_str(include_str!("../../../../messages/zh-CN/interpreter.json")).unwrap();
    let en: Map<String, Value> =
        serde_json::from_str(include_str!("../../../../messages/en/interpreter.json")).unwrap();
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
    // 外壳的文案文件开头都有一行格式说明（`$schema`，和同目录别的文件一样；挪过来以前插件里的那份没有），不是文案
    for key in zh.keys().filter(|k| *k != "$schema") {
        assert!(key.starts_with("plugin_interpreter_"), "{key}");
        assert!(en.contains_key(key), "en 缺 {key}");
    }
    assert_eq!(zh["$schema"], en["$schema"]);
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

/// 一次调用的那份老宿主（`DesktopHost::for_call`）：推送、事件、她的耳朵在听什么、在玩什么是测试给的，记下来。
struct Scope {
    listening: Vec<String>,
    playing: Option<Playing>,
    off: bool,
    pushes: Mutex<Vec<Push>>,
    events: Mutex<Vec<Reported>>,
}

/// 报到游戏上的一件事：（游戏、事件名、数据）。
type Reported = (String, String, Map<String, Value>);

impl Scope {
    /// `caller` 调 `tool` 那一次。
    fn new(tool: &str, caller: &Caller) -> (Self, CallEnd) {
        let (_scope, end) = CallScope::open(interpreter::ID, tool, caller);
        let host = Self {
            listening: Vec::new(),
            playing: None,
            off: false,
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
    // 6b 起她调不到 interpreter.show（技能教她用 card）：以前的自动化、外部 Agent 照旧调，记成自动化
    let caller = Caller::automation("player.show-line", kotone_core::catalog::Author::Player);
    let (mut scope, _end) = Scope::new(interpreter::TOOL_SHOW, &caller);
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

    let (mut off, _end) = Scope::new(interpreter::TOOL_SHOW, &caller);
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

/// 首页（6b，换掉旧页面的 `interpreter.page.*`）经真宿主调真插件：状态带着设置和能选的语言（以前 `page.status` 的那几样），在听
/// 什么照插件自己的 `sessions`（6a 的“并进她的耳朵”那层近似去掉了：旧测试 `the_old_page_also_shows_what_the_plugin_listens_to`
/// 测的就是那层近似，跟着删的 `pluginApps` 指令一起换成这里）；页面的旧按钮名调不到了（以前页面点了才放行的“替玩家说一句”整个
/// 没了：替代它的是首页跑自带的自动化，`automation/interpreter_tests.rs`）。
#[tokio::test]
async fn the_home_page_reads_its_own_state_and_the_old_buttons_are_gone() {
    let (host, _home) = plugin_host(json!({"app": "KOOK.exe", "display": "danmaku"})).await;
    let (scope, _end) = Scope::new(interpreter::TOOL_HOME, &Caller::Player);
    let out = call(&host, &scope, interpreter::TOOL_HOME, json!({}))
        .await
        .unwrap();
    let home = out.structured_content.unwrap_or(out.content);
    assert_eq!(
        home["prefs"],
        json!({"app": "KOOK.exe", "target": "中文", "display": "danmaku"})
    );
    assert_eq!(home["targets"], json!(interpreter::TARGETS));
    assert_eq!(home["sessions"], json!([]));
    assert!(home.get("listening").is_none() && home.get("sessionListeners").is_none());
    for old in [
        "interpreter.page.status",
        "interpreter.page.start",
        "interpreter.page.stop",
    ] {
        let (scope, _end) = Scope::new(old, &Caller::Player);
        assert!(call(&host, &scope, old, json!({})).await.is_err(), "{old}");
    }
    host.stop(interpreter::ID).await;
}

/// ADR 071 验收第 3 条（第 4 步 6b）：玩家关掉同传插件，她后台那件事接着调同传的工具时拿到“插件没在运行”（插件进程停了：
/// `call_on` 照 `NOT_RUNNING` 写；还没停、开关先关了的那一下，`plugins::run_call` 回“插件关着”）；技能写明这两种都说一声同传停了、
/// 结束、不重试。
#[tokio::test]
async fn a_switched_off_interpreter_answers_not_running_and_the_skill_says_stop() {
    let (host, _home) = plugin_host(json!({})).await;
    let (scope, _end) = Scope::new(interpreter::TOOL_SPEAKER_READ, &Caller::companion());
    host.stop(interpreter::ID).await;
    for (tool, args) in [
        (interpreter::TOOL_SPEAKER_READ, json!({"session": "s-1"})),
        (interpreter::TOOL_STATUS, json!({})),
    ] {
        let error = call(&host, &scope, tool, args).await.unwrap_err();
        assert!(
            error.starts_with(&format!("「同传」{}", kotone_plugin::host::NOT_RUNNING)),
            "{tool}：{error}"
        );
    }
    let (_, skill) = interpreter::SKILLS
        .iter()
        .find(|(n, _)| *n == "interpreter")
        .unwrap();
    let rule = skill
        .lines()
        .find(|l| l.contains(kotone_plugin::host::NOT_RUNNING))
        .expect("技能写了插件没在运行时怎么办");
    assert!(rule.contains("插件关着"), "{rule}");
    assert!(
        rule.contains("同传停了") && rule.contains("不要重试"),
        "{rule}"
    );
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
        interpreter::TOOL_HOME,
        interpreter::TOOL_HOME_SAVE,
    ] {
        assert!(!listens(tool, Speaker) && !listens(tool, Mic), "{tool}");
    }
}
