//! 对局中的提醒（ADR 043 B 轮第 2 条，讨论记录第二节推送清单里“对局中”那几行）：都从局内接口（`127.0.0.1:2999`，
//! 只读）来，**只说事实**，说法固定（几个说法轮着用），不叫模型（ADR 043 D2、D3）。主循环每 2 秒一轮，比这一份和上一份
//! 局内数据（[`events::Roster`]）：
//!
//! | 推送（清单 id） | 什么时候 | 样子 | 多要紧 |
//! |---|---|---|---|
//! | `enemy-ult`（关键等级） | 你、双方全图 / 远距离大招的英雄（[`LONG_ULTS`](events::LONG_ULTS)）、峡谷里你的对线对手到 6 级；双方到关键等级的英雄（[`POWER_SPIKES`](events::POWER_SPIKES)：卡萨丁、天使、蒙多 16 级，船长 13 级） | 语音 + 一行 | 普通 |
//! | `enemy-item`（出成装了） | 双方谁出了一件成装（[`events::completed`]，和 `lol.item` 同一个判断；说的时候用玩家的叫法 [`SHORT_ITEMS`](events::SHORT_ITEMS)）；复活甲、中娅、水银、女妖、巨蛇之牙（[`KEY_ITEMS`](events::KEY_ITEMS)，水银饰带不是成装也算）；谁身上第一次有了带重伤的装备（[`GRIEVOUS`](events::GRIEVOUS)，小件也算） | 对面的成装、关键装备、重伤：语音 + 一行；队友和你自己别的成装：只有一行 | 低 |
//! | `spell-ready` | 你或她记下的召唤师技能（`lol.spell`）转好了 | 语音 + 一行 | 普通 |
//! | `objective` | 峡谷的小龙、远古龙、虚空巢虫、峡谷先锋、大龙刷新前 30 秒（[`RIFT_RULES`]，只在峡谷，快速模式不报）；说游戏里的时间（“小龙 12 分 30 秒刷新”） | 语音 + 一行 | 普通 |
//! | `enemies-down` | 对面阵亡、还要 30 秒以上才复活的（[`events::DOWN_LONG`]）这一份刚到 3 个（60 秒内只说一次） | 语音 + 一行 | 要紧 |
//! | `my-death` | 你阵亡时：对面每个人的等级、KDA、装备（按装备总价排），上次阵亡以后新出的标出来 | 卡片（一局一张，每次阵亡原地更新、再弹一次） | 普通 |
//!
//! 谁先说、过时不说由宿主管（地基唯一的说话队列 `kotone_core::output`，ADR 061）：同一轮里来了几条，要紧的先说、
//! 不那么要紧的排队或合并成一句；每条照样显示一行、记进聊天。插件这边只管同一件事不重复（同一个人到同一个关键等级只说一次、同一个人同一件装备只说一次）。大乱斗、海斗
//! 没有分路和峡谷资源：只有“关键等级”（不算对线对手）“出成装了”“技能转好”“对面阵亡”“你阵亡”。
//!
//! 游戏事件（给自动化和她）也在这里报，规矩在 `client/events.rs`，和推送是同一份前后数据、同一个判断、同一帧：阵亡和
//! “你阵亡时”的卡片、“对面阵亡”（ADR 046 D7）；ADR 068 第 8a 期起关键等级和 `lol.level`、出装备和 `lol.item`
//! （[`events::Judge`]）、技能转好和 `lol.spell_ready`、对面阵亡和 `lol.enemies_down`、你阵亡时的卡片和 `lol.my_death`
//! 的 `enemies`。资源快刷的 `lol.objective_soon` 用同一份刷新时间（[`next_spawns`]），提前 [`OBJECTIVE_SOON_LEAD`] 秒报
//! （推送是提前 30 秒，自动化等到它要的那一刻再说）。报的事先过 [`crate::pushes::Pacer`]（总线每个来源每秒 20 件）。

use std::collections::{BTreeMap, HashMap, HashSet};

use kotone_core::log;
use kotone_plugin_api::{Host, Push, PushCard, PushCell, PushLine, PushOutcome, PushTone};
use serde_json::{json, Value};

use super::PAGE_ENEMY_BUILD;
use crate::client::events::{self, base_item, ItemKind, KeyLevel, NewItem, Roster};
use crate::client::live::{LiveGame, LiveItem, LivePlayer};
use crate::client::spells::SpellUse;
use crate::client::GameData;
use crate::LolPlugin;

