//! 第 4 步 3b（ADR 068）的验收（Rust 这一半）：游戏语音以前的推送 `said`（她对队友说了，卡片）成了游戏语音插件自带的自动化
//! “替你说了一句以后留一张卡片”（`plugins/game-voice/automations/said.luau`），插件在玩家这边放的那一遍成了“替你说了一句以后你
//! 自己也听一遍”（`echo.luau`）。这里照启动时那样装上内置插件和它们自带的自动化、照真的读法记成实例，事件照插件真的记法造
//! （[`GameVoice::remember_said`]，事件名照插件的常量，外壳的代码里不写插件的事件名），真的脚本引擎跑真的程序；卡片、说一句是假的
//! （只记下来）。
//!
//! 回放的对照是以前推送的规则（`plugins/game-voice/src/pushes.rs` 的 `sentences_within_two_minutes_share_a_card`，删了）：上一句
//! 说完后 2 分钟内的并进同一张（刚好 2 分钟还算）、一句一行；隔得更久、满了 20 句另起一张；页面是游戏语音的“她对队友说了”卡片；
//! 不给她留说明。卡片的摘要以前是“她对队友说了”，3c 审查起带上最新的那一句（“她对队友说了：……”，一行最多 40 字）。
//!
//! 3c 审查：首页上的“说一句”跑插件带的自动化“试说一句”（`try-say.luau`，页面调 `kotone.automation.run`，记为玩家），它经入口
//! `game_voice.say` 说；页面不直接调入口。

use std::path::Path;
use std::sync::{Arc, Mutex};

use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::Caller;
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
use kotone_plugin_game_voice as gv;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::triggers::{Armed, Triggers};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

const T: u64 = 1_800_000_000_000;
/// 以前推送的“上一句说完后多久以内并进同一张”（`MERGE_WINDOW_MS`）。
const MERGE_WINDOW_MS: u64 = 2 * 60 * 1000;
/// 以前推送的“一张最多几句”（`MAX_LINES`）。
const MAX_LINES: usize = 20;

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(gv::MANIFEST).unwrap()
}

/// 实例 id（插件 id + 说明里的 id）。
fn instance(name: &str) -> String {
    format!("{}.{name}", gv::ID)
}

/// 照启动时那样装上内置插件（清单 + 进程内，不启动）和它们自带的自动化（`plugins/host/mod.rs` 的启动那一段）。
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

/// 权限表里游戏语音那一行：Kotone 自己带的（第二档默认开）。
fn table() -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        gv::ID.into(),
        PluginAutomations {
            name: manifest().name,
            builtin: true,
            declared_tools: super::bundled::declared_tools(&manifest()),
            ..PluginAutomations::default()
        },
    );
    table
}

