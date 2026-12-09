//! 同传自带两条自动化（`listen.luau` 队友外语同传、`speak.luau` 我的发言同传）在真实脚本引擎和安排分发上的测试：
//! - 事件触发元数据与参数（[`interpreter::EVENT_HEARD`]，`mode = "queued"`）；
//! - `listen.luau`：快速跳过（空、纯标点/数字、单字杂音、已是目标语言）、`llm.complete` JSON 解析与防失控裁剪、`问你：` 前缀、
//!   气泡/弹幕卡片输出、`interpreter.record` 回写；
//! - `speak.luau`：快速跳过、目标语言优先级（`args.target` > `prefs.speakTarget` > `detectedTeammateLanguage` > 英语）、
//!   `chat` 模式与 `game-voice.say` 语音模式；
//! - 安排分发与运行时安全不变量（3.1）：`game-voice` 默认关时 `prepare()` 不挡 `speak.luau`，但运行时真调 `game-voice.say`
//!   （插件关着或第二档 `game_voice.say` 关着）必须拦截；无游戏窗口时 `prepare()` 放行，但运行时真调 `chat()` 必须拦截。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::{Author, Caller};
use kotone_core::permissions::{PluginAutomations, Table, OUTPUT_GAME_VOICE, PERMISSION_DENIED};
use kotone_core::settings::Settings;
use kotone_core::tools::{WindowIdentity, WindowInfo};
use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
use kotone_plugin_interpreter as interpreter;
use kotone_script::library::{instance_event_args, validate_args, Automation, AutomationLibrary};
use kotone_script::runs::RunTarget;
use kotone_script::triggers::{RunMode, Trigger};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

use super::program::{program_tool, tool_reply, Waited};
use super::{grants, prepare, Cause, ProgramRequest, ToolRules};

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(interpreter::MANIFEST).unwrap()
}

/// 实例 id（插件 id + 说明里的 id）。
fn instance(name: &str) -> String {
    format!("{}.{name}", interpreter::ID)
}

/// 照启动时那样装上内置插件（清单 + 进程内，不启动）和它们自带的自动化。
fn host(home: &Path) -> PluginHost {
    let host = PluginHost::with_runtime(
        HostConfig::new(home, "0.2.0-test"),
        Arc::new(NoServices),
        Arc::new(Bus::default()),
        tauri::async_runtime::handle().inner().clone(),
    );
    for (manifest, launch) in crate::plugins::host::builtin::launches() {
        host.add(manifest, launch).unwrap();
    }
    for (id, files) in crate::plugins::host::builtin::automations() {
        host.embed_automations(&id, files).unwrap();
    }
    host
}

/// 权限表里同传那一行：Kotone 自己带的（第二档默认开）。
fn table() -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        interpreter::ID.into(),
        PluginAutomations {
            name: manifest().name,
            builtin: true,
            declared_tools: super::bundled::declared_tools(&manifest()),
            ..PluginAutomations::default()
        },
    );
    table
}

/// 读成实例（和启动、插件变化时同一套：`bundled::bundles_with`），返回 `name` 那一条。
fn synced(
    library: &AutomationLibrary,
    host: &PluginHost,
    settings: &Settings,
    name: &str,
) -> Automation {
    let events = super::bundled::tests::events(host, settings);
    let bundles = super::bundled::bundles_with(host, settings, &events, &table());
    library.set_bundles(bundles).unwrap();
    library.get(&instance(name)).expect("记成了实例")
}