/// 清单 `[[pushes]]` 里这几条的 id。
pub(crate) const PUSH_ENEMY_ULT: &str = "enemy-ult";
pub(crate) const PUSH_ENEMY_ITEM: &str = "enemy-item";
pub(crate) const PUSH_SPELL_READY: &str = "spell-ready";
pub(crate) const PUSH_OBJECTIVE: &str = "objective";
pub(crate) const PUSH_ENEMIES_DOWN: &str = "enemies-down";
pub(crate) const PUSH_MY_DEATH: &str = "my-death";
/// 阵亡那张卡片的名字。
pub(crate) const DEATH_CARD_TITLE: &str = "对面的装备";

/// 峡谷的分路（局内接口的 `position`）→ 说的时候的叫法。
const POSITIONS: [(&str, &str); 5] = [
    ("TOP", "上单"),
    ("JUNGLE", "打野"),
    ("MIDDLE", "中单"),
    ("BOTTOM", "下路"),
    ("UTILITY", "辅助"),
];

/// 峡谷资源的刷新规则（游戏时间，秒）。按赛季写成数据（讨论记录第二节“刷新规则按赛季写成数据”）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiftRules {
    /// 小龙第一次刷新、被拿以后多久再刷。
    pub dragon_first: f64,
    pub dragon_respawn: f64,
    /// 一边拿到几条小龙就有龙魂，之后只刷远古龙：拿到龙魂后多久刷、远古龙被拿以后多久再刷。
    pub soul_at: usize,
    pub elder_after_soul: f64,
    pub elder_respawn: f64,
    /// 虚空巢虫（一波，不再刷）、峡谷先锋（一次，不再刷）。
    pub grubs: Option<f64>,
    pub herald: Option<f64>,
    /// 大龙第一次刷新、被拿以后多久再刷。
    pub baron_first: f64,
    pub baron_respawn: f64,
}

/// 2026 赛季（26.1 起）的峡谷：拳头补丁说明 26.1 “Baron Nashor: 25:00 ⇒ 20:00”、去掉了阿塔坎，“Epic Monster spawn
/// times are unchanged unless noted above”；25.09 起峡谷先锋 15:00（英文维基 Rift_Herald 的版本记录 V25.09：“Spawn
/// time reduced to 15:00 from 16:00”，19:45 消失）、虚空巢虫 8:00 只刷一波；小龙 5:00、被拿以后 5 分钟，龙魂以后
/// 6 分钟刷远古龙、远古龙被拿以后 6 分钟，大龙被拿以后 6 分钟，多年没变。2026-11-26 查、11-28 对过维基（先锋原来写成
/// 16:00 是错的），以后的版本改了就加一份。快速模式的刷新时间不一样，不用这一份（[`rift_timers`]）。
pub const RIFT_RULES: RiftRules = RiftRules {
    dragon_first: 300.0,
    dragon_respawn: 300.0,
    soul_at: 4,
    elder_after_soul: 360.0,
    elder_respawn: 360.0,
    grubs: Some(480.0),
    herald: Some(900.0),
    baron_first: 1200.0,
    baron_respawn: 360.0,
};

/// 资源刷新前多久提醒。
pub const OBJECTIVE_LEAD: f64 = 30.0;
/// 资源刷新前多久报 `lol.objective_soon`（ADR 068 第 8a 期：自动化等到玩家设的那一刻再说，最早提前这么久）。
pub const OBJECTIVE_SOON_LEAD: f64 = 60.0;
/// 对面这样阵亡的有几个才提醒。
pub const DOWN_AT: usize = 3;
/// “对面阵亡”两次之间至少隔多久（游戏时间，秒）：一波团战只说一次。
pub const DOWN_GAP: f64 = 60.0;

/// 峡谷（只有它有分路和峡谷资源；大乱斗是 `ARAM`、海斗是 `KIWI`）。
pub fn is_rift(game: &LiveGame) -> bool {
    game.mode.eq_ignore_ascii_case("CLASSIC")
}

/// 快速模式的队列（客户端的 `queues.json`：480 “快速模式”；拳头开发者文档的 `queues.json`：480 “Swiftplay Games”）。
pub const SWIFTPLAY_QUEUE: i64 = 480;

/// 照 [`RIFT_RULES`] 报峡谷资源：峡谷、不是快速模式。快速模式也在峡谷打，资源刷得早，刷新时间这里没有——宁可不报也不报错的。
/// 拳头的模式表里快速模式的 `gameMode` 是 `SWIFTPLAY`（[`is_rift`] 已经不算），没录到局内接口实际写什么，所以再按
/// 这局的队列（`queue`，客户端的对局信息里来，不知道时 None）认一次。
pub fn rift_timers(game: &LiveGame, queue: Option<i64>) -> bool {
    is_rift(game) && queue != Some(SWIFTPLAY_QUEUE)
}

fn position_name(position: &str) -> Option<&'static str> {
    POSITIONS
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case(position))
        .map(|(_, name)| *name)
}

