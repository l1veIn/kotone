//! 第 4 步 5a（ADR 068“推送怎么拆”）的验收（Rust 这一半）：原神以前的推送 `runs`（“BetterGI 的运行”，卡片）成了原神插件的
//! 事件（开始跑了、进度变了、跑完了、出错了，名字照插件的常量）和它自带的自动化“BetterGI 任务进度”
//! （`plugins/genshin/automations/run-progress.luau`）。这里照启动时那样装上内置插件和它们自带的自动化、照真的读法记成实例；
//! 事件照插件真的记法造（插件的 [`genshin::runs::Tracker`]：Kotone 启动了、BetterGI 的通知来了，事件名照插件的常量，外壳的代码
//! 里不写插件的事件名），真的脚本引擎跑真的程序；卡片是假的（只记下来）。
//!
//! 回放的对照是以前推送的规则（`plugins/genshin/src/runs.rs` 以前的推送测试）：一次运行一张卡片（key 是这次运行的编号），开始、
//! 跑到哪、跑完、出错都原地更新；卡片的数据就是这次运行；跑完、出错（等太久不知道结果）时给她留一句（和以前推送的那句
//! `note` 一字不差）。5a 审查起那一句不再由插件拼好放进事件（ADR 068“插件只给事实”），由自动化照事件里的事实拼
//! （`run-progress.luau`，玩家看得到、改得了）：这里查拼出来的和以前插件拼的一样（以前的句子照 `runs.rs` 以前的测试）。
//! 卡片的页面从外壳里的 `ui://kotone/genshin/run` 换成插件的 `ui://genshin/cards/run`（旧地址照 `OLD_PAGES` 显示成它）；
//! 以前推送的“给她的一句”可以比 40 个字长，现在卡片的一行字最多 40 个字（多出来的换成“…”），给她的也是这一行。

use std::path::Path;
use std::sync::{Arc, Mutex};

use genshin::runs::{Kind, Notice, Planned, Tracker};
use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::Caller;
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
use kotone_plugin_genshin as genshin;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::triggers::{Armed, Triggers};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

const T: u64 = 1_800_000_000_000;
const AUTOMATION: &str = "run-progress";

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(genshin::MANIFEST).unwrap()
}

fn instance(name: &str) -> String {
    format!("{}.{name}", genshin::ID)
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

/// 权限表里原神那一行：Kotone 自己带的（第二档默认开）。
fn table() -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        genshin::ID.into(),
        PluginAutomations {
            name: manifest().name,
            builtin: true,
            declared_tools: super::bundled::declared_tools(&manifest()),
            ..PluginAutomations::default()
        },
    );
    table
}

/// 原神开着（它默认关）。
fn on() -> Settings {
    let mut settings = Settings::default();
    settings
        .plugins
        .entry(genshin::ID.into())
        .or_default()
        .enabled = Some(true);
    settings
}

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

/// 插件报的一件事 → 总线上的事件（报在原神上）。
fn event(planned: &Planned, at: u64) -> Event {
    Event::new(&planned.event, Caller::plugin(genshin::ID))
        .at(at)
        .with_data(planned.data.clone())
}

/// BetterGI 的一条通知（照 `WebhookNotifier.cs` 的 JSON，插件真的读法）。
fn notice(name: &str, result: u8, message: &str) -> Notice {
    Notice::parse(
        json!({"event": name, "result": result, "message": message})
            .to_string()
            .as_bytes(),
    )
    .unwrap()
}

/// 一次 Kotone 启动的一条龙：启动、BetterGI 说开始、跑到配置组“锄地”、配置组完、跑完（`result`：0 成功、1 失败）。
fn dragon_run(result: u8, message: &str) -> Vec<(Planned, u64)> {
    let mut tracker = Tracker::default();
    let mut out = Vec::new();
    let mut add = |planned: Vec<Planned>, at: u64| out.extend(planned.into_iter().map(|p| (p, at)));
    add(tracker.launched(Kind::Dragon, "默认配置", &[], "", T), T);
    add(
        tracker.notice(&notice("dragon.start", 0, "一条龙启动"), T + 1),
        T + 1,
    );
    add(
        tracker.notice(&notice("group.start", 0, "配置组锄地启动"), T + 2),
        T + 2,
    );
    add(
        tracker.notice(&notice("group.end", 0, "配置组锄地结束"), T + 3),
        T + 3,
    );
    add(
        tracker.notice(&notice("dragon.end", result, message), T + 4),
        T + 4,
    );
    out
}

