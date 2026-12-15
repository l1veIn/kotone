//! 第 4 步 8b-1（ADR 068“推送怎么拆”，英雄联盟第 2 小期的前一半）的验收（Rust 这一半）：英雄联盟对局中的六条推送（关键等级、
//! 出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）删了，成了插件报的事件（8a）和它自带的六条自动化
//! （`plugins/lol/automations/*.luau`）。这里照启动时那样读它带的自动化、记成实例（8d-2b 以前英雄联盟在旧插件表里，从旧插件表读
//! `builtin_bundles`；8d-2b 搬上插件桥，从插件桥的宿主读，[`super::bundled::tests::builtin_bundles_for`]）；事件是 8b-1 冻结的那一份（`plugins/lol/tests/fixtures/068-events-8b.json`，
//! 插件的 `before_068.rs` 用 8a 冻结推送时的同一批输入生成、插件的测试锁着它不变）；真的脚本引擎跑真的程序；一行字、她说的话、
//! 弹幕、卡片是假的（只记下来），时钟是假的（`wait` 拨表）。
//!
//! 对照是 8a 冻结的“之前”（`plugins/lol/tests/fixtures/068-pushes-before.json`）里这六条推送，**期望值一个字不改**：
//!
//! - 一行字：以前推送的一行（几格）用“ · ”连成一句（[`joined`]）。以前每格有颜色（好的、坏的、中性），8b-1 时一行没有颜色、丢了；
//!   第 11b 期（玩家 2026-12-05 定）`line` 加了可选的 `tone`，照以前恢复：整行用以前那一行上色的那一格的颜色（[`old_tone`]，以前
//!   只有前面那一格上色，现在一整句一个颜色）。
//! - 她说的话：以前推送的几种说法之一（以前宿主按次数轮着挑，现在自动化照插件给的 `seq`——这局第几件这种事——轮着挑，这里查是
//!   其中之一、同样的输入同样的输出，另有一条查真的在轮）；`urgency` 照以前清单里的多要紧（低 0、普通 1、要紧 2），5 秒过时，过时了
//!   改弹幕（锚点“过时由 expires 兜底改弹幕”；以前推送过时就不说了）。例外（玩家 2026-12-05 定，第 11a 期）：出装提醒里的关键
//!   装备和第一次出重伤以前是“低”，现在是 2（[`item_urgency`]），普通成装照旧 0。
//! - 你阵亡时：一张卡片，key 照旧 `death:<对局>`，数据和以前推送的卡片数据一模一样（页面 `ui://lol/cards/enemy-build`，8b 由旧的
//!   “对面的装备”页面接住）；以前的卡片没有一行字，现在有一句事实（第几次阵亡、几点、几秒后复活）。
//!
//! **和以前不一样、写明的**（报告里逐条列）：
//! - 同一份局内数据里几个人到关键等级 / 出了装备，以前并成一条（“对面岩雀、你和我方卡牌 6 级了”），现在一人一件、一人一行一句
//!   （ADR 068：合并交给说话队列；队列只会用“；”把几句连起来，拼不出以前那句）。这些样例在 [`MERGED`] 的规矩下单独查（以前那一行
//!   里的每个人、每件装备正好在新的一行里出现一次），说话队列真的把同一帧的几句并成一句另有一条查。
//! - [`KNOWN`] 里的样例、[`DIFFERENT`] 里不按样例说的几处。
//!
//! 第 4 步 8b-2（英雄联盟第 2 小期的后一半）：剩下的五条卡片推送（开局战绩、这局总结、今天的状态、选英雄、海克斯三选一）也删了，
//! 成了插件报的事件（8a）和它自带的五条自动化（[`FIVE`]）。事件是 8b-2 冻结的那一份（`068-events-8b2.json`，同一批输入、同样的
//! 样例名），对照的还是 8a 冻结的推送：卡片的 key、给不给她、她说的话（以前的说法之一，以前宿主说过的才说）、一行字照以前的一字不差；
//! 卡片的一行字以前没有或者比 40 个字长的，期望值是这里手写的（[`card_summaries`]），和以前那句的不同写在 [`CARD_DIFFERENT`]。
//! 四张大卡片只带 `{kind, key}`（页面用 `lol.card` 取数据，数据和以前一样由插件的测试查），三选一的卡片数据照以前的。
//!
//! 8b-2 审查后：四张大卡片的数据还带卡片的一行字（`summary`：页面取不到时显示它）、选英雄和今日胜负带 `rev`（每次原地更新数据都
//! 不一样，宿主才再推给页面）；选英雄没有卡片数据（`hasCard` false）时不放卡片、不告诉她；“英雄联盟这局打得特别好或特别差时她说几句”照同一张表自己挑卡片上
//! 那句，不等这局总结先跑（[`game_end_cheer_names_the_summary_cards_line_whatever_runs_first`]）。
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kotone_core::bus::Event;
use kotone_core::catalog::{Author, Caller};
use kotone_core::output::card::Tone;
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::triggers::{Armed, Triggers};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

pub(super) const LOL: &str = kotone_plugin_lol::ID;
/// 英雄联盟的事件名（本体不写插件的事件名，`kotone-core` 的 `event_boundaries` 查；照插件 id 拼）。
fn kind(name: &str) -> String {
    format!("{LOL}.{name}")
}
pub(super) const ULT: &str = "enemy-ult";
pub(super) const ITEM: &str = "enemy-item";
const SPELL: &str = "spell-ready";
const OBJECTIVE: &str = "objective";
const DOWN: &str = "enemies-down";
const DEATH: &str = "my-death";
/// 对局中的六条（以前推送的 id = 现在自动化的文件名）。
const SIX: [&str; 6] = [ULT, ITEM, SPELL, OBJECTIVE, DOWN, DEATH];
const OPENING: &str = "opening";
const SUMMARY: &str = "summary";
const TODAY: &str = "today";
const CHAMP_SELECT: &str = "champ-select";
const AUGMENT: &str = "augment-pick";
/// 卡片那五条（第 8b-2 期；以前推送的 id = 现在自动化的文件名）。
const FIVE: [&str; 5] = [OPENING, SUMMARY, TODAY, CHAMP_SELECT, AUGMENT];
/// “英雄联盟这局打得特别好或特别差时她说几句”（插件带的，叫她）。
const CHEER: &str = "game-end-cheer";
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