/// 说的时候怎么叫这个人：有外号的用外号（[`LONG_ULTS`](events::LONG_ULTS)、[`POWER_SPIKES`](events::POWER_SPIKES)），否则用英雄的短名（“亚索”）。
fn spoken(p: &LivePlayer, data: Option<&GameData>) -> String {
    events::nickname(&p.alias)
        .map(str::to_string)
        .unwrap_or_else(|| crate::client::text::champion_names(p, data).1)
}

/// 同一轮到了同一个关键等级的人。
#[derive(Debug, Default)]
struct Reached {
    enemies: Vec<String>,
    allies: Vec<String>,
    me: bool,
}

impl Reached {
    /// 这一级的一行（几格）和几个说法。6 级说“有大招”，别的等级只说几级。
    fn words(&self, level: i64) -> (Vec<PushCell>, Vec<String>) {
        let enemy_names = summarize_names(&self.enemies);
        let allied_names = match (self.me, self.allies.is_empty()) {
            (true, true) => "你".to_string(),
            (true, false) => format!("你和我方{}", summarize_names(&self.allies)),
            (false, false) => format!("我方{}", summarize_names(&self.allies)),
            (false, true) => String::new(),
        };
        let ult = level == 6;
        let mut cells = Vec::new();
        let mut voice = Vec::new();
        match (enemy_names.is_empty(), allied_names.is_empty()) {
            (true, true) => {}
            (true, false) => {
                cells.push(compact_cell(&allied_names, PushTone::Good));
                voice.push(format!("{allied_names} {level} 级了"));
                if ult {
                    voice.push(format!("{allied_names}有大招了"));
                }
                voice.push(format!("{allied_names}到 {level} 级了"));
            }
            (false, true) => {
                cells.push(compact_cell(&format!("对面{enemy_names}"), PushTone::Bad));
                voice.push(format!("对面{enemy_names} {level} 级了"));
                if ult {
                    voice.push(format!("对面{enemy_names}有大招了"));
                }
                voice.push(format!("{enemy_names}到 {level} 级了"));
            }
            (false, false) => {
                cells.push(compact_cell(&format!("对面{enemy_names}"), PushTone::Bad));
                cells.push(compact_cell(&allied_names, PushTone::Good));
                voice.push(format!("对面{enemy_names}、{allied_names} {level} 级了"));
                voice.push(format!("双方都有人到 {level} 级了"));
            }
        }
        cells.push(cell(
            if ult {
                "6 级了，有大招".to_string()
            } else {
                format!("{level} 级了")
            },
            None,
        ));
        (cells, voice)
    }
}

/// 一段话的几个说法里，留下不超过 [`Push::VOICE_MAX`] 个字的（太长的宿主会截断，宁可不用）。
fn fit(voice: Vec<String>) -> Vec<String> {
    voice
        .into_iter()
        .filter(|v| v.chars().count() <= Push::VOICE_MAX)
        .collect()
}

fn cell(text: impl Into<String>, tone: Option<PushTone>) -> PushCell {
    PushCell {
        text: text.into(),
        tone,
    }
}

fn compact_cell(text: &str, tone: PushTone) -> PushCell {
    cell(
        text.chars().take(PushCell::MAX_CHARS).collect::<String>(),
        Some(tone),
    )
}

fn summarize_names(names: &[String]) -> String {
    if names.len() > 2 {
        format!("{}等 {} 个", names[..2].join("、"), names.len())
    } else {
        names.join("、")
    }
}

fn line_push(trigger: &str, key: String, cells: Vec<PushCell>, voice: Vec<String>) -> Push {
    Push {
        trigger: trigger.into(),
        key,
        line: Some(PushLine { cells }),
        voice: fit(voice),
        ..Push::default()
    }
}

/// 出装备的一条：谁（“亚索”“我方金克丝”“你”）、出了什么（叫法或“重伤”）、说不说出来。
type Found = (String, String, bool);

/// 说的时候怎么叫这件装备：关键装备、玩家的叫法（[`SHORT_ITEMS`](events::SHORT_ITEMS)，海斗、斗魂竞技场的按后四位），没有的用局内接口里的
/// 名字、客户端的装备资料里的名字。
fn item_spoken(item: &LiveItem, data: Option<&GameData>) -> String {
    let base = base_item(item.id);
    events::item_short(item.id)
        .map(str::to_string)
        .or_else(|| Some(item.name.trim().to_string()).filter(|n| !n.is_empty()))
        .or_else(|| {
            data.and_then(|d| d.items.get(&item.id).or_else(|| d.items.get(&base)))
                .cloned()
        })
        .unwrap_or_else(|| "成装".into())
}