/// 玩家在 BetterGI 里自己点的配置组（Kotone 没启动）：开始、跑完。
fn player_group() -> Vec<(Planned, u64)> {
    let mut tracker = Tracker::default();
    let mut out: Vec<(Planned, u64)> = Vec::new();
    for (planned, at) in [
        (
            tracker.notice(&notice("group.start", 0, "配置组采集启动"), T + 10),
            T + 10,
        ),
        (
            tracker.notice(&notice("group.end", 0, "配置组采集结束"), T + 11),
            T + 11,
        ),
    ] {
        out.extend(planned.into_iter().map(|p| (p, at)));
    }
    out
}

/// 卡片的数据经过脚本（Luau 里没有 null）：值是 null 的字段（还没结束的 `finishedAtMs`）不在，卡片照“没有”认。
fn without_nulls(run: &Value) -> Value {
    let mut run = run.clone();
    if let Some(map) = run.as_object_mut() {
        map.retain(|_, v| !v.is_null());
    }
    run
}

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

fn program(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

/// 假宿主：卡片只记下来；别的都不做。
#[derive(Default)]
struct CardHost {
    cards: Mutex<Vec<Card>>,
}

impl CardHost {
    /// 这件事触发它的话跑一次（参数 = 实例现在的值 + 事件的全部字段）。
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

    /// 一串事一件件来；回放出来的卡片。
    fn replay(self: &Arc<Self>, automation: &Automation, events: &[(Planned, u64)]) -> Vec<Card> {
        for (planned, at) in events {
            assert!(
                self.on(automation, &event(planned, *at)),
                "{}",
                planned.event
            );
        }
        self.cards()
    }

    fn cards(&self) -> Vec<Card> {
        self.cards.lock().unwrap().clone()
    }
}

impl ScriptHost for CardHost {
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
    fn say(&self, _: &Say, _: bool) -> Result<(), String> {
        Err("不说话".into())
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
    fn tool(&self, _: &str, _: &Value) -> Result<ToolReply, String> {
        Err("不调工具".into())
    }
}

/// 验收：和以前的推送同一张卡片——Kotone 启动的一条龙从“正在启动”到跑完，每一步都是同一张（key 是这次运行的编号），卡片的
/// 数据就是这次运行（插件的卡片页面），只有跑完那一下给她留一句（就是以前推送给她的那句）；出错的报“出错了”、也给她留一句；
/// 同样的几件事再来一遍：同样的卡片。实例默认开（以前的推送默认开）。
#[test]
fn one_card_per_run_updated_in_place_like_the_old_push() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), AUTOMATION);
    let listed = super::automation_json(&auto, false);
    assert_eq!(listed["instance"]["plugin"], genshin::ID);
    assert_eq!(
        listed["instance"]["enabled"], true,
        "默认开（和以前的推送一样）"
    );
    assert!(listed["instance"].get("blocked").is_none(), "{listed}");

    let events = dragon_run(0, "一条龙和配置组任务结束");
    let names: Vec<&str> = events.iter().map(|(p, _)| p.event.as_str()).collect();
    assert_eq!(
        names,
        [
            genshin::runs::EVENT_STARTED,
            genshin::runs::EVENT_UPDATED,
            genshin::runs::EVENT_UPDATED,
            genshin::runs::EVENT_UPDATED,
            genshin::runs::EVENT_FINISHED,
        ]
    );
    let run = Arc::new(CardHost::default());
    let cards = run.replay(&auto, &events);
    assert_eq!(cards.len(), events.len(), "每一步都更新卡片");
    let key = events[0].0.run()["key"].as_str().unwrap().to_string();
    for (card, (planned, _)) in cards.iter().zip(&events) {
        assert_eq!(card.key.as_deref(), Some(key.as_str()), "同一次运行同一张");
        let ui = card.ui.as_ref().unwrap();
        assert_eq!(ui.uri, genshin::RUN_CARD);
        assert_eq!(
            ui.data,
            without_nulls(planned.run()),
            "卡片的数据就是这次运行"
        );
        assert!(card.summary.chars().count() <= 40, "{}", card.summary);
    }
    assert_eq!(cards[0].summary, "BetterGI 的一条龙「默认配置」正在启动");
    assert_eq!(
        cards[2].summary,
        "BetterGI 的一条龙「默认配置」正在跑：锄地"
    );
    assert!(cards[..4].iter().all(|c| !c.tell_her), "跑完以前不给她留话");
    let done = cards.last().unwrap();
    assert!(done.tell_her, "跑完给她留一句");
    // 以前插件拼好的那句（事件的 note，runs.rs 以前的测试照它）：现在自动化拼，一字不差；事件里不再带
    assert_eq!(
        done.summary,
        "BetterGI 的一条龙「默认配置」跑完了：一条龙和配置组任务结束"
    );
    assert!(events.iter().all(|(p, _)| !p.data.contains_key("note")));
    // 以前推送的页面（外壳里的 ui://kotone/genshin/run）照插件给的旧地址显示成这张
    assert_eq!(
        crate::plugins::host::builtin::moved_page("ui://kotone/genshin/run"),
        Some(genshin::RUN_CARD)
    );

    // 出错：报“出错了”，同一张原地更新、给她留一句
    let failed = dragon_run(1, "一条龙出错了");
    assert_eq!(failed[4].0.event, genshin::runs::EVENT_FAILED);
    let failed_host = Arc::new(CardHost::default());
    let cards_failed = failed_host.replay(&auto, &failed);
    let last = cards_failed.last().unwrap();
    assert!(last.tell_her);
    assert_eq!(
        last.summary,
        "BetterGI 的一条龙「默认配置」出错了：一条龙出错了"
    );
    assert_eq!(last.ui.as_ref().unwrap().data["status"], "failed");

    // 同样的几件事再来一遍：同样的卡片
    let replay = Arc::new(CardHost::default());
    assert_eq!(replay.replay(&auto, &events), cards);
    tauri::async_runtime::block_on(host.shutdown());
}

