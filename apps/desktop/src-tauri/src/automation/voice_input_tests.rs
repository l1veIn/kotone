//! ADR 070 第 2 期（第 4 步 2b）的验收（Rust 这一半）：“语音输入”是语音输入插件自带的自动化（`plugins/voice-input/automations/
//! talk.luau`，编进 Kotone，外壳启动时交给宿主）。这里照启动时那样装上内置插件和它们自带的自动化、照真的读法记成实例，真的脚本
//! 引擎跑真的程序；`tool()` 先过和真宿主同一道判断（[`program_tool`]）再交给真的语音输入插件（没有 Key：`NoServices` 不给模型，
//! 润色、翻译跳过，只做屏蔽词）。听（`listen`）、发到游戏聊天（`chat`）、问玩家（`ask_player`）、卡片是假的：只记下来，
//! 照测试给的结果回。悬浮窗那一半（“语音输入 · 在听 → 发出去了”）在 `bubble.rs` 的测试和 Playwright 里。

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kotone_core::bus::Bus;
use kotone_core::catalog::{Author, Caller};
use kotone_core::hotkey_custom::CustomState;
use kotone_core::hotkey_hold::{Press, ThisKey};
use kotone_core::listen_once::{Heard, ListenArgs, Until};
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_plugin::host::{HostConfig, NoServices, PluginHost, Services};
use kotone_plugin_voice_input as vi;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::{
    AskPlayer, Asked, Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say,
    ScriptHost, TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

use super::program::program_tool;
use super::ToolRules;

mod modes;
mod upgrade;

/// “语音输入”那条实例的 id（插件 id + 说明里的 id）。
pub(super) const TALK: &str = "voice-input.talk";

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(vi::MANIFEST).unwrap()
}

/// 照启动时那样装上内置插件（清单 + 进程内）和它们自带的自动化（`plugins/host/mod.rs` 的启动那一段）。
pub(super) fn host(home: &Path) -> PluginHost {
    host_with(home, Arc::new(NoServices))
}

/// [`host`]，外壳给插件的服务换成 `services`。
fn host_with(home: &Path, services: Arc<dyn Services>) -> PluginHost {
    let host = PluginHost::with_runtime(
        HostConfig::new(home, "0.2.0-test"),
        services,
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

/// 权限表里语音输入那一行：Kotone 自己带的（第二档默认开）。
fn table() -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        vi::ID.into(),
        PluginAutomations {
            name: manifest().name,
            builtin: true,
            declared_tools: super::bundled::declared_tools(&manifest()),
            ..PluginAutomations::default()
        },
    );
    table
}

/// 读成实例（和启动、插件变化时同一套：`bundled::bundles_with`）。
fn synced(library: &AutomationLibrary, host: &PluginHost, settings: &Settings) {
    let events = super::bundled::tests::events(host, settings);
    let bundles = super::bundled::bundles_with(host, settings, &events, &table());
    library.set_bundles(bundles).unwrap();
}

/// 实例的程序（说明后面那段，和实例运行时一样）。
fn program(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

/// 实例现在的参数值（热键触发时程序拿到的 `args`），`changes` 改几个。
fn args(automation: &Automation, changes: Value) -> Map<String, Value> {
    let listed = super::automation_json(automation, false);
    let mut values = listed["instance"]["values"].as_object().unwrap().clone();
    for (k, v) in changes.as_object().unwrap() {
        values.insert(k.clone(), v.clone());
    }
    values
}

/// 程序做过的事（先后顺序）。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Did {
    Listen(Until, bool),
    Tool(String, Value),
    Ask(String, Vec<String>),
    Chat(String, Option<String>),
    Card(Card),
}

/// 假宿主：按住的热键（“这个键”）触发的那一次。听到的话、发到游戏聊天的回执、玩家的回答照测试给的；`tool()` 先过
/// [`program_tool`]，再调真的语音输入插件（`voice-input.*`）。
pub(super) struct TalkHost {
    rules: ToolRules,
    called: Vec<String>,
    host: Arc<PluginHost>,
    key: ThisKey,
    heard: Mutex<VecDeque<Heard>>,
    /// 每次 `chat()` 回的回执（用完了照最后一个）。
    receipts: Mutex<VecDeque<Value>>,
    answer: Option<String>,
    /// 听完第几句以后玩家又按了一下键（“一直听”停下）。
    press_after: Option<usize>,
    did: Mutex<Vec<Did>>,
    /// 这次运行 `chat()` 发去的窗口（[`ScriptHost::chat_window`]；None = 不知道）。
    window: Option<u64>,
    /// 插件以外的工具（`config.*`、`game_chat.channel_next`）：照测试给的那一份做（None = 交给插件宿主）。
    extra: Option<Extra>,
    /// 真的“听”（`modes` 的测试：假麦克风 + mock 引擎 + 脚本化的静音判停）：有就照外壳 `foundation::hearing::listen_once`
    /// 那样交给它（[`Self::heard`] 不用）。
    hearing: Option<Arc<kotone_stt::hearing::Hearing>>,
    /// 什么时候听完、什么时候进了发到游戏聊天（量松开到发的延迟）。
    marks: Mutex<Vec<(&'static str, std::time::Instant)>>,
}

/// [`TalkHost::extra`]：工具名、参数 → 结果（不归它管的回 None）。
type Extra = Arc<dyn Fn(&str, &Value) -> Option<Result<Value, String>> + Send + Sync>;

impl TalkHost {
    pub(super) fn new(host: Arc<PluginHost>, automation: &Automation, heard: Vec<Heard>) -> Self {
        let source = program(automation);
        Self {
            rules: ToolRules::of(Settings::default()).for_plugin(vi::ID, table()),
            called: kotone_script::library::tools_called(&source).unwrap(),
            host,
            key: ThisKey::pressed_now(Press::Hold),
            heard: Mutex::new(heard.into()),
            receipts: Mutex::new(
                vec![json!({
                    "ok": true, "game": {"id": "lol", "name": "英雄联盟"},
                    "channel": {"id": "team", "name": "队伍"}, "route": "keys", "lines": 1, "sentLines": 1, "window": 4242
                })]
                .into(),
            ),
            answer: None,
            press_after: None,
            did: Mutex::default(),
            window: None,
            extra: None,
            hearing: None,
            marks: Mutex::default(),
        }
    }

