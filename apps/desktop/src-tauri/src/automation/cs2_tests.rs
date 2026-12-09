//! 第 4 步 7a（ADR 068“推送怎么拆”）的验收（Rust 这一半）：CS2 以前的五个推送（下包倒数的卡片、炸弹还剩 10 秒、赛点、半场、
//! 比赛结束）成了 CS2 插件的事件（名字照插件的常量）和它自带的四条自动化（`plugins/cs2/automations/*.luau`）。这里照启动时那样
//! 装上内置插件和它们自带的自动化、照真的读法记成实例；事件照插件真的记法造（插件的引擎 [`cs2::engine::Engine`] 喂 GSI 的
//! POST：`plugins/cs2/tests/fixtures/` 的样例和照 Valve 文档合成的几份），状态表就是引擎同一刻的样子；真的脚本引擎跑真的程序；
//! 卡片、一行字、她说的话是假的（只记下来），时钟是假的（`wait` 拨表）。
//!
//! 回放的对照是以前推送的规则（`git show 48e4d87c:plugins/cs2/src/engine.rs` 的推送、`engine_tests.rs` 以前的推送断言）：
//!
//! - 下包倒数：一颗包一张卡片（key `bomb:<这张图>:<回合>`），拆了、炸了、回合结束原地更新，数据就是这颗包；以前卡片的一行是名字
//!   “下包倒数”，现在是事实（“第 8 回合下了包，约 40 秒后爆炸”，ADR 068“卡片的 summary 要有信息量”）。
//! - 炸弹还剩 10 秒：一行“炸弹还剩 10 秒”，她说“包还有十秒 / 还剩十秒 / 十秒后爆炸”之一（以前的优先级“高”= urgency 2，5 秒过时、
//!   不改弹幕）；拆了、炸了就不说。以前按次数轮着挑说法，现在照回合挑（同样输入同样输出，下一颗包换一种）。观战时刚看到就只剩
//!   不到提醒的秒数时说实际剩的（7a 审查）。
//! - 赛点：一行“赛点 · 我们 12 : 5 对面”，她说“我们赛点了 / 我们拿到赛点了”之一（以前的优先级“普通”= urgency 1）；对面的、不知道
//!   在哪边的照以前的三种说法。
//! - 半场：一行“半场 · 我们 7 : 5 对面”，她说“半场了，7 比 5 / 半场换边，7 比 5”之一（以前的优先级“低”= urgency 0）。
//! - 比赛结束：一张卡片（key `match-end:<这张图>`），数据就是这张图，给她留一句。7a 审查：卡片的一行最多 40 个字（给她的也是这一行），
//!   以前推送给她的那句（160 字上下）截到 40 字就没了击杀数据，改成一句不超过 40 字的紧凑事实（地图（模式）、比分、输赢、击杀 /
//!   死亡 / 助攻，放得下再加 MVP）；截断只作兜底。以前那句的全部内容在卡片的数据里照旧。
//! - 半场、赛点的说法 7a 审查后真的轮着用：照插件这次收到的第几张图（`matchNumber`）加比分挑，下一张图换一种。
//!
//! 以前一行字分好、坏的颜色（赛点“我们”是好的、“对面”是坏的）：7a 时卡片的一行没有颜色、丢了；第 11b 期（玩家 2026-12-05 定）
//! `line` / `card` 加了可选的 `tone`，赛点那一行照以前恢复（我们 good、对面 bad、不知道在哪边不上色），半场、炸弹还剩 10 秒以前就
//! 没颜色，照旧。

use std::path::Path;
use std::sync::{Arc, Mutex};

use cs2::engine::{Engine, EV_BOMB_PLANTED, EV_HALFTIME, EV_MATCH_ENDED, EV_MATCH_POINT, GAME};
use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::{Author, Caller};
use kotone_core::output::card::Tone;
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
use kotone_plugin_cs2 as cs2;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::triggers::{Armed, Triggers};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

const BOMB: &str = "bomb-countdown";
const MATCH_POINT: &str = "match-point";
const HALFTIME: &str = "halftime";
const MATCH_END: &str = "match-end";
const ME: &str = "76561190000000001";
const MATE: &str = "76561190000000002";

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(cs2::MANIFEST).unwrap()
}

fn instance(name: &str) -> String {
    format!("{}.{name}", cs2::ID)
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

/// 权限表里 CS2 那一行：Kotone 自己带的（第二档默认开）。
fn table() -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        cs2::ID.into(),
        PluginAutomations {
            name: manifest().name,
            builtin: true,
            declared_tools: super::bundled::declared_tools(&manifest()),
            ..PluginAutomations::default()
        },
    );
    table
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

// ---------------------------------------------------------------- 插件那边：喂 POST、拿事件和状态表

/// 一份 POST（照 Valve GSI 文档的字段，和插件引擎测试的写法一样）。
#[derive(Clone)]
struct Post {
    phase: &'static str,
    round: &'static str,
    bomb: &'static str,
    win: &'static str,
    ct: i64,
    t: i64,
    team: &'static str,
    player: &'static str,
    countdown: Option<f64>,
}

impl Default for Post {
    fn default() -> Self {
        Self {
            phase: "live",
            round: "freezetime",
            bomb: "",
            win: "",
            ct: 0,
            t: 0,
            team: "T",
            player: ME,
            countdown: None,
        }
    }
}