/// 实例的程序（说明后面那段，和实例运行时一样）。
fn program(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

struct InterpreterHost {
    rules: ToolRules,
    called: Vec<String>,
    states: HashMap<String, Value>,
    llm_reply: Mutex<Value>,
    has_window: bool,
    llm_calls: Mutex<Vec<Value>>,
    record_calls: Mutex<Vec<Value>>,
    voice_calls: Mutex<Vec<Value>>,
    chats: Mutex<Vec<(String, Option<String>)>>,
    cards: Mutex<Vec<Card>>,
    danmakus: Mutex<Vec<String>>,
}

impl InterpreterHost {
    fn new(
        source: &str,
        settings: Settings,
        table: Table,
        states: HashMap<String, Value>,
        llm_reply: Value,
        has_window: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            rules: ToolRules::of(settings).for_plugin(interpreter::ID, table),
            called: kotone_script::library::tools_called(source).unwrap(),
            states,
            llm_reply: Mutex::new(llm_reply),
            has_window,
            llm_calls: Mutex::default(),
            record_calls: Mutex::default(),
            voice_calls: Mutex::default(),
            chats: Mutex::default(),
            cards: Mutex::default(),
            danmakus: Mutex::default(),
        })
    }

    fn run(self: &Arc<Self>, source: &str, args: &Map<String, Value>) -> kotone_script::RunReport {
        kotone_script::run_with_args(
            source,
            args,
            self.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        )
    }
}