    /// 照这份工具规矩（设置、权限表）跑（升级链测试：升级后的设置和权限表）。
    pub(super) fn with_rules(mut self, rules: ToolRules) -> Self {
        self.rules = rules;
        self
    }

    pub(super) fn run(
        self: &Arc<Self>,
        automation: &Automation,
        args: &Map<String, Value>,
    ) -> Outcome {
        kotone_script::run_with_args(
            &program(automation),
            args,
            self.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        )
        .outcome
    }

    pub(super) fn did(&self) -> Vec<Did> {
        self.did.lock().unwrap().clone()
    }

    pub(super) fn chats(&self) -> Vec<String> {
        self.did()
            .into_iter()
            .filter_map(|d| match d {
                Did::Chat(text, _) => Some(text),
                _ => None,
            })
            .collect()
    }

    fn cards(&self) -> Vec<Card> {
        self.did()
            .into_iter()
            .filter_map(|d| match d {
                Did::Card(card) => Some(card),
                _ => None,
            })
            .collect()
    }

    /// 识别记录（经真的插件读）。
    pub(super) fn records(&self) -> Vec<Value> {
        let out = tauri::async_runtime::block_on(
            self.host
                .call_tool("voice-input.records", json!({"limit": 10})),
        )
        .unwrap();
        out.structured.unwrap()["records"]
            .as_array()
            .unwrap()
            .clone()
    }
}

impl ScriptHost for TalkHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: u64, cancel: &Cancel) -> bool {
        !cancel.is_cancelled()
    }
    fn game_focused(&self) -> bool {
        true
    }
    fn key(&self, _: KeyAction, _: &str) -> Result<(), String> {
        Err("测试不按键".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("测试不打字".into())
    }
    fn chat(&self, text: &str, channel: Option<&str>) -> Result<(), String> {
        self.chat_receipt(text, channel).map(drop)
    }
    fn chat_receipt(&self, text: &str, channel: Option<&str>) -> Result<Value, String> {
        self.marks
            .lock()
            .unwrap()
            .push(("chat", std::time::Instant::now()));
        self.did
            .lock()
            .unwrap()
            .push(Did::Chat(text.to_string(), channel.map(str::to_string)));
        let mut receipts = self.receipts.lock().unwrap();
        let receipt = if receipts.len() > 1 {
            receipts.pop_front().unwrap()
        } else {
            receipts.front().cloned().unwrap()
        };
        // 和真宿主一样：没发出去是 Err（程序里 `raise = false` 时变成 {ok = false, reason, window?}）
        match receipt["ok"].as_bool() {
            Some(true) => Ok(receipt),
            _ => Err(receipt["reason"].as_str().unwrap_or("没发出去").to_string()),
        }
    }
    /// 玩家按热键触发的、Kotone 自带插件带的自动化：`chat()` 照玩家自己的语音输入发。
    fn chat_as_player(&self) -> bool {
        true
    }
    fn chat_window(&self) -> Option<u64> {
        self.window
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
        Err("语音输入不说话".into())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Err("语音输入不弹幕".into())
    }
    fn card(&self, card: &Card) -> Result<(), String> {
        self.did.lock().unwrap().push(Did::Card(card.clone()));
        Ok(())
    }
    fn ask_player(&self, ask: &AskPlayer) -> Result<Option<String>, String> {
        self.did
            .lock()
            .unwrap()
            .push(Did::Ask(ask.text.clone(), ask.choices.clone()));
        Ok(self.answer.clone())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        unreachable!("语音输入不叫她")
    }
    fn ask_checked(&self, _: &str) -> Result<Asked, String> {
        unreachable!("语音输入不叫她")
    }
    fn this_key(&self) -> Option<ThisKey> {
        Some(self.key.clone())
    }
    fn listen(&self, args: &ListenArgs, _: &Cancel) -> Result<Heard, String> {
        if let Some(hearing) = &self.hearing {
            self.did
                .lock()
                .unwrap()
                .push(Did::Listen(args.until, args.eval));
            // 和外壳一样（`foundation::hearing::listen_once`）：先查方式要的键，再交给“听”，阻塞到听完
            kotone_stt::hearing::orchestrator::check_listen_key(args.until, Some(&self.key))?;
            let request = kotone_stt::hearing::orchestrator::ListenRequest::new(args, "语音输入")
                .with_key(Some(self.key.clone()));
            let hearing = hearing.clone();
            let heard =
                tauri::async_runtime::block_on(async move { hearing.listen_once(request).await });
            self.marks
                .lock()
                .unwrap()
                .push(("listened", std::time::Instant::now()));
            return heard;
        }
        let mut did = self.did.lock().unwrap();
        did.push(Did::Listen(args.until, args.eval));
        let listened = did.iter().filter(|d| matches!(d, Did::Listen(..))).count();
        drop(did);
        if self.press_after == Some(listened) {
            self.key.press_again();
        }
        Ok(self
            .heard
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Heard::said("", 0)))
    }
    fn tool(&self, name: &str, args: &Value) -> Result<ToolReply, String> {
        // 存下的自动化：没有要玩家确认过的工具（`Some(空)`）
        program_tool(&self.called, &self.rules, name, Some(&Default::default()))?;
        self.did
            .lock()
            .unwrap()
            .push(Did::Tool(name.to_string(), args.clone()));
        if let Some(out) = self.extra.as_ref().and_then(|extra| extra(name, args)) {
            return Ok(match out {
                Ok(value) => ToolReply::Value(value),
                Err(why) => ToolReply::Failed(why),
            });
        }
        let out = tauri::async_runtime::block_on(self.host.call_tool(name, args.clone()))
            .map_err(|e| e.to_string())?;
        Ok(if out.is_error {
            ToolReply::Failed(out.text)
        } else {
            ToolReply::Value(out.structured.unwrap_or(Value::Null))
        })
    }
}