impl Post {
    fn json(&self) -> Value {
        let mut round = json!({"phase": self.round});
        if !self.bomb.is_empty() {
            round["bomb"] = json!(self.bomb);
        }
        if !self.win.is_empty() {
            round["win_team"] = json!(self.win);
        }
        let mut v = json!({
            "provider": {"name": "Counter-Strike 2", "appid": 730, "steamid": ME, "timestamp": 1},
            "map": {"name": "de_mirage", "mode": "competitive", "phase": self.phase,
                "team_ct": {"score": self.ct}, "team_t": {"score": self.t}},
            "round": round,
            "player": {
                "steamid": self.player, "team": self.team, "activity": "playing",
                "state": {"health": 100, "armor": 100, "helmet": true, "money": 4000, "round_kills": 0, "round_killhs": 0, "equip_value": 4000},
                "match_stats": {"kills": 21, "deaths": 14, "assists": 5, "mvps": 4, "score": 52},
            },
            "auth": {"token": "0123456789abcdef0123456789abcdef"},
        });
        if let Some(left) = self.countdown {
            v["phase_countdowns"] = json!({"phase": "bomb", "phase_ends_in": format!("{left}")});
        }
        v
    }
}

/// 插件那一边：引擎，收到一份就把报的事件和这一刻的状态表记下来（插件先写状态表再报事件，`plugin.rs` 的 `send`）。
#[derive(Default)]
struct Cs2 {
    engine: Engine,
}

impl Cs2 {
    fn feed(&mut self, payload: &Value, at: u64) -> (Vec<Event>, Value) {
        let events = self
            .engine
            .feed(cs2::gsi::parse(payload), at)
            .into_iter()
            .map(|e| {
                crate::plugins::plugins::game_event_of(cs2::ID, GAME, e.kind, e.data, None, at)
            })
            .collect();
        (events, Value::Object(self.engine.state()))
    }

    fn post(&mut self, post: &Post, at: u64) -> (Vec<Event>, Value) {
        self.feed(&post.json(), at)
    }
}

fn fixture(name: &str) -> Value {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../plugins/cs2/tests/fixtures")
            .join(format!("{name}.json")),
    )
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

/// 下包那一刻的墙上时间（插件的 `plantedAtMs`）。
const PLANTED_AT: u64 = 1_800_000_060_000;

/// 自己（T）第 8 回合下了包（样例 `live_bomb_planted`）：先收一份冻结时间的、一份开打的，再收“下了”。回：“下了”这件事、那一刻的
/// 状态表、插件（之后接着喂）。
fn planted() -> (Event, Value, Cs2) {
    let mut cs2 = Cs2::default();
    let mut frame = fixture("live_bomb_planted");
    frame["round"] = json!({"phase": "freezetime"});
    cs2.feed(&frame, PLANTED_AT - 20_000);
    frame["round"] = json!({"phase": "live"});
    cs2.feed(&frame, PLANTED_AT - 15_000);
    let (events, state) = cs2.feed(&fixture("live_bomb_planted"), PLANTED_AT);
    let event = events
        .into_iter()
        .find(|e| e.kind == EV_BOMB_PLANTED)
        .expect("下了");
    (event, state, cs2)
}

/// 同一份样例，包换成 `bomb`（拆了 defused、炸了 exploded）。
fn bomb_now(bomb: &str) -> Value {
    let mut frame = fixture("live_bomb_planted");
    frame["round"]["bomb"] = json!(bomb);
    frame
}

// ---------------------------------------------------------------- 假宿主：时钟、状态表、记下输出

/// 记下来的一样输出：（程序里第几毫秒，什么）。
#[derive(Debug, Clone, PartialEq)]
enum Out {
    Card(u64, Box<Card>),
    Said(u64, String, u8, u64, bool),
}

/// 假宿主：`wait` 拨表；`state(path)` 照时间线（程序里第几毫秒时状态表是什么样）；卡片、说话记下来。
#[derive(Default)]
struct Cs2Host {
    clock: Mutex<u64>,
    timeline: Vec<(u64, Value)>,
    out: Mutex<Vec<Out>>,
}

impl Cs2Host {
    fn with(timeline: Vec<(u64, Value)>) -> Arc<Self> {
        Arc::new(Self {
            timeline,
            ..Self::default()
        })
    }

    /// 这件事触发它的话跑一次（参数 = 实例现在的值 + 事件的全部字段）；回记下的输出。
    fn on(self: &Arc<Self>, automation: &Automation, event: &Event) -> Option<Vec<Out>> {
        if !fires(automation, event) || super::instance_runs(automation).is_err() {
            return None;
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
        Some(self.out.lock().unwrap().clone())
    }

    fn now(&self) -> u64 {
        *self.clock.lock().unwrap()
    }
}

impl ScriptHost for Cs2Host {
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
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Err("不弹幕".into())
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
    fn tool(&self, _: &str, _: &Value) -> Result<ToolReply, String> {
        Err("不调工具".into())
    }
    /// 状态表：时间线上这一刻以前最后的那一份；路径是 `cs2.<键>`。
    fn state(&self, path: &str) -> Result<Value, String> {
        let now = self.now();
        let Some((_, state)) = self.timeline.iter().rev().find(|(at, _)| *at <= now) else {
            return Ok(Value::Null);
        };
        let key = path.strip_prefix("cs2.").ok_or("只有 cs2")?;
        Ok(state.get(key).cloned().unwrap_or(Value::Null))
    }
}

fn cards(out: &[Out]) -> Vec<(u64, Card)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Card(at, card) => Some((*at, (**card).clone())),
            Out::Said(..) => None,
        })
        .collect()
}