/// 出装备那一行：两边都有时对面第一个、我方第一个打头，最多三格；只有一边时只有一条写成一句（“对面亚索出了无尽”）。
fn item_cells(enemies: &[Found], allies: &[Found]) -> Vec<PushCell> {
    if let (Some(enemy), Some(ally)) = (enemies.first(), allies.first()) {
        let enemy_cell =
            |(who, what, _): &Found| compact_cell(&format!("对面{who} {what}"), PushTone::Bad);
        let ally_cell =
            |(who, what, _): &Found| compact_cell(&format!("{who} {what}"), PushTone::Good);
        return [enemy_cell(enemy), ally_cell(ally)]
            .into_iter()
            .chain(enemies.iter().skip(1).map(enemy_cell))
            .chain(allies.iter().skip(1).map(ally_cell))
            .take(PushLine::MAX_CELLS)
            .collect();
    }
    let (found, side, tone) = if enemies.is_empty() {
        (allies, "", PushTone::Good)
    } else {
        (enemies, "对面", PushTone::Bad)
    };
    found
        .iter()
        .take(PushLine::MAX_CELLS)
        .enumerate()
        .map(|(i, (who, what, _))| {
            if found.len() == 1 {
                let text = format!("{side}{who}出了{what}");
                cell(
                    text.chars()
                        .take(PushCell::ONE_CELL_MAX_CHARS)
                        .collect::<String>(),
                    Some(tone),
                )
            } else {
                let text = format!("{side}{who} {what}");
                cell(
                    text.chars().take(PushCell::MAX_CHARS).collect::<String>(),
                    (i == 0).then_some(tone),
                )
            }
        })
        .collect()
}

/// 出装备那一句的几个说法（只用要说出来的那几条；一条都没有 = 不说，只显示一行）。
fn item_voice(enemies: &[Found], allies: &[Found]) -> Vec<String> {
    if let (Some((enemy, enemy_item, _)), Some((ally, ally_item, _))) =
        (enemies.first(), allies.first())
    {
        return vec![
            format!("对面{enemy}出{enemy_item}，{ally}出{ally_item}"),
            "双方都出了新装备".into(),
        ];
    }
    let (found, side) = if enemies.is_empty() {
        (allies, "")
    } else {
        (enemies, "对面")
    };
    let Some((who, what, _)) = found.first() else {
        return Vec::new();
    };
    let more = if found.len() > 1 {
        format!("，还有 {} 件", found.len() - 1)
    } else {
        String::new()
    };
    vec![
        format!("{side}{who}出了{what}{more}"),
        if side.is_empty() {
            format!("{who}出{what}了{more}")
        } else {
            format!("{who}出了{what}{more}")
        },
        format!("{side}{who}有{what}了"),
    ]
}

/// 说的时候的游戏时间：`750` 秒 → “12 分 30 秒”，整分 → “20 分”。
fn spoken_clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as i64;
    match total % 60 {
        0 => format!("{} 分", total / 60),
        s => format!("{} 分 {s} 秒", total / 60),
    }
}

/// 一种峡谷资源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Objective {
    Dragon,
    Elder,
    Grubs,
    Herald,
    Baron,
}

impl Objective {
    pub fn id(self) -> &'static str {
        match self {
            Objective::Dragon => "dragon",
            Objective::Elder => "elder",
            Objective::Grubs => "grubs",
            Objective::Herald => "herald",
            Objective::Baron => "baron",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Objective::Dragon => "小龙",
            Objective::Elder => "远古龙",
            Objective::Grubs => "虚空巢虫",
            Objective::Herald => "峡谷先锋",
            Objective::Baron => "大龙",
        }
    }
}

/// 局内接口的事件列表全不全：`EventID` 从 0（`GameStart`）起一个挨一个（录过的几局都是这样）。中间缺了的（断线重连、
/// 接口漏了）不知道缺的是不是拿龙、拿大龙，龙和大龙的时间就不算了。
fn events_complete(game: &LiveGame) -> bool {
    let mut ids: Vec<i64> = game.events.iter().map(|e| e.id).collect();
    ids.sort_unstable();
    ids.iter().enumerate().all(|(i, id)| *id == i as i64)
}