fn talk(home: &Path) -> (Arc<PluginHost>, Automation) {
    let host = Arc::new(host(home));
    let library = AutomationLibrary::open(home.join("automations.json")).unwrap();
    synced(&library, &host, &Settings::default());
    let talk = library.get(TALK).expect("“语音输入”记成了实例");
    (host, talk)
}

/// 验收：新装——“语音输入”默认开、按住触发、说明里写着新装绑 CapsLock；参数默认按住说话、照选的频道、做文字处理、留卡片、
/// 不告诉她。附带的四条也在、都没有默认键。
#[test]
fn talk_is_on_by_default_and_asks_for_capslock() {
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let listed = super::automation_json(&talk, false);
    assert_eq!(listed["name"], "语音输入");
    assert_eq!(listed["instance"]["plugin"], vi::ID);
    assert_eq!(listed["instance"]["enabled"], true);
    assert!(listed["instance"].get("blocked").is_none(), "{listed}");
    let hotkey = &talk.instance.as_ref().unwrap().hotkey;
    assert_eq!(
        hotkey.as_ref().map(|h| (h.press, h.default_key.clone())),
        Some((kotone_script::bundled::Press::Hold, Some("CapsLock".into())))
    );
    assert_eq!(
        listed["instance"]["values"],
        json!({"mode": "按住说话", "channel": "照选的频道", "process": true, "steps": "照设置", "card": true, "tell_her": false})
    );
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    synced(&library, &host, &Settings::default());
    for id in [
        "channel-next",
        "resend-last",
        "toggle-processing",
        "cycle-processing",
    ] {
        let automation = library
            .get(&format!("{}.{id}", vi::ID))
            .unwrap_or_else(|| panic!("{id}"));
        let hotkey = automation.instance.unwrap().hotkey.unwrap();
        assert_eq!(hotkey.default_key, None, "{id} 没有默认键");
    }
    tauri::async_runtime::block_on(host.shutdown());
}

/// 默认键只在新建实例的那一次交出来（以后玩家改了、删了不再绑回去）；只认 Kotone 自己带的插件。
#[test]
fn the_default_key_is_bound_only_when_the_instance_is_new() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let settings = Settings::default;
    let refresh = || {
        super::bundled::refresh_keyed(
            Some(&host),
            &library,
            &settings,
            &|s: &Settings| super::bundled::tests::events(&host, s),
            &|| {},
        )
        .unwrap()
        .1
    };
    assert_eq!(
        refresh(),
        [(TALK.to_string(), "CapsLock".to_string(), "hold")]
    );
    assert!(refresh().is_empty(), "已经有这个实例：不再交");
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：没有 Key 也能用——按住说一句（`listen("release")`，要录评测录档），屏蔽词处理（润色、翻译跳过），发到游戏聊天，记下
/// 发出去了（游戏、频道、窗口照回执），聊天里一张“发出去了”的卡片（不告诉她）。
#[test]
fn without_a_key_listen_filter_and_send() {
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let program = Arc::new(TalkHost::new(
        host.clone(),
        &talk,
        vec![Heard::said("傻逼别送了", 1200)],
    ));
    assert_eq!(
        program.run(&talk, &args(&talk, json!({}))),
        Outcome::Finished
    );
    let did = program.did();
    assert_eq!(did[0], Did::Listen(Until::Release, true));
    assert!(
        matches!(&did[1], Did::Tool(name, a) if name == "voice-input.process" && a["text"] == "傻逼别送了"),
        "{did:?}"
    );
    assert_eq!(program.chats(), ["**别送了"]);
    assert!(
        matches!(&did[2], Did::Chat(_, Some(c)) if c == "chosen"),
        "照选的频道：明写 chosen（不写的照默认频道）"
    );
    let records = program.records();
    assert_eq!(records[0]["outcome"], "sent");
    assert_eq!(records[0]["finalText"], "**别送了");
    assert_eq!(records[0]["game"]["name"], "英雄联盟");
    assert_eq!(records[0]["window"], 4242);
    let cards = program.cards();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].summary, "发出去了：**别送了");
    assert_eq!(cards[0].key.as_deref(), Some("voice-input.last"));
    assert!(!cards[0].tell_her && cards[0].ui.is_none());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：录音笔——先给玩家看原话和处理后的话，点“发”才发；点“不发”不发、不放卡片。
#[test]
fn dictation_shows_the_words_first_and_sends_only_after_yes() {
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let dictation = args(&talk, json!({"mode": "录音笔"}));
    for (answer, sent) in [("不发", false), ("发", true)] {
        let mut program = TalkHost::new(host.clone(), &talk, vec![Heard::said("傻逼别送了", 3000)]);
        program.answer = Some(answer.into());
        let program = Arc::new(program);
        assert_eq!(program.run(&talk, &dictation), Outcome::Finished);
        let did = program.did();
        assert_eq!(did[0], Did::Listen(Until::Again, true));
        let ask = did
            .iter()
            .position(|d| matches!(d, Did::Ask(..)))
            .expect("先问");
        let Did::Ask(text, choices) = &did[ask] else {
            unreachable!()
        };
        assert_eq!(text, "傻逼别送了 → **别送了");
        assert_eq!(choices, &["发", "不发"]);
        let chat = did.iter().position(|d| matches!(d, Did::Chat(..)));
        assert_eq!(chat.is_some(), sent, "{answer}");
        if let Some(chat) = chat {
            assert!(chat > ask, "点了“发”才发");
            assert_eq!(program.cards()[0].summary, "发出去了：**别送了");
        } else {
            assert!(program.cards().is_empty());
        }
    }
    tauri::async_runtime::block_on(host.shutdown());
}