fn said(out: &[Out]) -> Vec<(u64, String, u8, u64, bool)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Said(at, text, urgency, expires, fallback) => {
                Some((*at, text.clone(), *urgency, *expires, *fallback))
            }
            Out::Card(..) => None,
        })
        .collect()
}

/// 以前推送“炸弹还剩 10 秒”的三种说法（`git show 48e4d87c:plugins/cs2/src/engine.rs`）。
const TEN_SECONDS: [&str; 3] = ["包还有十秒", "还剩十秒", "十秒后爆炸"];

/// 以前推送截摘要的写法（老插件契约的 `push::clip`）：超了留前面 max - 1 个字加“…”。
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

struct Rig {
    _home: tempfile::TempDir,
    host: PluginHost,
    library: AutomationLibrary,
}

fn rig() -> Rig {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    Rig {
        _home: home,
        host,
        library,
    }
}

/// CS2 开着（v0.2 起默认关，由引导按需开启）。
fn on() -> Settings {
    let mut settings = Settings::default();
    settings.plugins.entry(cs2::ID.into()).or_default().enabled = Some(true);
    settings
}

impl Rig {
    fn auto(&self, name: &str) -> Automation {
        synced(&self.library, &self.host, &on(), name)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        tauri::async_runtime::block_on(self.host.shutdown());
    }
}

// ---------------------------------------------------------------- 回放

/// 验收：自己下的包炸了——一张卡片（下了、炸了原地更新，数据就是状态表里的这颗包）；还剩 10 秒时一行“炸弹还剩 10 秒”、她说一句
/// （以前的说法之一，urgency 2、5 秒过时、不改弹幕），只说一次；四条都默认开、CS2 默认开（和以前的推送一样）。同样的再来一遍：
/// 同样的输出。
#[test]
fn the_bomb_countdown_card_and_the_ten_second_line_like_the_old_pushes() {
    let rig = rig();
    for name in [BOMB, MATCH_POINT, HALFTIME, MATCH_END] {
        let listed = super::automation_json(&rig.auto(name), false);
        assert_eq!(listed["instance"]["plugin"], cs2::ID);
        assert_eq!(listed["instance"]["enabled"], true, "{name} 默认开");
        assert!(listed["instance"].get("blocked").is_none(), "{listed}");
    }
    let auto = rig.auto(BOMB);
    let (event, state, mut plugin) = planted();
    let bomb = event.data["bomb"].clone();
    assert_eq!(bomb, state["bomb"], "报“下了”时状态表里已经是这颗包");
    assert_eq!(bomb["round"], 8);
    assert_eq!(bomb["explodesAtMs"], PLANTED_AT + 40_000);
    let (_, exploded) = plugin.feed(&bomb_now("exploded"), PLANTED_AT + 40_100);
    assert_eq!(exploded["bomb"]["state"], "exploded");
    let timeline = vec![(0, state.clone()), (40_100, exploded.clone())];
    let run = Cs2Host::with(timeline.clone());
    let out = run.on(&auto, &event).expect("下了就跑");

    let cards = cards(&out);
    let key = format!("bomb:{}:8", bomb["matchId"].as_str().unwrap());
    // 下了、还剩 10 秒的一行、炸了
    assert_eq!(cards.len(), 3, "{cards:?}");
    let (at, first) = &cards[0];
    assert_eq!(*at, 0);
    assert_eq!(first.key.as_deref(), Some(key.as_str()));
    assert_eq!(first.summary, "第 8 回合下了包，约 40 秒后爆炸");
    assert!(!first.tell_her, "下包不给她留话（和以前一样）");
    let ui = first.ui.as_ref().unwrap();
    assert_eq!(ui.uri, cs2::BOMB_CARD);
    assert_eq!(ui.data, bomb, "卡片的数据就是这颗包（以前推送的卡片数据）");
    // 还剩 10 秒：一行（只有一行字的卡片）、她说一句，30 秒那一刻
    let (at, line) = &cards[1];
    assert_eq!(*at, 30_000);
    assert_eq!(line.summary, "炸弹还剩 10 秒");
    assert!(line.key.is_none() && line.ui.is_none() && !line.tell_her);
    let spoken = said(&out);
    assert_eq!(spoken.len(), 1, "只说一次");
    let (at, text, urgency, expires, fallback) = &spoken[0];
    assert_eq!(*at, 30_000);
    assert!(TEN_SECONDS.contains(&text.as_str()), "{text}");
    // 照回合挑：第 8 回合是第三种（8 % 3 = 2）
    assert_eq!(text, "十秒后爆炸");
    assert_eq!((*urgency, *expires, *fallback), (2, 5, false));
    // 炸了：同一张原地更新
    let (at, last) = &cards[2];
    assert!(*at >= 40_100);
    assert_eq!(last.key.as_deref(), Some(key.as_str()));
    assert_eq!(last.summary, "第 8 回合的包炸了");
    assert_eq!(last.ui.as_ref().unwrap().data, exploded["bomb"]);
    for (_, card) in &cards {
        assert!(card.summary.chars().count() <= 40);
    }
    // 同样的再来一遍：同样的输出
    let again = Cs2Host::with(timeline).on(&auto, &event).unwrap();
    assert_eq!(again, out);
}