/// 游戏语音开着（它默认关）。
fn on() -> Settings {
    let mut settings = Settings::default();
    settings.plugins.entry(gv::ID.into()).or_default().enabled = Some(true);
    settings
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

/// 插件记下一句、发出去的那件事（数据照插件真的记法：[`gv::GameVoice::remember_said`]）。
fn said(gv_state: &gv::GameVoice, text: &str, at: u64) -> Event {
    let data = gv_state.remember_said(text, at);
    Event::new(gv::voice_chat::EVENT_SAID, Caller::plugin(gv::ID))
        .at(at)
        .with_data(data.as_object().unwrap().clone())
}

/// 这件事来了，它触发不触发（和 `automation::on_event` 同一个判断）。
fn fires(automation: &Automation, event: &Event) -> bool {
    let armed: Vec<Armed> = automation
        .on
        .iter()
        .filter_map(|trigger| trigger.as_event())
        .map(|trigger| Armed {
            id: &automation.id,
            trigger,
        })
        .collect();
    !Triggers::default().on_event(&armed, event, 1).is_empty()
}

/// 实例的程序（说明后面那段，和实例运行时一样）。
fn program(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

/// 假宿主：卡片、说一句只记下来；别的都不做。
#[derive(Default)]
struct SaidHost {
    cards: Mutex<Vec<Card>>,
    says: Mutex<Vec<String>>,
    /// 程序调的工具（名字、参数）：入口 `game_voice.say` 也是这样调的。
    tools: Mutex<Vec<(String, Value)>>,
}

impl SaidHost {
    /// 这件事触发它的话跑一次（和真的一样：参数 = 实例现在的值 + 事件的全部字段，`kotone_script::library::instance_event_args`）。
    fn on(self: &Arc<Self>, automation: &Automation, event: &Event) -> bool {
        if !fires(automation, event) || super::instance_runs(automation).is_err() {
            return false;
        }
        let args: Map<String, Value> =
            kotone_script::library::instance_event_args(&automation.params, event).unwrap();
        let report = kotone_script::run_with_args(
            &program(automation),
            &args,
            self.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        );
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
        true
    }

    fn last_card(&self) -> Card {
        self.cards
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("放了卡片")
    }
}

impl ScriptHost for SaidHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: u64, cancel: &Cancel) -> bool {
        !cancel.is_cancelled()
    }
    fn game_focused(&self) -> bool {
        false
    }
    fn key(&self, _: KeyAction, _: &str) -> Result<(), String> {
        Err("测试不按键".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("测试不打字".into())
    }
    fn chat(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("不发聊天".into())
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
    fn say(&self, say: &Say, _: bool) -> Result<(), String> {
        self.says.lock().unwrap().push(say.text.clone());
        Ok(())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Err("不弹幕".into())
    }
    fn card(&self, card: &Card) -> Result<(), String> {
        self.cards.lock().unwrap().push(card.clone());
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        Err("不叫她".into())
    }
    fn tool(&self, name: &str, args: &Value) -> Result<ToolReply, String> {
        self.tools
            .lock()
            .unwrap()
            .push((name.to_string(), args.clone()));
        Ok(ToolReply::Value(json!({"said": true})))
    }
}

/// 卡片里的几行（`{text, atMs}`）。
fn lines(card: &Card) -> Vec<Value> {
    card.ui.as_ref().unwrap().data["lines"]
        .as_array()
        .unwrap()
        .clone()
}

/// 一个不碰系统的游戏语音（只用它记最近几句的那一份）。
fn plugin_state() -> Arc<gv::GameVoice> {
    use gv::cable::{CableDevices, CaptureEndpoint};
    struct Nothing;
    impl gv::System for Nothing {
        fn detect(&self) -> CableDevices {
            CableDevices::default()
        }
        fn capture_endpoints(&self) -> Result<Vec<CaptureEndpoint>, String> {
            Ok(Vec::new())
        }
        fn default_capture(
            &self,
        ) -> Result<(Option<CaptureEndpoint>, Option<CaptureEndpoint>), String> {
            Ok((None, None))
        }
        fn set_default_capture(&self, _: &str, _: bool) -> Result<(), String> {
            Err("测试不改默认麦克风".into())
        }
        fn start(&self, _: gv::router::RouterConfig) -> Result<Arc<dyn gv::Route>, String> {
            Err("测试不开转发".into())
        }
        fn measure_peak(&self, _: &str, _: u64) -> Result<f32, String> {
            Err("测试不录音".into())
        }
    }
    gv::GameVoice::new(Arc::new(Nothing))
}

/// 验收：同样的几句，留下的卡片和以前的推送一样——2 分钟内（刚好 2 分钟还算）并进同一张、一句一行；隔得更久另起一张；满了
/// 20 句另起一张；页面是游戏语音的卡片；不给她留说明。实例默认开，参数默认 120 秒、20 句。摘要是“她对队友说了：<最新一句>”
/// （以前固定“她对队友说了”，3c 审查改：悬浮窗、游戏里只看得到摘要）。
#[test]
fn the_said_card_is_the_same_as_the_old_push() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), "said");
    let listed = super::automation_json(&auto, false);
    assert_eq!(listed["instance"]["plugin"], gv::ID);
    assert_eq!(listed["instance"]["enabled"], true);
    assert!(listed["instance"].get("blocked").is_none(), "{listed}");
    assert_eq!(listed["instance"]["values"]["merge_seconds"], 120);
    assert_eq!(listed["instance"]["values"]["max_lines"], 20);

    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    assert!(run.on(&auto, &said(&state, "我去拿龙", T)));
    let a = run.last_card();
    assert!(run.on(&auto, &said(&state, "等我一下", T + MERGE_WINDOW_MS)));
    let b = run.last_card();
    assert_eq!(a.key, b.key);
    let both = lines(&b);
    assert_eq!(both.len(), 2);
    assert_eq!(both[0]["text"], "我去拿龙");
    assert_eq!(both[1]["text"], "等我一下");
    assert_eq!(both[1]["atMs"], T + MERGE_WINDOW_MS);
    // 摘要带上最新的那一句（3c 审查：悬浮窗、游戏里看到的就是它，ADR 066）
    assert_eq!(a.summary, "她对队友说了：我去拿龙");
    assert_eq!(b.summary, "她对队友说了：等我一下");
    assert_eq!(b.ui.as_ref().unwrap().uri, gv::SAID_CARD);
    assert!(!b.tell_her, "她自己说的：她的对话里本来就有");
    assert!(run.on(&auto, &said(&state, "撤", T + 2 * MERGE_WINDOW_MS + 1)));
    let c = run.last_card();
    assert_ne!(b.key, c.key, "隔了 2 分钟以上");
    assert_eq!(lines(&c).len(), 1);

    // 满了 20 句另起一张
    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    let keys: Vec<Option<String>> = (0..=MAX_LINES)
        .map(|i| {
            assert!(run.on(&auto, &said(&state, "x", T + i as u64)));
            run.last_card().key
        })
        .collect();
    assert!(keys[..MAX_LINES].iter().all(|k| *k == keys[0]));
    assert_ne!(keys[MAX_LINES], keys[0], "满了另起一张");
    // 同样的几句再来一遍：同样的卡片
    let again = Arc::new(SaidHost::default());
    let state = plugin_state();
    for i in 0..=MAX_LINES {
        assert!(again.on(&auto, &said(&state, "x", T + i as u64)));
    }
    assert_eq!(*again.cards.lock().unwrap(), *run.cards.lock().unwrap());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 3b 审查 3：说了 40 句以上（一串连着的话满了 40 句，下一句另起一串）：每一句只在一张卡片上、不会出现在两张上，也不会提前另起