/// 没发出去：记录写没发出去和原因；卡片是“没发出去”那一页（带记录 id，上面能点“重发”）；“让她知道”开着才带 tell_her。
#[test]
fn a_failed_send_leaves_a_resend_card() {
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let mut program = TalkHost::new(host.clone(), &talk, vec![Heard::said("上路来人", 900)]);
    program.receipts = Mutex::new(vec![json!({"ok": false, "reason": "游戏不在前台"})].into());
    let program = Arc::new(program);
    let told = args(&talk, json!({"tell_her": true, "channel": "所有人"}));
    assert_eq!(program.run(&talk, &told), Outcome::Finished);
    assert!(
        program
            .did()
            .contains(&Did::Chat("上路来人".into(), Some("all".into()))),
        "{:?}",
        program.did()
    );
    let records = program.records();
    assert_eq!(records[0]["outcome"], "error");
    assert_eq!(records[0]["error"], "游戏不在前台");
    let cards = program.cards();
    assert_eq!(cards[0].summary, "没发出去：游戏不在前台");
    assert!(cards[0].tell_her);
    let ui = cards[0].ui.as_ref().expect("“重发”那一页");
    assert_eq!(ui.uri, vi::FAILED_CARD);
    assert_eq!(ui.data["record"], records[0]["sessionId"]);
    assert_eq!(ui.data["text"], "上路来人");
    tauri::async_runtime::block_on(host.shutdown());
}

/// 一直听：一句一句地发，再按一下键就停。文字处理关着：原话直接发、不记识别记录。
#[test]
fn continuous_mode_stops_on_the_next_press() {
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let mut program = TalkHost::new(
        host.clone(),
        &talk,
        vec![
            Heard::said("一", 500),
            Heard::said("二", 500),
            Heard::said("三", 500),
        ],
    );
    program.press_after = Some(2);
    let program = Arc::new(program);
    let continuous = args(&talk, json!({"mode": "一直听", "process": false}));
    assert_eq!(program.run(&talk, &continuous), Outcome::Finished);
    assert_eq!(program.chats(), ["一", "二"], "第二句以后按了一下：停");
    assert!(program.did().iter().all(|d| !matches!(d, Did::Tool(..))));
    assert!(program.records().is_empty());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：插件页关了语音输入——实例标“插件关着”、热键不登记（CapsLock 照常给游戏和系统）；开着、实例关掉也一样；开着的照常登记。
#[test]
fn plugin_off_frees_the_key() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let state = |settings: &Settings, automation: &Automation| {
        let rules = ToolRules::of(settings.clone()).for_plugin(vi::ID, table());
        super::hotkeys::automation_state_in(&rules, automation)
    };
    let mut off = Settings::default();
    off.plugins.entry(vi::ID.into()).or_default().enabled = Some(false);
    synced(&library, &host, &off);
    let talk = library.get(TALK).unwrap();
    let listed = super::automation_json(&talk, false);
    assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
    assert_eq!(state(&off, &talk), CustomState::Off);

    let on = Settings::default();
    synced(&library, &host, &on);
    let talk = library.get(TALK).unwrap();
    assert_eq!(state(&on, &talk), CustomState::Ready);
    let disabled = library.set_instance(TALK, Some(false), None).unwrap();
    assert_eq!(state(&on, &disabled), CustomState::Off);
    tauri::async_runtime::block_on(host.shutdown());
}

/// [`crate::foundation::config_cmd::params_permitted_in`]，这段程序是不是 Kotone 自带插件带的照这个宿主认（transport）。
fn params_ok(host: &PluginHost, caller: &Caller, keys: &[&str], table: &Table) -> bool {
    let keys: Vec<String> = keys.iter().map(|s| s.to_string()).collect();
    let own = super::grants::kotone_own_in(Some(host), caller);
    // 这几条测试里没有自动化库：目录里没有开关
    let registry = crate::foundation::config_cmd::catalog_of(Some(host), Vec::new());
    let ok = crate::foundation::config_cmd::params_permitted_in(
        "config.set",
        caller,
        &keys,
        own,
        table,
        &crate::foundation::config_cmd::switch_in(&registry),
    )
    .is_ok();
    ok
}

/// Kotone 自带插件带的自动化经 `config.set` 只能改同一个插件带的自动化的参数（“开关文字处理”“换一种处理”）：别的插件的、插件
/// 设置照旧拒；玩家写的自动化照旧拒。
#[test]
fn a_plugin_automation_may_change_only_its_own_plugins_params() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let ours = Caller::automation(
        "voice-input.toggle-processing",
        Author::Plugin { id: vi::ID.into() },
    );
    assert!(params_ok(
        &host,
        &ours,
        &["automation.voice-input.talk.process"],
        &table()
    ));
    for other in [
        "automation.game-library.match-recap.min_minutes",
        "plugin.voice-input.polish",
    ] {
        assert!(
            !params_ok(
                &host,
                &ours,
                &["automation.voice-input.talk.steps", other],
                &table()
            ),
            "{other}"
        );
    }
    let players = Caller::automation("mine", Author::Player);
    assert!(!params_ok(
        &host,
        &players,
        &["automation.voice-input.talk.process"],
        &table()
    ));
    tauri::async_runtime::block_on(host.shutdown());
}