impl ScriptHost for InterpreterHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: u64, cancel: &Cancel) -> bool {
        !cancel.is_cancelled()
    }
    fn game_focused(&self) -> bool {
        self.has_window
    }
    fn require_window(&self) -> Result<(), String> {
        if self.has_window {
            Ok(())
        } else {
            Err("这次运行没有绑定游戏窗口（安排时没看出程序要操作游戏）：按键、打字、鼠标、看屏幕、发到游戏聊天都用不了".into())
        }
    }
    fn key(&self, _: KeyAction, _: &str) -> Result<(), String> {
        Err("测试不按键".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("测试不打字".into())
    }
    fn chat(&self, text: &str, channel: Option<&str>) -> Result<(), String> {
        self.require_window()?;
        self.chats
            .lock()
            .unwrap()
            .push((text.to_string(), channel.map(str::to_string)));
        Ok(())
    }
    fn brightness(&self, _: Region) -> Result<f64, String> {
        Err("没有屏幕".into())
    }
    fn color_at(&self, _: f64, _: f64) -> Result<[u8; 3], String> {
        Err("没有屏幕".into())
    }
    fn pixels(&self, _: Region) -> Result<Pixels, String> {
        Err("没有屏幕".into())
    }
    fn ocr(&self, _: Region) -> Result<Vec<TextLine>, String> {
        Err("没有屏幕".into())
    }
    fn image(&self, _: &str) -> Result<Pixels, String> {
        Err("没有图片".into())
    }
    fn mouse(&self, _: MouseAction) -> Result<(), String> {
        Err("测试不点鼠标".into())
    }
    fn say(&self, _: &Say, _: bool) -> Result<(), String> {
        Err("测试不说话".into())
    }
    fn danmaku(&self, text: &str) -> Result<(), String> {
        self.danmakus.lock().unwrap().push(text.to_string());
        Ok(())
    }
    fn card(&self, card: &Card) -> Result<(), String> {
        self.cards.lock().unwrap().push(card.clone());
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn state(&self, path: &str) -> Result<Value, String> {
        program_tool(
            &self.called,
            &self.rules,
            kotone_core::catalog::state::GET,
            Some(&Default::default()),
        )?;
        Ok(self.states.get(path).cloned().unwrap_or(Value::Null))
    }
    fn tool(&self, name: &str, args: &Value) -> Result<ToolReply, String> {
        let entry = program_tool(&self.called, &self.rules, name, Some(&Default::default()))?;
        let content = match name {
            kotone_core::catalog::host::foundation::TOOL_LLM_COMPLETE => {
                self.llm_calls.lock().unwrap().push(args.clone());
                self.llm_reply.lock().unwrap().clone()
            }
            interpreter::TOOL_RECORD => {
                self.record_calls.lock().unwrap().push(args.clone());
                json!({"recorded": true, "historyLen": 1, "truncated": false})
            }
            kotone_plugin_game_voice::TOOL_SAY => {
                let caller = Caller::automation(
                    instance(interpreter::AUTOMATION_SPEAK),
                    Author::Plugin {
                        id: interpreter::ID.into(),
                    },
                );
                let perm = self.rules.for_plugin_table_for_test();
                grants::output_gate(&perm, &caller, &[], OUTPUT_GAME_VOICE)?;
                self.voice_calls.lock().unwrap().push(args.clone());
                json!({"status": "ok"})
            }
            other => panic!("未预期的工具调用：{other}"),
        };
        let reply = crate::foundation::catalog::Reply {
            content,
            structured: None,
        };
        tool_reply(name, entry.untrusted, Waited::Done(Ok(reply)), |_| {})
    }
}

fn heard_event(data: Value) -> Event {
    Event::new(interpreter::EVENT_HEARD, Caller::plugin(interpreter::ID))
        .with_data(data.as_object().unwrap().clone())
}

fn base_states(prefs: Value, detected: Option<&str>) -> HashMap<String, Value> {
    let mut map = HashMap::new();
    map.insert("interpreter.prefs".into(), prefs);
    map.insert(
        "interpreter.detectedTeammateLanguage".into(),
        detected.map_or(Value::Null, |s| json!(s)),
    );
    map.insert("game-library.foreground".into(), json!("lol"));
    map.insert(
        "game-library.known".into(),
        json!([{"id": "lol", "name": "英雄联盟"}]),
    );
    map
}

/// 同传开着（v0.2 起默认关，由引导按需开启）。
fn interp_on() -> Settings {
    let mut settings = Settings::default();
    settings
        .plugins
        .entry(interpreter::ID.into())
        .or_default()
        .enabled = Some(true);
    settings
}

#[test]
fn listen_automation_metadata_and_fast_skips() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let listen = synced(
        &library,
        &host,
        &interp_on(),
        interpreter::AUTOMATION_LISTEN,
    );
    assert_eq!(listen.name, "队友外语同传");
    assert_eq!(
        super::automation_json(&listen, false)["instance"]["enabled"],
        true
    );
    let Some(Trigger::Event(on)) = &listen.on else {
        panic!("listen 应为事件触发");
    };
    assert_eq!(on.event, [interpreter::EVENT_HEARD]);
    assert_eq!(on.matches.get("source"), Some(&json!("speaker")));
    assert_eq!(on.mode, RunMode::Queued);

    let source = program(&listen);
    for (text, language) in [
        ("   ", None),
        ("??!! 123 ... 。！？", None),
        ("a", Some("en")),
        ("Let's push mid", Some("zh-CN")),
        ("我去打大龙", None),
    ] {
        let evt = heard_event(json!({
            "text": text,
            "source": "speaker",
            "session": "s1",
            "app": "Discord.exe",
            "language": language,
            "atMs": 1000,
            "history": [],
            "recent": []
        }));
        let args = instance_event_args(&listen.params, &evt).unwrap();
        let runner = InterpreterHost::new(
            &source,
            interp_on(),
            table(),
            base_states(
                json!({"target": "中文", "display": "bubble", "engineTool": "llm.complete"}),
                None,
            ),
            json!({"json": {"t": "不该调用", "skip": false, "ask": false}}),
            false,
        );
        let report = runner.run(&source, &args);
        assert_eq!(report.outcome, Outcome::Finished, "{text}: {report:?}");
        assert!(
            runner.llm_calls.lock().unwrap().is_empty(),
            "应快速跳过不调 LLM：{text}"
        );
        assert!(runner.cards.lock().unwrap().is_empty());
        assert!(runner.record_calls.lock().unwrap().is_empty());
    }

    tauri::async_runtime::block_on(host.shutdown());
}