/// 以前推送的语音一个说法最多几个字（推送删了以后只有这里还照它比：自带的自动化写的说法不比以前长；第 9b 期审查从
/// `kotone_core::output::card` 挪进测试）。
const VOICE_MAX: usize = 20;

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
        "同一帧几件：每件各留一条聊天记录。自己、队友和敌方的提醒方式相同，跟随全局或指定输出，不额外弹出悬浮行",
    ),
    (
        OBJECTIVE,
        "等到提前量那一刻看一眼英雄联盟插件的状态表（第 4 步 8d-3 起；以前用 lol.match）：这局结束了就不说；暂停过的照现在的游戏时间再等（以前推送按游戏时间判断，本来就对）",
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

/// 出装提醒说那一句的 urgency（玩家 2026-12-05 定，第 11a 期）：关键装备（复活甲、中娅、水银……）和第一次出重伤是 2（要紧，
/// 能打断正在念的不那么要紧的提醒），普通成装照以前清单里的多要紧（“低”，0）。以前推送这几种都是“低”。
fn item_urgency(kind: &str, priority: &str) -> u8 {
    match kind {
        "key" | "grievous" => 2,
        _ => urgency_of(priority),
    }
}

pub(super) fn instance(name: &str) -> String {
    format!("{LOL}.{name}")
}

/// 权限表里英雄联盟那一行：Kotone 自己带的（第二档默认开），工具是插件的。
fn table() -> Table {
    let lol = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
    let mut table = Table::default();
    table.plugin_automations.insert(
        LOL.into(),
        PluginAutomations {
            name: lol.name.clone(),
            builtin: true,
            declared_tools: super::bundled::declared_tools(&lol),
            ..PluginAutomations::default()
        },
    );
    table
}

/// 照启动时那样：英雄联盟带的自动化记成实例（8d-2b 起从插件桥的宿主读），回其中的一条。
fn synced(library: &AutomationLibrary, settings: &Settings, name: &str) -> Automation {
    let bundles = super::bundled::tests::builtin_bundles_for(settings, &table());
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
pub(super) enum Out {
    Card(u64, Box<Card>),
    Said(u64, String, u8, u64, bool),
    Danmaku(u64, String),
    /// 叫她（`ask`）：交给她的那句。
    Asked(u64, String),
}

#[derive(Default)]
pub(super) struct LolHost {
    clock: Mutex<u64>,
    out: Mutex<Vec<Out>>,
    live: Mutex<Live>,
    scan: Mutex<Option<ToolReply>>,
}

/// 假的这一局（程序里 `state("lol")` 读到的：阶段、这局的编号、现在的游戏时间；第 4 步 8d-3 以前“资源刷新提醒”调 `lol.match`）。
#[derive(Debug, Clone, Default)]
struct Live {
    game_id: i64,
    /// 不指定时用仅语音，和冻结样例对照。
    delivery: Option<(bool, bool)>,
    /// 触发那一刻的游戏时间。
    start: f64,
    /// 程序跑到第几毫秒时这局结束了（之后状态表的阶段是结算）。
    ends_at_ms: Option<u64>,
    /// 程序跑到第几毫秒时暂停了多久（毫秒）：游戏时间少走这么多。
    paused: Option<(u64, u64)>,
    /// 程序看了几次状态表（`state("lol")`）。
    looks: usize,
}

impl LolHost {
    /// 这件事触发它的话跑一次（参数 = 实例现在的值 + 事件的全部字段）；回记下的输出。这一局照事件（`gameId`、游戏时间）。
    pub(super) fn on(automation: &Automation, event: &Event) -> Option<Vec<Out>> {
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
    fn default_delivery(&self) -> (bool, bool) {
        self.live.lock().unwrap().delivery.unwrap_or((true, false))
    }
    fn say(&self, say: &Say, danmaku: bool) -> Result<(), String> {
        let at = self.now();
        if danmaku {
            self.danmaku(&say.text)?;
        }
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
    fn ask(&self, text: &str) -> Result<bool, String> {
        let at = self.now();
        self.out
            .lock()
            .unwrap()
            .push(Out::Asked(at, text.to_string()));
        Ok(true)
    }
    /// 只有手动识别会调工具，每次触发仅允许读一帧。
    fn tool(&self, name: &str, _: &Value) -> Result<ToolReply, String> {
        if name == "lol.augment_scan" {
            return Ok(self.scan.lock().unwrap().take().expect("只识别一次"));
        }
        Err(format!("不调 {name}"))
    }
    /// 英雄联盟插件的状态表（每秒一份，ADR 075；字段照插件清单 `[state]`）：对局中是阶段、这局的编号、现在的游戏时间（取整），
    /// 这局结束了阶段是结算。别的命名空间没有。
    fn state(&self, path: &str) -> Result<Value, String> {
        if path != LOL {
            return Ok(Value::Null);
        }
        let now = self.now();
        let mut live = self.live.lock().unwrap();
        live.looks += 1;
        if live.ends_at_ms.is_some_and(|end| now >= end) {
            return Ok(json!({"phase": "post_match", "game_id": live.game_id}));
        }
        let paused = live
            .paused
            .map_or(0, |(at, ms)| if now > at { (now - at).min(ms) } else { 0 });
        let time = live.start + (now - paused) as f64 / 1000.0;
        Ok(
            json!({"phase": "in_match", "game_id": live.game_id, "game_time": time.max(0.0).round() as i64}),
        )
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

/// 只有一行字的卡片的颜色（第 11b 期的 `tone`），和 [`lines`] 一一对上。
fn line_tones(out: &[Out]) -> Vec<Option<Tone>> {
    out.iter()
        .filter_map(|o| match o {
            Out::Card(_, card) if card.ui.is_none() && card.key.is_none() => Some(card.tone),
            _ => None,
        })
        .collect()
}

/// 以前推送那一行的颜色：上色的那一格的（以前只有前面一两格上色，后面的说明不上色）；几格颜色不一样的（几个人并成一条）
/// 没有一个颜色，返回 None，由 [`MERGED`] 那一路按每个人查。
fn old_tone(push: &Value) -> Option<Tone> {
    let tones: Vec<Tone> = push["line"]["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| serde_json::from_value(c["tone"].clone()).ok())
        .collect();
    tones
        .first()
        .copied()
        .filter(|first| tones.iter().all(|t| t == first))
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

fn asked(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Asked(_, text) => Some(text.clone()),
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

/// 以前推送的一行：几格用“ · ”连起来（颜色另看 [`old_tone`]）。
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

/// 英雄联盟开着（v0.2 起默认关，由引导按需开启）。
fn on() -> Settings {
    let mut settings = Settings::default();
    settings.plugins.entry(LOL.into()).or_default().enabled = Some(true);
    settings
}

impl Rig {
    fn auto(&self, name: &str) -> Automation {
        synced(&self.library, &on(), name)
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

/// 验收：六条（8b-2 起加上卡片那五条，一共十一条）都是英雄联盟带的、默认开（和以前的推送一样），都读进来了；以前的推送一条不剩
/// （清单里没有它们了，8b-2 起清单里一条推送都没有）。
#[test]
fn the_six_in_game_automations_are_bundled_and_on_by_default() {
    let rig = rig();
    for name in SIX.into_iter().chain(FIVE) {
        let listed = super::automation_json(&rig.auto(name), false);
        assert_eq!(listed["instance"]["plugin"], LOL);
        assert_eq!(listed["instance"]["enabled"], true, "{name} 默认开");
        assert!(listed["instance"].get("blocked").is_none(), "{listed}");
    }
    // 以前的推送一条不剩：8d-2b 起是 0.2 清单，没有推送这一节（以前查旧清单的 `pushes`）；插件给宿主的设置说明里也没有推送开关
    let lol = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
    assert!(
        !kotone_plugin_lol::MANIFEST.contains("[[pushes]]"),
        "8b-2 起推送都删了"
    );
    assert_eq!(lol.id, LOL);
    // 加上四条一键喊话与手动“识别海斗海克斯”
    assert_eq!(
        kotone_plugin_lol::AUTOMATIONS.len(),
        18,
        "十一条加以前的两条，加四条一键喊话与手动识别海斗海克斯"
    );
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
        // 同一份里每一件的事件（和 frames 一一对上）：出装提醒的 urgency 看是哪种装备
        let mut events_of: BTreeMap<(String, u64), Vec<&Event>> = BTreeMap::new();
        for (case, frame, event, out) in &runs {
            frames
                .entry((case.clone(), frame.to_bits()))
                .or_default()
                .push(out);
            events_of
                .entry((case.clone(), frame.to_bits()))
                .or_default()
                .push(event);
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
                // 第 11b 期：一人一行，对面的是 bad、你和队友的是 good（以前那一行里每个人那一格的颜色）
                for o in outs {
                    for ((_, l), tone) in lines(o).into_iter().zip(line_tones(o)) {
                        let wanted = if l.starts_with("对面") {
                            Tone::Bad
                        } else {
                            Tone::Good
                        };
                        assert_eq!(tone, Some(wanted), "{name} {case} {at}：{l}");
                    }
                }
                // 出装提醒按玩家选择的输出方式，己方普通成装也说。
                let speaking = outs.iter().filter(|o| !said(o).is_empty()).count();
                if name == ITEM {
                    assert_eq!(speaking, outs.len(), "{name} {case} {at}");
                } else {
                    assert_eq!(speaking > 0, !voice.is_empty(), "{name} {case} {at}");
                }
                continue;
            }
            let out = outs[0];
            // 保留冻结样例，只对这一件装备应用原版的新称呼，聊天和语音都逐字比。
            let expected = |line: String| {
                if name == ITEM
                    && events_of[&(case.clone(), at.to_bits())][0].data["itemId"]
                        .as_i64()
                        .is_some_and(|id| matches!(id, 3036 | 223036))
                {
                    line.replace("大米", "多米尼克")
                } else {
                    line
                }
            };
            assert_eq!(
                lines(out),
                [(0, expected(joined(push)))],
                "{name} {case} {at} 秒的一行"
            );
            // 第 11b 期：颜色照以前那一行
            assert!(
                old_tone(push).is_some(),
                "{name} {case} {at}：以前那一行有颜色"
            );
            assert_eq!(
                line_tones(out),
                [old_tone(push)],
                "{name} {case} {at} 秒的一行的颜色"
            );
            let spoken = said(out);
            let ways: Vec<_> = voices(push).into_iter().map(expected).collect();
            if ways.is_empty() && name == ITEM {
                let event = events_of[&(case.clone(), at.to_bits())][0];
                assert_eq!(event.data["kind"], "completed");
                assert_ne!(event.data["team"], "enemy");
                assert_eq!(spoken.len(), 1);
                assert_eq!((spoken[0].2, spoken[0].3, spoken[0].4), (0, 5, false));
            } else if ways.is_empty() {
                assert!(spoken.is_empty(), "{name} {case} {at}：以前不说");
            } else {
                assert_eq!(spoken.len(), 1, "{name} {case} {at}");
                let (when, text, urgency, expires, fallback) = &spoken[0];
                assert_eq!(*when, 0);
                assert!(
                    ways.contains(text),
                    "{name} {case} {at}：{text} 不在 {ways:?}"
                );
                let wanted = if name == ITEM {
                    let event = events_of[&(case.clone(), at.to_bits())][0];
                    item_urgency(event.data["kind"].as_str().unwrap(), priority)
                } else {
                    urgency_of(priority)
                };
                assert_eq!(*urgency, wanted, "{name} {case} {at}");
                assert_eq!(
                    (*expires, *fallback),
                    (5, name != ITEM),
                    "{name} {case} {at}"
                );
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
            // 旧回放和提供给个人脚本的简称不变，原版只改 3036 的显示名。
            let what = if what == "大米" {
                "多米尼克"
            } else {
                what
            };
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
        assert_eq!(
            line_tones(out),
            [old_tone(push)],
            "{case} {wanted}：颜色（第 11b 期）"
        );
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

/// 归属只影响选中哪些事件，输出方式对全部选中的事件一视同仁。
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
    let mut teammate = mine.clone();
    teammate.data["me"] = json!(false);
    let cases = [&teammate, &mine, &completed];
    let defaults = rig.auto(ITEM);
    let params = &defaults.instance.as_ref().unwrap().values;
    assert_eq!(params["delivery"], "default");
    for name in ["include_allies", "include_self", "include_enemies"] {
        assert_eq!(params[name], true);
    }
    for (mode, global, expected) in [
        ("default", (true, false), (true, false)),
        ("default", (false, true), (false, true)),
        ("default", (true, true), (true, true)),
        ("say", (false, true), (true, false)),
        ("danmaku", (true, false), (false, true)),
        ("both", (false, true), (true, true)),
        ("line", (true, true), (false, false)),
    ] {
        let auto = rig.with(ITEM, json!({"delivery": mode}));
        for event in cases.into_iter().chain([&key_item, &grievous]) {
            let (out, _) =
                LolHost::on_with(&auto, event, |live| live.delivery = Some(global)).unwrap();
            assert_eq!(lines(&out).len(), 1, "{mode} {out:?}");
            assert!(matches!(&out[0], Out::Card(_, card) if card.hide_floating));
            assert_eq!(said(&out).len(), usize::from(expected.0), "{mode} {out:?}");
            assert_eq!(
                danmakus(&out).len(),
                usize::from(expected.1),
                "{mode} {out:?}"
            );
            assert!(said(&out).iter().all(|s| !s.4), "{mode} 不应额外兜底");
            if expected == (true, true) {
                assert_eq!(danmakus(&out)[0], said(&out)[0].1);
            }
        }
    }
    // 包括三项全关、全开和所有子集。只发弹幕时，自己和队友的普通成装也要发。
    for mask in 0..8 {
        let auto = rig.with(
            ITEM,
            json!({
                "delivery":"danmaku",
                "include_allies": mask & 1 != 0,
                "include_self": mask & 2 != 0,
                "include_enemies": mask & 4 != 0
            }),
        );
        for (i, event) in cases.iter().enumerate() {
            let out = LolHost::on(&auto, event).unwrap();
            if mask & (1 << i) == 0 {
                assert!(out.is_empty(), "{mask} {i} {out:?}");
            } else {
                assert_eq!(danmakus(&out), [lines(&out)[0].1.clone()]);
            }
        }
    }

    let key_only = rig.with(ITEM, json!({"scope":"key", "delivery":"say"}));
    assert!(LolHost::on(&key_only, &completed).unwrap().is_empty());
    assert!(LolHost::on(&key_only, &mine).unwrap().is_empty());
    assert_eq!(lines(&LolHost::on(&key_only, &key_item).unwrap()).len(), 1);
    assert_eq!(said(&LolHost::on(&key_only, &grievous).unwrap()).len(), 1);
}

#[test]
fn enemy_item_first_and_nicknames_keep_the_original_automation() {
    let rig = rig();
    let mut item = first(&frozen_events(), "mayhem-replay", &kind("item"), |d| {
        d["itemId"] == 3036 && d["team"] == "enemy"
    });
    let original = rig.auto(ITEM);
    assert_eq!(
        original.instance.as_ref().unwrap().values["item_aliases"],
        ""
    );
    assert!(lines(&LolHost::on(&original, &item).unwrap())[0]
        .1
        .contains("多米尼克"));

    // seq 是全局序号，不是这个英雄买的第几件。首件判断只看插件给的标记。
    item.data["firstCompleted"] = json!(true);
    for aliases in [
        "多米尼克=大穿甲",
        "帽子=大帽， 大米 = 大穿甲",
        "多米尼克领主的致意=大穿甲",
        "3036=大穿甲",
        "3036＝大穿甲；3089=大帽",
    ] {
        let auto = rig.with(
            ITEM,
            json!({"scope":"first","delivery":"both","item_aliases":aliases}),
        );
        item.data["itemId"] = json!(223036);
        let out = LolHost::on(&auto, &item).unwrap();
        assert!(lines(&out)[0].1.contains("大穿甲"), "{aliases} {out:?}");
        assert!(said(&out)[0].1.contains("大穿甲"), "{aliases} {out:?}");
        assert_eq!(danmakus(&out)[0], said(&out)[0].1);
    }
    let auto = rig.with(
        ITEM,
        json!({"scope":"first","item_aliases":"米=小米,大米= ,错格式,3036=1234567890123"}),
    );
    assert!(lines(&LolHost::on(&auto, &item).unwrap())[0]
        .1
        .contains("多米尼克"));
    item.data["firstCompleted"] = json!(false);
    item.data["seq"] = json!(1);
    assert!(LolHost::on(&auto, &item).unwrap().is_empty());
    item.data["kind"] = json!("grievous");
    item.data["completed"] = json!(false);
    assert!(LolHost::on(&auto, &item).unwrap().is_empty());
}

#[test]
fn active_slot_hint_shares_my_item_alert_and_respects_delivery_and_filters() {
    let rig = rig();
    let mut item = first(
        &frozen_events(),
        "rift-completed-items",
        &kind("item"),
        |d| d["me"] == true,
    );
    item.data["itemId"] = json!(3157);
    item.data["item"] = json!("中娅沙漏");
    item.data["itemShort"] = json!("中娅");
    item.data["kind"] = json!("key");
    let original = rig.auto(ITEM);
    assert_eq!(
        original.instance.as_ref().unwrap().values["remind_slot"],
        true
    );
    // 没有明确主动标记的旧事件不猜。
    assert_eq!(
        lines(&LolHost::on(&original, &item).unwrap())[0].1,
        "你出了中娅"
    );
    item.data["hasActive"] = json!(true);
    let text = "你出了中娅，记得换到顺手的格子";
    for (delivery, voice, overlay) in [
        ("default", true, true),
        ("say", true, false),
        ("danmaku", false, true),
        ("both", true, true),
        ("line", false, false),
    ] {
        let auto = rig.with(ITEM, json!({"delivery": delivery}));
        let (out, _) =
            LolHost::on_with(&auto, &item, |live| live.delivery = Some((true, true))).unwrap();
        assert_eq!(lines(&out), [(0, text.to_string())]);
        assert_eq!(said(&out).len(), usize::from(voice));
        assert_eq!(danmakus(&out).len(), usize::from(overlay));
        if voice {
            assert_eq!(said(&out)[0], (0, text.to_string(), 2, 5, false));
        }
        if overlay {
            assert_eq!(danmakus(&out)[0], text);
        }
    }
    for (team, me, active) in [
        ("ally", false, true),
        ("enemy", false, true),
        ("ally", true, false),
    ] {
        let mut other = item.clone();
        other.data["me"] = json!(me);
        other.data["team"] = json!(team);
        other.data["hasActive"] = json!(active);
        let out = LolHost::on(&original, &other).unwrap();
        assert!(!lines(&out)[0].1.contains("格子"));
        assert!(!said(&out)[0].1.contains("格子"));
    }
    let disabled = rig.with(ITEM, json!({"remind_slot":false}));
    assert_eq!(
        lines(&LolHost::on(&disabled, &item).unwrap())[0].1,
        "你出了中娅"
    );
    item.data["kind"] = json!("completed");
    item.data["itemId"] = json!(223074);
    item.data["item"] = json!("贪欲九头蛇");
    item.data["itemShort"] = json!("");
    item.data["firstCompleted"] = json!(false);
    assert_eq!(
        said(&LolHost::on(&original, &item).unwrap())[0].1,
        "你出了贪欲九头蛇，记得换到顺手的格子"
    );
    for params in [
        json!({"include_self":false,"remind_slot":true}),
        json!({"include_self":true,"scope":"key"}),
        json!({"scope":"first"}),
    ] {
        assert!(LolHost::on(&rig.with(ITEM, params), &item)
            .unwrap()
            .is_empty());
    }
    item.data["firstCompleted"] = json!(true);
    let alias = "一二三四五六七八九十甲乙";
    let long = rig.with(
        ITEM,
        json!({"delivery":"both","item_aliases":format!("3074={alias}")}),
    );
    let out = LolHost::on(&long, &item).unwrap();
    let speech = said(&out);
    assert_eq!(speech.len(), 1);
    assert_eq!(speech[0].2, 0);
    assert_eq!(speech[0].1, format!("你出了{alias}，调下格子"));
    assert!(speech[0].1.chars().count() <= 20);
    assert_eq!(speech[0].1, danmakus(&out)[0]);
}

#[test]
fn enemy_item_copy_without_event_args_does_not_announce_an_empty_item() {
    let host = Arc::new(LolHost::default());
    let report = kotone_script::run_with_args(
        &program(&rig().auto(ITEM)),
        &Map::new(),
        host.clone() as Arc<dyn ScriptHost>,
        Limits::default(),
        Cancel::default(),
    );
    assert!(
        matches!(report.outcome, Outcome::Error(ref e) if e.contains("事件参数")),
        "{report:?}"
    );
    assert!(host.out.lock().unwrap().is_empty());
}

#[test]
fn old_item_choices_migrate_once_and_missing_delivery_follows_global() {
    for (whose, delivery) in [
        ("all", Some("say")),
        ("enemy", Some("danmaku")),
        ("all", Some("line")),
        ("enemy", None),
    ] {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("automations.json");
        let mut params = json!({"scope":"key", "whose":whose});
        let mut kinds = json!({"scope":"enum", "whose":"enum"});
        if let Some(mode) = delivery {
            params["delivery"] = json!(mode);
            kinds["delivery"] = json!("enum");
        }
        let saved = json!({
            "version":1, "nextId":1, "automations":[],
            "instances":[{"plugin":LOL,"automation":ITEM,"enabled":false,
                "pluginVersion":"0.2.0","params":params,"paramKinds":kinds}]
        });
        std::fs::write(&file, saved.to_string()).unwrap();
        let library = AutomationLibrary::open(file.clone()).unwrap();
        let item = synced(&library, &on(), ITEM);
        let view = item.instance.unwrap();
        assert!(!view.enabled);
        assert_eq!(view.values["scope"], "key");
        assert_eq!(view.plugin_version, "0.2.1");
        assert_eq!(view.update.unwrap().from, ["0.2.0"]);
        assert_eq!(view.values["remind_slot"], true);
        assert_eq!(view.values["item_aliases"], "");
        assert_eq!(view.values["delivery"], delivery.unwrap_or("default"));
        assert_eq!(view.values["include_enemies"], true);
        assert_eq!(view.values["include_allies"], whose == "all");
        assert_eq!(view.values["include_self"], whose == "all");
        assert!(library.changed_params()[&instance(ITEM)]
            .get("whose")
            .is_none());
        let change = json!({"include_self": whose != "all", "remind_slot":false});
        library
            .set_instance(&item.id, None, change.as_object())
            .unwrap();
        let reopened = AutomationLibrary::open(file).unwrap();
        let next = synced(&reopened, &on(), ITEM).instance.unwrap();
        assert!(!next.enabled);
        assert_eq!(next.values["remind_slot"], false);
        assert_eq!(next.values["include_self"], whose != "all");
        assert_eq!(next.values["include_allies"], whose == "all");
    }
}

/// 出装提醒说的那一句多要紧（玩家 2026-12-05 定，第 11a 期）：关键装备（复活甲、中娅、水银……，`kind = key`）和第一次出重伤
/// （`grievous`）用 `urgency = 2`（要紧：说话队列里能打断正在念的不那么要紧的提醒，不等着合并）；普通成装（`completed`）照旧 0。
/// 队友、你自己的关键装备也说，同样是 2。
#[test]
fn enemy_item_key_and_grievous_are_urgent_completed_is_not() {
    let rig = rig();
    let events = frozen_events();
    let auto = rig.auto(ITEM);
    let urgency_of_said = |e: &Event| {
        let spoken = said(&LolHost::on(&auto, e).unwrap());
        assert_eq!(spoken.len(), 1, "{:?}", e.data);
        assert_eq!(spoken[0].3, 5, "5 秒过时照旧");
        spoken[0].2
    };
    let completed = first(&events, "rift-completed-items", &kind("item"), |d| {
        d["kind"] == "completed" && d["team"] == "enemy"
    });
    assert_eq!(urgency_of_said(&completed), 0, "普通成装");
    let key_item = first(&events, "rift-serpents-fang", &kind("item"), |d| {
        d["kind"] == "key"
    });
    assert_eq!(urgency_of_said(&key_item), 2, "关键装备");
    let grievous = first(&events, "mayhem-replay", &kind("item"), |d| {
        d["kind"] == "grievous"
    });
    assert_eq!(urgency_of_said(&grievous), 2, "第一次出重伤");
    let mine = first(
        &events,
        "rift-simultaneous-milestones",
        &kind("item"),
        |d| d["kind"] == "key" && d["me"] == true,
    );
    assert_eq!(urgency_of_said(&mine), 2, "你自己的关键装备");
    // 冻结的事件里每一件说出来的都照这条规矩
    let mut seen = BTreeMap::new();
    for (case, _, event, out) in spoke(replay(&auto, &events)) {
        let kind = event.data["kind"].as_str().unwrap().to_string();
        for (_, _, urgency, _, _) in said(&out) {
            let wanted = if kind == "completed" { 0 } else { 2 };
            assert_eq!(urgency, wanted, "{case} {kind}");
            *seen.entry(kind.clone()).or_insert(0) += 1;
        }
    }
    assert_eq!(seen.len(), 3, "三种都说过：{seen:?}");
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
    // 不是关键等级的那几级：在 on.match 阶段直接拦掉，不再启动程序
    let plain = first(&events, "mayhem-replay", &kind("level"), |d| {
        d["spike"] == ""
    });
    assert!(LolHost::on(&defaults, &plain).is_none());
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

/// 8b-1 审查：等提前量的时候这局结束了（状态表说结算了，或者换了一局；8d-3 以前是 `lol.match` 说不在对局里）——什么都不说、
/// 不显示；暂停过的照现在的游戏时间再等（暂停 20 秒，晚 20 秒说，说的还是几点刷）。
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
    let mut events = frozen_events();
    events.extend(card_events());
    let mut off = Settings::default();
    off.plugins.entry(LOL.into()).or_default().enabled = Some(false);
    for name in SIX.into_iter().chain(FIVE) {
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
/// 不在前台、玩家切出去时照样说；程序里单写一个 `key` 会被当成按键函数，变量名避开了）；“资源刷新提醒”读的状态表（`state("lol")`，算调了 `state.get`；8d-3 以前调 `lol.match`）不用确认
/// （只读、英雄联盟自己的工具）。
#[test]
fn the_real_rules_let_them_speak_and_none_binds_the_game_window() {
    let rig = rig();
    // 照启动时那样给权限表记英雄联盟那一行（Kotone 自己带的、它的工具）：程序里调工具（“资源刷新提醒”看一眼状态表，`state.get`）照存着的表判
    // （8d-2b 起读插件桥宿主里的插件时记，`rig()` 里读过了）
    for name in SIX.into_iter().chain(FIVE) {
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
            super::ToolRules::of(on()).for_plugin(LOL, table()),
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
    let catalog = super::bundled::tests::events(super::bundled::tests::builtin_host(), &on());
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
        // 能合并的只有不那么要紧的（低于打断门槛）：出装提醒里关键装备、重伤的那句是 2（第 11a 期），达到门槛的不等着合并，
        // 这里挑同一份里几句都低于门槛的
        let gate = SpeechQueueConfig::default().interrupt_min_urgency;
        let ((case, frame), says) = frames
            .into_iter()
            .find(|(_, says)| {
                (2..=max).contains(&says.len()) && says.iter().all(|s| s.urgency < gate)
            })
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

/// 第一批审查（第 11a 期把关键装备、重伤那句改成 `urgency = 2`）：同一份局内数据里几件关键装备，各说各的，不在合并窗口里并成
/// 一句——达到打断门槛的不等着合并（[`same_frame_lines_are_merged_into_one_by_the_speech_queue`] 只挑低于门槛的）。交给真的说话
/// 队列（和程序的 `say()` 同一个投递），几句各领头念一次、念出来的就是那几句原话。
#[tokio::test]
async fn same_frame_key_items_are_said_one_by_one_not_merged() {
    use crate::foundation::output::deliver::{automation_source, By};
    use crate::foundation::output::speech::fakes::PlayingSpeaker;
    use crate::foundation::output::speech::SpeechRuntime;
    use kotone_core::output::SpeechQueueConfig;
    use kotone_core::speech::{SpeechOutput, SpeechRequest};

    let rig = rig();
    let auto = rig.auto(ITEM);
    let gate = SpeechQueueConfig::default().interrupt_min_urgency;
    let mut frames: BTreeMap<(String, u64), Vec<Say>> = BTreeMap::new();
    for (case, frame, _, out) in &spoke(replay(&auto, &frozen_events())) {
        for (_, text, urgency, expires, fallback) in said(out) {
            if urgency < gate {
                continue;
            }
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
    let ((case, frame), says) = frames
        .into_iter()
        .find(|(_, says)| says.len() >= 2)
        .expect("冻结的局里有同一份数据出了几件关键装备（或重伤）的");
    let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: LOL.into() });
    let runtime = SpeechRuntime::new(SpeechQueueConfig::default());
    let speaker = Arc::new(PlayingSpeaker::default());
    speaker.release();
    let mut waiting = Vec::new();
    for say in &says {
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
    let at = f64::from_bits(frame);
    let mut led = 0;
    for w in waiting {
        let said = w.await.unwrap();
        assert_eq!(said.result, Ok(()), "{case} {at}");
        led += usize::from(said.led);
    }
    assert_eq!(led, says.len(), "{case} {at}：每句各领头念一次");
    let mut spoken = speaker.texts();
    let mut texts: Vec<String> = says.iter().map(|s| s.text.clone()).collect();
    assert_eq!(
        spoken.len(),
        says.len(),
        "{case} {at}：不并成一句：{spoken:?}"
    );
    spoken.sort();
    texts.sort();
    assert_eq!(spoken, texts, "{case} {at}");
}

// ---------------------------------------------------------------- 卡片那五条（第 4 步 8b-2）

/// 和以前不一样、不按样例说的几处（哪一条，怎么不一样）：报告里逐条列，玩家定要不要找回来。
const CARD_DIFFERENT: &[(&str, &str)] = &[
    (
        OPENING,
        "卡片的标题以前是“开局战绩”，现在是自动化的名字“加载时双方战绩”；给她的那句以前最多 160 个字（模式、我方、开黑都写），现在是卡片的一行字、最多 40 个字（模式不写，放不下时先省我方、开黑、隐藏了身份，再省对面的人）；以前推送的卡片自带整份数据，现在卡片只带 key，页面打开时取插件存下的那一刻（最近 30 天、最多 200 张），更早的只显示卡片上那一行字（四张大卡片都这样）",
    ),
    (
        SUMMARY,
        "给她的那句以前最多 160 个字（带模式、时长），现在是卡片的一行字、最多 40 个字（放不下时先省模式和时长）；找不到自己的那局（详情里没有我）以前也推一张“这局结束了”，现在插件不报“这局结算了”，没有卡片；和自带的“英雄联盟这局打得特别好或特别差时她说几句”同一件事触发，谁先跑不一定（以前推送总在前）：8b-2 审查后它照同一张表、同一条规矩自己挑卡片上那句写给她，不靠卡片先放出来；以前推送的卡片自带整份数据，现在卡片只带 key，页面打开时取插件存下的那一刻（最近 30 天、最多 200 张），更早的只显示卡片上那一行字（四张大卡片都这样）",
    ),
    (
        TODAY,
        "以前的卡片没有一行字、带“要提醒”（挪到聊天最下面、悬浮窗弹一次）；现在有一行字（今天几胜几负、几连胜连败），同一个 key 原地更新，不挪、不弹；卡片的标题以前是“今天的状态”，现在是“今日胜负”；以前推送的卡片自带整份数据，现在卡片只带 key，页面打开时取插件存下的那一刻（最近 30 天、最多 200 张），更早的只显示卡片上那一行字（四张大卡片都这样）",
    ),
    (
        CHAMP_SELECT,
        "开始、变了时以前的卡片没有一行字，现在有（你用什么英雄和它的数）；结束时给她的那句以前带全部队友，现在最多 40 个字（放不下时不写队友）；被秒退时以前只把卡片标成结束了，现在一行字写“没进游戏”；网上的数据以前只在这条推送开着时取，现在“用网上的统计”开着就取（自动化关着也取，待玩家定）；“用网上的统计”关着、一项数据都没有时以前不推，现在也不放卡片、不告诉她（8b-2 审查后，事件的 hasCard）；以前推送的卡片自带整份数据，现在卡片只带 key，页面打开时取插件存下的那一刻（最近 30 天、最多 200 张），更早的只显示卡片上那一行字（四张大卡片都这样）",
    ),
    (
        AUGMENT,
        "卡片的标题以前是“海克斯三选一 / 四选一”，现在是“海斗三选一”；以前的卡片没有一行字，现在有（第几个最好、叫什么）；评级是空的那张，卡片数据里以前写 null，现在没有这一项；问要不要下载的卡片以前点了按钮后由插件推送更新（正在下、下好了、没下成、不用了），现在由卡片的页面自己问下载的进度；“用不了”那一行以前第一格是红的、key 一局一个，现在没有 key（一局本来就只报一次；颜色第 11b 期照以前恢复成 bad，整句一个颜色）；截屏识别以前只在这条推送开着时做，现在只看插件设置“三选一时看画面”，自动化“海斗三选一”关着时插件照样截屏识别（待玩家定）",
    ),
];

/// 冻结的卡片那五条的事件（8b-2，`068-events-8b2.json`）：客户端的事，没有游戏时间（`frame` 记 0）。
fn card_events() -> Vec<Frozen> {
    fixture("068-events-8b2.json")["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| Frozen {
            case: e["case"].as_str().unwrap().to_string(),
            frame: 0.0,
            event: crate::plugins::plugins::game_event_of(
                LOL,
                LOL,
                e["kind"].as_str().unwrap(),
                e["data"].as_object().unwrap().clone(),
                None,
                1,
            ),
        })
        .collect()
}

/// 冻结的卡片那五条推送：（样例，推送，多要紧）。
fn card_pushes(trigger: &str) -> Vec<(String, Value, String)> {
    fixture("068-pushes-before.json")["pushes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["push"]["trigger"] == trigger)
        .map(|e| {
            (
                e["case"].as_str().unwrap().to_string(),
                e["push"].clone(),
                e["priority"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// 卡片的一行字（手写的期望值：以前没有一行字，或者以前给她的那句比 40 个字长）：（样例，一行字）。
fn card_summaries() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([
        (
            "opening-ten-players",
            "对面：寒冰 5 连败，金克丝 3 连胜。隐藏了身份：对面 1 人。还在查 1 人",
        ),
        (
            "opening-crowded",
            "对面：名字很长的英雄5 5 连败，名字很长的英雄6 5 连败。还在查 1 人",
        ),
        (
            "summary-carry",
            "赢了，寒冰 12/3/20，伤害全队第一。卡片上写了：“伤害第一，稳稳的”",
        ),
        (
            "summary-carry-next-game",
            "这局赢了。你用寒冰 12/3/20，伤害全队第一。卡片上写了：“大腿，抱紧了”",
        ),
        (
            "summary-loss",
            "这局输了。你用寒冰 12/3/20，伤害全队第二。卡片上写了：“这把就当热身”",
        ),
        ("today-two-losses", "今天 0 胜 2 负，现在 2 连败"),
        ("today-one-more-win", "今天 1 胜 2 负"),
        ("today-capped", "今天至少 20 局，10 胜 10 负"),
        (
            "champ-select-mayhem-started",
            "选英雄（海斗）：你用英雄8（海斗胜率 51.5%，评级 B）",
        ),
        (
            "champ-select-mayhem-rerolled",
            "选英雄（海斗）：你用英雄1（海斗胜率 55.0%，评级 S）",
        ),
        (
            "champ-select-mayhem-ended-into-game",
            "选英雄结束了（海斗）：你用英雄1（海斗胜率 55.0%，评级 S）",
        ),
        (
            "champ-select-ended-back-to-lobby",
            "选英雄结束了（海斗），没进游戏",
        ),
        (
            "champ-select-rift-started",
            "选英雄（峡谷）：你用英雄39（上路，强度 T0），队友 英雄157、英雄64",
        ),
        (
            "champ-select-rift-ended-into-game",
            "选英雄结束了（峡谷）：你用英雄39（上路，强度 T0）",
        ),
        ("augment-offered", "第三个最好：终极九头蛇"),
        ("augment-refreshed-same-best", "第三个最好：终极九头蛇"),
        ("augment-refreshed-two-cells", "第三个最好：珠光护手"),
        ("augment-refreshed-new-best", "第一个最好：珠光护手"),
        ("augment-four", "第一个最好：珠光护手"),
        ("augment-done", "第一个最好：珠光护手"),
        ("augment-all-weak", "都一般，可以刷新，不然选第二个"),
        (
            "augment-ocr-ask",
            "海克斯评分要用本地文字识别模型（约 16 MB），要下载吗",
        ),
    ])
}

/// 以前推送的卡片数据去掉写着 null 的项（程序里的 nil 不进表：自动化放的卡片数据里没有这一项，[`CARD_DIFFERENT`]）。
fn without_nulls(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), without_nulls(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_nulls).collect()),
        other => other.clone(),
    }
}

/// 四张大卡片的页面地址（新地址，旧页面接住，卡片只带 `{kind, key}`）和 `lol.card` 的 kind。
fn big_card(trigger: &str) -> Option<(&'static str, &'static str)> {
    match trigger {
        OPENING => Some(("ui://lol/cards/opening", "opening")),
        SUMMARY => Some(("ui://lol/cards/summary", "summary")),
        TODAY => Some(("ui://lol/cards/today", "today")),
        CHAMP_SELECT => Some(("ui://lol/cards/champ-select", "champ_select")),
        _ => None,
    }
}

/// 验收：冻结的事件喂给卡片那五条自动化，以前推送过的样例逐条对上——卡片的 key 照旧（同一局 / 同一天 / 同一次选英雄 / 同一次三选一
/// 一张，原地更新）、给不给她照旧（开局战绩、这局总结、选英雄结束进了游戏的给）、一行字是手写的那句（最多 40 个字，以前给她的那句
/// 放得下的部分；以前推送的一行照旧一字不差）、四张大卡片只带 `{kind, key}`（新地址）、三选一的卡片数据和以前一样、她说的话是以前的
/// 说法之一（以前宿主说过的才说：一次三选一的卡片刚出现、首选 / 都不好变了），多要紧照以前、5 秒过时。以前推了却没有事件的几个
/// （这局总结找不到自己；问要不要下载那张卡片点了按钮以后）没有输出；没有多出来的。同样的再来一遍：同样的输出。
#[test]
fn the_card_automations_show_what_the_old_pushes_showed() {
    let rig = rig();
    let events = card_events();
    let expected = card_summaries();
    let mut checked = 0;
    for name in FIVE {
        let auto = rig.auto(name);
        let runs = replay(&auto, &events);
        let old = card_pushes(name);
        let with_event: Vec<&(String, Value, String)> = old
            .iter()
            .filter(|(case, _, _)| events.iter().any(|e| e.case == *case))
            .collect();
        assert_eq!(
            runs.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
            with_event
                .iter()
                .map(|(c, _, _)| c.as_str())
                .collect::<Vec<_>>(),
            "{name}：样例一件对一件"
        );
        // 以前宿主说过的：同一个 key 第一次推、或者说法变了
        let mut last_voice: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut old_spoke = BTreeMap::new();
        for (case, push, _) in &old {
            let voice = voices(push);
            let key = push["key"].as_str().unwrap().to_string();
            old_spoke.insert(
                case.clone(),
                !voice.is_empty() && last_voice.get(&key) != Some(&voice),
            );
            if !voice.is_empty() {
                last_voice.insert(key, voice);
            }
        }
        for ((case, _, event, out), (old_case, push, priority)) in runs.iter().zip(&with_event) {
            assert_eq!(case, old_case);
            checked += 1;
            // 再来一遍一样
            assert_eq!(LolHost::on(&auto, event).unwrap(), *out, "{case}");
            if push.get("line").is_some() {
                assert_eq!(lines(out), vec![(0, joined(push))], "{case}");
                // 第 11b 期：“用不了”那一行照以前是 bad 的颜色
                assert_eq!(line_tones(out), vec![old_tone(push)], "{case}");
                assert!(cards(out).is_empty() && said(out).is_empty(), "{case}");
                continue;
            }
            assert!(lines(out).is_empty(), "{case}");
            let shown = cards(out);
            assert_eq!(shown.len(), 1, "{case}");
            let card = &shown[0];
            assert_eq!(card.key.as_deref(), push["key"].as_str(), "{case}");
            assert_eq!(
                card.tell_her,
                push["tellHer"].as_bool().unwrap_or(false),
                "{case}"
            );
            assert_eq!(
                card.summary,
                expected[case.as_str()],
                "{case}（以前给她的：{}）",
                push["summary"]
            );
            assert!(card.summary.chars().count() <= 40, "{case}");
            let ui = card.ui.as_ref().unwrap();
            let old_card = &push["card"];
            match big_card(name) {
                Some((uri, kind)) => {
                    assert_eq!(ui.uri, uri, "{case}");
                    let key = card.key.as_deref().unwrap();
                    let key = key.split_once(':').map_or(key, |(_, k)| k);
                    let data_key = match &ui.data["key"] {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    // 8b-2 审查后：还带卡片的一行字（页面取不到时显示），今日胜负带今天几局、选英雄带第几件（rev）
                    let mut want =
                        json!({"kind": kind, "key": ui.data["key"], "summary": card.summary});
                    match name {
                        TODAY => want["rev"] = event.data["games"].clone(),
                        CHAMP_SELECT => want["rev"] = event.data["seq"].clone(),
                        _ => {}
                    }
                    assert_eq!(ui.data, want, "{case}");
                    if name == CHAMP_SELECT {
                        assert_eq!(Some(data_key.as_str()), card.key.as_deref(), "{case}");
                    } else {
                        assert_eq!(data_key, key, "{case}");
                    }
                }
                None => {
                    let page = old_card["uri"]
                        .as_str()
                        .unwrap()
                        .rsplit('/')
                        .next()
                        .unwrap();
                    assert_eq!(ui.uri, format!("ui://lol/cards/{page}"), "{case}");
                    assert_eq!(ui.data, without_nulls(&old_card["data"]), "{case}");
                }
            }
            let spoken = said(out);
            if old_spoke[case] {
                assert_eq!(spoken.len(), 1, "{case}");
                let (_, text, urgency, expires, _) = &spoken[0];
                assert!(voices(push).contains(text), "{case}：{text}");
                assert_eq!(*urgency, urgency_of(priority), "{case}");
                assert_eq!(*expires, 5, "{case}");
            } else {
                assert!(spoken.is_empty(), "{case}：以前没说");
            }
            assert!(danmakus(out).is_empty(), "{case}");
        }
    }
    assert_eq!(checked, events.len(), "每件都对上了一条以前的推送");
    assert_eq!(
        expected.len(),
        checked - 4,
        "手写的一行字都用上了（用不了的那四行照以前）"
    );
    for (name, why) in CARD_DIFFERENT {
        assert!(FIVE.contains(name) && !why.is_empty());
    }
}

/// 卡片那五条的参数：不告诉她（开局战绩、这局总结、选英雄结束时）——卡片照放，只是不给她；今天打了几局以上才放——没到不放；
/// 三选一不说——卡片照放，不说话。
#[test]
fn card_automation_params_change_what_they_do() {
    let rig = rig();
    let events = card_events();
    let event_of = |case: &str| {
        events
            .iter()
            .find(|f| f.case == case)
            .unwrap_or_else(|| panic!("{case}"))
            .event
            .clone()
    };
    for (name, case) in [
        (OPENING, "opening-ten-players"),
        (SUMMARY, "summary-carry"),
        (CHAMP_SELECT, "champ-select-mayhem-ended-into-game"),
    ] {
        let event = event_of(case);
        let on = cards(&LolHost::on(&rig.auto(name), &event).unwrap());
        assert!(on[0].tell_her, "{name} 默认告诉她");
        let quiet =
            cards(&LolHost::on(&rig.with(name, json!({"tell_her": false})), &event).unwrap());
        assert_eq!(quiet.len(), 1, "{name}");
        assert!(!quiet[0].tell_her, "{name}");
        assert_eq!(quiet[0].summary, on[0].summary, "{name}");
    }
    let picky = rig.with(TODAY, json!({"min_games": 3}));
    assert!(
        LolHost::on(&picky, &event_of("today-two-losses"))
            .unwrap()
            .is_empty(),
        "2 局不到 3 局"
    );
    assert_eq!(
        cards(&LolHost::on(&picky, &event_of("today-one-more-win")).unwrap()).len(),
        1
    );
    let event = event_of("augment-offered");
    let spoken = LolHost::on(&rig.auto(AUGMENT), &event).unwrap();
    assert_eq!(said(&spoken).len(), 1);
    let silent = LolHost::on(&rig.with(AUGMENT, json!({"speak": false})), &event).unwrap();
    assert!(said(&silent).is_empty());
    assert_eq!(cards(&silent), cards(&spoken), "卡片照放");
}

#[test]
fn manual_bindings_require_an_entry_point_without_event_data() {
    use super::hotkeys::{automation_state_in, check_manual_binding};
    use kotone_core::hotkey_custom::CustomState;
    let rig = rig();
    let event = rig.auto(AUGMENT);
    let scan = rig.auto("augment-scan");
    let caller = Caller::automation(&scan.id, super::program::author_of(&scan));
    let rules = super::ToolRules::of(on()).for_caller_in(&caller, &table());
    assert_eq!(super::automation_json(&event, false)["requiresEvent"], true);
    assert_eq!(super::automation_json(&scan, false)["requiresEvent"], false);
    assert!(
        matches!(automation_state_in(&rules, &event), CustomState::Blocked(why) if why.contains("游戏事件"))
    );
    assert_eq!(automation_state_in(&rules, &scan), CustomState::Ready);
    let mut settings = on();
    settings
        .plugins
        .get_mut(LOL)
        .unwrap()
        .sources
        .insert("stats".into(), false);
    let off = super::ToolRules::of(settings).for_caller_in(&caller, &table());
    assert!(
        matches!(automation_state_in(&off, &scan), CustomState::Blocked(why) if why.contains("统计"))
    );

    let mut both = event.clone();
    both.instance.as_mut().unwrap().hotkey = scan.instance.unwrap().hotkey;
    check_manual_binding(&both).unwrap();
    let mut timed = event.clone();
    timed.schedule = Some(serde_json::from_value(json!({"cron":"@daily"})).unwrap());
    check_manual_binding(&timed).unwrap();
    let mut state = event.clone();
    state.on =
        Some(serde_json::from_value(json!({"state":"lol","when":"true","enabled":true})).unwrap());
    check_manual_binding(&state).unwrap();
    let mut custom = event;
    custom.instance = None;
    check_manual_binding(&custom).unwrap();
}

#[test]
fn manual_augment_scan_reports_failures_and_shows_a_card_on_success() {
    use super::program::{program_reply, program_tool, Waited};
    use crate::foundation::catalog::Reply;
    use kotone_core::hotkey_hold::{Press, ThisKey};
    let rig = rig();
    let scan = rig.auto("augment-scan");
    let caller = Caller::automation(&scan.id, super::program::author_of(&scan));
    let source = program(&scan);
    let prepare = |by: &Caller, permission: &Table| {
        super::prepare(
            super::ProgramRequest {
                name: &scan.name,
                source: &source,
                automation_id: Some(scan.id.clone()),
                args: Map::new(),
            },
            Some(&scan.confirmed),
            super::Cause::hotkey(ThisKey::pressed_now(Press::Tap)),
            by,
            true,
            super::ToolRules::of(on()),
            permission,
            || Err("扫描工具自行检查游戏画面".into()),
        )
    };
    prepare(&caller, &table()).unwrap();
    for other in [
        Caller::automation(&scan.id, Author::Player),
        Caller::automation("lol.other", super::program::author_of(&scan)),
        Caller::automation(
            &scan.id,
            Author::Plugin {
                id: "another".into(),
            },
        ),
    ] {
        assert!(
            prepare(&other, &table()).is_err(),
            "不应把卡片交给 {other:?}"
        );
    }
    let mut third = table();
    third.plugin_automations.get_mut(LOL).unwrap().builtin = false;
    assert!(prepare(&caller, &third).is_err());
    let rules = super::ToolRules::of(on()).for_caller_in(&caller, &table());
    let entry = program_tool(
        &kotone_script::library::tools_called(&source).unwrap(),
        &rules,
        "lol.augment_scan",
        Some(&scan.confirmed),
    )
    .unwrap();
    assert!(entry.untrusted, "普通程序仍然拿不到外部文本");
    let project = |data: Value| {
        // 插件桥的真实返回形状：有卡片时 structuredContent 就是卡片，失败时只有 JSON 文字。
        let reply = match data.get("card") {
            Some(card) => Reply {
                content: json!(format!("推荐摘要\n{data}")),
                structured: Some(card.clone()),
            },
            None => Reply {
                content: json!(data.to_string()),
                structured: None,
            },
        };
        program_reply(
            &entry.name,
            entry.untrusted,
            rules.program_view(&entry),
            Waited::Done(Ok(reply)),
            |_| {},
        )
        .unwrap()
    };
    let run = |reply, speak| {
        let host = Arc::new(LolHost::default());
        *host.scan.lock().unwrap() = Some(reply);
        let args = kotone_script::library::validate_args(
            &scan.params,
            json!({"speak":speak}).as_object().unwrap(),
        )
        .unwrap();
        let report = kotone_script::run_with_args(
            &program(&scan),
            &args,
            host.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        );
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
        assert!(host.scan.lock().unwrap().is_none());
        let out = host.out.lock().unwrap().clone();
        out
    };
    for (reply, expected) in [
        (ToolReply::Failed("无权访问".into()), "无权访问"),
        (project(json!({"status":"ocr_missing"})), "下载"),
        (project(json!({"status":"client_disabled"})), "读客户端数据"),
        (
            ToolReply::Value(json!({"status":"not_found","reason":"未看到选择界面"})),
            "未看到",
        ),
        (
            ToolReply::Value(json!({"status":"disabled","reason":"请打开网上统计"})),
            "网上统计",
        ),
    ] {
        let out = run(reply, false);
        assert!(lines(&out)[0].1.contains(expected));
        assert!(said(&out).is_empty() && cards(&out).is_empty());
    }
    let out = run(ToolReply::Failed("长错误\n".repeat(50)), true);
    assert!(lines(&out)[0].1.chars().count() <= 40);
    assert_eq!(said(&out).len(), 1);
    let result = project(json!({
        "status":"ok", "text":"不可透传", "speak":"不可透传", "ocr":"不可透传",
        "championId":1, "card":{"champion":{"id":1, "short":"安妮"},
            "source":"aramhex","ended":false,"best":1,"count":3,"slots":[
            {"id":10,"name":"破晓","verdict":"ok"},
            {"id":11,"name":"火焰","verdict":"best","ocr":"不可透传"},
            {"unread":true}
        ]}
    }));
    assert!(!format!("{result:?}").contains("不可透传"));
    let out = run(result.clone(), true);
    assert_eq!(said(&out)[0].1, "选第二个");
    let shown = cards(&out);
    assert_eq!(shown.len(), 1);
    let ui = shown[0].ui.as_ref().unwrap();
    assert_eq!(ui.uri, "ui://lol/cards/augment-pick");
    assert_eq!(ui.data["best"], 1);
    let silent = run(result, false);
    assert!(said(&silent).is_empty());
    assert_eq!(cards(&silent), shown);
}

/// 三选一她说的话照插件给的 `seq`（这局第几件）轮着挑：都是以前的说法之一，挨着的两件不一样。
#[test]
fn augment_pick_rotates_its_ways_by_the_seq() {
    let rig = rig();
    let events = card_events();
    let auto = rig.auto(AUGMENT);
    let old = card_pushes(AUGMENT);
    for case in ["augment-offered", "augment-all-weak"] {
        let event = events
            .iter()
            .find(|f| f.case == case)
            .unwrap()
            .event
            .clone();
        let ways = voices(&old.iter().find(|p| p.0 == case).unwrap().1);
        let texts: Vec<String> = (1..=4)
            .map(|seq| {
                let mut e = event.clone();
                e.data["seq"] = json!(seq);
                said(&LolHost::on(&auto, &e).unwrap())[0].1.clone()
            })
            .collect();
        assert!(texts.iter().all(|t| ways.contains(t)), "{case}：{texts:?}");
        assert_ne!(texts[0], texts[1], "{case}");
    }
}

/// 8b-2 审查后：选英雄没有卡片数据（“用网上的统计”关着、一项数据都没有，事件的 `hasCard` 是 false）时，开始、变了、结束都不放
/// 卡片、不告诉她（以前的推送要“用网上的统计”开着）。
#[test]
fn champ_select_without_card_data_puts_out_nothing() {
    let rig = rig();
    let auto = rig.auto(CHAMP_SELECT);
    let events = card_events();
    let mut checked = 0;
    for f in events
        .iter()
        .filter(|f| f.event.kind == kind("champ_select"))
    {
        let mut e = f.event.clone();
        assert_eq!(e.data["hasCard"], true, "{}：冻结的都有卡片数据", f.case);
        assert!(
            !cards(&LolHost::on(&auto, &e).unwrap()).is_empty(),
            "{}",
            f.case
        );
        e.data["hasCard"] = json!(false);
        assert_eq!(LolHost::on(&auto, &e).unwrap(), Vec::new(), "{}", f.case);
        checked += 1;
    }
    assert_eq!(checked, 6);
}

/// 8b-2 审查后：“英雄联盟这局打得特别好或特别差时她说几句”和“这局总结”同一件事触发、谁先跑不一定。前一条照同一张表、同一条规矩自己挑卡片上那句写进
/// 交给她的话里，不靠卡片先放出来：两种先后跑出来一样，她拿到的那句就是这局总结卡片上引的那句。只在特别好（赢了、伤害第一）或
/// 特别差（今天三连败）的局叫她。
#[test]
fn game_end_cheer_names_the_summary_cards_line_whatever_runs_first() {
    let rig = rig();
    let summary = rig.auto(SUMMARY);
    let cheer = rig.auto(CHEER);
    let events = card_events();
    let mut asked_lines = Vec::new();
    for f in events.iter().filter(|f| f.event.kind == kind("game_end")) {
        for loss_streak in [None, Some(3)] {
            let mut e = f.event.clone();
            if let Some(n) = loss_streak {
                e.data["todayLossStreak"] = json!(n);
            }
            let card_first = (
                LolHost::on(&summary, &e).unwrap(),
                LolHost::on(&cheer, &e).unwrap(),
            );
            let cheer_first = {
                let c = LolHost::on(&cheer, &e).unwrap();
                (LolHost::on(&summary, &e).unwrap(), c)
            };
            assert_eq!(card_first, cheer_first, "{}", f.case);
            let (card_out, cheer_out) = card_first;
            let text = cards(&card_out)[0].summary.clone();
            let quoted = text
                .rsplit_once('“')
                .and_then(|(_, rest)| rest.split_once('”'))
                .map(|(line, _)| line.to_string())
                .unwrap_or_else(|| panic!("{}：卡片上没引那句：{text}", f.case));
            let great = e.data["win"] == true && e.data["damageRank"] == 1;
            let prompts = asked(&cheer_out);
            if great || loss_streak.is_some() {
                assert_eq!(prompts.len(), 1, "{}", f.case);
                assert!(
                    prompts[0].contains(&format!("“{quoted}”")),
                    "{}：{}",
                    f.case,
                    prompts[0]
                );
                asked_lines.push(quoted);
            } else {
                assert!(prompts.is_empty(), "{}：普通的局不叫她", f.case);
            }
        }
    }
    assert!(asked_lines.len() >= 4, "{asked_lines:?}");
}

/// 开局战绩：英雄名短的几局（冻结的两份名字长，走不到这些），一行字照规矩拼——我方的、开黑（“开黑：我方 锤石 + 璐璐”）、
/// “这个英雄最近没玩过 / 这个英雄 N 局”、谁都没事可说时的兜底那句、一个人的名字就超过 40 个字时用“…”截断。8b-2 删了的插件
/// 测试以前查的，照样查在自动化的输出上：没有玩家名（事件里本来就没有，这里塞一个看自动化也不往外写）、没有“突破口”（判断人是她的事）。
#[test]
fn opening_lines_with_short_names_reach_every_rule() {
    let rig = rig();
    let auto = rig.auto(OPENING);
    let player = |team: &str, me: bool, champion: &str, extra: Value| {
        let mut p = json!({
            "team": team, "me": me, "championId": 1, "champion": champion, "position": "",
            "party": null, "hidden": false, "pending": false, "rank": null,
            "games": 5, "wins": 3, "streak": 1, "champGames": 0, "champWins": 0,
            "firstTime": false, "mainChampion": false, "gameName": "路人甲", "riotId": "路人甲#1",
        });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    let scouted = |players: Vec<Value>, hidden: i64, pending: i64| {
        let mut data = Map::new();
        data.insert("gameId".into(), json!(9_300_001));
        data.insert("queueId".into(), json!(2400));
        data.insert("pending".into(), json!(pending));
        data.insert("hidden".into(), json!(hidden));
        data.insert("mode".into(), json!("海克斯大乱斗"));
        data.insert("randomPick".into(), json!(false));
        data.insert("players".into(), Value::Array(players));
        crate::plugins::plugins::game_event_of(LOL, LOL, &kind("scouted"), data, None, 1)
    };
    let long = "名字特别特别特别特别特别特别特别特别特别特别特别特别特别特别特别长的英雄";
    let long_line = format!("对面：{long} 5 连胜");
    let clipped: String = long_line.chars().take(39).chain(['…']).collect();
    let cases: Vec<(&str, Event, String)> = vec![
        (
            "我方、开黑、这个英雄最近没玩过",
            scouted(
                vec![
                    player("ally", true, "亚索", json!({"firstTime": true})),
                    player("ally", false, "锤石", json!({"party": 3})),
                    player("ally", false, "璐璐", json!({"party": 3})),
                    player("enemy", false, "盖伦", json!({})),
                ],
                0,
                0,
            ),
            "我方：亚索 这个英雄最近没玩过。开黑：我方 锤石 + 璐璐".into(),
        ),
        (
            "对面常玩、对面开黑",
            scouted(
                vec![
                    player("ally", true, "亚索", json!({})),
                    player(
                        "enemy",
                        false,
                        "盲僧",
                        json!({"party": 2, "mainChampion": true, "champGames": 12}),
                    ),
                    player("enemy", false, "劫", json!({"party": 2})),
                ],
                0,
                0,
            ),
            "对面：盲僧 这个英雄 12 局。开黑：对面 盲僧 + 劫".into(),
        ),
        (
            "谁都没事可说",
            scouted(
                vec![
                    player("ally", true, "亚索", json!({})),
                    player("enemy", false, "盖伦", json!({})),
                ],
                0,
                0,
            ),
            "双方战绩查完了（海克斯大乱斗）".into(),
        ),
        (
            "一个人就放不下",
            scouted(
                vec![
                    player("ally", true, "亚索", json!({})),
                    player("enemy", false, long, json!({"streak": 5})),
                ],
                0,
                0,
            ),
            clipped,
        ),
    ];
    for (case, event, want) in cases {
        let out = LolHost::on(&auto, &event).unwrap();
        let shown = cards(&out);
        assert_eq!(shown.len(), 1, "{case}");
        let text = &shown[0].summary;
        assert_eq!(text, &want, "{case}");
        assert!(text.chars().count() <= 40, "{case}");
        assert!(
            !text.contains("路人甲") && !text.contains('#'),
            "{case}：没有玩家名"
        );
        assert!(!text.contains("突破口"), "{case}");
        assert_eq!(shown[0].key.as_deref(), Some("opening:9300001"));
    }
    // 冻结的两份也一样：没有玩家名、没有“突破口”
    for f in card_events()
        .iter()
        .filter(|f| f.event.kind == kind("scouted"))
    {
        let text = cards(&LolHost::on(&auto, &f.event).unwrap())[0]
            .summary
            .clone();
        assert!(
            !text.contains("突破口") && !text.contains('#'),
            "{}：{text}",
            f.case
        );
    }
}

/// 三选一她说的话（8b-2 审查后插件里只剩测试用的说法删了，规矩查在自动化说的话上）：玩家 2026-11-27“选第一个、选第二个、选第三个、
/// 选第四个”——三张、四张都按从左数第几个说，不说左边 / 中间 / 右边，不提一共几张；都不好时“都一般，可以刷新”或者“刷新吧，不然选
/// 第几个”；没有首选不说；每句都短（不超过以前推送说的话的上限）。
#[test]
fn augment_pick_says_which_one_by_number() {
    let rig = rig();
    let auto = rig.auto(AUGMENT);
    let base = card_events()
        .into_iter()
        .find(|f| f.case == "augment-offered")
        .unwrap()
        .event;
    const NTH: [&str; 4] = ["第一个", "第二个", "第三个", "第四个"];
    let ways_of = |best: Option<usize>, weak: bool, count: usize| -> Vec<String> {
        let mut seen = Vec::new();
        for seq in 1..=4 {
            let mut e = base.clone();
            e.data["best"] = best.map_or(Value::Null, |b| json!(b));
            e.data["weak"] = json!(weak);
            e.data["count"] = json!(count);
            e.data["seq"] = json!(seq);
            for (_, text, _, _, _) in said(&LolHost::on(&auto, &e).unwrap()) {
                if !seen.contains(&text) {
                    seen.push(text);
                }
            }
        }
        seen.sort();
        seen
    };
    for count in [3, 4] {
        for (best, nth) in NTH.iter().enumerate().take(count) {
            let mut want = vec![format!("选{nth}"), format!("{nth}最好"), format!("拿{nth}")];
            want.sort();
            assert_eq!(
                ways_of(Some(best), false, count),
                want,
                "{count} 张、第 {best}"
            );
            let mut weak = vec![
                "都一般，可以刷新".to_string(),
                format!("这几张都不太好，刷新吧，不然选{nth}"),
            ];
            weak.sort();
            assert_eq!(ways_of(Some(best), true, count), weak, "{count} 张都不好");
            for text in ways_of(Some(best), false, count).into_iter().chain(ways_of(
                Some(best),
                true,
                count,
            )) {
                assert!(text.chars().count() <= VOICE_MAX, "{text}");
                assert!(
                    !["左", "中间", "右", "三张", "四张"]
                        .iter()
                        .any(|w| text.contains(w)),
                    "{text}"
                );
            }
        }
    }
    assert!(ways_of(None, false, 3).is_empty(), "没有首选不说");
    assert!(ways_of(None, true, 3).is_empty(), "没有首选不说");
}
