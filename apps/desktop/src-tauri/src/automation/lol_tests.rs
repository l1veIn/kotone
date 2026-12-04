//! 第 4 步 8b-1（ADR 068“推送怎么拆”，英雄联盟第 2 小期的前一半）的验收（Rust 这一半）：英雄联盟对局中的六条推送（关键等级、
//! 出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）删了，成了插件报的事件（8a）和它自带的六条自动化
//! （`plugins/lol/automations/*.luau`）。英雄联盟还在旧插件表里（8d 才上插件桥）：这里照启动时那样从旧插件表读它带的自动化
//! （[`super::bundled::builtin_bundles`]）、记成实例；事件是 8b-1 冻结的那一份（`plugins/lol/tests/fixtures/068-events-8b.json`，
//! 插件的 `before_068.rs` 用 8a 冻结推送时的同一批输入生成、插件的测试锁着它不变）；真的脚本引擎跑真的程序；一行字、她说的话、
//! 弹幕、卡片是假的（只记下来），时钟是假的（`wait` 拨表）。
//!
//! 对照是 8a 冻结的“之前”（`plugins/lol/tests/fixtures/068-pushes-before.json`）里这六条推送，**期望值一个字不改**：
//!
//! - 一行字：以前推送的一行（几格）用“ · ”连成一句（[`joined`]）。以前每格有颜色（好的、坏的、中性），现在的一行没有颜色。
//! - 她说的话：以前推送的几种说法之一（以前宿主按次数轮着挑，现在自动化照插件给的 `seq`——这局第几件这种事——轮着挑，这里查是
//!   其中之一、同样的输入同样的输出，另有一条查真的在轮）；`urgency` 照以前清单里的多要紧（低 0、普通 1、要紧 2），5 秒过时，过时了
//!   改弹幕（锚点“过时由 expires 兜底改弹幕”；以前推送过时就不说了）。
//! - 你阵亡时：一张卡片，key 照旧 `death:<对局>`，数据和以前推送的卡片数据一模一样（页面 `ui://lol/cards/enemy-build`，8b 由旧的
//!   “对面的装备”页面接住）；以前的卡片没有一行字，现在有一句事实（第几次阵亡、几点、几秒后复活）。
//!
//! **和以前不一样、写明的**（报告里逐条列）：
//! - 同一份局内数据里几个人到关键等级 / 出了装备，以前并成一条（“对面岩雀、你和我方卡牌 6 级了”），现在一人一件、一人一行一句
//!   （ADR 068：合并交给说话队列；队列只会用“；”把几句连起来，拼不出以前那句）。这些样例在 [`MERGED`] 的规矩下单独查（以前那一行
//!   里的每个人、每件装备正好在新的一行里出现一次），说话队列真的把同一帧的几句并成一句另有一条查。
//! - [`KNOWN`] 里的样例、[`DIFFERENT`] 里不按样例说的几处。
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kotone_core::bus::Event;
use kotone_core::catalog::{Author, Caller};
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::triggers::{Armed, Triggers};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

const LOL: &str = kotone_plugin_lol::ID;
/// 英雄联盟的事件名（本体不写插件的事件名，`kotone-plugin-api` 的 `event_boundaries` 查；照插件 id 拼）。
fn kind(name: &str) -> String {
    format!("{LOL}.{name}")
}
const ULT: &str = "enemy-ult";
const ITEM: &str = "enemy-item";
const SPELL: &str = "spell-ready";
const OBJECTIVE: &str = "objective";
const DOWN: &str = "enemies-down";
const DEATH: &str = "my-death";
/// 对局中的六条（以前推送的 id = 现在自动化的文件名）。
const SIX: [&str; 6] = [ULT, ITEM, SPELL, OBJECTIVE, DOWN, DEATH];
/// 你阵亡时那张卡片的页面（8b 起的地址；旧的“对面的装备”页面接住，8d 换成插件的 MCP App）。
const DEATH_CARD: &str = "ui://lol/cards/enemy-build";

/// 和以前不一样、写明的样例：（样例，那一份的游戏时间，哪一条，为什么）。8b-1 审查后：大乱斗的技能转好插件按地图报分路（别的地图
/// 一律 NONE，和以前按模式叫一样），那一条删了；对面阵亡的 1550 秒那次照插件给的 `recentMaxLongCount` 和以前一样不说了，换成
/// 1602 秒那次不一样（见下）。
const KNOWN: &[(&str, f64, &str, &str)] = &[(
    "rift-enemies-down",
    1602.0,
    DOWN,
    "以前“说过以后 60 秒内不再说”：1550 秒那次没说，1602 秒离上一次说（1504 秒）98 秒，说了。现在照“之前 60 秒里到没到过 3 个”（插件的 recentMaxLongCount，不管说没说过——说没说过要看自动化的参数，插件不知道）：1550 秒到过 3 个，1602 秒不说",
)];

/// 和以前不一样、不按样例说的几处（哪一条，怎么不一样）：报告里逐条列，玩家定要不要找回来。
const DIFFERENT: &[(&str, &str)] = &[
    (
        DEATH,
        "第二次起阵亡：以前推送带“要提醒”，卡片挪到聊天最下面、悬浮窗再弹一次；现在自动化放的卡片同一个 key 原地更新，不挪、不弹（地基的 card{} 没有这一项，加不加是地基输出的参数，待玩家定）",
    ),
    (
        ULT,
        "同一帧几个人：以前并成一行一句，现在一人一行（一行字更多），说的几句由说话队列用“；”并成一句；过时了改弹幕的那句和已经显示的一行重复",
    ),
    (
        ITEM,
        "同一帧几件：以前并成一行一句，现在一件一行（一行字更多），说的几句由说话队列用“；”并成一句；过时了改弹幕的那句和已经显示的一行重复",
    ),
    (
        OBJECTIVE,
        "等到提前量那一刻用 lol.match 看一眼：这局结束了就不说；暂停过的照现在的游戏时间再等（以前推送按游戏时间判断，本来就对）",
    ),
];

/// 以前清单里的多要紧 → 现在说话的 urgency。
fn urgency_of(priority: &str) -> u8 {
    match priority {
        "low" => 0,
        "high" => 2,
        _ => 1,
    }
}

fn instance(name: &str) -> String {
    format!("{LOL}.{name}")
}

/// 权限表里英雄联盟那一行：Kotone 自己带的（第二档默认开），工具是插件的。
fn table() -> Table {
    let lol = crate::plugins::plugins::registry()
        .iter()
        .find(|p| p.manifest().id == LOL)
        .unwrap();
    let mut table = Table::default();
    table.plugin_automations.insert(
        LOL.into(),
        PluginAutomations {
            name: lol.manifest().name.clone(),
            builtin: true,
            declared_tools: lol.tools().into_iter().map(|t| t.name).collect(),
            ..PluginAutomations::default()
        },
    );
    table
}