/// 照局内接口的事件（拿龙、拿大龙）和规则算：接下来每种资源什么时候刷（游戏时间）。只给峡谷用。
///
/// 龙魂：有一边拿到 [`RiftRules::soul_at`] 条小龙（远古龙不算）就有了，之后只刷远古龙，所以有龙魂时**最后一条小龙就是
/// 龙魂那条**。拿龙的人是哪边看 `KillerName`（[`LiveGame::is_ally_name`]：名字不带编号、隐藏了身份的是英雄的称号，
/// 都认得）；认不出的那条两边都可能是：
/// - 拿过远古龙、有一边认得出的已经到了、或者总共拿了 `2 × soul_at − 1` 条（两边加起来，总有一边到了）→ 有龙魂；
/// - 认不出的都算给一边也到不了 → 没有，照旧刷小龙；
/// - 别的说不准 → 这一项不给（宁可不报，也不把远古龙说成小龙）。
///
/// 事件列表不全时（[`events_complete`]）龙和大龙都不给，虚空巢虫、峡谷先锋只刷一次、时间固定，照给。
pub fn next_spawns(game: &LiveGame, rules: &RiftRules) -> Vec<(Objective, f64)> {
    let mut out = Vec::new();
    let complete = events_complete(game);
    // 每边拿了几条小龙（我方，对面），认不出是哪边的几条
    let mut sides = [0usize; 2];
    let mut unknown = 0usize;
    let mut last_dragon: Option<f64> = None;
    let mut last_elder: Option<f64> = None;
    let mut last_baron: Option<f64> = None;
    let mut events: Vec<_> = game.events.iter().collect();
    events.sort_by(|a, b| a.time.total_cmp(&b.time));
    for e in events {
        match e.name.as_str() {
            "DragonKill" if e.detail.starts_with("Elder") => last_elder = Some(e.time),
            "DragonKill" => {
                last_dragon = Some(e.time);
                match game.is_ally_name(&e.killer) {
                    Some(true) => sides[0] += 1,
                    Some(false) => sides[1] += 1,
                    None => unknown += 1,
                }
            }
            "BaronKill" => last_baron = Some(e.time),
            _ => {}
        }
    }
    let total = sides[0] + sides[1] + unknown;
    let soul = if last_elder.is_some()
        || sides.iter().any(|n| *n >= rules.soul_at)
        || total + 1 >= 2 * rules.soul_at
    {
        Some(true)
    } else if sides.iter().all(|n| n + unknown < rules.soul_at) {
        Some(false)
    } else {
        None
    };
    let dragon = match soul {
        // 龙魂那条 = 最后一条小龙（之后不再刷小龙）；只看到远古龙、没看到小龙的，按远古龙算
        Some(true) => match (last_dragon, last_elder) {
            (Some(soul), Some(t)) if t < soul => Some(soul + rules.elder_after_soul),
            (_, Some(t)) => Some(t + rules.elder_respawn),
            (Some(soul), None) => Some(soul + rules.elder_after_soul),
            (None, None) => None,
        }
        .map(|t| (Objective::Elder, t)),
        Some(false) => Some((
            Objective::Dragon,
            last_dragon.map_or(rules.dragon_first, |t| t + rules.dragon_respawn),
        )),
        None => None,
    };
    if let Some(d) = dragon.filter(|_| complete) {
        out.push(d);
    }
    if let Some(t) = rules.grubs {
        out.push((Objective::Grubs, t));
    }
    if let Some(t) = rules.herald {
        out.push((Objective::Herald, t));
    }
    if complete {
        out.push((
            Objective::Baron,
            last_baron.map_or(rules.baron_first, |t| t + rules.baron_respawn),
        ));
    }
    out
}

/// 一轮看出来的：要推的、要报的游戏事件（类型，数据，游戏时间）。
#[derive(Debug, Default)]
pub struct Out {
    pub pushes: Vec<Push>,
    pub events: Vec<events::Fact>,
}

/// 这局提醒过什么（一局一份；换了一局从头来）。
#[derive(Debug, Default)]
pub struct Alerts {
    game: Option<i64>,
    roster: Option<Roster>,
    /// 关键等级、装备的判断（每个人第一次看到时的样子、到过的关键等级、说过的装备）：推送和事件同一份。
    judge: events::Judge,
    /// 说过的峡谷资源（推送的 key：哪种、几点刷）。
    objective_said: HashSet<String>,
    /// 报过 `lol.objective_soon` 的峡谷资源（哪种、几点刷）。
    objective_soon_said: HashSet<String>,
    /// 上一次说“对面死了几个”的游戏时间。
    down_at: Option<f64>,
    /// 这局阵亡了几次。
    deaths: u32,
    /// 上一次阵亡时对面每个人身上的装备（下一次阵亡时标出新出的）。
    at_last_death: Option<HashMap<String, Vec<i64>>>,
}