/// 第三方插件（宿主里不是进程内的）带的自动化改它自己带的自动化的参数：照旧拒（只给 Kotone 自带的，照 transport 认）。
#[test]
fn a_third_party_plugin_automation_may_not_change_params() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let theirs = Caller::automation("farm.toggle", Author::Plugin { id: "farm".into() });
    assert!(!super::grants::kotone_own_in(Some(&host), &theirs));
    assert!(!params_ok(
        &host,
        &theirs,
        &["automation.farm.talk.process"],
        &table()
    ));
    // 宿主不在：认不出是自带的，也拒
    let ours = Caller::automation("voice-input.toggle", Author::Plugin { id: vi::ID.into() });
    assert!(!super::grants::kotone_own_in(None, &ours));
    tauri::async_runtime::block_on(host.shutdown());
}

/// 自带插件的自动化改自己的参数放行以后照样过规则：玩家在「设置 → 权限」里把 `automation.set_params` 设成禁止，它也拒。
#[test]
fn the_players_forbid_on_set_params_stops_a_bundled_toggle_too() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let ours = Caller::automation(
        "voice-input.toggle-processing",
        Author::Plugin { id: vi::ID.into() },
    );
    let mut forbid = table();
    forbid.companion.rules.insert(
        kotone_core::catalog::host::TOOL_AUTOMATION_SET_PARAMS.into(),
        kotone_core::permissions::Rule::Deny,
    );
    let keys = ["automation.voice-input.talk.process"];
    assert!(params_ok(&host, &ours, &keys, &table()));
    assert!(!params_ok(&host, &ours, &keys, &forbid));
    tauri::async_runtime::block_on(host.shutdown());
}

/// 热键能不能按（「自动化」页、热键页照它）：“语音输入”“重发最近一条”只用语音输入自己的工具和 `chat()`（Kotone 自己带的插件
/// 第二档默认开），绑了键就能按；“切换频道”（`game_chat.channel_next`，改游戏库里选的频道）、“开关文字处理”“换一种处理”
/// （`config.set`）动的是 Kotone 这边的东西，照 ADR 067 的两档授权先去插件页确认一次（权限规矩不因为是自带的就放宽）。
#[test]
fn which_voice_input_automations_need_a_confirmation_first() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    synced(&library, &host, &Settings::default());
    let rules = ToolRules::of(Settings::default()).for_plugin(vi::ID, table());
    let state = |id: &str| {
        let automation = library.get(&format!("{}.{id}", vi::ID)).unwrap();
        super::hotkeys::automation_state_in(&rules, &automation)
    };
    for id in ["talk", "resend-last"] {
        assert_eq!(state(id), CustomState::Ready, "{id}");
    }
    for (id, tool) in [
        ("channel-next", "game_chat.channel_next"),
        ("toggle-processing", "config.set"),
        ("cycle-processing", "config.set"),
    ] {
        let CustomState::NeedsAllow(why) = state(id) else {
            panic!("{id}: {:?}", state(id))
        };
        assert!(why.contains(tool) && why.contains("插件页"), "{id}: {why}");
    }
    tauri::async_runtime::block_on(host.shutdown());
}

// ---------- 第 2b 期审查后 ----------

/// 外壳给插件的服务里“发到游戏聊天”那一条照真的拼请求（[`crate::foundation::game_chat::plugin_request`]：只发回给的窗口，没给时
/// 发回在玩的那个游戏的窗口，`strict_target`），不真的按键：记下要交给入口的那一次（切回哪个窗口、strict、记成谁）。
struct Resender {
    /// 在玩的那个游戏的窗口（None = 没有在玩的、找不到它的窗口）。
    playing: Option<u64>,
    seen: Mutex<Vec<(Option<usize>, bool, Caller)>>,
}

impl Services for Resender {
    fn tool_types_into_games(&self, tool: &str) -> bool {
        crate::plugins::host::builtin::types_into_games(tool)
    }

    fn game_chat_send(
        &self,
        plugin: &str,
        params: kotone_plugin::bridge::GameChatSendParams,
        _cancel: kotone_plugin::host::CancellationToken,
    ) -> kotone_plugin::sdk::BoxFuture<Result<Value, String>> {
        let out =
            match crate::foundation::game_chat::plugin_request(plugin, params, || self.playing) {
                Ok((request, window)) => {
                    self.seen.lock().unwrap().push((
                        request.restore.map(|r| r.window.0),
                        request.strict_target,
                        request.caller.clone(),
                    ));
                    json!({
                        "ok": true, "game": {"id": "lol", "name": "英雄联盟"},
                        "channel": {"id": "team", "name": "队伍"}, "window": window
                    })
                }
                Err(refused) => refused,
            };
        Box::pin(async move { Ok(out) })
    }
}