/// 照启动时那样：旧插件表里英雄联盟带的自动化记成实例，回其中的一条。
fn synced(library: &AutomationLibrary, settings: &Settings, name: &str) -> Automation {
    let events = crate::foundation::bus::event_catalog(settings);
    let bundles =
        super::bundled::builtin_bundles(crate::plugins::plugins::registry(), settings, &events);
    library.set_bundles(bundles).unwrap();
    library.get(&instance(name)).expect("记成了实例")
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

// ---------------------------------------------------------------- 假宿主：时钟、记下输出

/// 记下来的一样输出：（程序里第几毫秒，什么）。
#[derive(Debug, Clone, PartialEq)]
enum Out {
    Card(u64, Box<Card>),
    Said(u64, String, u8, u64, bool),
    Danmaku(u64, String),
}

#[derive(Default)]
struct LolHost {
    clock: Mutex<u64>,
    out: Mutex<Vec<Out>>,
    live: Mutex<Live>,
}

/// 假的这一局（程序里 `tool("lol.match")` 拿到的：这局的编号、现在的游戏时间）。
#[derive(Debug, Clone, Default)]
struct Live {
    game_id: i64,
    /// 触发那一刻的游戏时间。
    start: f64,
    /// 程序跑到第几毫秒时这局结束了（之后 `lol.match` 说不在对局里）。
    ends_at_ms: Option<u64>,
    /// 程序跑到第几毫秒时暂停了多久（毫秒）：游戏时间少走这么多。
    paused: Option<(u64, u64)>,
    /// 程序调了几次 `lol.match`。
    looks: usize,
}

impl LolHost {
    /// 这件事触发它的话跑一次（参数 = 实例现在的值 + 事件的全部字段）；回记下的输出。这一局照事件（`gameId`、游戏时间）。
    fn on(automation: &Automation, event: &Event) -> Option<Vec<Out>> {
        Self::on_with(automation, event, |_| {}).map(|(out, _)| out)
    }

    /// 同 [`LolHost::on`]，这一局照 `tweak` 改（这局中途结束、暂停）；回输出和这一局最后的样子。
    fn on_with(
        automation: &Automation,
        event: &Event,
        tweak: impl FnOnce(&mut Live),
    ) -> Option<(Vec<Out>, Live)> {
        if !fires(automation, event) || super::instance_runs(automation).is_err() {
            return None;
        }
        let host = Arc::new(Self::default());
        {
            let mut live = host.live.lock().unwrap();
            live.game_id = event.data["gameId"].as_i64().unwrap_or(0);
            live.start = event.game_time.unwrap_or(0.0);
            tweak(&mut live);
        }
        let args: Map<String, Value> =
            kotone_script::library::instance_event_args(&automation.params, event).unwrap();
        let report = kotone_script::run_with_args(
            &program(automation),
            &args,
            host.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        );
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
        let out = host.out.lock().unwrap().clone();
        let live = host.live.lock().unwrap().clone();
        Some((out, live))
    }

    fn now(&self) -> u64 {
        *self.clock.lock().unwrap()
    }
}

impl ScriptHost for LolHost {
    fn now_ms(&self) -> u64 {
        self.now()
    }
    fn sleep(&self, ms: u64, cancel: &Cancel) -> bool {
        *self.clock.lock().unwrap() += ms;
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
        let at = self.now();
        self.out.lock().unwrap().push(Out::Said(
            at,
            say.text.clone(),
            say.urgency,
            say.expires.as_secs(),
            say.fallback,
        ));
        Ok(())
    }
    fn danmaku(&self, text: &str) -> Result<(), String> {
        let at = self.now();
        self.out
            .lock()
            .unwrap()
            .push(Out::Danmaku(at, text.to_string()));
        Ok(())
    }
    fn card(&self, card: &Card) -> Result<(), String> {
        let at = self.now();
        self.out
            .lock()
            .unwrap()
            .push(Out::Card(at, Box::new(card.clone())));
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        Err("不叫她".into())
    }
    /// 只有 `lol.match`（可信、只读，程序拿到结构化数据）：这局的编号、现在的游戏时间（取整），这局结束了说不在对局里。
    fn tool(&self, name: &str, _: &Value) -> Result<ToolReply, String> {
        if name != format!("{LOL}.match") {
            return Err(format!("不调 {name}"));
        }
        let now = self.now();
        let mut live = self.live.lock().unwrap();
        live.looks += 1;
        if live.ends_at_ms.is_some_and(|end| now >= end) {
            return Ok(ToolReply::Value(
                json!({"status": "not_in_game", "reason": "not_in_game"}),
            ));
        }
        let paused = live
            .paused
            .map_or(0, |(at, ms)| if now > at { (now - at).min(ms) } else { 0 });
        let time = live.start + (now - paused) as f64 / 1000.0;
        Ok(ToolReply::Value(
            json!({"status": "ok", "gameId": live.game_id, "gameTime": time.max(0.0).round() as i64}),
        ))
    }
    fn state(&self, _: &str) -> Result<Value, String> {
        Ok(Value::Null)
    }
}

/// 只有一行字的卡片（`line()`）：（第几毫秒，那一行）。
fn lines(out: &[Out]) -> Vec<(u64, String)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Card(at, card) if card.ui.is_none() && card.key.is_none() => {
                Some((*at, card.summary.clone()))
            }
            _ => None,
        })
        .collect()
}

/// 带页面的卡片。
fn cards(out: &[Out]) -> Vec<Card> {
    out.iter()
        .filter_map(|o| match o {
            Out::Card(_, card) if card.ui.is_some() => Some((**card).clone()),
            _ => None,
        })
        .collect()
}

fn said(out: &[Out]) -> Vec<(u64, String, u8, u64, bool)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Said(at, text, urgency, expires, fallback) => {
                Some((*at, text.clone(), *urgency, *expires, *fallback))
            }
            _ => None,
        })
        .collect()
}