#[test]
fn listen_automation_translates_displays_card_danmaku_and_records() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let listen = synced(
        &library,
        &host,
        &interp_on(),
        interpreter::AUTOMATION_LISTEN,
    );
    let source = program(&listen);

    let evt = heard_event(json!({
        "text": "Are you ready to push mid?",
        "source": "speaker",
        "session": "s-1",
        "app": "Discord.exe",
        "language": "en",
        "atMs": 123456,
        "history": [{"role": "user", "content": "<src>hi</src>"}, {"role": "assistant", "content": "{\"t\":\"嗨\"}"}],
        "recent": ["hi"]
    }));
    let args = instance_event_args(&listen.params, &evt).unwrap();

    // 1. 气泡模式 + ask=true：卡片带“问你：”、floating=true、不弹幕、写回 record
    let runner = InterpreterHost::new(
        &source,
        interp_on(),
        table(),
        base_states(
            json!({"target": "中文", "display": "bubble", "engineTool": "custom.mt"}),
            None,
        ),
        json!({"json": {"t": "你准备好推中了吗？", "skip": false, "ask": true}}),
        false,
    );
    let report = runner.run(&source, &args);
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    let llm = runner.llm_calls.lock().unwrap();
    assert_eq!(llm.len(), 1);
    assert_eq!(llm[0]["tool"], "custom.mt");
    assert_eq!(llm[0]["input"], "<src>Are you ready to push mid?</src>");
    assert!(llm[0]["system"].as_str().unwrap().contains("英雄联盟"));
    assert_eq!(llm[0]["messages"].as_array().unwrap().len(), 2);

    let cards = runner.cards.lock().unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].key.as_deref(), Some("interpreter.match"));
    assert_eq!(cards[0].summary, "问你：你准备好推中了吗？");
    assert!(!cards[0].hide_floating);
    let line = cards[0].append.as_ref().unwrap();
    assert_eq!(line.text, "问你：你准备好推中了吗？");
    assert_eq!(line.detail.as_deref(), Some("Are you ready to push mid?"));
    assert!(runner.danmakus.lock().unwrap().is_empty());

    let records = runner.record_calls.lock().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0],
        json!({
            "session": "s-1",
            "orig": "Are you ready to push mid?",
            "trans": "你准备好推中了吗？",
            "source": "speaker",
            "app": "Discord.exe",
            "language": "en",
            "atMs": 123456
        })
    );

    // 2. 弹幕模式：card hide_floating=true + danmaku()
    let runner = InterpreterHost::new(
        &source,
        interp_on(),
        table(),
        base_states(
            json!({"target": "中文", "display": "danmaku", "engineTool": "llm.complete"}),
            None,
        ),
        json!({"json": {"t": "推中路", "skip": false, "ask": false}}),
        false,
    );
    let report = runner.run(&source, &args);
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    let cards = runner.cards.lock().unwrap();
    assert!(cards[0].hide_floating);
    assert_eq!(*runner.danmakus.lock().unwrap(), ["推中路"]);

    // 3. skip=true 或超长失控输出保护
    let runner = InterpreterHost::new(
        &source,
        interp_on(),
        table(),
        base_states(json!({"target": "中文", "display": "bubble"}), None),
        json!({"json": {"t": "", "skip": true, "ask": false}}),
        false,
    );
    assert_eq!(runner.run(&source, &args).outcome, Outcome::Finished);
    assert!(runner.cards.lock().unwrap().is_empty());
    assert!(runner.record_calls.lock().unwrap().is_empty());

    let huge = "译".repeat(500);
    let runner = InterpreterHost::new(
        &source,
        interp_on(),
        table(),
        base_states(json!({"target": "中文", "display": "bubble"}), None),
        json!({"json": {"t": huge, "skip": false, "ask": false}}),
        false,
    );
    assert_eq!(runner.run(&source, &args).outcome, Outcome::Finished);
    let rec_trans = runner.record_calls.lock().unwrap()[0]["trans"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        rec_trans.chars().count() <= 200,
        "失控长度应被裁剪：{}",
        rec_trans.chars().count()
    );

    tauri::async_runtime::block_on(host.shutdown());
}