/// 给她的一句由自动化照事实拼（5a 审查）：部分没成、取消、出错（原因是 BetterGI 的原话，没说就用跑的中间报的错）、不知道是
/// 哪次运行的出错、等太久收起的三种——和以前插件拼的一样（`runs.rs` 以前的测试、以前 `tick` 写的那几句），都给她留；卡片的
/// 数据带着完整的原因和等太久的是哪一种。
#[test]
fn her_sentences_are_built_in_the_automation() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), AUTOMATION);
    let last_card = |events: Vec<Planned>| {
        assert!(events.iter().all(|p| !p.data.contains_key("note")));
        let timed: Vec<(Planned, u64)> = events.into_iter().map(|p| (p, T + 100)).collect();
        let card = Arc::new(CardHost::default())
            .replay(&auto, &timed)
            .pop()
            .unwrap();
        assert!(card.tell_her, "{}", card.summary);
        card
    };
    let wait = genshin::runs::START_WAIT_MS;

    let mut t = Tracker::default();
    t.launched(Kind::Dragon, "", &[], "", T);
    t.notice(&notice("dragon.start", 0, "一条龙启动"), T + 1);
    let partial = last_card(t.notice(&notice("dragon.end", 2, "部分完成"), T + 2));
    assert_eq!(
        partial.summary,
        "BetterGI 的一条龙跑完了，有一部分没成：部分完成"
    );

    let mut t = Tracker::default();
    t.launched(Kind::Group, "锄地", &["锄地".into()], "", T);
    t.notice(&notice("group.start", 0, "配置组锄地启动"), T + 1);
    let cancelled = last_card(t.notice(&notice("task.cancel", 0, ""), T + 2));
    assert_eq!(cancelled.summary, "BetterGI 的配置组「锄地」取消了");

    let mut t = Tracker::default();
    t.launched(Kind::Dragon, "", &[], "", T);
    t.notice(&notice("dragon.start", 0, "一条龙启动"), T + 1);
    let failed = last_card(t.notice(&notice("dragon.end", 1, "进不去游戏"), T + 2));
    assert_eq!(failed.summary, "BetterGI 的一条龙出错了：进不去游戏");
    assert_eq!(failed.ui.unwrap().data["message"], "进不去游戏");

    // BetterGI 结束时没说原因：用跑的中间报的错
    let mut t = Tracker::default();
    t.launched(Kind::Dragon, "", &[], "", T);
    t.notice(&notice("dragon.start", 0, "一条龙启动"), T + 1);
    t.notice(&notice("task.error", 1, "传送失败"), T + 2);
    let quiet = last_card(t.notice(&notice("dragon.end", 1, ""), T + 3));
    assert_eq!(quiet.summary, "BetterGI 的一条龙出错了：传送失败");
    assert_eq!(quiet.ui.unwrap().data["error"], "传送失败");

    let mut t = Tracker::default();
    let lone = last_card(t.notice(&notice("js.error", 1, "脚本出错"), T));
    assert_eq!(lone.summary, "BetterGI 的任务出错了：脚本出错");

    // 等太久收起：一条龙一直没开始（多半是 Webhook 没指向 Kotone；整句比 40 个字长，卡片的一行到“…”为止，原因在卡片里）
    let mut t = Tracker::default();
    t.launched(Kind::Dragon, "", &[], "", T);
    let no_start = last_card(t.tick(T + wait + 1));
    assert!(
        no_start
            .summary
            .starts_with("BetterGI 的一条龙不知道结果：15 分钟没收到 BetterGI"),
        "{}",
        no_start.summary
    );
    assert!(no_start.summary.ends_with('…'));
    assert_eq!(no_start.ui.unwrap().data["timeout"], "start");

    let mut t = Tracker::default();
    t.launched(Kind::Plan, "早上", &[], "pln_a", T);
    let plan = last_card(t.tick(T + wait + 1));
    assert_eq!(
        plan.summary,
        "BetterGI 的计划「早上」不知道结果：15 分钟没看到这个计划开始"
    );

    let mut t = Tracker::default();
    t.notice(&notice("dragon.start", 0, "一条龙启动"), T);
    let long = last_card(t.tick(T + genshin::runs::RUN_WAIT_MS + 1));
    assert_eq!(
        long.summary,
        "BetterGI 的一条龙不知道结果：12 小时还没结束，不再等了"
    );
    assert_eq!(long.ui.unwrap().data["timeout"], "finish");
    tauri::async_runtime::block_on(host.shutdown());
}