/// 审查 1：没发出去的回执不带窗口（例如开始听时前台是 Kotone 自己）、玩家点卡片上的“重发”时前台是 Kotone 自己——重发发回在玩的
/// 那个游戏的窗口（strict：切不回去就不发，不会打进 Kotone 自己的输入框；切回去、前台核对见 kotone-core 的
/// `a_strict_resend_never_types_into_kotone_or_another_window`）；两个都没有就不发、说清楚先切回游戏。带着窗口的回执照它记下。
#[test]
fn a_resend_without_a_window_goes_back_to_the_game_being_played() {
    for playing in [Some(77u64), None] {
        let home = tempfile::tempdir().unwrap();
        let resender = Arc::new(Resender {
            playing,
            seen: Mutex::default(),
        });
        let host = Arc::new(host_with(home.path(), resender.clone()));
        let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
        synced(&library, &host, &Settings::default());
        let talk = library.get(TALK).unwrap();
        let mut program = TalkHost::new(host.clone(), &talk, vec![Heard::said("上路来人", 900)]);
        program.receipts =
            Mutex::new(vec![json!({"ok": false, "reason": "前台是 Kotone 自己"})].into());
        let program = Arc::new(program);
        assert_eq!(
            program.run(&talk, &args(&talk, json!({}))),
            Outcome::Finished
        );
        let records = program.records();
        assert_eq!(records[0]["outcome"], "error");
        assert!(
            records[0].get("window").is_none_or(Value::is_null),
            "{}",
            records[0]
        );
        let ui = program.cards()[0].ui.clone().expect("“重发”那一页");
        // 卡片上点“重发”（页面经 tools/call 调 voice-input.resend）
        let out = tauri::async_runtime::block_on(
            host.call_tool("voice-input.resend", json!({"record": ui.data["record"]})),
        )
        .unwrap();
        let out = out.structured.unwrap();
        let seen = resender.seen.lock().unwrap().clone();
        match playing {
            Some(window) => {
                assert_eq!(out["ok"], true, "{out}");
                assert_eq!(seen.len(), 1);
                assert_eq!(seen[0].0, Some(window as usize), "切回在玩的那个游戏的窗口");
                assert!(seen[0].1, "strict：切不回去不发");
                assert_eq!(seen[0].2, Caller::Plugin { id: vi::ID.into() });
                let records = program.records();
                assert_eq!(records[0]["outcome"], "sent");
                assert_eq!(records[0]["window"], window, "记下发去的窗口，下次还发回它");
            }
            None => {
                assert_eq!(out["ok"], false, "{out}");
                assert_eq!(
                    out["reason"],
                    crate::foundation::game_chat::NO_WINDOW_TO_RESEND
                );
                assert!(out["reason"].as_str().unwrap().contains("切回游戏"));
                assert!(seen.is_empty(), "不交给入口");
            }
        }
        tauri::async_runtime::block_on(host.shutdown());
    }

    // 这次运行有绑定的窗口：没发出去的回执也带上它，记在识别记录上
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let mut program = TalkHost::new(host.clone(), &talk, vec![Heard::said("上路来人", 900)]);
    program.receipts = Mutex::new(vec![json!({"ok": false, "reason": "游戏不在前台"})].into());
    program.window = Some(4242);
    let program = Arc::new(program);
    assert_eq!(
        program.run(&talk, &args(&talk, json!({}))),
        Outcome::Finished
    );
    assert_eq!(program.records()[0]["window"], 4242);
    tauri::async_runtime::block_on(host.shutdown());
}

/// 审查 2：玩家按热键触发的、Kotone 自带插件带的自动化，`chat()` 照玩家自己的语音输入（0.1）发——用到窗口的只有 `chat()` 的
/// 不绑窗口、不看前台（前台是 Kotone 自己、Discord、桌面也安排得上）；第三方插件的、不是热键触发的、还按键的照旧绑前台、照旧拒。
#[test]
fn the_players_own_voice_input_is_not_bound_to_the_window_in_front() {
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let source = program(&talk);
    let ours = Caller::automation(TALK, Author::Plugin { id: vi::ID.into() });
    let theirs = Caller::automation("farm.talk", Author::Plugin { id: "farm".into() });
    let own = super::grants::kotone_own_in(Some(&host), &ours);
    assert!(own);
    assert!(!super::grants::kotone_own_in(Some(&host), &theirs));
    let kotone_in_front = || Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".to_string());
    let never =
        |_: Option<&str>| -> Result<(), String> { panic!("不该查允许自动化输入") };
    // 自带插件 + 热键：不绑、不看前台
    assert_eq!(
        super::run_target(
            &source,
            super::program::players_voice(own, true),
            || -> Result<_, String> { panic!("不该看前台") },
            never
        )
        .unwrap(),
        None
    );
    // 不是热键触发的（手动、定时、她调的）、第三方插件的：照旧绑前台，前台是 Kotone 自己就不安排
    for voice in [
        super::program::players_voice(own, false),
        super::program::players_voice(false, true),
    ] {
        let refused = super::run_target(&source, voice, kotone_in_front, |_| Ok(())).unwrap_err();
        assert!(refused.contains("先切到游戏"), "{refused}");
    }
    // 自带插件 + 热键，但程序还按键：照旧绑
    let keys = format!("{source}\nkey(\"Enter\")");
    assert!(super::run_target(&keys, true, kotone_in_front, |_| Ok(())).is_err());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 审查 4：程序里 `chat()` 缺省不跟着选的频道（默认频道）；明写 `channel = "chosen"` 才跟（“语音输入”的“照选的频道”）。
#[test]
fn chat_follows_the_chosen_channel_only_when_asked() {
    let cancel = Cancel::default();
    let caller = Caller::automation(TALK, Author::Plugin { id: vi::ID.into() });
    let plain = super::program::chat_request("gg", None, caller.clone(), &cancel);
    assert!(!plain.follow_chosen && plain.channel.is_none());
    let chosen = super::program::chat_request(
        "gg",
        Some(super::program::CHOSEN_CHANNEL),
        caller.clone(),
        &cancel,
    );
    assert!(chosen.follow_chosen && chosen.channel.is_none());
    let team = super::program::chat_request("gg", Some("team"), caller, &cancel);
    assert!(!team.follow_chosen);
    assert_eq!(team.channel.map(|c| c.id).as_deref(), Some("team"));
}

/// 审查 5、7：录评测录档只认 Kotone 自带插件带的自动化写的 `eval`（别的当没写）；悬浮窗上只有它们写自己的名字，第三方插件的、
/// 玩家写的写“自动化：名字”。
#[test]
fn eval_and_the_bare_name_are_only_for_kotone_s_own_plugins() {
    let asked = ListenArgs {
        eval: true,
        ..ListenArgs::default()
    };
    assert!(super::program::listen_args_for(true, &asked).eval);
    assert!(!super::program::listen_args_for(false, &asked).eval);
    assert!(!super::program::listen_args_for(true, &ListenArgs::default()).eval);
    assert_eq!(super::program::who_for(true, "语音输入"), "语音输入");
    assert_eq!(
        super::program::who_for(false, "语音输入"),
        crate::foundation::hearing::who("语音输入")
    );
    assert_ne!(super::program::who_for(false, "语音输入"), "语音输入");
}

/// 一台只为改参数的“桌面端”（`config.search` / `config.set` 的存法，和 `config_tests.rs` 的 Rig 一样）：设置仓库、装着内置插件
/// 的宿主、自动化库、变更历史。插件的设置这里不改。
struct ConfigRig {
    home: tempfile::TempDir,
    repo: kotone_core::settings::SettingsRepository,
    host: Arc<PluginHost>,
    library: AutomationLibrary,
}

impl ConfigRig {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let host = Arc::new(host(home.path()));
        let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
        synced(&library, &host, &Settings::default());
        let repo = kotone_core::settings::SettingsRepository::new_at(
            Arc::new(std::sync::RwLock::new(Settings::default())),
            home.path().join("config.json"),
        );
        Self {
            home,
            repo,
            host,
            library,
        }
    }

    fn catalog(&self) -> kotone_core::config::registry::Registry {
        crate::foundation::config_cmd::catalog_of(Some(&self.host), self.library.config_entries())
    }

    /// `config.search` / `config.set` 照桌面端的处理（`config_cmd::invoke` 的那两段，回执不放）：改参数先过
    /// [`crate::foundation::config_cmd::params_permitted_in`]。
    fn tool(
        &self,
        caller: &Caller,
        table: &Table,
        name: &str,
        args: &Value,
    ) -> Option<Result<Value, String>> {
        use kotone_core::config::ops;
        let catalog = self.catalog();
        match name {
            "config.search" => {
                let settings = ops::Store::settings(self);
                let found = ops::search(
                    &catalog,
                    &settings,
                    args["query"].as_str().unwrap_or(""),
                    args["scope"].as_str(),
                    false,
                );
                Some(Ok(serde_json::to_value(found).unwrap()))
            }
            "config.set" => {
                let changes: Vec<ops::SetChange> = args["changes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| ops::SetChange {
                        key: c["key"].as_str().unwrap().into(),
                        value: c["value"].clone(),
                    })
                    .collect();
                let keys: Vec<String> = changes.iter().map(|c| c.key.clone()).collect();
                let own = super::grants::kotone_own_in(Some(&self.host), caller);
                let registry = self.catalog();
                if let Err(e) = crate::foundation::config_cmd::params_permitted_in(
                    name,
                    caller,
                    &keys,
                    own,
                    table,
                    &crate::foundation::config_cmd::switch_in(&registry),
                ) {
                    return Some(Err(format!("{e:?}")));
                }
                let history = kotone_core::config::history::History::at(
                    self.home.path().join("config-history.jsonl"),
                )
                .with_registry(Arc::new(self.catalog()));
                Some(
                    ops::set(
                        &catalog,
                        self,
                        &history,
                        caller,
                        &changes,
                        args["reason"].as_str().unwrap_or(""),
                    )
                    .map(|outcome| serde_json::to_value(outcome).unwrap()),
                )
            }
            _ => None,
        }
    }

    /// “语音输入”那条实例下一次跑拿到的参数。
    fn talk_args(&self) -> Map<String, Value> {
        let automation = self.library.get(TALK).unwrap();
        args(&automation, json!({}))
    }
}