#[test]
fn speak_automation_supports_chat_and_voice_modes_and_target_fallback() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let speak = synced(&library, &host, &interp_on(), interpreter::AUTOMATION_SPEAK);
    assert_eq!(speak.name, "我的发言同传");
    assert_eq!(
        super::automation_json(&speak, false)["instance"]["enabled"],
        false
    );
    let Some(Trigger::Event(on)) = &speak.on else {
        panic!("speak 应为事件触发");
    };
    assert_eq!(on.event, [interpreter::EVENT_HEARD]);
    assert_eq!(on.matches.get("source"), Some(&json!("mic")));
    assert_eq!(on.mode, RunMode::Queued);

    let source = program(&speak);

    // 1. < 2 字杂音快速跳过
    let short_evt = heard_event(json!({
        "text": "嗯",
        "source": "mic",
        "session": "m-1",
        "language": "zh",
        "atMs": 2000,
        "history": [],
        "recent": []
    }));
    let short_args = instance_event_args(&speak.params, &short_evt).unwrap();
    let runner = InterpreterHost::new(
        &source,
        interp_on(),
        table(),
        base_states(json!({"speakOutput": "chat"}), Some("ja")),
        json!({"json": {"t": "うん", "skip": false}}),
        true,
    );
    assert_eq!(runner.run(&source, &short_args).outcome, Outcome::Finished);
    assert!(runner.llm_calls.lock().unwrap().is_empty());

    // 2. chat 模式 + 自动跟随 detectedTeammateLanguage ("ja" -> "日语")
    let mic_evt = heard_event(json!({
        "text": "我去拿大龙",
        "source": "mic",
        "session": "m-1",
        "language": "zh",
        "atMs": 3000,
        "history": [],
        "recent": []
    }));
    let mic_args = instance_event_args(&speak.params, &mic_evt).unwrap();
    let runner = InterpreterHost::new(
        &source,
        interp_on(),
        table(),
        base_states(
            json!({"speakOutput": "chat", "speakTarget": "", "engineTool": "llm.complete"}),
            Some("ja"),
        ),
        json!({"json": {"t": "バロン取るわ", "skip": false}}),
        true,
    );
    let report = runner.run(&source, &mic_args);
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    let llm_sys = runner.llm_calls.lock().unwrap()[0]["system"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(llm_sys.contains("日语"), "{llm_sys}");
    assert_eq!(
        *runner.chats.lock().unwrap(),
        [("バロン取るわ".to_string(), Some("team".to_string()))]
    );
    assert_eq!(runner.record_calls.lock().unwrap().len(), 1);

    // 3. voice 模式（开黑语音启用 + game_voice.say 第二档允许）
    let mut settings = interp_on();
    settings
        .plugins
        .entry(kotone_plugin_game_voice::ID.into())
        .or_default()
        .enabled = Some(true);
    let mut voice_args = mic_args.clone();
    voice_args.insert("output".into(), json!("voice"));
    let runner = InterpreterHost::new(
        &source,
        settings,
        table(),
        base_states(
            json!({"speakOutput": "chat", "speakTarget": "英语"}),
            Some("ja"),
        ),
        json!({"json": {"t": "Taking Baron", "skip": false}}),
        false,
    );
    let report = runner.run(&source, &voice_args);
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    let llm_sys = runner.llm_calls.lock().unwrap()[0]["system"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(llm_sys.contains("英语"), "{llm_sys}");
    assert_eq!(
        *runner.voice_calls.lock().unwrap(),
        [json!({"text": "Taking Baron"})]
    );
    assert!(runner.chats.lock().unwrap().is_empty());

    tauri::async_runtime::block_on(host.shutdown());
}

#[test]
fn speak_dispatch_polish_and_runtime_safety_invariants() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let speak = synced(&library, &host, &interp_on(), interpreter::AUTOMATION_SPEAK);
    let source = program(&speak);
    let caller = Caller::automation(
        speak.id.clone(),
        Author::Plugin {
            id: interpreter::ID.into(),
        },
    );

    // 1. game-voice 插件默认关着时，prepare() 不拦截 speak.luau（推迟到运行时若真调 game-voice.say 再拦截）
    let default_settings = interp_on();
    assert!(
        !default_settings.plugin_enabled(kotone_plugin_game_voice::ID, false),
        "开黑语音默认关"
    );
    let action_no_win = prepare(
        ProgramRequest {
            name: &speak.name,
            source: &source,
            automation_id: Some(speak.id.clone()),
            args: validate_args(&speak.params, &Map::new()).unwrap(),
        },
        Some(&speak.confirmed),
        Cause::default(),
        &caller,
        true,
        ToolRules::of(default_settings.clone()).for_plugin(interpreter::ID, table()),
        &table(),
        || Err("当前没有前台窗口".into()),
    )
    .expect("speak.luau 在 game-voice 关闭且无前台窗口时仍可安排");
    assert!(
        action_no_win.target.is_none(),
        "无游戏窗口时 best-effort 绑定为 None"
    );

    // 2. 若前台确实有允许自动化输入的游戏窗口，仍正常绑定目标窗口（chat 模式可用）
    let sample_window = || {
        Ok((
            RunTarget {
                handle: 42,
                pid: 1001,
                process_started_at: Some(1),
                label: "英雄联盟 (League of Legends.exe)".into(),
            },
            WindowInfo {
                identity: WindowIdentity {
                    handle: 42,
                    pid: 1001,
                    process_started_at: Some(1),
                },
                title: "英雄联盟".into(),
                class_name: String::new(),
                process_name: Some("League of Legends.exe".into()),
                visible: true,
                minimized: false,
                cloaked: false,
                foreground: true,
                client_rect: None,
                monitor_rect: None,
                dpi: None,
            },
        ))
    };
    let action_with_win = prepare(
        ProgramRequest {
            name: &speak.name,
            source: &source,
            automation_id: Some(speak.id.clone()),
            args: validate_args(&speak.params, &Map::new()).unwrap(),
        },
        Some(&speak.confirmed),
        Cause::default(),
        &caller,
        true,
        ToolRules::of(default_settings.clone()).for_plugin(interpreter::ID, table()),
        &table(),
        sample_window,
    )
    .expect("有游戏窗口时正常绑定");
    assert!(action_with_win.target.is_some());

    // 3. 普通非软依赖插件关闭时仍应在 prepare() 被拦截（不破坏原有 ToolRules::check）
    let mut lol_off_settings = interp_on();
    lol_off_settings
        .plugins
        .entry("lol".into())
        .or_default()
        .enabled = Some(false);
    let non_uses_err = prepare(
        ProgramRequest {
            name: "测试",
            source: "tool('lol.match') chat('hi')",
            automation_id: Some(speak.id.clone()),
            args: Map::new(),
        },
        Some(&Default::default()),
        Cause::default(),
        &caller,
        true,
        ToolRules::of(lol_off_settings).for_plugin(interpreter::ID, table()),
        &table(),
        sample_window,
    )
    .unwrap_err();
    assert!(non_uses_err.contains("插件关着"), "{non_uses_err}");

    // 4. 安全不变量一：无绑定窗口（target=None, players_voice=false）时，chat() 在运行时必须失败
    let mic_evt = heard_event(json!({
        "text": "我去拿大龙",
        "source": "mic",
        "session": "m-1",
        "language": "zh",
        "atMs": 4000,
        "history": [],
        "recent": []
    }));
    let chat_args = instance_event_args(&speak.params, &mic_evt).unwrap();
    let runner_no_win = InterpreterHost::new(
        &source,
        default_settings.clone(),
        table(),
        base_states(json!({"speakOutput": "chat"}), Some("en")),
        json!({"json": {"t": "Taking Baron", "skip": false}}),
        false,
    );
    let report = runner_no_win.run(&source, &chat_args);
    let Outcome::Error(err) = &report.outcome else {
        panic!("无窗口调用 chat() 应失败：{report:?}");
    };
    assert!(err.contains("没有绑定游戏窗口"), "{err}");

    // 5. 安全不变量二a：game-voice 插件关闭时，运行时调 game-voice.say 必须被拒
    let mut voice_args = chat_args.clone();
    voice_args.insert("output".into(), json!("voice"));
    let runner_gv_off = InterpreterHost::new(
        &source,
        default_settings,
        table(),
        base_states(json!({"speakOutput": "voice"}), Some("en")),
        json!({"json": {"t": "Taking Baron", "skip": false}}),
        false,
    );
    let report = runner_gv_off.run(&source, &voice_args);
    let Outcome::Error(err) = &report.outcome else {
        panic!("game-voice 关闭时调 game-voice.say 应失败：{report:?}");
    };
    assert!(err.contains("开黑语音") && err.contains("关着"), "{err}");

    // 6. 安全不变量二b：game-voice 插件开启但第二档 game_voice.say 权限关闭时，运行时调 game-voice.say 必须被拒
    let mut gv_on_settings = interp_on();
    gv_on_settings
        .plugins
        .entry(kotone_plugin_game_voice::ID.into())
        .or_default()
        .enabled = Some(true);
    let mut denied_table = table();
    denied_table
        .plugin_automations
        .get_mut(interpreter::ID)
        .unwrap()
        .outputs
        .insert(OUTPUT_GAME_VOICE.into(), false);
    let runner_perm_off = InterpreterHost::new(
        &source,
        gv_on_settings,
        denied_table,
        base_states(json!({"speakOutput": "voice"}), Some("en")),
        json!({"json": {"t": "Taking Baron", "skip": false}}),
        false,
    );
    let report = runner_perm_off.run(&source, &voice_args);
    let Outcome::Error(err) = &report.outcome else {
        panic!("game_voice.say 第二档关闭时调 game-voice.say 应失败：{report:?}");
    };
    assert!(err.contains(PERMISSION_DENIED), "{err}");

    tauri::async_runtime::block_on(host.shutdown());
}