/// 拆了：卡片原地更新成“拆了”，之后不说还剩 10 秒（和以前一样）；回合结束了还没炸（CT 全灭）：更新成“回合已经结束”。
#[test]
fn defused_or_round_over_updates_the_card_and_says_nothing() {
    let rig = rig();
    let auto = rig.auto(BOMB);
    let (event, state, mut plugin) = planted();
    let (_, defused) = plugin.feed(&bomb_now("defused"), PLANTED_AT + 20_000);
    assert_eq!(defused["bomb"]["state"], "defused");
    let out = Cs2Host::with(vec![(0, state.clone()), (20_000, defused.clone())])
        .on(&auto, &event)
        .unwrap();
    assert!(said(&out).is_empty(), "拆了就不说还剩十秒");
    let shown = cards(&out);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(shown[1].1.summary, "第 8 回合的包拆了");
    assert_eq!(shown[1].1.key, shown[0].1.key);
    assert_eq!(shown[1].1.ui.as_ref().unwrap().data, defused["bomb"]);

    let (_, state, mut plugin) = planted();
    let mut over = fixture("live_bomb_planted");
    over["round"] = json!({"phase": "over", "bomb": "planted", "win_team": "T"});
    over["map"]["team_t"]["score"] = json!(4);
    let (_, ended) = plugin.feed(&over, PLANTED_AT + 5_000);
    assert_eq!(ended["bomb"]["state"], "over");
    let out = Cs2Host::with(vec![(0, state), (5_000, ended.clone())])
        .on(&auto, &event)
        .unwrap();
    assert!(said(&out).is_empty());
    let shown = cards(&out);
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[1].1.summary, "第 8 回合下了包，回合已经结束");
}

/// 观战：游戏给了倒数（还剩 31.2 秒），插件照它改爆炸时间，卡片跟着更新（数据是改过的）；到点照改过的时间说。
#[test]
fn spectating_corrects_the_countdown_and_the_card_follows() {
    let rig = rig();
    let auto = rig.auto(BOMB);
    let (event, state, mut plugin) = planted();
    let mut watching = fixture("live_bomb_planted");
    watching["player"]["steamid"] = json!(MATE);
    watching["phase_countdowns"] = json!({"phase": "bomb", "phase_ends_in": "20.0"});
    let (_, corrected) = plugin.feed(&watching, PLANTED_AT + 5_000);
    assert_eq!(
        corrected["bomb"]["explodesAtMs"],
        PLANTED_AT + 25_000,
        "照游戏的倒数"
    );
    let out = Cs2Host::with(vec![(0, state), (5_000, corrected.clone())])
        .on(&auto, &event)
        .unwrap();
    let cards = cards(&out);
    // 7a 审查：以前写“约 25 秒后爆炸”（从下包那一刻算，观战修正以后不对：这时只剩 20 秒），现在照放卡片这一刻算
    assert_eq!(cards[1].0, 5_000);
    assert_eq!(cards[1].1.summary, "第 8 回合下了包，约 20 秒后爆炸");
    assert_eq!(cards[1].1.ui.as_ref().unwrap().data, corrected["bomb"]);
    let spoken = said(&out);
    assert_eq!(spoken.len(), 1);
    assert_eq!(spoken[0].0, 15_000, "照改过的时间：25 秒的包剩 10 秒");
    assert_eq!(spoken[0].1, "十秒后爆炸");
}

/// 7a 审查：观战时刚看到包就只剩不到提醒的秒数（游戏给的倒数 4 秒，提醒是 10 秒）：说实际剩的（“炸弹还剩 4 秒”“四秒后爆炸”），
/// 不念错的 10 秒；只剩不到 1 秒时不说。
#[test]
fn a_late_look_says_the_seconds_really_left() {
    let rig = rig();
    let auto = rig.auto(BOMB);
    for (left, expected) in [("4.0", Some((4, "四秒后爆炸"))), ("0.6", None)] {
        let (event, state, mut plugin) = planted();
        let mut watching = fixture("live_bomb_planted");
        watching["player"]["steamid"] = json!(MATE);
        watching["phase_countdowns"] = json!({"phase": "bomb", "phase_ends_in": left});
        let (_, corrected) = plugin.feed(&watching, PLANTED_AT + 5_000);
        let out = Cs2Host::with(vec![(0, state), (5_000, corrected)])
            .on(&auto, &event)
            .unwrap();
        let spoken = said(&out);
        match expected {
            Some((seconds, text)) => {
                assert_eq!(spoken.len(), 1, "{left}");
                assert_eq!(spoken[0].0, 5_000);
                assert_eq!(spoken[0].1, text);
                assert!(cards(&out)
                    .iter()
                    .any(|(_, c)| c.summary == format!("炸弹还剩 {seconds} 秒")));
                assert!(cards(&out)
                    .iter()
                    .all(|(_, c)| c.summary != "炸弹还剩 10 秒"));
            }
            None => {
                assert!(spoken.is_empty(), "{left}：{spoken:?}");
                assert!(cards(&out)
                    .iter()
                    .all(|(_, c)| !c.summary.starts_with("炸弹还剩")));
            }
        }
    }
}