impl kotone_core::config::ops::Store for ConfigRig {
    fn settings(&self) -> Value {
        crate::foundation::config_cmd::snapshot_of(
            &self.repo.snapshot(),
            Some(&self.host),
            self.library.changed_params(),
        )
    }
    fn preview(&self, patch: &Value) -> Result<Value, String> {
        self.repo.preview(patch)
    }
    fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String> {
        self.repo.apply(patch, expect)
    }
    fn apply_plugin(&self, _: &str, _: &Map<String, Value>) -> Result<(), String> {
        Err("这里不改插件的设置".into())
    }
    fn restore_plugin(&self, _: &str, _: &Map<String, Value>) -> Result<(), String> {
        Err("这里不改插件的设置".into())
    }
    fn apply_params(&self, automation: &str, params: &Map<String, Value>) -> Result<(), String> {
        self.library
            .set_instance(automation, None, Some(params))
            .map(|_| ())
    }
}

/// 权限表里语音输入那一行，玩家在插件页确认过这几个工具（ADR 067：确认时记下它的副作用）。
fn confirmed(tools: &[&str]) -> Table {
    let rules = ToolRules::of(Settings::default()).for_plugin(vi::ID, table());
    let mut table = table();
    let row = table.plugin_automations.get_mut(vi::ID).unwrap();
    for tool in tools {
        let entry = rules
            .catalog_entry(tool)
            .unwrap_or_else(|| panic!("{tool}"));
        row.tools.insert(
            tool.to_string(),
            entry.side_effects.iter().map(|e| e.to_string()).collect(),
        );
    }
    table
}

/// 跑一条附带的自动化（热键按了一下），插件以外的工具照 `extra`。
fn run_companion(
    host: &Arc<PluginHost>,
    automation: &Automation,
    table: &Table,
    extra: Extra,
) -> Arc<TalkHost> {
    let mut program = TalkHost::new(host.clone(), automation, Vec::new());
    program.rules = ToolRules::of(Settings::default()).for_plugin(vi::ID, table.clone());
    program.key = ThisKey::pressed_now(Press::Tap);
    program.extra = Some(extra);
    let program = Arc::new(program);
    assert_eq!(
        program.run(automation, &args(automation, json!({}))),
        Outcome::Finished,
        "{:?}",
        program.did()
    );
    program
}