/// 第 4 步 6c（ADR 071 第 3 期“删掉的”、ADR 072）：玩家写的自动化拿以前的“同传翻好一句”当触发的，升级时不改成“同传听到一句”
/// （数据对不上：以前是译文，现在是原话），触发不动、记一笔说为什么、现在用什么；程序里调了删掉的旧工具（显示一句）的、写着
/// `interpreter.*`（现在会多匹配到“听到一句”）的也记一笔。和游戏中心的 `game.*`（069 那一次搬迁）分开说；别的事件不算。
/// 每一次搬迁只做一次（库里记着做过的）。
#[test]
fn automations_on_the_old_interpreter_event_keep_their_trigger_and_get_a_note() {
    let retired = interpreter::upgrade::RETIRED_EVENTS[0];
    let wildcard = format!("{}.*", interpreter::ID);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({
        "version": 1, "nextId": 4,
        "automations": [
            {"id": "auto-1", "name": "翻好就念", "params": [],
             "action": {"kind": "program", "source": "tool('interpreter.show', {text = 'x'})"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": [retired, "game.match_ended", interpreter::EVENT_HEARD]}},
            {"id": "auto-2", "name": "听到就记", "params": [],
             "action": {"kind": "program", "source": "say('听到了')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": [interpreter::EVENT_HEARD]}},
            {"id": "auto-3", "name": "同传的事", "params": [],
             "action": {"kind": "program", "source": "say('同传')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": [wildcard.as_str(), "*"]}}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let gone = super::retired_events();
    assert!(gone(retired) && gone("game.match_ended") && !gone(interpreter::EVENT_HEARD));
    let bindings = [kotone_core::hotkey_bindings::Binding(
        json!({"key": "F7", "tool": "interpreter.show", "args": {"text": "x"}}),
    )];
    let notes = super::upgrade_library(&library, &bindings);
    let Some(kotone_script::triggers::Trigger::Event(on)) = library.get("auto-1").unwrap().on
    else {
        panic!("还是事件触发");
    };
    assert_eq!(
        on.event,
        [retired, "game.match_ended", interpreter::EVENT_HEARD],
        "触发没改"
    );
    let Some(kotone_script::triggers::Trigger::Event(on)) = library.get("auto-3").unwrap().on
    else {
        panic!("还是事件触发");
    };
    assert_eq!(on.event, [wildcard.as_str(), "*"], "触发没改");
    // 069 那一次：游戏中心的；071 这一次：同传删掉的事件、通配、旧工具、热键
    assert_eq!(notes.len(), 5, "{notes:?}");
    assert!(notes[0].contains("game.match_ended") && notes[0].contains("游戏中心"));
    assert!(!notes[0].contains(retired));
    assert!(notes[1].contains(retired) && notes[1].contains(interpreter::EVENT_HEARD));
    assert!(notes[1].contains("原话") && !notes[1].contains("游戏中心"));
    assert!(
        notes[2].contains("同传的事") && notes[2].contains(&wildcard) && !notes[2].contains("、*"),
        "通配记一笔，全部（*）不算：{}",
        notes[2]
    );
    assert!(notes[2].contains(interpreter::EVENT_HEARD));
    assert!(notes[3].contains("翻好就念") && notes[3].contains("interpreter.show 这个工具没了"));
    assert!(notes[4].contains("F7") && notes[4].contains("interpreter.show"));
    assert!(!notes.iter().any(|n| n.contains("听到就记")), "{notes:?}");
    drop(library);
    let again = AutomationLibrary::open(path).unwrap();
    assert!(
        super::upgrade_library(&again, &bindings).is_empty(),
        "只做一次"
    );
}

/// 第 4 步 6c 审查 8：跑过 069 那一次搬迁的库（以前只记“改写过一次”，`eventsRenamedIn`）不再记游戏中心的那几笔，照样补上 071
/// 这一次：同传删掉的事件、程序里的 `interpreter.show`、热键上的 `interpreter.show`；游戏中心删的工具（`game.focus`）不再记。再跑
/// 一次什么都不记。
#[test]
fn a_library_that_ran_the_069_upgrade_still_gets_the_071_notes_once() {
    let retired = interpreter::upgrade::RETIRED_EVENTS[0];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({
        "version": 1, "nextId": 2, "eventsRenamedIn": "0.2.0",
        "automations": [
            {"id": "auto-1", "name": "翻好就念", "params": [],
             "action": {"kind": "program", "source": "tool('interpreter.show', {text = 'x'}) tool('game.focus', {id = 'x'})"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": [retired, "game.match_ended"]}}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let bindings = [
        kotone_core::hotkey_bindings::Binding(
            json!({"key": "F7", "tool": "interpreter.show", "args": {"text": "x"}}),
        ),
        kotone_core::hotkey_bindings::Binding(
            json!({"key": "F8", "tool": "game.focus", "args": {"id": "x"}}),
        ),
    ];
    let notes = super::upgrade_library(&library, &bindings);
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes[0].contains(retired) && !notes[0].contains("game.match_ended"));
    assert!(notes[1].contains("interpreter.show 这个工具没了") && !notes[1].contains("game.focus"));
    assert!(notes[2].contains("F7") && !notes.iter().any(|n| n.contains("F8")));
    drop(library);
    let again = AutomationLibrary::open(path).unwrap();
    assert!(
        super::upgrade_library(&again, &bindings).is_empty(),
        "只补一次"
    );
}

/// 第 4 步 6c：程序里 `tool("interpreter.show")`、`tool("voice.listen.stop")`（删掉了，`kotone_core::upgrade::REMOVED_TOOLS`）拿到的
/// 错误就是“这个工具没了、现在用什么”那一句（和热键、外部 Agent 同一句），不说成“找不到工具、名字写错了”；没删过的照旧。
#[test]
fn a_program_calling_a_removed_tool_is_told_what_replaced_it() {
    let rules = ToolRules::of(Settings::default());
    for old in ["interpreter.show", "voice.listen.stop"] {
        let called = vec![old.to_string()];
        let err = program_tool(&called, &rules, old, None).unwrap_err();
        assert_eq!(
            Some(err),
            kotone_core::upgrade::removed_tool_note(old),
            "{old}"
        );
    }
    let called = vec!["nope.tool".to_string()];
    let err = program_tool(&called, &rules, "nope.tool", None).unwrap_err();
    assert!(err.contains("找不到工具"), "{err}");
}