/// 一张——最后每张卡片（同一个 key 的最后一版）合起来正好是说过的每一句、按先后；默认参数下和以前的推送一样（20 句一张：20、20、5）。
/// 中间隔了 2 分钟以上的：照样从这一串的第一句起分组，同几句每次分得一样。
#[test]
fn more_than_forty_lines_each_land_on_one_card() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), "said");
    // （自动化，key）→ 这张卡片最后一版的几行；按第一次出现的先后
    let final_cards = |run: &SaidHost| -> Vec<(Option<String>, Vec<String>)> {
        let mut out: Vec<(Option<String>, Vec<String>)> = Vec::new();
        for card in run.cards.lock().unwrap().iter() {
            let texts: Vec<String> = lines(card)
                .iter()
                .map(|l| l["text"].as_str().unwrap().to_string())
                .collect();
            match out.iter_mut().find(|(k, _)| *k == card.key) {
                Some(slot) => {
                    // 同一张卡片原地更新：只会多几行，前面的不变
                    assert!(texts.starts_with(&slot.1), "{texts:?} / {:?}", slot.1);
                    slot.1 = texts;
                }
                None => out.push((card.key.clone(), texts)),
            }
        }
        out
    };
    let all = |cards: &[(Option<String>, Vec<String>)]| -> Vec<String> {
        cards.iter().flat_map(|(_, t)| t.clone()).collect()
    };

    // 一秒一句，45 句：20、20、5（和以前的推送一样）
    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    let texts: Vec<String> = (0..45).map(|i| format!("第{i}句")).collect();
    for (i, text) in texts.iter().enumerate() {
        assert!(run.on(&auto, &said(&state, text, T + i as u64 * 1000)));
    }
    let cards = final_cards(&run);
    assert_eq!(
        cards.iter().map(|(_, t)| t.len()).collect::<Vec<_>>(),
        [20, 20, 5]
    );
    assert_eq!(all(&cards), texts, "每一句只在一张卡片上");

    // 中间隔了 3 分钟（5 句以后），再一秒一句说到 45 句：5、20、15（满了 40 句另起一串）、5
    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    let at = |i: u64| T + i * 1000 + if i >= 5 { 3 * 60 * 1000 } else { 0 };
    for (i, text) in texts.iter().enumerate() {
        assert!(run.on(&auto, &said(&state, text, at(i as u64))));
    }
    let cards = final_cards(&run);
    assert_eq!(
        cards.iter().map(|(_, t)| t.len()).collect::<Vec<_>>(),
        [5, 20, 15, 5]
    );
    assert_eq!(all(&cards), texts, "每一句只在一张卡片上");
    let keys: Vec<&Option<String>> = cards.iter().map(|(k, _)| k).collect();
    let mut unique = keys.clone();
    unique.dedup();
    assert_eq!(unique.len(), keys.len());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 3b 审查 4：连着两句——事件按先后派发、两次运行按先后编号，但两次运行同时跑，谁先放卡片说不准；先触发的那次（一句）晚到了