impl Alerts {
    /// 看一份局内数据（`game_id` 是这局的对局 id，没有时 0；`queue` 是这局的队列，不知道时 None）：和上一份比，出了
    /// 什么事。第一次看到这局只记下样子。
    pub fn step(
        &mut self,
        game_id: i64,
        queue: Option<i64>,
        game: &LiveGame,
        data: Option<&GameData>,
        spells: &[SpellUse],
    ) -> Out {
        let restarted = self
            .roster
            .as_ref()
            .is_some_and(|r| game.time + 5.0 < r.time);
        if self.game != Some(game_id) || restarted {
            *self = Self {
                game: Some(game_id),
                ..Self::default()
            };
        }
        self.judge.see(game);
        let now = Roster::of(game);
        let Some(before) = self.roster.replace(now) else {
            self.judge.remember_items(game);
            return Out::default();
        };
        let changes = events::changes(&before, game);
        // 同一次判断：推送和事件都从这两份来（ADR 068 第 8a 期）
        let levels = self.judge.levels(&changes, game);
        let items = self.judge.items(&before, &changes, game, data);
        let mut out = Out {
            events: events::death_events(
                &before,
                game,
                self.judge.first_seen(),
                data,
                self.at_last_death.as_ref(),
            ),
            pushes: Vec::new(),
        };
        let key = |kind: &str| format!("{kind}:{game_id}:{}", events::frame_of(game));
        if let Some(push) = key_levels(&levels, game, data, key(PUSH_ENEMY_ULT)) {
            out.pushes.push(push);
        }
        if let Some(push) = key_items(&items, game, data, key(PUSH_ENEMY_ITEM)) {
            out.pushes.push(push);
        }
        self.judge.remember_items(game);
        let mut spell_events = Vec::new();
        for (push, event) in spells_ready(before.time, game, spells, game_id) {
            out.pushes.push(push);
            spell_events.push(event);
        }
        let mut objective_events = Vec::new();
        if rift_timers(game, queue) {
            let spawns = next_spawns(game, &RIFT_RULES);
            let due = objectives(game, &spawns, game_id);
            out.pushes.extend(
                due.into_iter()
                    .filter(|p| self.objective_said.insert(p.key.clone())),
            );
            for (objective, at) in spawns {
                let soon = at - OBJECTIVE_SOON_LEAD <= game.time && game.time < at;
                let said = format!("{}:{}", objective.id(), at.round() as i64);
                if soon && self.objective_soon_said.insert(said) {
                    objective_events.push(events::objective_soon_event(objective.id(), at, game));
                }
            }
        }
        let (down_push, down_event) = self.enemies_down(&before, game, key(PUSH_ENEMIES_DOWN));
        out.pushes.extend(down_push);
        if let Some(push) = self.my_death(&before, game, data, game_id) {
            out.pushes.push(push);
        }
        // 事件的顺序：阵亡（上面已经在了）、对面阵亡、技能转好、资源快刷、等级、装备——一帧太多时排在后面的晚一轮发
        // （`crate::pushes::Pacer`），晚一点也不要紧的放后面
        out.events.extend(down_event);
        out.events.extend(spell_events);
        out.events.extend(objective_events);
        out.events
            .extend(events::roster_events(&levels, &items, game, data));
        out
    }

    /// 对面阵亡（[`events::Down`]，推送和 `lol.enemies_down` 同一次比较）：这一份多倒了人就报一件事（ADR 068 第 8a 期审查后，
    /// 门槛、间隔交给自动化）；还要 [`events::DOWN_LONG`] 秒以上才复活的（“够久的”）这一份刚到 [`DOWN_AT`] 个（上一份不到）才推，
    /// 几个、最快的几秒复活都按够久的那几个算，[`DOWN_GAP`] 之内只推一次。推的那一份一定也报了事（够久的多了）。
    fn enemies_down(
        &mut self,
        before: &Roster,
        game: &LiveGame,
        key: String,
    ) -> (Option<Push>, Option<events::Fact>) {
        let Some(down) = events::Down::of(before, game) else {
            return (None, None);
        };
        let event = down.more().then(|| events::enemies_down_event(&down, game));
        if down.long < DOWN_AT || down.previous_long >= DOWN_AT {
            return (None, event);
        }
        if self.down_at.is_some_and(|t| game.time - t < DOWN_GAP) {
            return (None, event);
        }
        self.down_at = Some(game.time);
        let n = down.long;
        let soonest = down.soonest_long.unwrap_or(0.0).round() as i64;
        let push = line_push(
            PUSH_ENEMIES_DOWN,
            key,
            vec![
                cell(format!("对面死了 {n} 个"), Some(PushTone::Good)),
                cell(format!("最快 {soonest} 秒复活"), None),
            ],
            vec![
                format!("对面死了 {n} 个，最快 {soonest} 秒复活"),
                format!("对面倒了 {n} 个，最快 {soonest} 秒回来"),
            ],
        );
        (Some(push), event)
    }

    /// 你刚阵亡：一张对面装备的卡片（一局一张，同一个 key；第二次起带 `alert` 让悬浮窗再弹一次）。
    fn my_death(
        &mut self,
        before: &Roster,
        game: &LiveGame,
        data: Option<&GameData>,
        game_id: i64,
    ) -> Option<Push> {
        let me = game.me()?;
        let was_dead = before.players.get(&me.key()).is_some_and(|s| s.dead);
        if !me.dead || was_dead {
            return None;
        }
        self.deaths += 1;
        let card = death_card(game, data, self.deaths, self.at_last_death.as_ref());
        self.at_last_death = Some(
            game.enemies()
                .map(|p| (p.key(), p.items.iter().map(|i| i.id).collect()))
                .collect(),
        );
        Some(Push {
            trigger: PUSH_MY_DEATH.into(),
            key: format!("death:{game_id}"),
            card: Some(PushCard {
                title: DEATH_CARD_TITLE.into(),
                uri: PAGE_ENEMY_BUILD.into(),
                params: Value::Null,
                data: card,
            }),
            alert: self.deaths > 1,
            ..Push::default()
        })
    }
}