/// 验收：改参数就改行为——“还剩几秒时提醒”调成 20：20 秒时说“二十”的说法、一行“炸弹还剩 20 秒”；调成 0：不提醒，只留卡片。
#[test]
fn the_remind_seconds_param_changes_when_she_speaks() {
    let rig = rig();
    let auto = rig.auto(BOMB);
    let set = |params: Value| {
        rig.library
            .set_instance(&auto.id, None, Some(params.as_object().unwrap()))
            .unwrap()
    };
    let (event, state, _) = planted();
    let twenty = set(json!({"remind_seconds": 20}));
    let out = Cs2Host::with(vec![(0, state.clone())])
        .on(&twenty, &event)
        .unwrap();
    let spoken = said(&out);
    assert_eq!(spoken.len(), 1);
    assert_eq!(spoken[0].0, 20_000);
    assert!(
        ["包还有二十秒", "还剩二十秒", "二十秒后爆炸"].contains(&spoken[0].1.as_str()),
        "{}",
        spoken[0].1
    );
    assert_eq!(spoken[0].1, "二十秒后爆炸", "第 8 回合是第三种");
    assert!(cards(&out)
        .iter()
        .any(|(at, c)| *at == 20_000 && c.summary == "炸弹还剩 20 秒"));
    let off = set(json!({"remind_seconds": 0}));
    let out = Cs2Host::with(vec![(0, state)]).on(&off, &event).unwrap();
    assert!(said(&out).is_empty());
    assert!(
        cards(&out).iter().all(|(_, c)| c.ui.is_some()),
        "没有那一行"
    );
}

/// 一张竞技图（和插件引擎测试同一条时间线）：上半场 7 : 5（我在 CT），半场换边，下半场 12 : 5 我们赛点，对面追到 11 : 12，
/// 打完 13 : 11。回：每件事（报在 CS2 上）。
fn a_whole_map() -> Vec<Event> {
    whole_map(&mut Cs2::default(), 1_800_000_000_000)
}

/// 同 [`a_whole_map`]，接着 `cs2` 打（同一个插件打的第几张图接着数），从 `start` 开始。
fn whole_map(cs2: &mut Cs2, start: u64) -> Vec<Event> {
    let mut all = Vec::new();
    let base = Post {
        team: "CT",
        ..Post::default()
    };
    cs2.post(
        &Post {
            phase: "warmup",
            round: "warmup",
            ..base.clone()
        },
        start,
    );
    let mut at = start + 1_000;
    let mut play = |cs2: &mut Cs2,
                    winner: &'static str,
                    ct: &mut i64,
                    t: &mut i64,
                    team: &'static str,
                    phase: &'static str| {
        let mut out = Vec::new();
        let p = Post {
            ct: *ct,
            t: *t,
            team,
            ..base.clone()
        };
        out.extend(cs2.post(&p, at).0);
        at += 15_000;
        out.extend(
            cs2.post(
                &Post {
                    round: "live",
                    ..p.clone()
                },
                at,
            )
            .0,
        );
        at += 60_000;
        if winner == "CT" {
            *ct += 1;
        } else {
            *t += 1;
        }
        out.extend(
            cs2.post(
                &Post {
                    round: "over",
                    win: winner,
                    ct: *ct,
                    t: *t,
                    phase,
                    ..p
                },
                at,
            )
            .0,
        );
        at += 7_000;
        out
    };
    let (mut ct, mut t) = (0, 0);
    for i in 0..12 {
        let w = if i < 7 { "CT" } else { "T" };
        all.extend(play(cs2, w, &mut ct, &mut t, "CT", "live"));
    }
    all.extend(
        cs2.post(
            &Post {
                phase: "intermission",
                round: "over",
                win: "T",
                ct: 7,
                t: 5,
                team: "CT",
                ..base.clone()
            },
            start + 900_000,
        )
        .0,
    );
    let (mut ct, mut t) = (5, 7);
    for i in 0..10 {
        let w = if i < 5 { "T" } else { "CT" };
        all.extend(play(cs2, w, &mut ct, &mut t, "T", "live"));
    }
    all.extend(play(cs2, "CT", &mut ct, &mut t, "T", "live"));
    all.extend(play(cs2, "T", &mut ct, &mut t, "T", "gameover"));
    all
}

/// 回放一整张图：每条自带的自动化收它听的那几件事，回记下的输出（每件事一个新的假宿主）。
fn replay(auto: &Automation, events: &[Event]) -> Vec<Vec<Out>> {
    events
        .iter()
        .filter_map(|e| Cs2Host::with(Vec::new()).on(auto, e))
        .collect()
}