/// 不盖住后触发的那次（两句）：卡片最后是两句（`super::card_order`，外壳放卡片时同一份）。先后照常到的两次都放。
#[test]
fn two_quick_lines_keep_the_later_card() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), "said");
    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    assert!(run.on(&auto, &said(&state, "我去拿龙", T)));
    assert!(run.on(&auto, &said(&state, "等我一下", T + 500)));
    let [first, second] = run.cards.lock().unwrap().clone().try_into().unwrap();
    assert_eq!(first.key, second.key);
    let key = first.key.clone().unwrap();
    assert_eq!(lines(&first).len(), 1);
    assert_eq!(lines(&second).len(), 2);
    // 触发的先后：第一句 run-7、第二句 run-8；第二次先放上，第一次晚到
    for arrivals in [
        [("run-7", &first), ("run-8", &second)],
        [("run-8", &second), ("run-7", &first)],
    ] {
        let order = super::card_order::CardOrder::new();
        let shown = Mutex::new(None::<Card>);
        for (run_id, card) in arrivals {
            order
                .post(&auto.id, &key, run_id, || {
                    *shown.lock().unwrap() = Some(card.clone());
                    Ok(())
                })
                .unwrap();
        }
        let shown = shown.into_inner().unwrap().unwrap();
        let texts: Vec<Value> = lines(&shown).iter().map(|l| l["text"].clone()).collect();
        assert_eq!(texts, [json!("我去拿龙"), json!("等我一下")]);
    }
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：实例关掉——不触发、没有卡片；游戏语音关着——它带的实例标“插件关着”、不跑。
#[test]
fn no_card_when_the_automation_or_the_plugin_is_off() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    // 游戏语音默认关
    let off = synced(&library, &host, &Settings::default(), "said");
    let listed = super::automation_json(&off, false);
    assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
    assert!(!run.on(&off, &said(&state, "我去拿龙", T)));
    assert!(run.cards.lock().unwrap().is_empty());

    let auto = synced(&library, &host, &on(), "said");
    let disabled = library.set_instance(&auto.id, Some(false), None).unwrap();
    assert!(!run.on(&disabled, &said(&state, "我去拿龙", T)));
    assert!(run.cards.lock().unwrap().is_empty());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：改参数就改行为——隔多久以内并进同一张改成 0：每句一张；一张最多几句改成 2：第 3 句另起一张。
#[test]
fn changing_the_params_changes_the_cards() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), "said");
    let set = |params: Value| {
        library
            .set_instance(&auto.id, None, Some(params.as_object().unwrap()))
            .unwrap()
    };
    let keys = |auto: &Automation| -> Vec<Option<String>> {
        let run = Arc::new(SaidHost::default());
        let state = plugin_state();
        (0..3)
            .map(|i| {
                assert!(run.on(auto, &said(&state, "x", T + i * 1000)));
                run.last_card().key
            })
            .collect()
    };
    let default = keys(&auto);
    assert!(
        default.iter().all(|k| *k == default[0]),
        "默认 3 句并成一张"
    );
    let each = keys(&set(json!({"merge_seconds": 0})));
    assert!(
        each[0] != each[1] && each[1] != each[2],
        "0 秒：每句一张 {each:?}"
    );
    let two = keys(&set(json!({"merge_seconds": 120, "max_lines": 2})));
    assert_eq!(two[0], two[1]);
    assert_ne!(two[1], two[2], "满了 2 句另起一张");
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收（待玩家定的那一遍）：“替你说了一句以后你自己也听一遍”默认开，念的就是那句话（走说一句，和她平常说的话排同一个队）；
/// 关掉就不念。
#[test]
fn the_echo_says_the_same_sentence_once() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let echo = synced(&library, &host, &on(), "echo");
    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    assert!(run.on(&echo, &said(&state, "我去拿龙", T)));
    assert_eq!(*run.says.lock().unwrap(), ["我去拿龙"]);
    assert!(run.cards.lock().unwrap().is_empty());
    let off = library.set_instance(&echo.id, Some(false), None).unwrap();
    assert!(!run.on(&off, &said(&state, "撤", T + 1)));
    assert_eq!(run.says.lock().unwrap().len(), 1);
    tauri::async_runtime::block_on(host.shutdown());
}