/// 关键等级（[`events::Judge::levels`] 判断过的这一份）：同一轮的并成一条（同一级的人并在一起说；几个等级碰在同一轮就
/// 连起来说）。
fn key_levels(
    levels: &[KeyLevel],
    game: &LiveGame,
    data: Option<&GameData>,
    key: String,
) -> Option<Push> {
    let my_team = game.my_team();
    let mut reached: BTreeMap<i64, Reached> = BTreeMap::new();
    for up in levels {
        let p = up.player;
        let is_me = p.riot_id == game.me;
        for level in &up.levels {
            let group = reached.entry(*level).or_default();
            if is_me {
                group.me = true;
            } else if p.team == my_team {
                group.allies.push(spoken(p, data));
            } else {
                // 6 级的对线对手没有外号时按分路叫（“对面中单”）。
                group.enemies.push(if *level == 6 && up.lane && !up.long {
                    position_name(&p.position)
                        .map(str::to_string)
                        .unwrap_or_else(|| spoken(p, data))
                } else {
                    spoken(p, data)
                });
            }
        }
    }
    let mut lines: Vec<(Vec<PushCell>, Vec<String>)> = reached
        .iter()
        .map(|(level, group)| group.words(*level))
        .filter(|(_, voice)| !voice.is_empty())
        .collect();
    let (cells, voice) = match lines.len() {
        0 => return None,
        1 => lines.remove(0),
        // 几个等级碰在同一轮（很少）：一整句写在一格里，念的时候连起来；连起来太长就只说有人到了
        _ => {
            let joined = lines
                .iter()
                .map(|(_, voice)| voice[0].as_str())
                .collect::<Vec<_>>()
                .join("，");
            let mut voice = vec![joined.clone()];
            if joined.chars().count() > Push::VOICE_MAX {
                voice = vec!["好几个人到关键等级了".into()];
            }
            let text: String = joined.chars().take(PushCell::ONE_CELL_MAX_CHARS).collect();
            (vec![cell(text, None)], voice)
        }
    };
    Some(line_push(PUSH_ENEMY_ULT, key, cells, voice))
}

/// 出装备（[`events::Judge::items`] 判断过的这一份）：同一轮的并成一条，最多写三个；对面的、关键装备、重伤说一句，队友
/// 和你自己别的成装只显示一行。
fn key_items(
    items: &[NewItem],
    game: &LiveGame,
    data: Option<&GameData>,
    key: String,
) -> Option<Push> {
    let my_team = game.my_team();
    let mut enemies: Vec<Found> = Vec::new();
    let mut allies: Vec<Found> = Vec::new();
    for found in items {
        let p = found.player;
        let enemy = p.team != my_team;
        let (what, voiced) = match found.kind {
            ItemKind::Key => (item_spoken(found.item, data), true),
            ItemKind::Grievous => ("重伤".to_string(), true),
            ItemKind::Completed => (item_spoken(found.item, data), enemy),
        };
        if p.riot_id == game.me {
            allies.insert(0, ("你".into(), what, voiced));
        } else if enemy {
            enemies.push((spoken(p, data), what, voiced));
        } else {
            allies.push((format!("我方{}", spoken(p, data)), what, voiced));
        }
    }
    if enemies.is_empty() && allies.is_empty() {
        return None;
    }
    let cells = item_cells(&enemies, &allies);
    let heard = |found: &[Found]| -> Vec<Found> { found.iter().filter(|f| f.2).cloned().collect() };
    let voice = item_voice(&heard(&enemies), &heard(&allies));
    Some(line_push(PUSH_ENEMY_ITEM, key, cells, voice))
}