/// 给她的一句太长：卡片的一行（也是给她的）最多 40 个字（第 40 个字换成“…”），卡片的数据里照样是 BetterGI 的原话。
#[test]
fn a_long_note_is_clipped_in_the_summary_only() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), AUTOMATION);
    let long = "原".repeat(60);
    let events = dragon_run(0, &long);
    let run = Arc::new(CardHost::default());
    let card = run.replay(&auto, &events).pop().unwrap();
    assert_eq!(card.summary.chars().count(), 40, "{}", card.summary);
    assert!(card.summary.ends_with('…'));
    assert_eq!(card.ui.unwrap().data["message"], json!(long));
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：实例关掉——不触发、没有卡片；原神关着——它带的实例标“插件关着”、不跑。
#[test]
fn no_card_when_the_automation_or_the_plugin_is_off() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let run = Arc::new(CardHost::default());
    let events = dragon_run(0, "一条龙和配置组任务结束");
    let plugin_off = synced(&library, &host, &Settings::default(), AUTOMATION);
    let listed = super::automation_json(&plugin_off, false);
    assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
    for (planned, at) in &events {
        assert!(!run.on(&plugin_off, &event(planned, *at)));
    }
    assert!(run.cards().is_empty());

    let auto = synced(&library, &host, &on(), AUTOMATION);
    let disabled = library.set_instance(&auto.id, Some(false), None).unwrap();
    for (planned, at) in &events {
        assert!(!run.on(&disabled, &event(planned, *at)));
    }
    assert!(run.cards().is_empty());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：改参数就改行为——“跑完告诉她”关了：卡片照旧、不给她留话；“跑的中间也更新卡片”关了：只有开始和跑完两张；“我在
/// BetterGI 里自己点的也留卡片”关了：玩家自己点的没有卡片、Kotone 启动的照旧。
#[test]
fn changing_the_params_changes_the_cards() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &on(), AUTOMATION);
    let set = |params: Value| {
        library
            .set_instance(&auto.id, None, Some(params.as_object().unwrap()))
            .unwrap()
    };
    let events = dragon_run(0, "一条龙和配置组任务结束");
    let player = player_group();
    let default = Arc::new(CardHost::default()).replay(&auto, &events);
    let mine = Arc::new(CardHost::default()).replay(&auto, &player);
    assert_eq!(mine.len(), 2, "默认：玩家自己点的也有");
    assert_eq!(
        mine[0].ui.as_ref().unwrap().data["byKotone"],
        false,
        "玩家自己点的"
    );
    assert!(mine[1].tell_her);

    let quiet = set(json!({"tell_her": false, "show_steps": true, "player_runs": true}));
    let cards = Arc::new(CardHost::default()).replay(&quiet, &events);
    assert_eq!(cards.len(), default.len());
    assert!(cards.iter().all(|c| !c.tell_her), "不给她留话");
    assert_eq!(
        cards.last().unwrap().summary,
        default.last().unwrap().summary
    );

    let ends = set(json!({"tell_her": true, "show_steps": false, "player_runs": true}));
    let run = Arc::new(CardHost::default());
    for (planned, at) in &events {
        run.on(&ends, &event(planned, *at));
    }
    let cards = run.cards();
    assert_eq!(cards.len(), 2, "只有开始和跑完");
    assert_eq!(cards[0], default[0]);
    assert_eq!(cards[1], *default.last().unwrap());

    let kotone_only = set(json!({"tell_her": true, "show_steps": true, "player_runs": false}));
    let run = Arc::new(CardHost::default());
    for (planned, at) in &player {
        run.on(&kotone_only, &event(planned, *at));
    }
    assert!(run.cards().is_empty(), "玩家自己点的没有卡片");
    assert_eq!(
        Arc::new(CardHost::default()).replay(&kotone_only, &events),
        default,
        "Kotone 启动的照旧"
    );
    tauri::async_runtime::block_on(host.shutdown());
}