/// 验收：半场、赛点、比赛结束和以前的推送一样——
/// - 半场：一行“半场 · 我们 7 : 5 对面”，她说“半场了，7 比 5”或“半场换边，7 比 5”（urgency 0、5 秒过时、不改弹幕）；
/// - 赛点：只在 12 : 5 那一下（之后连着几回合都是我们的赛点不再说、结束那回合不说），一行“赛点 · 我们 12 : 5 对面”，她说
///   “我们赛点了”或“我们拿到赛点了”（urgency 1）；
/// - 比赛结束：一张卡片，key 是这张图，数据是这张图（24 回合），给她留一句：7a 审查后是一句不超过 40 字的紧凑事实（地图（模式）、
///   比分、输赢、击杀 / 死亡 / 助攻、放得下的 MVP），不再截以前那句；以前那句的全部内容在卡片的数据里。
/// - 说法照第几张图加比分挑（7a 审查：真的轮着用），这里逐条断言说哪一句；同一个插件接着打下一张图，半场、赛点换一种说法。
///
/// 同样的一整张图再来一遍：同样的输出。
#[test]
fn halftime_match_point_and_match_end_like_the_old_pushes() {
    let rig = rig();
    let events = a_whole_map();
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == EV_HALFTIME).count(), 1);
    assert_eq!(kinds.iter().filter(|k| **k == EV_MATCH_POINT).count(), 1);
    assert_eq!(kinds.iter().filter(|k| **k == EV_MATCH_ENDED).count(), 1);

    let half = replay(&rig.auto(HALFTIME), &events);
    assert_eq!(half.len(), 1, "只在半场那件事上跑");
    let lines = cards(&half[0]);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].1.summary, "半场 · 我们 7 : 5 对面");
    assert!(lines[0].1.key.is_none() && lines[0].1.ui.is_none() && !lines[0].1.tell_her);
    let spoken = said(&half[0]);
    assert_eq!(spoken.len(), 1);
    assert!(
        ["半场了，7 比 5", "半场换边，7 比 5"].contains(&spoken[0].1.as_str()),
        "{}",
        spoken[0].1
    );
    // 第 1 张图、7 : 5：1 + 12 = 13，第二种
    assert_eq!(spoken[0].1, "半场换边，7 比 5");
    assert_eq!((spoken[0].2, spoken[0].3, spoken[0].4), (0, 5, false));

    let point = replay(&rig.auto(MATCH_POINT), &events);
    assert_eq!(point.len(), 1, "只说一次");
    assert_eq!(cards(&point[0])[0].1.summary, "赛点 · 我们 12 : 5 对面");
    // 第 11b 期：我们赛点是好的颜色（以前推送那一格的 good）
    assert_eq!(cards(&point[0])[0].1.tone, Some(Tone::Good));
    let spoken = said(&point[0]);
    assert_eq!(spoken.len(), 1);
    assert!(
        ["我们赛点了", "我们拿到赛点了"].contains(&spoken[0].1.as_str()),
        "{}",
        spoken[0].1
    );
    // 第 1 张图、12 : 5：1 + 17 = 18，第一种
    assert_eq!(spoken[0].1, "我们赛点了");
    assert_eq!((spoken[0].2, spoken[0].3, spoken[0].4), (1, 5, false));

    let end = replay(&rig.auto(MATCH_END), &events);
    assert_eq!(end.len(), 1);
    assert!(
        said(&end[0]).is_empty(),
        "比赛结束只放卡片（和以前一样不出声）"
    );
    let cards_end = cards(&end[0]);
    assert_eq!(cards_end.len(), 1);
    let card = &cards_end[0].1;
    let ended = events.iter().find(|e| e.kind == EV_MATCH_ENDED).unwrap();
    let data = &ended.data["match"];
    assert_eq!(
        card.key.as_deref(),
        Some(format!("match-end:{}", data["matchId"].as_str().unwrap()).as_str())
    );
    assert!(card.tell_her, "给她留一句（和以前一样）");
    let ui = card.ui.as_ref().unwrap();
    assert_eq!(ui.uri, cs2::MATCH_CARD);
    assert_eq!(&ui.data, data, "卡片的数据就是这张图");
    assert_eq!(ui.data["rounds"].as_array().unwrap().len(), 24);
    // 7a 审查：以前推送给她的那句（`end_note`：“CS2 这张图打完了：荒漠迷城（竞技）我们 13 : 11 对面，赢了；玩家 21 杀 14 死 5
    // 助攻，MVP 4 次。”）截到 40 字就没了击杀数据；现在拼一句完整的、不超过 40 字（截断只作兜底，这里没用上）
    assert_eq!(
        card.summary,
        "荒漠迷城（竞技）13:11 赢了，21 杀 14 死 5 助攻，MVP 4 次"
    );
    assert!(card.summary.chars().count() <= 40);
    assert_eq!(clip(&card.summary, 40), card.summary, "没截");
    assert!(card.summary.contains("21 杀 14 死 5 助攻"));
    // 以前那句的全部内容在卡片的数据里照旧（地图、模式、比分、输赢、击杀 / 死亡 / 助攻、MVP）
    assert_eq!(data["mapName"], "荒漠迷城");
    assert_eq!(data["modeName"], "竞技");
    assert_eq!(
        (data["myScore"].clone(), data["enemyScore"].clone()),
        (json!(13), json!(11))
    );
    assert_eq!(data["scoreText"], "我们 13 : 11 对面");
    assert_eq!(data["result"], "win");
    assert_eq!(
        data["stats"],
        json!({"kills": 21, "deaths": 14, "assists": 5, "mvps": 4, "score": 52})
    );

    // 同一个插件接着打下一张图（第 2 张）：半场、赛点换一种说法
    let mut plugin = Cs2::default();
    let first = whole_map(&mut plugin, 1_800_000_000_000);
    let second = whole_map(&mut plugin, 1_800_002_000_000);
    let spoken_in = |auto: &str, events: &[Event]| -> Vec<String> {
        replay(&rig.auto(auto), events)
            .iter()
            .flat_map(|out| said(out).into_iter().map(|s| s.1))
            .collect()
    };
    assert_eq!(spoken_in(HALFTIME, &first), ["半场换边，7 比 5"]);
    assert_eq!(
        spoken_in(HALFTIME, &second),
        ["半场了，7 比 5"],
        "下一张图换一种"
    );
    assert_eq!(spoken_in(MATCH_POINT, &first), ["我们赛点了"]);
    assert_eq!(
        spoken_in(MATCH_POINT, &second),
        ["我们拿到赛点了"],
        "下一张图换一种"
    );

    // 同样的一整张图再来一遍：同样的输出
    for name in [HALFTIME, MATCH_POINT, MATCH_END] {
        let auto = rig.auto(name);
        assert_eq!(
            replay(&auto, &a_whole_map()),
            replay(&auto, &events),
            "{name}"
        );
    }
}