/// 记下的召唤师技能里，上一份和这一份之间转好的（`prev < 好的时间 <= 现在`）。峡谷里按分路叫（“中单闪现好了”），
/// 别的模式按英雄。每条推送带同一刻的 `lol.spell_ready`。
fn spells_ready(
    prev: f64,
    game: &LiveGame,
    spells: &[SpellUse],
    game_id: i64,
) -> Vec<(Push, events::Fact)> {
    spells
        .iter()
        .filter(|u| prev < u.ready_at && u.ready_at <= game.time)
        .map(|u| {
            let player = game
                .players
                .iter()
                .find(|p| p.alias.eq_ignore_ascii_case(&u.alias));
            let who = player
                .filter(|_| is_rift(game))
                .and_then(|p| position_name(&p.position))
                .map(str::to_string)
                .unwrap_or_else(|| u.champion.clone());
            let spell = &u.spell;
            let push = line_push(
                PUSH_SPELL_READY,
                format!(
                    "spell:{game_id}:{}:{spell}:{}",
                    u.alias,
                    u.ready_at.round() as i64
                ),
                vec![
                    cell(format!("{who}{spell}"), Some(PushTone::Ok)),
                    cell("好了", None),
                ],
                vec![
                    format!("{who}{spell}好了"),
                    format!("{who}的{spell}好了"),
                    format!("{who}{spell}转好了"),
                ],
            );
            (push, events::spell_ready_event(u, game))
        })
        .collect()
}

/// 峡谷资源：现在在“刷新前 30 秒”到刷新之间的（同一次刷新只说一次由 [`Alerts`] 按 key 管）。不只看上一份和这一份
/// 之间跨没跨过：刚连上、一轮慢了也照说——说的是几点刷（“小龙 12 分 30 秒刷新”），不是“30 秒后”，宿主晚一点说、
/// 气泡和聊天里留着也不会错。
fn objectives(game: &LiveGame, spawns: &[(Objective, f64)], game_id: i64) -> Vec<Push> {
    spawns
        .iter()
        .copied()
        .filter(|(_, at)| at - OBJECTIVE_LEAD <= game.time && game.time < *at)
        .map(|(objective, at)| {
            let name = objective.name();
            let when = spoken_clock(at);
            line_push(
                PUSH_OBJECTIVE,
                format!(
                    "objective:{game_id}:{}:{}",
                    objective.id(),
                    at.round() as i64
                ),
                vec![
                    cell(name, Some(PushTone::Ok)),
                    cell(format!("{} 刷新", crate::client::clock(at)), None),
                ],
                vec![
                    format!("{name} {when}刷新"),
                    format!("{when}刷{name}"),
                    format!("{name}快刷了，{when}"),
                ],
            )
        })
        .collect()
}

/// 阵亡那张卡片的数据（页面 `ui://kotone/lol/enemy-build`）：第几次阵亡、几点、几秒复活；我自己；对面每个人
/// `{champion, level, kills, deaths, assists, gold, items: [{id, name, icon, new}], hidden}`，按装备总价从高到低
/// （一样多按击杀）。`new`：上次阵亡以后新出的（第一次阵亡不标）。只放数字和装备，不评价谁。
pub fn death_card(
    game: &LiveGame,
    data: Option<&GameData>,
    deaths: u32,
    before: Option<&HashMap<String, Vec<i64>>>,
) -> Value {
    let rows = events::enemy_rows(game, data, before);
    let me = game.me();
    json!({
        "deaths": deaths,
        "at": crate::client::clock(game.time),
        "respawn": me.map(|p| p.respawn.max(0.0).round() as i64).unwrap_or(0),
        "me": events::my_row(game, data),
        "enemies": rows,
        "goldKnown": events::gold_known(data),
    })
}

fn pushed(push: &Push, result: Result<PushOutcome, String>) {
    if let Err(e) = result {
        log::log(&format!("lol: 推送「{}」发不出去：{e}", push.trigger));
    }
}

impl LolPlugin {
    /// 后台每一轮（客户端开着时）：对局里（局内接口有游戏时间）看一眼有什么要提醒的、要报的阵亡、等级和装备事件；
    /// 不在对局里时清掉这局的记录。
    pub(crate) fn live_alerts(
        &self,
        host: &std::sync::Arc<dyn Host>,
        phase: &str,
        live: Option<&LiveGame>,
    ) {
        let Some(game) = live.filter(|g| g.time > 0.0 && crate::client::in_game_phase(phase))
        else {
            // 换局、回到房间：从头来，排着没发的局内事件也清掉（[`crate::pacer`]）
            self.clear_live_alerts();
            return;
        };
        let data = self.loaded_data();
        let spells = self.spell_uses();
        let game_id = self.current_game_id().unwrap_or(0);
        let queue = self.current_queue();
        let out =
            self.pushes
                .lock()
                .unwrap()
                .alerts
                .step(game_id, queue, game, data.as_deref(), &spells);
        let events = out
            .events
            .into_iter()
            .map(|(kind, data, time)| super::Paced::live(kind, data, time))
            .collect();
        self.emit_paced(host, events);
        for push in out.pushes {
            let result = host.push(push.clone());
            pushed(&push, result);
        }
    }
}

/// 测试数据（录的海斗、拼的峡谷）：本插件的测试和外壳的总线回放（`test-support`）共用。
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod testdata;
#[cfg(test)]
pub(crate) mod tests;