/// 审查 11：真的跑“开关文字处理”“换一种处理”——`config.search` 读到“语音输入”现在的参数，`config.set` 写回去（过
/// `params_permitted_in`、记进变更历史），“语音输入”下一次跑就用新的参数；玩家把 `automation.set_params` 设成禁止的，改不成、
/// 卡片上说为什么。
#[test]
fn the_processing_toggles_really_change_the_talk_params() {
    let rig = Arc::new(ConfigRig::new());
    let table = confirmed(&["config.search", "config.set"]);
    let toggle = rig.library.get("voice-input.toggle-processing").unwrap();
    let cycle = rig.library.get("voice-input.cycle-processing").unwrap();
    let extra = |caller: &str, table: &Table| -> Extra {
        let rig = rig.clone();
        let table = table.clone();
        let caller = Caller::automation(caller, Author::Plugin { id: vi::ID.into() });
        Arc::new(move |name, args| rig.tool(&caller, &table, name, args))
    };
    assert_eq!(rig.talk_args()["process"], true);

    // 开关文字处理：开 → 关 → 开
    let did = run_companion(&rig.host, &toggle, &table, extra(&toggle.id, &table)).did();
    let tools: Vec<&str> = did
        .iter()
        .filter_map(|d| match d {
            Did::Tool(name, _) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tools, ["config.search", "config.set"]);
    assert_eq!(rig.talk_args()["process"], false, "{did:?}");
    run_companion(&rig.host, &toggle, &table, extra(&toggle.id, &table));
    assert_eq!(rig.talk_args()["process"], true);

    // 换一种处理：照设置 → 只屏蔽词 → 屏蔽词 + 润色；文字处理关着时顺便打开
    run_companion(&rig.host, &cycle, &table, extra(&cycle.id, &table));
    assert_eq!(rig.talk_args()["steps"], "只屏蔽词");
    run_companion(&rig.host, &toggle, &table, extra(&toggle.id, &table));
    assert_eq!(rig.talk_args()["process"], false);
    run_companion(&rig.host, &cycle, &table, extra(&cycle.id, &table));
    assert_eq!(rig.talk_args()["steps"], "屏蔽词 + 润色");
    assert_eq!(rig.talk_args()["process"], true);

    // 玩家禁止了改自动化的参数：改不成，卡片上说
    let mut forbid = table.clone();
    forbid.companion.rules.insert(
        kotone_core::catalog::host::TOOL_AUTOMATION_SET_PARAMS.into(),
        kotone_core::permissions::Rule::Deny,
    );
    let program = run_companion(&rig.host, &toggle, &forbid, extra(&toggle.id, &forbid));
    assert_eq!(rig.talk_args()["process"], true, "没改");
    let cards = program.cards();
    assert!(
        cards[0].summary.starts_with("文字处理没切成"),
        "{:?}",
        cards
    );
    tauri::async_runtime::block_on(rig.host.shutdown());
}

/// 前台是英雄联盟（假的，不看真的窗口）。
struct LolInFront;

impl kotone_core::inject::FocusBackend for LolInFront {
    fn foreground_window(&self) -> Option<kotone_core::inject::TargetWindow> {
        Some(kotone_core::inject::TargetWindow(7))
    }
    fn restore(&self, _: kotone_core::inject::TargetWindow) -> bool {
        true
    }
    fn foreground_process_name(&self) -> Option<String> {
        Some("League of Legends.exe".into())
    }
}

/// 审查 11：真的跑“切换频道”——`game_chat.channel_next` 由入口照前台的游戏挑出发聊天的方法（游戏库登记的那个），调它声明的切
/// 频道工具（真的游戏库插件的 `game-library.channel.next`），切到哪个写在卡片上。本体不写游戏库的工具名：从方法里来。
#[test]
fn channel_next_really_reaches_the_method_s_tool() {
    use kotone_core::output::game_chat::{ChatTarget, GameChat};
    let home = tempfile::tempdir().unwrap();
    let (host, _) = talk(home.path());
    tauri::async_runtime::block_on(async {
        let _games = host.start(Vec::new).await;
    });
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    synced(&library, &host, &Settings::default());
    let next = library.get("voice-input.channel-next").unwrap();
    let live = host.clone();
    let chat = Arc::new(
        GameChat::new(
            Arc::new(kotone_core::inject::StubInjector),
            Arc::new(LolInFront),
            kotone_core::input_lock::InputLock::new(),
            Arc::new(std::sync::RwLock::new(Settings::default())),
        )
        .with_targets(|| {
            vec![ChatTarget::plain(
                "lol",
                "英雄联盟",
                &["League of Legends.exe"],
            )]
        })
        .with_live_methods(move || live.methods()),
    );
    let called = Arc::new(Mutex::new(Vec::new()));
    let extra: Extra = {
        let (chat, host, called) = (chat.clone(), host.clone(), called.clone());
        let caller = Caller::automation(&next.id, Author::Plugin { id: vi::ID.into() });
        Arc::new(move |name, _args| {
            (name == "game_chat.channel_next").then(|| {
                let (tool, args) = crate::foundation::game_chat::channel_next_call(&chat, &caller)?;
                called.lock().unwrap().push((tool.clone(), args.clone()));
                let out = tauri::async_runtime::block_on(host.call_tool(&tool, args))
                    .map_err(|e| e.to_string())?;
                if out.is_error {
                    return Err(out.text);
                }
                Ok(out.structured.unwrap_or(Value::Null))
            })
        })
    };
    let table = confirmed(&["game_chat.channel_next"]);
    let program = run_companion(&host, &next, &table, extra);
    let called = called.lock().unwrap().clone();
    assert_eq!(called.len(), 1, "{:?}", program.did());
    assert_eq!(called[0].0, "game-library.channel.next");
    assert_eq!(called[0].1, json!({"game": "lol"}));
    let cards = program.cards();
    assert!(
        cards[0].summary.starts_with("语音输入发到："),
        "{:?}",
        cards
    );
    tauri::async_runtime::block_on(host.shutdown());
}