/// 对面赛点、不知道我在哪边：照以前的另外两种说法（“对面赛点了 / 对面拿到赛点了”、“CT 赛点了”），一行写 CT / T 的比分。
#[test]
fn their_match_point_and_an_unknown_side() {
    let rig = rig();
    let auto = rig.auto(MATCH_POINT);
    let event = |data: Value| {
        crate::plugins::plugins::game_event_of(
            cs2::ID,
            GAME,
            EV_MATCH_POINT,
            data.as_object().unwrap().clone(),
            None,
            1,
        )
    };
    let theirs = Cs2Host::with(Vec::new())
        .on(
            &auto,
            &event(json!({"team": "CT", "ours": false, "ctScore": 12, "tScore": 9, "myScore": 9, "enemyScore": 12})),
        )
        .unwrap();
    assert_eq!(cards(&theirs)[0].1.summary, "赛点 · 我们 9 : 12 对面");
    // 第 11b 期：对面赛点是不好的颜色（以前推送那一格的 bad）
    assert_eq!(cards(&theirs)[0].1.tone, Some(Tone::Bad));
    assert!(["对面赛点了", "对面拿到赛点了"].contains(&said(&theirs)[0].1.as_str()));
    // 没有第几张图（当 0）、21 分：第二种
    assert_eq!(said(&theirs)[0].1, "对面拿到赛点了");
    let unknown = Cs2Host::with(Vec::new())
        .on(
            &auto,
            &event(json!({"team": "CT", "ctScore": 12, "tScore": 9})),
        )
        .unwrap();
    assert_eq!(cards(&unknown)[0].1.summary, "赛点 · CT 12 : 9 T");
    // 不知道我在哪边：和以前一样不上色
    assert_eq!(cards(&unknown)[0].1.tone, None);
    assert_eq!(said(&unknown)[0].1, "CT 赛点了");
    let half = Cs2Host::with(Vec::new())
        .on(
            &rig.auto(HALFTIME),
            &crate::plugins::plugins::game_event_of(
                cs2::ID,
                GAME,
                EV_HALFTIME,
                json!({"ctScore": 7, "tScore": 5})
                    .as_object()
                    .unwrap()
                    .clone(),
                None,
                1,
            ),
        )
        .unwrap();
    assert_eq!(cards(&half)[0].1.summary, "半场 · CT 7 : 5 T");
    assert_eq!(cards(&half)[0].1.tone, None, "半场以前就没颜色");
    assert!(["半场了，CT 7 比 5", "半场换边，CT 7 比 5"].contains(&said(&half)[0].1.as_str()));
    assert_eq!(said(&half)[0].1, "半场了，CT 7 比 5", "12 分：第一种");
}