fn danmakus(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Danmaku(_, text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------- 冻结的事件、冻结的推送

fn fixture(name: &str) -> Value {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../plugins/lol/tests/fixtures")
            .join(name),
    )
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

/// 冻结的一件事：样例、那一份局内数据的游戏时间、事件。
struct Frozen {
    case: String,
    frame: f64,
    event: Event,
}

fn frozen_events() -> Vec<Frozen> {
    fixture("068-events-8b.json")["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| Frozen {
            case: e["case"].as_str().unwrap().to_string(),
            frame: e["frame"].as_f64().unwrap(),
            event: crate::plugins::plugins::game_event_of(
                LOL,
                LOL,
                e["kind"].as_str().unwrap(),
                e["data"].as_object().unwrap().clone(),
                e["at"].as_f64(),
                1,
            ),
        })
        .collect()
}

/// 冻结的这六条推送：（样例，游戏时间，推送，多要紧）。
fn frozen_pushes() -> Vec<(String, f64, Value, String)> {
    fixture("068-pushes-before.json")["pushes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| SIX.contains(&e["push"]["trigger"].as_str().unwrap()))
        .map(|e| {
            (
                e["case"].as_str().unwrap().to_string(),
                e["at"].as_f64().unwrap(),
                e["push"].clone(),
                e["priority"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// 以前推送的一行：几格用“ · ”连起来（以前每格的颜色没了）。
fn joined(push: &Value) -> String {
    push["line"]["cells"]
        .as_array()
        .map(|cells| {
            cells
                .iter()
                .map(|c| c["text"].as_str().unwrap())
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .unwrap_or_default()
}

fn voices(push: &Value) -> Vec<String> {
    push["voice"]
        .as_array()
        .map(|v| v.iter().map(|s| s.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

struct Rig {
    _home: tempfile::TempDir,
    library: AutomationLibrary,
}

fn rig() -> Rig {
    let home = tempfile::tempdir().unwrap();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    Rig {
        _home: home,
        library,
    }
}

impl Rig {
    fn auto(&self, name: &str) -> Automation {
        synced(&self.library, &Settings::default(), name)
    }

    /// 改参数（只改这几项，别的照默认）。
    fn with(&self, name: &str, params: Value) -> Automation {
        let auto = self.auto(name);
        self.library
            .set_instance(&auto.id, None, Some(params.as_object().unwrap()))
            .unwrap()
    }
}

/// 一条自动化收全部冻结的事件：（样例，那一份的游戏时间，事件，输出）。
fn replay(auto: &Automation, events: &[Frozen]) -> Vec<(String, f64, Event, Vec<Out>)> {
    events
        .iter()
        .filter_map(|f| {
            LolHost::on(auto, &f.event).map(|out| (f.case.clone(), f.frame, f.event.clone(), out))
        })
        .collect()
}

/// 有输出的（关键等级没到的那几级照样触发、什么都不做）。
fn spoke(runs: Vec<(String, f64, Event, Vec<Out>)>) -> Vec<(String, f64, Event, Vec<Out>)> {
    runs.into_iter().filter(|r| !r.3.is_empty()).collect()
}

fn known(case: &str, frame: f64, trigger: &str) -> bool {
    KNOWN
        .iter()
        .any(|(c, f, t, _)| *c == case && *f == frame && *t == trigger)
}

// ---------------------------------------------------------------- 回放

/// 验收：六条都是英雄联盟带的、默认开（和以前的推送一样），都读进来了；以前的推送一条不剩（清单里没有它们了）。
#[test]
fn the_six_in_game_automations_are_bundled_and_on_by_default() {
    let rig = rig();
    for name in SIX {
        let listed = super::automation_json(&rig.auto(name), false);
        assert_eq!(listed["instance"]["plugin"], LOL);
        assert_eq!(listed["instance"]["enabled"], true, "{name} 默认开");
        assert!(listed["instance"].get("blocked").is_none(), "{listed}");
    }
    let lol = crate::plugins::plugins::registry()
        .iter()
        .find(|p| p.manifest().id == LOL)
        .unwrap();
    for name in SIX {
        assert!(
            lol.manifest().push_spec(name).is_none(),
            "{name} 的推送删了"
        );
    }
}

/// 验收：冻结的事件喂给六条自动化，一人一件的样例逐字产生以前推送的一行字、以前的说法之一（多要紧、5 秒过时照以前；过时改弹幕）、
/// 你阵亡时同样的卡片；以前推送过的每一条都有，以前没推送的没多出来——除了 [`KNOWN`]。同一份里几个人的（以前并成一条）照
/// [`MERGED`] 查。同样的再来一遍：同样的输出。
#[test]
fn the_in_game_automations_say_what_the_old_pushes_said() {
    let rig = rig();
    let events = frozen_events();
    let pushes = frozen_pushes();
    assert!(pushes.len() >= 140, "{}", pushes.len());
    let mut matched = 0;
    let mut merged = Vec::new();
    for name in [ULT, ITEM, SPELL, DOWN] {
        let auto = rig.auto(name);
        let runs = spoke(replay(&auto, &events));
        // 同一份局内数据（样例 + 游戏时间）的几件
        let mut frames: BTreeMap<(String, u64), Vec<&Vec<Out>>> = BTreeMap::new();
        for (case, frame, _, out) in &runs {
            frames
                .entry((case.clone(), frame.to_bits()))
                .or_default()
                .push(out);
        }
        let old: Vec<&(String, f64, Value, String)> =
            pushes.iter().filter(|p| p.2["trigger"] == name).collect();
        for (case, at, push, priority) in &old {
            if known(case, *at, name) {
                continue;
            }
            let outs = frames
                .get(&(case.clone(), at.to_bits()))
                .unwrap_or_else(|| panic!("{name} {case} {at} 秒：以前推了，现在没有"));
            if outs.len() > 1 {
                merged.push((name, case.clone(), *at, push.clone(), outs.len()));
                // 并成一条的：现在一人一行；以前那一条确实是几个人的（几格、“还有几件”、几个名字连着、“好几个人”）
                assert!(
                    outs.iter().all(|o| lines(o).len() <= 1),
                    "{name} {case} {at}"
                );
                let line = joined(push);
                let voice = voices(push).join("|");
                // 以前那一行里的每个人（每件装备）正好在新的一行里出现一次，新的每一行正好是以前那一行里的一个人（一件）
                let before = if name == ITEM {
                    old_items(push)
                } else {
                    old_levels(push)
                };
                let now: Vec<(String, String)> = outs
                    .iter()
                    .flat_map(|o| lines(o))
                    .map(|(_, l)| {
                        if name == ITEM {
                            new_item(&l)
                        } else {
                            new_level(&l)
                        }
                    })
                    .collect();
                assert!(
                    before.len() > 1,
                    "{name} {case} {at}：以前那一条不是几个人的：{line}"
                );
                let mut rest = now.clone();
                for b in &before {
                    let i = rest.iter().position(|n| n == b).unwrap_or_else(|| {
                        panic!("{name} {case} {at}：以前“{line}”里的 {b:?} 现在没有一行：{now:?}")
                    });
                    rest.remove(i);
                }
                // 多出来的只能是以前那一行放不下的（以前一行最多 OLD_MAX_CELLS 格，多的不显示）
                assert!(
                    rest.is_empty() || before.len() == OLD_MAX_CELLS,
                    "{name} {case} {at}：以前“{line}”，现在多了 {rest:?}"
                );
                let mut unique = now.clone();
                unique.sort();
                unique.dedup();
                assert_eq!(
                    unique.len(),
                    now.len(),
                    "{name} {case} {at}：同一个人（件）出现了两次：{now:?}"
                );
                // 以前不出声的（只有队友、你自己的成装）现在也不出声；以前出声的现在至少说一句
                let speaking = outs.iter().filter(|o| !said(o).is_empty()).count();
                assert_eq!(speaking > 0, !voice.is_empty(), "{name} {case} {at}");
                continue;
            }
            let out = outs[0];
            assert_eq!(
                lines(out),
                [(0, joined(push))],
                "{name} {case} {at} 秒的一行"
            );
            let spoken = said(out);
            let ways = voices(push);
            if ways.is_empty() {
                assert!(spoken.is_empty(), "{name} {case} {at}：以前不说");
            } else {
                assert_eq!(spoken.len(), 1, "{name} {case} {at}");
                let (when, text, urgency, expires, fallback) = &spoken[0];
                assert_eq!(*when, 0);
                assert!(
                    ways.contains(text),
                    "{name} {case} {at}：{text} 不在 {ways:?}"
                );
                assert_eq!(*urgency, urgency_of(priority), "{name} {case} {at}");
                assert_eq!((*expires, *fallback), (5, true), "{name} {case} {at}");
            }
            assert!(danmakus(out).is_empty());
            matched += 1;
        }
        // 以前没推的，现在也不说（KNOWN 的除外）
        for (case, frame) in frames.keys() {
            let at = f64::from_bits(*frame);
            let pushed = old.iter().any(|p| p.0 == *case && p.1 == at);
            assert!(
                pushed || known(case, at, name),
                "{name} {case} {at} 秒：以前没推，现在说了"
            );
        }
        // 同样的再来一遍：同样的输出
        assert_eq!(spoke(replay(&auto, &events)).len(), runs.len());
        let again: Vec<Vec<Out>> = replay(&auto, &events).into_iter().map(|r| r.3).collect();
        let first: Vec<Vec<Out>> = replay(&auto, &events).into_iter().map(|r| r.3).collect();
        assert_eq!(again, first, "{name}");
    }
    MERGED.check(&merged);
    println!("逐字对上 {matched} 条，并成一条的 {} 条", merged.len());
    for (name, why) in DIFFERENT {
        assert!(SIX.contains(name), "{name}");
        println!("  不一样：{name}：{why}");
    }
    for (name, case, at, push, n) in &merged {
        println!(
            "  并成一条：{name} {case} {at} 秒（{n} 件）：以前一行“{}”，说法 {:?}",
            joined(push),
            voices(push)
        );
    }
    // 以前这四条推了 100 条（关键等级 14、出成装了 78、技能转好 2、对面阵亡 6）：逐字对上的 + 并成一条的 + KNOWN 里的一条
    // （8b-1 审查：大乱斗技能转好那一条对上了；对面阵亡 1550 秒那次对上了、1602 秒那次进了 KNOWN）
    assert_eq!(KNOWN.len(), 1);
    assert_eq!(matched, 59);
    assert_eq!(matched + merged.len() + KNOWN.len(), 100);
}

/// 以前并成的一行最多几格（多的不显示：例如同一份里四个人出了装备，一行只放三个）。
const OLD_MAX_CELLS: usize = 3;

/// 以前并成一行的出成装了：每格“谁 装备”→（谁，装备）。
fn old_items(push: &Value) -> Vec<(String, String)> {
    push["line"]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let text = c["text"].as_str().unwrap();
            let (who, what) = text.split_once(' ').unwrap_or_else(|| panic!("{text}"));
            (who.to_string(), what.to_string())
        })
        .collect()
}

/// 现在的一行出装：“谁出了装备”→（谁，装备）。
fn new_item(line: &str) -> (String, String) {
    let (who, what) = line.split_once("出了").unwrap_or_else(|| panic!("{line}"));
    (who.to_string(), what.to_string())
}

/// 以前并成一行的关键等级 →（谁，几级）：“对面慎、中单 · 你和我方金克丝 · 6 级了，有大招”（几格人、最后一格几级），或者
/// “对面船长 13 级了，对面卡萨丁 16 级了”（几级不一样的连成一句）。谁写成新的一行的样子：对面的“对面X”，我方的“我方X”，你“你”。
fn old_levels(push: &Value) -> Vec<(String, String)> {
    let line = joined(push);
    let level_of = |s: &str| -> String {
        s.chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect()
    };
    let mut out = Vec::new();
    if !line.contains(" · ") {
        for part in line.split('，') {
            let (who, level) = part.split_once(' ').unwrap_or_else(|| panic!("{line}"));
            out.push((who.to_string(), level_of(level)));
        }
        return out;
    }
    let cells: Vec<&str> = line.split(" · ").collect();
    let (level, groups) = cells.split_last().unwrap();
    let level = level_of(level);
    for group in groups {
        let (side, names) = if let Some(rest) = group.strip_prefix("对面") {
            ("对面", rest)
        } else if let Some(rest) = group.strip_prefix("你和我方") {
            out.push(("你".to_string(), level.clone()));
            ("我方", rest)
        } else if let Some(rest) = group.strip_prefix("我方") {
            ("我方", rest)
        } else if *group == "你" {
            out.push(("你".to_string(), level.clone()));
            continue;
        } else {
            panic!("{line}：{group}");
        };
        for name in names.split('、') {
            out.push((format!("{side}{name}"), level.clone()));
        }
    }
    out
}

/// 现在的一行关键等级：“对面中单 · 6 级了，有大招”→（谁，几级）。
fn new_level(line: &str) -> (String, String) {
    let (who, rest) = line.split_once(" · ").unwrap_or_else(|| panic!("{line}"));
    let level: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (who.to_string(), level)
}

/// 同一份里几个人的样例（以前并成一条）：只出现在关键等级、出成装了这两条（技能转好、对面阵亡一份最多一件），条数锁住
/// （录的三把海斗、拼的峡谷里一共这么多：关键等级 9 条、出成装了 31 条；跑这条测试时 `--nocapture` 逐条列出，报告里也列）。
struct Merged {
    ult: usize,
    item: usize,
}

const MERGED: Merged = Merged { ult: 9, item: 31 };

impl Merged {
    fn check(&self, merged: &[(&str, String, f64, Value, usize)]) {
        let count = |name: &str| merged.iter().filter(|m| m.0 == name).count();
        assert_eq!(count(ULT), self.ult, "关键等级并成一条的");
        assert_eq!(count(ITEM), self.item, "出成装了并成一条的");
        assert_eq!(count(SPELL) + count(DOWN), 0);
    }
}

/// 验收：资源快刷了——插件提前 60 秒报，自动化等到还剩 30 秒（默认）再说；一行字、说法和以前一样，说的时刻和以前推送的那一份
/// 差不到一份局内数据（2 秒）；刚连上、已经不到 30 秒的马上说。
#[test]
fn objectives_wait_for_the_lead_and_say_the_old_line() {
    let rig = rig();
    let events = frozen_events();
    let auto = rig.auto(OBJECTIVE);
    let runs = spoke(replay(&auto, &events));
    let old: Vec<(String, f64, Value, String)> = frozen_pushes()
        .into_iter()
        .filter(|p| p.2["trigger"] == OBJECTIVE)
        .collect();
    assert_eq!(runs.len(), old.len(), "一次刷新一件、一句");
    for (case, _, event, out) in &runs {
        let spawn = event.data["spawnAt"].as_i64().unwrap();
        let left = event.data["secondsLeft"].as_i64().unwrap();
        let wanted = format!(
            "objective:7:{}:{spawn}",
            event.data["objective"].as_str().unwrap()
        );
        let (_, pushed_at, push, priority) = old
            .iter()
            .find(|p| p.0 == *case && p.2["key"] == wanted.as_str())
            .unwrap_or_else(|| panic!("{case} {wanted}：以前没推"));
        let waited = (left - 30).max(0) as u64 * 1000;
        assert_eq!(lines(out), [(waited, joined(push))], "{case} {wanted}");
        let spoken = said(out);
        assert_eq!(spoken.len(), 1);
        assert_eq!(spoken[0].0, waited);
        assert!(voices(push).contains(&spoken[0].1), "{}", spoken[0].1);
        assert_eq!(spoken[0].2, urgency_of(priority));
        // 说的时刻（事件的游戏时间 + 等的）和以前推送的那一份差不到 2 秒
        let at = event.game_time.unwrap() + waited as f64 / 1000.0;
        assert!(
            (pushed_at - at).abs() < 2.0,
            "{case} {wanted}：以前 {pushed_at}，现在 {at}"
        );
    }
    // 刚连上已经不到 30 秒（刷新前 17 秒）：马上说
    assert!(runs
        .iter()
        .any(|(case, _, _, out)| case == "rift-objective-inside-the-lead" && said(out)[0].0 == 0));
}

/// 验收：你阵亡时——一张卡片，key 照旧（一局一张，原地更新），数据和以前推送的卡片数据一模一样；以前没有一行字，现在是一句事实；
/// 不给她留话（和以前一样）。
#[test]
fn my_death_shows_the_same_enemy_build_card() {
    let rig = rig();
    let events = frozen_events();
    let auto = rig.auto(DEATH);
    let runs = spoke(replay(&auto, &events));
    let old: Vec<(String, f64, Value, String)> = frozen_pushes()
        .into_iter()
        .filter(|p| p.2["trigger"] == DEATH)
        .collect();
    assert_eq!(runs.len(), old.len());
    assert_eq!(runs.len(), 36);
    for ((case, frame, _, out), (old_case, at, push, _)) in runs.iter().zip(&old) {
        assert_eq!((case, frame), (old_case, at));
        assert!(said(out).is_empty() && lines(out).is_empty());
        let shown = cards(out);
        assert_eq!(shown.len(), 1);
        let card = &shown[0];
        assert_eq!(card.key.as_deref(), push["key"].as_str());
        let ui = card.ui.as_ref().unwrap();
        assert_eq!(ui.uri, DEATH_CARD);
        assert_eq!(ui.data, push["card"]["data"], "{case} {at} 秒的卡片数据");
        assert!(!card.tell_her);
        let data = &push["card"]["data"];
        assert_eq!(
            card.summary,
            format!(
                "你第 {} 次阵亡（{}），{} 秒后复活",
                data["deaths"],
                data["at"].as_str().unwrap(),
                data["respawn"]
            )
        );
        assert!(card.summary.chars().count() <= 40);
    }
}

// ---------------------------------------------------------------- 参数

/// 一件事（数据照写的），游戏时间 `at`。
fn event(kind: &str, data: Value, at: f64) -> Event {
    crate::plugins::plugins::game_event_of(
        LOL,
        LOL,
        kind,
        data.as_object().unwrap().clone(),
        Some(at),
        1,
    )
}

/// 冻结的事件里第一件对得上的。
fn first(events: &[Frozen], case: &str, kind: &str, pick: impl Fn(&Value) -> bool) -> Event {
    events
        .iter()
        .find(|f| f.case == case && f.event.kind == kind && pick(&f.event.data))
        .unwrap_or_else(|| panic!("{case} 没有这样的 {kind}"))
        .event
        .clone()
}

/// 出成装了的参数：只报关键装备（`scope = key`）时成装不报、关键装备和重伤照报；只报对面（`whose = enemy`）时队友和你自己的不报；
/// 交付方式（`delivery`，管要说的那些）：弹幕只出一条弹幕（不说、不留一行），只一行就只一行；不出声的（你自己、队友的成装）
/// 照样只显示一行。默认（每件、双方、说 + 一行）和以前一样。
#[test]
fn enemy_item_params_change_what_is_reported_and_how() {
    let rig = rig();
    let events = frozen_events();
    let completed = first(&events, "rift-completed-items", &kind("item"), |d| {
        d["kind"] == "completed" && d["team"] == "enemy"
    });
    let key_item = first(
        &events,
        "rift-simultaneous-milestones",
        &kind("item"),
        |d| d["kind"] == "key" && d["team"] == "enemy",
    );
    let grievous = first(&events, "rift-serpents-fang", &kind("item"), |d| {
        d["kind"] == "key" || d["kind"] == "grievous"
    });
    let mine = first(&events, "rift-completed-items", &kind("item"), |d| {
        d["me"] == true
    });
    let defaults = rig.auto(ITEM);
    for e in [&completed, &key_item, &grievous, &mine] {
        assert_eq!(lines(&LolHost::on(&defaults, e).unwrap()).len(), 1);
    }
    assert_eq!(said(&LolHost::on(&defaults, &completed).unwrap()).len(), 1);
    assert!(
        said(&LolHost::on(&defaults, &mine).unwrap()).is_empty(),
        "你自己的成装只显示一行"
    );

    let key_only = rig.with(ITEM, json!({"scope": "key"}));
    assert!(LolHost::on(&key_only, &completed).unwrap().is_empty());
    assert!(LolHost::on(&key_only, &mine).unwrap().is_empty());
    assert_eq!(lines(&LolHost::on(&key_only, &key_item).unwrap()).len(), 1);
    assert_eq!(said(&LolHost::on(&key_only, &grievous).unwrap()).len(), 1);

    let enemy_only = rig.with(ITEM, json!({"scope": "every", "whose": "enemy"}));
    assert!(LolHost::on(&enemy_only, &mine).unwrap().is_empty());
    assert_eq!(
        lines(&LolHost::on(&enemy_only, &completed).unwrap()).len(),
        1
    );

    let danmaku = rig.with(ITEM, json!({"whose": "all", "delivery": "danmaku"}));
    let out = LolHost::on(&danmaku, &completed).unwrap();
    let plain = LolHost::on(&defaults, &completed).unwrap();
    assert_eq!(danmakus(&out), [lines(&plain)[0].1.clone()]);
    assert!(lines(&out).is_empty() && said(&out).is_empty());
    // 8b-1 审查：不出声的（你自己、队友的成装）不管怎么提醒都只显示一行，不出弹幕
    let out = LolHost::on(&danmaku, &mine).unwrap();
    assert_eq!(lines(&out), lines(&LolHost::on(&defaults, &mine).unwrap()));
    assert!(danmakus(&out).is_empty() && said(&out).is_empty());

    let line_only = rig.with(ITEM, json!({"delivery": "line"}));
    let out = LolHost::on(&line_only, &completed).unwrap();
    assert_eq!(lines(&out), lines(&plain));
    assert!(said(&out).is_empty() && danmakus(&out).is_empty());
}

/// 关键等级的参数：只报对面（`whose = enemy`）时你和队友的不报；对线对手（不是远距离大招）到 6 级不报（`opponent = false`）；
/// 卡萨丁、天使、蒙多 16 级、船长 13 级不报（`power_spikes = false`）。
#[test]
fn enemy_ult_params_change_who_is_reported() {
    let rig = rig();
    let events = frozen_events();
    let lane = first(&events, "rift-level-six", &kind("level"), |d| {
        d["laneOpponent"] == true && d["longUlt"] == false && d["spike"] == "ult"
    });
    let long = first(&events, "rift-level-six", &kind("level"), |d| {
        d["longUlt"] == true && d["spike"] == "ult" && d["team"] == "enemy"
    });
    let ally = first(&events, "mayhem-replay", &kind("level"), |d| {
        d["team"] == "ally" && d["spike"] == "ult"
    });
    let power = first(&events, "rift-power-spikes", &kind("level"), |d| {
        d["spike"] == "power"
    });
    let defaults = rig.auto(ULT);
    for e in [&lane, &long, &ally, &power] {
        assert_eq!(lines(&LolHost::on(&defaults, e).unwrap()).len(), 1);
    }
    // 6 级的对线对手没有外号：按分路叫
    assert_eq!(
        lines(&LolHost::on(&defaults, &lane).unwrap())[0].1,
        "对面中单 · 6 级了，有大招"
    );
    let enemy_only = rig.with(ULT, json!({"whose": "enemy"}));
    assert!(LolHost::on(&enemy_only, &ally).unwrap().is_empty());
    assert_eq!(lines(&LolHost::on(&enemy_only, &long).unwrap()).len(), 1);
    let no_lane = rig.with(ULT, json!({"whose": "all", "opponent": false}));
    assert!(LolHost::on(&no_lane, &lane).unwrap().is_empty());
    assert_eq!(lines(&LolHost::on(&no_lane, &long).unwrap()).len(), 1);
    let no_power = rig.with(ULT, json!({"opponent": true, "power_spikes": false}));
    assert!(LolHost::on(&no_power, &power).unwrap().is_empty());
    assert_eq!(lines(&LolHost::on(&no_power, &lane).unwrap()).len(), 1);
    // 不是关键等级的那几级：触发了也什么都不做
    let plain = first(&events, "mayhem-replay", &kind("level"), |d| {
        d["spike"] == ""
    });
    assert!(LolHost::on(&defaults, &plain).unwrap().is_empty());
}

/// 资源快刷了的提前量（`lead_seconds`）：60 = 一报就说，10 = 等到还剩 10 秒；说的话一样。
#[test]
fn objective_lead_seconds_moves_when_she_says_it() {
    let rig = rig();
    let soon = event(
        &kind("objective_soon"),
        json!({"objective": "baron", "spawnAt": 1200, "secondsLeft": 60, "gameId": 7, "frame": 1140, "seq": 1}),
        1140.0,
    );
    let at = |auto: &Automation| {
        let out = LolHost::on(auto, &soon).unwrap();
        assert_eq!(lines(&out)[0].1, "大龙 · 20:00 刷新");
        said(&out)[0].0
    };
    assert_eq!(at(&rig.auto(OBJECTIVE)), 30_000);
    assert_eq!(at(&rig.with(OBJECTIVE, json!({"lead_seconds": 60}))), 0);
    assert_eq!(
        at(&rig.with(OBJECTIVE, json!({"lead_seconds": 10}))),
        50_000
    );
}

/// 8b-1 审查：等提前量的时候这局结束了（`lol.match` 说不在对局里，或者换了一局）——什么都不说、不显示；暂停过的照现在的游戏
/// 时间再等（暂停 20 秒，晚 20 秒说，说的还是几点刷）。
#[test]
fn objective_says_nothing_when_the_game_ends_during_the_wait() {
    let rig = rig();
    let auto = rig.auto(OBJECTIVE);
    let soon = event(
        &kind("objective_soon"),
        json!({"objective": "baron", "spawnAt": 1200, "secondsLeft": 60, "gameId": 7, "frame": 1140, "seq": 1}),
        1140.0,
    );
    // 没结束：等 30 秒，看一眼，说
    let (out, live) = LolHost::on_with(&auto, &soon, |_| {}).unwrap();
    assert_eq!(said(&out).len(), 1);
    assert_eq!(live.looks, 1);
    // 等到第 10 秒时这局结束了
    let (out, live) = LolHost::on_with(&auto, &soon, |l| l.ends_at_ms = Some(10_000)).unwrap();
    assert!(out.is_empty(), "{out:?}");
    assert_eq!(live.looks, 1);
    // 换了一局（编号不一样）
    let (out, _) = LolHost::on_with(&auto, &soon, |l| l.game_id = 8).unwrap();
    assert!(out.is_empty(), "{out:?}");
    // 暂停了 20 秒：看一眼还差 20 秒才到提前量，再等 20 秒、再看一眼，然后说
    let (out, live) = LolHost::on_with(&auto, &soon, |l| l.paused = Some((5_000, 20_000))).unwrap();
    assert_eq!(live.looks, 2);
    assert_eq!(lines(&out), [(50_000, "大龙 · 20:00 刷新".to_string())]);
    assert_eq!(said(&out)[0].0, 50_000);
    // 已经过了刷新时间（暂停后又快进这种怪数据）：不说
    let (out, _) = LolHost::on_with(&auto, &soon, |l| l.start = 1300.0).unwrap();
    assert!(out.is_empty(), "{out:?}");
}

/// 对面阵亡的个数（`min_count`）：到了、之前 60 秒里没到过才说（一波团战说一次）；调成 4 就在第 4 个（还要 30 秒以上才复活的）
/// 倒下时说。
#[test]
fn enemies_down_min_count_moves_the_threshold() {
    let rig = rig();
    let events = frozen_events();
    let down: Vec<&Frozen> = events
        .iter()
        .filter(|f| f.case == "rift-enemies-down" && f.event.kind == kind("enemies_down"))
        .collect();
    let said_at = |auto: &Automation| -> Vec<(f64, String)> {
        down.iter()
            .filter_map(|f| {
                let out = LolHost::on(auto, &f.event).unwrap();
                lines(&out).first().map(|l| (f.frame, l.1.clone()))
            })
            .collect()
    };
    assert_eq!(
        said_at(&rig.auto(DOWN)),
        [
            (1504.0, "对面死了 3 个 · 最快 36 秒复活".to_string()),
        ],
        "默认 3 个：1506 秒（4 个）同一波不说；1550 秒之前 60 秒里到过 3 个（以前也不说）；1602 秒之前 60 秒里 1550 秒到过 3 个（以前说，见 KNOWN）"
    );
    assert_eq!(
        said_at(&rig.with(DOWN, json!({"min_count": 4}))),
        [
            (1506.0, "对面死了 4 个 · 最快 34 秒复活".to_string()),
            (1602.0, "对面死了 4 个 · 最快 31 秒复活".to_string()),
        ]
    );
}

// ---------------------------------------------------------------- 关掉、插件关着、真的宿主

/// 验收：实例关掉——不触发、没有输出；英雄联盟关着——它带的实例标“插件关着”、不跑。
#[test]
fn nothing_when_the_automation_or_the_plugin_is_off() {
    let rig = rig();
    let events = frozen_events();
    let mut off = Settings::default();
    off.plugins.entry(LOL.into()).or_default().enabled = Some(false);
    for name in SIX {
        let plugin_off = synced(&rig.library, &off, name);
        let listed = super::automation_json(&plugin_off, false);
        assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
        assert!(replay(&plugin_off, &events).is_empty(), "{name}");
        let auto = rig.auto(name);
        assert!(!replay(&auto, &events).is_empty(), "{name} 开着时有事可做");
        let disabled = rig
            .library
            .set_instance(&auto.id, Some(false), None)
            .unwrap();
        assert!(replay(&disabled, &events).is_empty(), "{name}");
        rig.library
            .set_instance(&auto.id, Some(true), None)
            .unwrap();
    }
}

/// 真的宿主那边：英雄联盟带的自动化能说话、显示一行、放卡片、出弹幕（第二档默认开）；六条都安排得上、都不绑游戏窗口（英雄联盟
/// 不在前台、玩家切出去时照样说；程序里单写一个 `key` 会被当成按键函数，变量名避开了）；“资源刷新提醒”调的 `lol.match` 不用确认
/// （只读、英雄联盟自己的工具）。
#[test]
fn the_real_rules_let_them_speak_and_none_binds_the_game_window() {
    let rig = rig();
    // 照启动时那样给权限表记英雄联盟那一行（Kotone 自己带的、它的工具）：程序里调工具（“资源刷新提醒”看一眼 lol.match）照存着的表判
    super::bundled::note_builtin_rows(crate::plugins::plugins::registry());
    for name in SIX {
        let auto = rig.auto(name);
        let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: LOL.into() });
        for output in [
            kotone_core::catalog::output::SAY,
            kotone_core::catalog::output::CARD,
            kotone_core::catalog::output::DANMAKU,
        ] {
            super::grants::gate(&table(), &caller, output)
                .unwrap_or_else(|e| panic!("{name} {output}：{e}"));
        }
        let source = program(&auto);
        assert!(
            !kotone_script::library::ProgramUses::of(&source).window,
            "{name} 不绑窗口"
        );
        let action = super::prepare(
            super::ProgramRequest {
                name: &auto.name,
                source: &source,
                automation_id: Some(auto.id.clone()),
                args: Map::new(),
            },
            Some(&auto.confirmed),
            super::Cause::default(),
            &caller,
            true,
            super::ToolRules::of(Settings::default()).for_plugin(LOL, table()),
            &table(),
            || Err("不绑窗口".into()),
        );
        assert!(action.is_ok(), "{name}：{:?}", action.err());
        assert!(action.unwrap().target.is_none(), "{name}");
    }
}

// ---------------------------------------------------------------- 升级：玩家写的、订阅英雄联盟等级 / 装备事件的自动化

/// 验收（ADR 072，第 4 步 8b-1）：玩家写的自动化订阅英雄联盟的等级、装备事件（`WIDENED_EVENTS`，或盖得住它们的通配）的，8a 起会多跑（队友、对面
/// 每一级、双方每件成装）。触发条件只能写“字段等于这些值”，写不出以前的范围（“自己，或者对面且到了 6 / 11 / 16 级”），所以触发
/// 不改、记一笔，附上照以前范围在程序开头加的那一句；那一句真的能用（照以前的范围放行、挡住）。别的事件、全部（`*`）不算；只做一次。
#[test]
fn old_automations_on_level_and_item_get_a_note_with_the_old_range() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let auto = |id: &str, name: &str, events: Value| {
        json!({"id": id, "name": name, "params": [],
               "action": {"kind": "program", "source": "say('x')"},
               "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1, "on": {"event": events}})
    };
    let old = json!({
        "version": 1, "nextId": 5, "migrations": ["069-4", "071-3"],
        "automations": [
            auto("auto-1", "我升级了", json!([kind("level")])),
            auto("auto-2", "对面出装", json!([kind("item"), kind("death")])),
            auto("auto-3", "英雄联盟的事", json!([kind("*"), "*"])),
            auto("auto-4", "阵亡了", json!([kind("death")])),
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let notes = super::upgrade_library(&library, &[]);
    assert_eq!(notes.len(), 3, "{notes:?}");
    let [level, item] = kotone_plugin_lol::WIDENED_EVENTS else {
        panic!("两种");
    };
    assert_eq!(
        (level.event.to_string(), item.event.to_string()),
        (kind("level"), kind("item"))
    );
    assert!(notes[0].contains("「我升级了」") && notes[0].contains(&kind("level")));
    assert!(
        notes[0].contains(level.guard) && !notes[0].contains(item.guard),
        "{}",
        notes[0]
    );
    assert!(notes[1].contains("「对面出装」") && notes[1].contains(item.guard));
    assert!(
        !notes[1].contains(level.guard) && !notes[1].contains(&kind("death")),
        "{}",
        notes[1]
    );
    assert!(notes[2].contains("「英雄联盟的事」") && notes[2].contains(&kind("*")));
    assert!(notes[2].contains(level.guard) && notes[2].contains(item.guard));
    assert!(!notes[2].contains("、*"), "全部（*）不算：{}", notes[2]);
    assert!(notes.iter().all(|n| n.contains("没改")));
    assert!(!notes.iter().any(|n| n.contains("阵亡了")));
    // 触发没改
    for (id, events) in [
        ("auto-1", vec![kind("level")]),
        ("auto-2", vec![kind("item"), kind("death")]),
        ("auto-3", vec![kind("*"), "*".to_string()]),
    ] {
        let Some(kotone_script::triggers::Trigger::Event(on)) = library.get(id).unwrap().on else {
            panic!("还是事件触发");
        };
        assert_eq!(on.event, events, "{id}");
    }

    // 照那一笔改（8b-1 审查：玩家自己写的自动化的程序只拿得到声明过的参数，`library::event_args`）：从那一笔里读出要加的参数和
    // 那一句，存成玩家改过的样子，再照真的路子拿 args（和 `run_on_event` 同一个函数）跑冻结的真事件——照以前的范围放行、挡住
    let catalog = crate::foundation::bus::event_catalog(&Settings::default());
    let follow = |id: &str, note: &str, widened: &kotone_plugin_lol::Widened| -> Automation {
        let part = note
            .split("；")
            .find(|p| p.contains(widened.event))
            .unwrap_or_else(|| panic!("{note}"));
        let params_text = part
            .split_once("先给它加参数 ")
            .and_then(|(_, rest)| rest.split_once("——"))
            .unwrap_or_else(|| panic!("{part}"))
            .0;
        let params: Vec<Value> = params_text
            .split('、')
            .map(|p| {
                let (name, kind) = p.trim_end_matches('）').split_once('（').unwrap();
                let kind = match kind {
                    "开关" => "boolean",
                    "文字" => "text",
                    other => panic!("{other}"),
                };
                json!({"name": name, "type": kind})
            })
            .collect();
        let guard = part
            .split_once("然后在程序开头加一句 ")
            .and_then(|(_, rest)| rest.split_once('）'))
            .map(|(guard, _)| guard)
            .unwrap_or_else(|| panic!("{part}"));
        assert_eq!(guard, widened.guard);
        let before = library.get(id).unwrap();
        let draft: kotone_script::library::AutomationDraft = serde_json::from_value(json!({
            "id": id,
            "name": before.name,
            "params": params,
            "action": {"kind": "program", "source": format!("{guard}\nline('x')")},
            "on": before.on,
        }))
        .unwrap();
        library
            .save(draft, kotone_script::library::CreatedBy::User, &catalog)
            .unwrap()
    };
    let leveled = follow("auto-1", &notes[0], level);
    let bought = follow("auto-2", &notes[1], item);
    let passes = |automation: &Automation, event: &Event| -> bool {
        let host = Arc::new(LolHost::default());
        let args = kotone_script::library::event_args(&automation.params, event);
        let report = kotone_script::run_with_args(
            automation.action.source(),
            &args,
            host.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        );
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
        let passed = !host.out.lock().unwrap().is_empty();
        passed
    };
    let events = frozen_events();
    let mut seen = (0, 0, 0, 0);
    for f in &events {
        let d = &f.event.data;
        match f.event.kind.as_str() {
            k if k == level.event => {
                let before_8a = d["me"] == true || (d["team"] == "enemy" && d["levelMark"] == true);
                assert_eq!(passes(&leveled, &f.event), before_8a, "{d:?}");
                seen.0 += usize::from(!before_8a);
                seen.2 += usize::from(before_8a);
            }
            k if k == item.event => {
                let before_8a = d["completed"] == true && (d["me"] == true || d["team"] == "enemy");
                assert_eq!(passes(&bought, &f.event), before_8a, "{d:?}");
                seen.1 += usize::from(!before_8a);
                seen.3 += usize::from(before_8a);
            }
            _ => {}
        }
    }
    drop(library);
    let again = AutomationLibrary::open(path).unwrap();
    assert!(super::upgrade_library(&again, &[]).is_empty(), "只做一次");
    assert!(
        seen.0 > 0 && seen.1 > 0 && seen.2 > 0 && seen.3 > 0,
        "两种都放行过、挡住过：{seen:?}"
    );
}

// ---------------------------------------------------------------- 轮换说法、说话队列合并

/// 8b-1 审查：几种说法照插件给的 `seq`（这局第几件这种事）轮着挑——同一件事 seq 不一样说法跟着换、隔几种回到同一种；都是以前的
/// 说法之一（资源刷新提醒以前推送的时间和事件不在同一份里，只查轮着换）。
#[test]
fn they_rotate_their_ways_by_the_seq_of_this_game() {
    let rig = rig();
    let events = frozen_events();
    let pushes = frozen_pushes();
    for name in [ULT, ITEM, SPELL, DOWN, OBJECTIVE] {
        let auto = rig.auto(name);
        let runs = spoke(replay(&auto, &events));
        let alone = |case: &str, frame: f64| {
            runs.iter().filter(|r| r.0 == case && r.1 == frame).count() == 1
        };
        let (event, ways) = runs
            .iter()
            .filter(|(case, frame, _, out)| said(out).len() == 1 && alone(case, *frame))
            .map(|(case, frame, event, _)| {
                let ways = pushes
                    .iter()
                    .find(|p| p.0 == *case && p.1 == *frame && p.2["trigger"] == name)
                    .map(|p| voices(&p.2))
                    .unwrap_or_default();
                (event.clone(), ways)
            })
            .find(|(_, ways)| name == OBJECTIVE || ways.len() > 1)
            .unwrap_or_else(|| panic!("{name}：没有一人一件、以前有几种说法的样例"));
        let text_at = |seq: u64| -> String {
            let mut e = event.clone();
            e.data["seq"] = json!(seq);
            said(&LolHost::on(&auto, &e).unwrap())[0].1.clone()
        };
        let texts: Vec<String> = (1..=6).map(text_at).collect();
        let mut distinct = texts.clone();
        distinct.sort();
        distinct.dedup();
        assert!(distinct.len() > 1, "{name}：{texts:?}");
        assert_ne!(texts[0], texts[1], "{name}：挨着的两件说法不一样");
        let m = distinct.len();
        for i in 0..texts.len() - m {
            assert_eq!(
                texts[i],
                texts[i + m],
                "{name}：隔 {m} 件回到同一种：{texts:?}"
            );
        }
        if name != OBJECTIVE {
            assert!(
                texts.iter().all(|t| ways.contains(t)),
                "{name}：{texts:?} 不都在 {ways:?}"
            );
        }
        // 没有 seq（老的事件）：照第一种说
        let mut e = event.clone();
        e.data.as_object_mut().unwrap().remove("seq");
        assert_eq!(
            said(&LolHost::on(&auto, &e).unwrap())[0].1,
            texts[0],
            "{name}"
        );
    }
}

/// 8b-1 审查：同一份局内数据里几个人到关键等级（几件成装），自动化一人一句；这几句交给真的说话队列（和自动化的 `say()` 同一个
/// 投递的 [`By::say`]、同一个排队的样子——只出声、能合并），在合并窗口里并成一句念（不是念几遍）。
///
/// [`By::say`]: crate::foundation::output::deliver::By::say
#[tokio::test]
async fn same_frame_lines_are_merged_into_one_by_the_speech_queue() {
    use crate::foundation::output::deliver::{automation_source, By};
    use crate::foundation::output::speech::fakes::PlayingSpeaker;
    use crate::foundation::output::speech::SpeechRuntime;
    use kotone_core::output::SpeechQueueConfig;
    use kotone_core::speech::{SpeechOutput, SpeechRequest};

    let rig = rig();
    let events = frozen_events();
    for name in [ULT, ITEM] {
        let auto = rig.auto(name);
        let runs = spoke(replay(&auto, &events));
        let mut frames: BTreeMap<(String, u64), Vec<Say>> = BTreeMap::new();
        for (case, frame, _, out) in &runs {
            for (_, text, urgency, expires, fallback) in said(out) {
                frames
                    .entry((case.clone(), frame.to_bits()))
                    .or_default()
                    .push(Say {
                        text,
                        urgency,
                        expires: std::time::Duration::from_secs(expires),
                        fallback,
                    });
            }
        }
        let max = SpeechQueueConfig::default().merge_max_items;
        let ((case, frame), says) = frames
            .into_iter()
            .find(|(_, says)| (2..=max).contains(&says.len()))
            .unwrap_or_else(|| panic!("{name}：没有同一份里说了几句的"));
        let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: LOL.into() });
        let runtime = SpeechRuntime::new(SpeechQueueConfig::default());
        let speaker = Arc::new(PlayingSpeaker::default());
        speaker.release();
        let mut waiting = Vec::new();
        for say in &says {
            // 和程序的 `say()` 一样：只出声（没有弹幕位置）的能合并
            let offer = By::say(caller.clone(), automation_source(&auto.name), say)
                .offer(say.text.clone(), true);
            let runtime = runtime.clone();
            let speaker: Arc<dyn SpeechOutput> = speaker.clone();
            let request = SpeechRequest {
                text: say.text.clone(),
                voice_id: None,
                volume: 80,
                rate: 0,
            };
            waiting.push(tokio::spawn(async move {
                runtime.say(offer, speaker, request, |_| {}).await
            }));
        }
        let mut led = 0;
        for w in waiting {
            let said = w.await.unwrap();
            assert_eq!(said.result, Ok(()), "{name} {case}");
            led += usize::from(said.led);
        }
        let at = f64::from_bits(frame);
        assert_eq!(led, 1, "{name} {case} {at}：只有一句领头念");
        let spoken = speaker.texts();
        assert_eq!(spoken.len(), 1, "{name} {case} {at}：并成一句：{spoken:?}");
        let mut parts: Vec<&str> = spoken[0].trim_end_matches('。').split('；').collect();
        let mut texts: Vec<&str> = says.iter().map(|s| s.text.as_str()).collect();
        parts.sort();
        texts.sort();
        assert_eq!(parts, texts, "{name} {case} {at}：{}", spoken[0]);
    }
}