/// 3c 审查：摘要一行最多 40 字（`card{summary}` 的上限）：最新一句太长截断成“…”，换行换成空格。
#[test]
fn the_summary_carries_the_latest_line_clipped() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), "said");
    let run = Arc::new(SaidHost::default());
    let state = plugin_state();
    let long = "一二三四五六七八九十".repeat(5);
    assert!(run.on(&auto, &said(&state, &long, T)));
    let summary = run.last_card().summary;
    assert_eq!(summary.chars().count(), 40, "{summary}");
    assert!(summary.starts_with("她对队友说了：一二三"), "{summary}");
    assert!(summary.ends_with('…'), "{summary}");
    assert!(run.on(&auto, &said(&state, "上路\n小心", T + 1000)));
    assert_eq!(run.last_card().summary, "她对队友说了：上路 小心");
    // 卡片里的那一句照原样（一句一行）
    assert_eq!(lines(&run.last_card())[0]["text"], long.as_str());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 3c 审查：首页上的“说一句”跑游戏语音带的自动化“试说一句”（页面调 `kotone.automation.run`，`grants::page_run`）——
/// 游戏语音的页面挑得到它、它默认开、没有触发（只在页面上点了才跑）；跑起来经入口 `game_voice.say` 说默认那句（参数改了说改的）。
/// 别的插件的页面跑不了它（只能跑自己带的，写插件名也不行）；游戏语音关着时它标“插件关着”、页面跑不了；它关掉了也跑不了。
#[test]
fn the_home_page_says_through_the_try_say_automation() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), "try-say");
    assert!(
        auto.on.is_none() && auto.schedule.is_none(),
        "只在页面上点了才跑"
    );
    let pick = |page: &str, args: Value| super::grants::page_run_pick(&library, page, &args);
    let picked = pick("game-voice", json!({"automation": "try-say"})).unwrap();
    assert_eq!(picked.id, instance("try-say"));
    // 跑一次（和 ▶ 一样：参数是实例现在的值）：经入口说那一句，不碰插件的方法
    let say = |automation: &Automation| -> Vec<(String, Value)> {
        let run = Arc::new(SaidHost::default());
        let args = kotone_script::library::validate_args(&automation.params, &Map::new()).unwrap();
        let report = kotone_script::run_with_args(
            &program(automation),
            &args,
            run.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        );
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
        let tools = run.tools.lock().unwrap().clone();
        tools
    };
    assert_eq!(
        say(&picked),
        [(
            "game-voice.say".to_string(),
            json!({"text": "这是开黑语音测试。"})
        )]
    );
    let changed = library
        .set_instance(
            &picked.id,
            None,
            Some(json!({"text": "集合"}).as_object().unwrap()),
        )
        .unwrap();
    assert_eq!(
        say(&changed),
        [("game-voice.say".to_string(), json!({"text": "集合"}))]
    );
    // 别的插件的页面：只能跑它自己带的
    assert!(pick("game-library", json!({"automation": "try-say"})).is_err());
    assert!(pick("game-library", json!({"automation": "game-voice.try-say"})).is_err());
    assert!(pick("game-voice", json!({"automation": "said-nope"})).is_err());
    // 它关掉了：跑不了，说怎么打开
    library.set_instance(&picked.id, Some(false), None).unwrap();
    let refused = pick("game-voice", json!({"automation": "try-say"})).unwrap_err();
    assert!(refused.contains("关着"), "{refused}");
    library.set_instance(&picked.id, Some(true), None).unwrap();
    // 游戏语音关着：标“插件关着”，页面跑不了
    let off = synced(&library, &host, &Settings::default(), "try-say");
    assert_eq!(
        super::automation_json(&off, false)["instance"]["blocked"],
        "pluginOff"
    );
    assert!(pick("game-voice", json!({"automation": "try-say"})).is_err());
    tauri::async_runtime::block_on(host.shutdown());
}