/// 7a 审查：比赛结束那一句不知道你在哪边时写“CT 13:9 T”、不写输赢；地图名特别长、放不下时照旧截到 40 个字（兜底）；没有你的数据时
/// 不写击杀。
#[test]
fn the_match_end_line_without_a_side_or_with_a_long_map_name() {
    let rig = rig();
    let auto = rig.auto(MATCH_END);
    let ended = |data: Value| {
        crate::plugins::plugins::game_event_of(
            cs2::ID,
            GAME,
            EV_MATCH_ENDED,
            json!({"map": "x", "mode": "competitive", "ctScore": 13, "tScore": 9, "result": "", "kills": 0, "deaths": 0, "assists": 0, "mvps": 0, "score": 0, "match": data})
                .as_object()
                .unwrap()
                .clone(),
            None,
            1,
        )
    };
    let unknown = Cs2Host::with(Vec::new())
        .on(
            &auto,
            &ended(json!({"matchId": "de_nuke-1", "map": "de_nuke", "mapName": "核子危机", "mode": "competitive", "modeName": "竞技", "ctScore": 13, "tScore": 9, "result": ""})),
        )
        .unwrap();
    assert_eq!(cards(&unknown)[0].1.summary, "核子危机（竞技）CT 13:9 T");
    let long = Cs2Host::with(Vec::new())
        .on(
            &auto,
            &ended(json!({"matchId": "workshop-1", "map": "workshop/123/aim", "mapName": "", "mode": "casual", "modeName": "休闲", "ctScore": 8, "tScore": 3, "myScore": 8, "enemyScore": 3, "result": "win", "stats": {"kills": 30, "deaths": 2, "assists": 1, "mvps": 7, "score": 80}})),
        )
        .unwrap();
    // 地图名空着用游戏里的名字；击杀放得下，MVP 放不下就不加（不截）
    assert_eq!(
        cards(&long)[0].1.summary,
        "workshop/123/aim（休闲）8:3 赢了，30 杀 2 死 1 助攻"
    );
    let longer = Cs2Host::with(Vec::new())
        .on(
            &auto,
            &ended(json!({"matchId": "workshop-2", "map": "workshop/1234567890/a_really_long_map", "mapName": "", "mode": "casual", "modeName": "休闲", "ctScore": 8, "tScore": 3, "myScore": 8, "enemyScore": 3, "result": "win", "stats": {"kills": 30, "deaths": 2, "assists": 1, "mvps": 7, "score": 80}})),
        )
        .unwrap();
    let summary = &cards(&longer)[0].1.summary;
    assert_eq!(summary.chars().count(), 40, "{summary}");
    assert!(summary.ends_with('…'), "{summary}");
    assert!(!summary.contains("MVP"), "放不下就不加 MVP：{summary}");
}

/// 验收：实例关掉——不触发、没有输出；CS2 关着——它带的实例标“插件关着”、不跑。
#[test]
fn nothing_when_the_automation_or_the_plugin_is_off() {
    let rig = rig();
    let (event, state, _) = planted();
    let mut off = Settings::default();
    off.plugins.entry(cs2::ID.into()).or_default().enabled = Some(false);
    let plugin_off = synced(&rig.library, &rig.host, &off, BOMB);
    let listed = super::automation_json(&plugin_off, false);
    assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
    assert!(Cs2Host::with(vec![(0, state.clone())])
        .on(&plugin_off, &event)
        .is_none());
    for name in [BOMB, MATCH_POINT, HALFTIME, MATCH_END] {
        let auto = rig.auto(name);
        let disabled = rig
            .library
            .set_instance(&auto.id, Some(false), None)
            .unwrap();
        assert!(Cs2Host::with(vec![(0, state.clone())])
            .on(&disabled, &event)
            .is_none());
        for e in a_whole_map() {
            assert!(
                Cs2Host::with(Vec::new()).on(&disabled, &e).is_none(),
                "{name}"
            );
        }
    }
}

/// 真的宿主那边：CS2 带的自动化能说话、放卡片（第二档默认开），能读状态表（`state("cs2.bomb")` 照 `state.get` 的权限，读的是
/// 插件写的这颗包）；安排得上（不绑游戏窗口）。
#[test]
fn the_real_rules_let_the_bundled_automations_speak_show_and_read_state() {
    let rig = rig();
    let auto = rig.auto(BOMB);
    let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: cs2::ID.into() });
    for output in [
        kotone_core::catalog::output::SAY,
        kotone_core::catalog::output::CARD,
    ] {
        super::grants::gate(&table(), &caller, output).unwrap_or_else(|e| panic!("{output}：{e}"));
    }
    let source = program(&auto);
    let called = kotone_script::library::tools_called(&source).unwrap();
    assert!(called.iter().any(|t| t == kotone_core::catalog::state::GET));
    let start = std::time::Instant::now();
    let store = kotone_core::state::StateStore::with_clock(
        kotone_core::state::Limits::default(),
        move || start,
    );
    store
        .register_schema(kotone_core::state::NamespaceSchema {
            namespace: cs2::ID.into(),
            owner: kotone_core::state::Owner::plugin(cs2::ID),
            label: manifest().name,
            schema: manifest().state.unwrap().schema,
        })
        .unwrap();
    let (_, state, _) = planted();
    store
        .put(
            &kotone_core::state::Owner::plugin(cs2::ID),
            cs2::ID,
            state.clone(),
        )
        .unwrap();
    store.flush();
    let rules = super::ToolRules::of(on()).for_plugin(cs2::ID, table());
    let read =
        super::program::program_state(&called, &rules, None, &store, "cs2.bomb", |p| p == cs2::ID)
            .unwrap();
    assert_eq!(read, state["bomb"]);
    // 四条都安排得上、都不绑游戏窗口（CS2 不在前台、玩家切出去时照样说、放卡片；程序里单写一个 `key` 会被当成按键函数，
    // 变量名避开了）
    for name in [BOMB, MATCH_POINT, HALFTIME, MATCH_END] {
        let auto = rig.auto(name);
        let source = program(&auto);
        assert!(
            !kotone_script::library::ProgramUses::of(&source).window,
            "{name} 不绑窗口"
        );
        let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: cs2::ID.into() });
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
            super::ToolRules::of(on()).for_plugin(cs2::ID, table()),
            &table(),
            || Err("不绑窗口".into()),
        );
        assert!(action.is_ok(), "{name}：{:?}", action.err());
        assert!(action.unwrap().target.is_none(), "{name}");
    }
}
