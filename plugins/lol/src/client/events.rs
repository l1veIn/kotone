//! 局内接口的事件列表 → 游戏事件（ADR 036 的 `lol.*`），以及客户端阶段 → 所有游戏共用的阶段。
//!
//! - 只报新的（`EventID` 比上次大的）；`team` 是相对玩家的 `ally` / `enemy`；
//! - 塔和水晶按建筑名里的 `T1` / `T2` 判断是谁推的（小兵推的塔没有英雄）；
//! - `data` 里只放英雄名，不放玩家名（别人起的名字不进自动化的入参）。
//! - **等级、装备**（ADR 043 B 轮；ADR 068 第 8a 期起和推送“关键等级”“出成装了”是同一个判断，[`Judge`]）：局内接口的事件
//!   列表里没有，比前后两份局内数据得出（[`Roster`]、[`changes`]）。等级——自己每升一级都报，对面到 6、11、16 级（大招升级的
//!   那几级）报，双方谁到了关键等级（[`Judge::levels`]：6 级的你、远距离大招 [`LONG_ULTS`]、对线对手；[`POWER_SPIKES`]）也报，
//!   带 `spike`；装备——双方谁出了一件成装（[`completed`]）、关键装备（[`KEY_ITEMS`]）、身上第一次有了带重伤的（[`GRIEVOUS`]，
//!   小件也算），带 `kind`；同一个人同一件只报一次，刚连上时身上已经有的、佛耶戈附身时的不算。第一次看到这局时只记下当时的
//!   样子，之前的不补。
//! - **技能转好、资源快刷、对面阵亡**（ADR 068 第 8a 期，[`spell_ready_event`]、[`objective_soon_event`]、
//!   [`enemies_down_event`]）：只放事实（谁、哪个技能、几点；哪种资源、几点刷、还有几秒；几个、最快几秒复活），说法归自动化。
//! - **阵亡、复活**（ADR 046 D6、D7，[`death_events`]）：也是比前后两份局内数据，`isDead` 由假变真的每个人报一件
//!   `lol.death`（两边都报），同一段时间里这个人的 `ChampionKill` 补上击杀者；“我阵亡了 / 我复活了”由同一处报。

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use crate::client::gamedata::GameData;
use crate::client::live::{LiveEvent, LiveGame, LiveItem, LivePlayer};
use crate::client::spells::SpellUse;

/// 客户端阶段（`/lol-gameflow/v1/gameflow-phase`）→ 所有游戏共用的阶段（ADR 036 D3）。
/// `live_ready` = 局内接口已经有数据（游戏时间 > 0），这时才算“对局中”，之前是“加载”。
pub fn generic_phase(native: &str, live_ready: bool) -> &'static str {
    match native {
        "Matchmaking" | "ReadyCheck" => "queue",
        "ChampSelect" => "pre_match",
        "GameStart" | "InProgress" | "Reconnect" => {
            if live_ready {
                "in_match"
            } else {
                "loading"
            }
        }
        "WaitingForStats" | "PreEndOfGame" | "EndOfGame" => "post_match",
        _ => "menu",
    }
}

/// 一件新的事：（`EventID`，类型，数据，游戏时间）。
pub type NewEvent = (i64, &'static str, Map<String, Value>, f64);

/// 比两份局内数据报的一件事：类型、数据、游戏时间（ADR 068 第 8a 期起和推送同一帧，见 `pushes/alerts.rs`）。
pub type Fact = (&'static str, Map<String, Value>, f64);

fn s<'a>(e: &'a Value, key: &str) -> &'a str {
    e.get(key).and_then(Value::as_str).unwrap_or("")
}

/// 这个名字（玩家名；隐藏了身份的人是 `summonerName`，[`LiveGame::find`]）的英雄和是哪边。
fn who(game: &LiveGame, name: &str) -> (String, &'static str) {
    let team = match game.is_ally_name(name) {
        Some(true) => "ally",
        Some(false) => "enemy",
        None => "",
    };
    let champion = game
        .find(name)
        .map(|p| p.champion.clone())
        .unwrap_or_default();
    (champion, team)
}

/// 建筑名里的 `T1`（ORDER）/ `T2`（CHAOS）→ 推掉它的是哪边。
fn structure_destroyer(game: &LiveGame, structure: &str) -> &'static str {
    let owner = if structure.contains("_T1_") {
        "ORDER"
    } else if structure.contains("_T2_") {
        "CHAOS"
    } else {
        return "";
    };
    match game.my_team() {
        "" => "",
        mine if mine == owner => "enemy",
        _ => "ally",
    }
}

fn team_side(game: &LiveGame, team: &str) -> &'static str {
    match game.my_team() {
        "" => "",
        mine if mine.eq_ignore_ascii_case(team) => "ally",
        _ if team.is_empty() => "",
        _ => "enemy",
    }
}

fn dragon(kind: &str) -> String {
    kind.to_ascii_lowercase()
}

fn object(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

/// `allgamedata` 里 `EventID` 大于 `after` 的事 → 游戏事件（旧的在前）。认不出的跳过。
pub fn new_events(all_game_data: &Value, game: &LiveGame, after: i64) -> Vec<NewEvent> {
    let Some(list) = all_game_data
        .get("events")
        .and_then(|e| e.get("Events"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in list {
        let id = e.get("EventID").and_then(Value::as_i64).unwrap_or(-1);
        if id <= after {
            continue;
        }
        let time = e.get("EventTime").and_then(Value::as_f64).unwrap_or(0.0);
        let stolen = s(e, "Stolen").eq_ignore_ascii_case("true");
        let (killer, team) = who(game, s(e, "KillerName"));
        let found: Option<(&'static str, Value)> = match s(e, "EventName") {
            "FirstBlood" => {
                let (champion, team) = who(game, s(e, "Recipient"));
                Some(("lol.first_blood", json!({"team": team, "killer": champion})))
            }
            "DragonKill" => Some((
                "lol.dragon_kill",
                json!({"team": team, "dragon": dragon(s(e, "DragonType")),
                    "dragonName": crate::client::text::dragon(s(e, "DragonType")), "stolen": stolen}),
            )),
            "HeraldKill" => Some(("lol.herald_kill", json!({"team": team, "stolen": stolen}))),
            "BaronKill" => Some(("lol.baron_kill", json!({"team": team, "stolen": stolen}))),
            "TurretKilled" => Some((
                "lol.turret_killed",
                json!({"team": structure_destroyer(game, s(e, "TurretKilled"))}),
            )),
            "InhibKilled" => Some((
                "lol.inhib_killed",
                json!({"team": structure_destroyer(game, s(e, "InhibKilled"))}),
            )),
            "Ace" => Some((
                "lol.ace",
                json!({"team": team_side(game, s(e, "AcingTeam"))}),
            )),
            "Multikill" => {
                let count = e.get("KillStreak").and_then(Value::as_i64).unwrap_or(0);
                (count >= 3).then(|| {
                    (
                        "lol.multikill",
                        json!({"team": team, "killer": killer, "count": count}),
                    )
                })
            }
            _ => None,
        };
        if let Some((kind, data)) = found {
            out.push((id, kind, object(data), time));
        }
    }
    out
}

/// 最新的 `EventID`（第一次连上时用它当起点，之前发生的不补）。
pub fn last_event_id(all_game_data: &Value) -> i64 {
    all_game_data
        .get("events")
        .and_then(|e| e.get("Events"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("EventID").and_then(Value::as_i64))
        .max()
        .unwrap_or(-1)
}

// ---------- 等级、装备：比前后两份局内数据 ----------

/// 一个人上一份数据里的样子。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    pub level: i64,
    pub dead: bool,
    /// 还要几秒复活（死着时；“对面阵亡”的提醒只数复活得慢的）。
    pub respawn: f64,
    /// 身上装备的 id（原样，海斗的 `22xxxx` 这类也照原样）。
    pub items: Vec<i64>,
}

/// 上一份局内数据里每个人的样子（按 [`LivePlayer::key`] 认人）和游戏时间。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Roster {
    pub time: f64,
    pub players: HashMap<String, Seen>,
}

impl Roster {
    pub fn of(game: &LiveGame) -> Self {
        Self {
            time: game.time,
            players: game
                .players
                .iter()
                .map(|p| {
                    (
                        p.key(),
                        Seen {
                            level: p.level,
                            dead: p.dead,
                            respawn: p.respawn,
                            items: p.items.iter().map(|i| i.id).collect(),
                        },
                    )
                })
                .collect(),
        }
    }
}

/// 升了级：上一份是几级。
#[derive(Debug, Clone)]
pub struct LevelUp<'a> {
    pub player: &'a LivePlayer,
    pub from: i64,
}

/// 身上多了一件（上一份没有这个 id）。
#[derive(Debug, Clone)]
pub struct Bought<'a> {
    pub player: &'a LivePlayer,
    pub item: &'a LiveItem,
}

/// 两份数据之间变了什么。上一份里没有的人（刚连上、换了人）不算。
#[derive(Debug, Clone, Default)]
pub struct Changes<'a> {
    pub levels: Vec<LevelUp<'a>>,
    pub items: Vec<Bought<'a>>,
}

pub fn changes<'a>(before: &Roster, game: &'a LiveGame) -> Changes<'a> {
    let mut out = Changes::default();
    for player in &game.players {
        let Some(seen) = before.players.get(&player.key()) else {
            continue;
        };
        if player.level > seen.level {
            out.levels.push(LevelUp {
                player,
                from: seen.level,
            });
        }
        let mut had: HashSet<i64> = seen.items.iter().copied().collect();
        for item in &player.items {
            if item.id > 0 && had.insert(item.id) {
                out.items.push(Bought { player, item });
            }
        }
    }
    out
}

/// 对面到了这几级才报等级事件（大招升级的那几级）。
pub const LEVEL_MARKS: [i64; 3] = [6, 11, 16];

/// 海斗、大乱斗、斗魂竞技场的装备 id 是峡谷装备前面加两位（`223157` 是海斗的中娅沙漏）：取后四位。
pub fn base_item(id: i64) -> i64 {
    if id >= 100_000 {
        id % 10_000
    } else {
        id
    }
}

/// 与 [`KEY_ITEMS`] 同一张表的 id。关键装备里水银饰带（3140）是小件。
pub const KEY_ITEM_IDS: [i64; 7] = [3026, 3157, 3140, 3139, 6035, 3102, 6695];

/// 客户端资料缺失时才用。按 `v1/items.json` 核对 active=true、总价至少 2000、to 为空。
const ACTIVE_COMPLETED_ITEMS: &[i64] = &[
    2065, 3107, 3190, 3222, // 舒瑞娅、救赎、鸟盾、米凯尔
    3074, 3748, 6698, // 贪欲、巨型、亵渎九头蛇
    3139, 6035, 3157, // 水银弯刀、密银黎明、中娅
    3142, 3143, 3146, 3152, // 幽梦、兰顿、科技枪、火箭腰带
];

/// 装备有可手动使用的效果，不代表冷却已好。先查当前模式的装备，再查普通版，不能用名字或描述猜。
fn has_active(id: i64, data: Option<&GameData>) -> bool {
    let base = base_item(id);
    data.and_then(|d| d.item_active.get(&id).or_else(|| d.item_active.get(&base)))
        .copied()
        .unwrap_or_else(|| base == 3140 || ACTIVE_COMPLETED_ITEMS.contains(&base))
}

/// 这件算不算成装（不再合成别的、总价 2000 以上）。有主动效果本身不会产生额外的出装事件。
pub fn completed(id: i64, data: Option<&GameData>) -> bool {
    let base = base_item(id);
    match data.filter(|d| !d.completed_items.is_empty()) {
        Some(d) => d.completed_items.contains(&id) || d.completed_items.contains(&base),
        None => base != 3140 && KEY_ITEM_IDS.contains(&base),
    }
}

/// 事件里的分路（`position`）：峡谷（局内接口的 `gameMode` 是 `CLASSIC`）照局内接口；别的地图（大乱斗、海斗、斗魂竞技场……）
/// 一律 `NONE`——拼的、录的数据里有时带着峡谷的分路，叫“中单”就错了（第 4 步 8b-1 审查：以前的推送按模式判断）。
pub fn position_of<'a>(game: &LiveGame, player: &'a LivePlayer) -> &'a str {
    if game.mode.eq_ignore_ascii_case("CLASSIC") {
        &player.position
    } else {
        "NONE"
    }
}

fn side_of(game: &LiveGame, player: &LivePlayer) -> &'static str {
    if player.team == game.my_team() {
        "ally"
    } else {
        "enemy"
    }
}

// ---------- 关键等级、关键装备：推送和事件同一个判断（ADR 068 第 8a 期） ----------

/// 全图或远距离大招的英雄（英文 id，玩家的叫法）。讨论记录第二节点名的卡牌、梦魇、潘森、慎、死歌、加里奥、寒冰、
/// 金克丝、EZ、德莱文、赛娜，加上同样是全图 / 远距离的几个。叫法是国服玩家常用的外号（事件里的 `championNickname`）。
pub const LONG_ULTS: &[(&str, &str)] = &[
    ("TwistedFate", "卡牌"),
    ("Nocturne", "梦魇"),
    ("Pantheon", "潘森"),
    ("Shen", "慎"),
    ("Karthus", "死歌"),
    ("Galio", "加里奥"),
    ("Ashe", "寒冰"),
    ("Jinx", "金克丝"),
    ("Ezreal", "EZ"),
    ("Draven", "德莱文"),
    ("Senna", "赛娜"),
    ("Soraka", "星妈"),
    ("Gangplank", "船长"),
    ("Ziggs", "炸弹人"),
    ("Xerath", "泽拉斯"),
    ("Jhin", "烬"),
    ("Caitlyn", "女警"),
    ("Taliyah", "岩雀"),
    ("Ryze", "瑞兹"),
    ("RekSai", "挖掘机"),
    ("Quinn", "奎因"),
    ("Sion", "塞恩"),
    ("Smolder", "斯莫德"),
];

/// 关键等级（英文 id，玩家的叫法，几级）：到这一级强一大截的英雄，双方谁到了都算，每个人每个等级一次
/// （2026-11-28 玩家点名：卡萨丁、天使、蒙多 16 级，船长 13 级）。6 级另有规矩（你、[`LONG_ULTS`]、对线对手），
/// 不用写在这里。玩家要再加英雄（“某某到几级也报一下”）就往这里加一行；英文 id 对客户端的英雄资料
/// （`champion-summary.json` 的 `alias`）。
pub const POWER_SPIKES: &[(&str, &str, i64)] = &[
    ("Kassadin", "卡萨丁", 16),
    ("Kayle", "天使", 16),
    ("DrMundo", "蒙多", 16),
    ("Gangplank", "船长", 13),
];

/// 关键装备（装备 id 的后四位，玩家的叫法）：复活甲、中娅、水银（饰带、弯刀、密银黎明都带净化）、女妖、
/// 巨蛇之牙（破护盾）。出了就算，不管你玩什么英雄。
pub const KEY_ITEMS: &[(i64, &str)] = &[
    (3026, "复活甲"),
    (3157, "中娅"),
    (3140, "水银"),
    (3139, "水银弯刀"),
    (6035, "密银黎明"),
    (3102, "女妖"),
    (6695, "巨蛇之牙"),
];

/// 装备的玩家叫法（后四位 → 叫法，事件里的 `itemShort`），没有的用客户端里的名字。只放国服玩家都这么叫、不会听错的；
/// 2026-11-28 对过客户端的装备资料（2026-11-23 录的 `items.json`）：都是成装（总价 2000 以上、不再合成别的）。
/// [`KEY_ITEMS`] 里的不在这里（用那边的叫法）。
pub const SHORT_ITEMS: &[(i64, &str)] = &[
    (3031, "无尽"),     // 无尽之刃
    (3089, "帽子"),     // 灭世者的死亡之帽
    (3072, "饮血"),     // 饮血剑
    (3153, "破败"),     // 破败王者之刃
    (3078, "三相"),     // 三相之力
    (6655, "卢登"),     // 卢登的回声
    (3143, "兰顿"),     // 兰顿之兆
    (3068, "日炎"),     // 日炎圣盾
    (3071, "黑切"),     // 黑色切割者
    (3193, "石像鬼"),   // 石像鬼石板甲
    (3065, "振奋"),     // 振奋盔甲
    (6662, "冰拳"),     // 冰脉护手
    (3135, "虚空"),     // 虚空之杖
    (3083, "狂徒"),     // 狂徒铠甲
    (3110, "冰心"),     // 冰霜之心
    (3742, "板甲"),     // 亡者的板甲
    (3075, "反甲"),     // 荆棘之甲
    (3165, "莫雷洛"),   // 莫雷洛秘典
    (6609, "链锯剑"),   // 炼金朋克链锯剑
    (3124, "鬼索"),     // 鬼索的狂暴之刃
    (3115, "纳什"),     // 纳什之牙
    (3156, "饮魔刀"),   // 玛莫提乌斯之噬
    (3053, "血手"),     // 斯特拉克的挑战护手
    (3036, "大米"),     // 旧脚本按 itemShort 匹配，保留事件值。出装提醒在自带脚本中改称“多米尼克”。
    (3046, "幻影"),     // 幻影之舞
    (3094, "火炮"),     // 疾射火炮
    (3085, "飓风"),     // 卢安娜的飓风
    (3100, "巫妖"),     // 巫妖之祸
    (3003, "大天使"),   // 大天使之杖
    (3142, "幽梦"),     // 幽梦之灵
    (3087, "电刀"),     // 斯塔缇克电刃
    (3190, "鸟盾"),     // 钢铁烈阳之匣
    (3152, "火箭腰带"), // 海克斯科技火箭腰带
    (3146, "科技枪"),   // 海克斯科技枪刃
    (3116, "冰杖"),     // 瑞莱的冰晶节杖
    (3748, "巨九"),     // 巨型九头蛇
    (3074, "九头蛇"),   // 贪欲九头蛇
    (6672, "海妖"),     // 海妖杀手
    (6673, "盾弓"),     // 不朽盾弓
    (6653, "兰德里"),   // 兰德里的折磨
    (4633, "裂隙"),     // 裂隙制造者
    (6665, "贾修"),     // 千变者贾修
    (6694, "赛瑞尔达"), // 赛瑞尔达的怨恨
];

/// 带重伤的装备（后四位）：死刑宣告、凡性的提醒、炼金朋克链锯剑、湮灭宝珠、莫雷洛秘典、炼金科技纯化器（已经不在商店里，
/// 留着不碍事）、棘刺背心、荆棘之甲。2026-11-27 对过客户端的装备资料（2026-11-23 录的 `items.json`，863 件）：说明里
/// 写着重伤的就这 8 件，海斗、斗魂竞技场的是同一件前面多两位（[`base_item`]）。
pub const GRIEVOUS: &[i64] = &[3123, 3033, 6609, 3916, 3165, 3011, 3076, 3075];

/// 峡谷的分路（局内接口的 `position`；大乱斗、海斗是 `NONE`）。
pub const LANES: [&str; 5] = ["TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY"];

/// 是不是峡谷的一个分路。
pub fn is_lane(position: &str) -> bool {
    LANES.iter().any(|lane| lane.eq_ignore_ascii_case(position))
}

/// 峡谷里你的对线对手（同一个分路的对面那个人）。
pub fn lane_opponent(game: &LiveGame) -> Option<&LivePlayer> {
    let mine = game.me()?.position.clone();
    if !is_lane(&mine) {
        return None;
    }
    game.enemies()
        .find(|p| p.position.eq_ignore_ascii_case(&mine))
}

/// 是不是全图 / 远距离大招的英雄（[`LONG_ULTS`]）。
pub fn long_ult(alias: &str) -> bool {
    LONG_ULTS.iter().any(|(a, _)| a.eq_ignore_ascii_case(alias))
}

/// 玩家对这个英雄的叫法（[`LONG_ULTS`]、[`POWER_SPIKES`] 里的外号）；没有时 None。
pub fn nickname(alias: &str) -> Option<&'static str> {
    LONG_ULTS
        .iter()
        .find(|(a, _)| a.eq_ignore_ascii_case(alias))
        .map(|(_, name)| *name)
        .or_else(|| {
            POWER_SPIKES
                .iter()
                .find(|(a, _, _)| a.eq_ignore_ascii_case(alias))
                .map(|(_, name, _)| *name)
        })
}

/// 玩家对这件装备的叫法（[`KEY_ITEMS`]、[`SHORT_ITEMS`]，按后四位）；没有时 None。
pub fn item_short(id: i64) -> Option<&'static str> {
    let base = base_item(id);
    KEY_ITEMS
        .iter()
        .chain(SHORT_ITEMS)
        .find(|(i, _)| *i == base)
        .map(|(_, name)| *name)
}

/// 出了的是哪种（`lol.item` 的 `kind`，锚点“成装提醒”的成装 / 关键 / 重伤）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// 一件新的成装（[`completed`]）。
    Completed,
    /// 关键装备（[`KEY_ITEMS`]）。
    Key,
    /// 身上第一次有了带重伤的装备（[`GRIEVOUS`]，小件也算）。
    Grievous,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Completed => "completed",
            ItemKind::Key => "key",
            ItemKind::Grievous => "grievous",
        }
    }
}

/// 一个人升了级：这一次新到的关键等级（`levels`，同一个人同一级只算一次；空的 = 不是关键等级），是不是你的对线对手、
/// 远距离大招的英雄。
#[derive(Debug, Clone)]
pub struct KeyLevel<'a> {
    pub player: &'a LivePlayer,
    pub from: i64,
    pub levels: Vec<i64>,
    pub lane: bool,
    pub long: bool,
}

/// 一个人出了一件要说的装备（哪种）。
#[derive(Debug, Clone)]
pub struct NewItem<'a> {
    pub player: &'a LivePlayer,
    pub item: &'a LiveItem,
    pub kind: ItemKind,
    /// 这个人这局的第一件成装。和 kind 独立，第一件也可能带重伤或属于关键装备。
    pub first_completed: bool,
}

/// 这局判断过什么（一局一份，[`crate`] 里对局中的提醒那一处拿着）：每个人第一次看到时的样子、到过的关键等级、说过的装备。
/// 推送“关键等级”“出成装了”和事件 `lol.level`、`lol.item` 都从这里来：同一份前后数据、同一次判断、同一帧（ADR 068 第 8a 期）。
#[derive(Debug, Default)]
pub struct Judge {
    /// 每个人这局第一次看到时的样子（[`LivePlayer::key`]）：阵亡事件里的英雄名按它（佛耶戈附身时还是佛耶戈）。
    first_seen: HashMap<String, LivePlayer>,
    /// 到过的关键等级（`<人>:<几级>`，人是 [`LivePlayer::key`]）。
    level_said: HashSet<String>,
    /// 说过的、或者早就在身上的装备（`<人>:<装备后四位>`，重伤是 `<人>:grievous`）：同一个人同一件只算一次，刚连上时
    /// 身上已经有的不算（[`Judge::remember_items`]）。
    item_said: HashSet<String>,
    /// 曾经有过成装的人。卖掉成装、切换提醒范围都不重置。
    completed_players: HashSet<String>,
}

impl Judge {
    /// 每一份局内数据先看一眼：第一次看到的人记下样子。
    pub fn see(&mut self, game: &LiveGame) {
        for p in &game.players {
            self.first_seen.entry(p.key()).or_insert_with(|| p.clone());
        }
    }

    pub fn first_seen(&self) -> &HashMap<String, LivePlayer> {
        &self.first_seen
    }

    /// 这个人现在是不是佛耶戈附身成了别人（英雄和这局第一次看到时不一样）：附身时身上是被附身那个人的装备，附身完又变回来，
    /// 都不算他出了装备。
    pub fn possessing(&self, p: &LivePlayer) -> bool {
        self.first_seen
            .get(&p.key())
            .is_some_and(|first| !first.alias.eq_ignore_ascii_case(&p.alias))
    }

    /// 每个人现在身上的装备都记成“说过了”（附身时的不记）：刚连上时身上已经有的、卖了又买回来的，都不再算。
    pub fn remember_items(&mut self, game: &LiveGame, data: Option<&GameData>) {
        for p in &game.players {
            if self.possessing(p) {
                continue;
            }
            let key = p.key();
            if !self.completed_players.contains(&key)
                && p.items.iter().any(|i| completed(i.id, data))
            {
                self.completed_players.insert(key.clone());
            }
            for item in p.items.iter().filter(|i| i.id > 0) {
                self.item_said
                    .insert(format!("{key}:{}", base_item(item.id)));
            }
        }
    }

    /// 升了级的人和这一次新到的关键等级：你、双方远距离大招的英雄和你的对线对手到 6 级；双方 [`POWER_SPIKES`] 里的英雄
    /// 到他们那一级。看不出自己在哪边（观战）时一个都不给；看不出在哪边的人不算。
    pub fn levels<'a>(&mut self, changes: &Changes<'a>, game: &'a LiveGame) -> Vec<KeyLevel<'a>> {
        if game.my_team().is_empty() {
            return Vec::new();
        }
        let opponent = lane_opponent(game).map(LivePlayer::key);
        let mut out = Vec::new();
        for up in &changes.levels {
            let p = up.player;
            if p.team.is_empty() {
                continue;
            }
            let crossed = |level: i64| up.from < level && p.level >= level;
            let is_me = p.riot_id == game.me;
            let long = long_ult(&p.alias);
            let player_key = p.key();
            let lane = opponent.as_deref() == Some(player_key.as_str());
            let mut levels = Vec::new();
            if crossed(6) && (is_me || long || lane) {
                levels.push(6);
            }
            levels.extend(
                POWER_SPIKES
                    .iter()
                    .filter(|(alias, _, level)| {
                        alias.eq_ignore_ascii_case(&p.alias) && *level != 6 && crossed(*level)
                    })
                    .map(|(_, _, level)| *level),
            );
            levels.retain(|level| self.level_said.insert(format!("{player_key}:{level}")));
            out.push(KeyLevel {
                player: p,
                from: up.from,
                levels,
                lane,
                long,
            });
        }
        out
    }

    /// 谁出了要说的装备：关键装备（每个人每件一次）、身上第一次有了重伤（上一份身上已经有一件的——小件合成大件、刚连上时
    /// 就有——不算第一次，是成装的照成装算）、一件新的成装。附身时的不算；看不出自己在哪边（观战）时一个都不给。
    pub fn items<'a>(
        &mut self,
        before: &Roster,
        changes: &Changes<'a>,
        game: &LiveGame,
        data: Option<&GameData>,
    ) -> Vec<NewItem<'a>> {
        if game.my_team().is_empty() {
            return Vec::new();
        }
        let grievous = |items: &[i64]| items.iter().any(|i| GRIEVOUS.contains(&base_item(*i)));
        let mut out = Vec::new();
        for bought in &changes.items {
            let p = bought.player;
            if p.team.is_empty() || self.possessing(p) {
                continue;
            }
            let base = base_item(bought.item.id);
            let said = format!("{}:{base}", p.key());
            let kind = if KEY_ITEMS.iter().any(|(id, _)| *id == base) {
                self.item_said.insert(said).then_some(ItemKind::Key)
            } else {
                let first_grievous = GRIEVOUS.contains(&base) && {
                    let had = before
                        .players
                        .get(&p.key())
                        .is_some_and(|s| grievous(&s.items));
                    self.item_said.insert(format!("{}:grievous", p.key())) && !had
                };
                let new = self.item_said.insert(said);
                if first_grievous {
                    Some(ItemKind::Grievous)
                } else if new && completed(bought.item.id, data) {
                    Some(ItemKind::Completed)
                } else {
                    None
                }
            };
            if let Some(kind) = kind {
                // 一次轮询可能发现同一个人买了多件，按装备栏顺序只标一件。
                let first_completed = completed(bought.item.id, data)
                    && self.completed_players.insert(p.key())
                    && !before
                        .players
                        .get(&p.key())
                        .is_some_and(|s| s.items.iter().any(|id| completed(*id, data)));
                out.push(NewItem {
                    player: p,
                    item: bought.item,
                    kind,
                    first_completed,
                });
            }
        }
        out
    }
}

/// 同一次判断（同一份局内数据）出来的事件带的 `frame`：这一份的游戏时间取整（秒），和推送的 key 最后那一段一样
/// （`enemy-ult:<对局>:<frame>`）。推送把同一帧的几件并成一行，事件一人一件：8b 的自动化、回放按它把同一帧的放在一起比。
pub fn frame_of(game: &LiveGame) -> i64 {
    game.time.round() as i64
}

/// 升了级、出了装备 → 游戏事件（类型，数据，游戏时间）（见模块说明）。`levels`、`items` 是 [`Judge::levels`]、
/// [`Judge::items`] 这一份的判断（和推送用的同一份）。
///
/// - `lol.level`：自己、对面每升一级都报；我方别人只在到了关键等级时报。`spike`：`ult` 6 级有大招，`power` 到了
///   [`POWER_SPIKES`] 那一级，别的是空的；`levelMark`：这一次跨过了 6 / 11 / 16 级（第 8a 期以前对面只报这几级——旧的
///   范围是 `me` 或者“对面且 `levelMark`”）。
/// - `lol.item`：[`Judge::items`] 给的每一件（`kind`）；`completed`：是不是成装（第 8a 期以前只报成装、只报对面和自己——
///   旧的范围是 `completed` 且“`me` 或对面”）。
pub fn roster_events(
    levels: &[KeyLevel],
    items: &[NewItem],
    game: &LiveGame,
    data: Option<&GameData>,
) -> Vec<Fact> {
    let me = game.me().map(LivePlayer::key);
    let mine = |p: &LivePlayer| me.as_deref() == Some(p.key().as_str());
    let enemy = |p: &LivePlayer| !game.my_team().is_empty() && p.team != game.my_team();
    let champion = |p: &LivePlayer| crate::client::text::champion_names(p, data).1;
    let mut out = Vec::new();
    for up in levels {
        let p = up.player;
        let reached = LEVEL_MARKS
            .iter()
            .any(|mark| up.from < *mark && p.level >= *mark);
        if mine(p) || enemy(p) || !up.levels.is_empty() {
            let spike = if up.levels.contains(&6) {
                "ult"
            } else if up.levels.is_empty() {
                ""
            } else {
                "power"
            };
            out.push((
                "lol.level",
                object(json!({"team": side_of(game, p), "champion": champion(p),
                    "level": p.level, "me": mine(p), "spike": spike, "levelMark": reached,
                    "laneOpponent": up.lane, "longUlt": up.long, "alias": p.alias,
                    "championNickname": nickname(&p.alias).unwrap_or(""), "position": position_of(game, p),
                    "frame": frame_of(game)})),
                game.time,
            ));
        }
    }
    for found in items {
        let p = found.player;
        // 名字：局内数据没写时查游戏数据（海斗、斗魂竞技场的那一件查不到就查原来那一件，和以前的推送一样；8b-1 补的）
        let name = if found.item.name.trim().is_empty() {
            data.and_then(|d| {
                d.items
                    .get(&found.item.id)
                    .or_else(|| d.items.get(&base_item(found.item.id)))
            })
            .cloned()
            .unwrap_or_default()
        } else {
            found.item.name.clone()
        };
        out.push((
            "lol.item",
            object(json!({"team": side_of(game, p), "champion": champion(p),
                "itemId": found.item.id, "item": name, "me": mine(p), "kind": found.kind.as_str(),
                "completed": completed(found.item.id, data), "firstCompleted": found.first_completed,
                "hasActive": has_active(found.item.id, data),
                "itemShort": item_short(found.item.id).unwrap_or(""), "alias": p.alias,
                "championNickname": nickname(&p.alias).unwrap_or(""), "frame": frame_of(game)})),
            game.time,
        ));
    }
    out
}

// ---------- 技能转好、资源快刷、对面阵亡（ADR 068 第 8a 期；和推送同一个判断，在对局中的提醒那一处报） ----------

/// 记下的召唤师技能转好了（`lol.spell_ready`）：谁（哪边、英雄、英文 id、分路）、哪个技能、几点交的、几点好的。
pub fn spell_ready_event(used: &SpellUse, game: &LiveGame) -> Fact {
    let player = game
        .players
        .iter()
        .find(|p| p.alias.eq_ignore_ascii_case(&used.alias));
    let me = game.me().map(LivePlayer::key);
    (
        "lol.spell_ready",
        object(json!({
            "team": player.map(|p| side_of(game, p)).unwrap_or(""),
            "champion": used.champion,
            "alias": used.alias,
            "position": player.map(|p| position_of(game, p)).unwrap_or(""),
            "me": player.is_some_and(|p| me.as_deref() == Some(p.key().as_str())),
            "spell": used.spell,
            "usedAt": used.used_at,
            "readyAt": used.ready_at,
            "frame": frame_of(game),
        })),
        game.time,
    )
}

/// 峡谷资源快刷了（`lol.objective_soon`）：哪种（`dragon` / `elder` / `grubs` / `herald` / `baron`）、几点刷（游戏时间，秒）、
/// 还有几秒、这局的编号（`game_id`，没有时 0；8b-1 审查：自动化等到提前量那一刻再用 `lol.match` 看还是不是这一局）。
pub fn objective_soon_event(objective: &str, spawn_at: f64, game: &LiveGame, game_id: i64) -> Fact {
    (
        "lol.objective_soon",
        object(json!({
            "objective": objective,
            "gameId": game_id,
            "spawnAt": spawn_at.round() as i64,
            "secondsLeft": (spawn_at - game.time).max(0.0).round() as i64,
            "frame": frame_of(game),
        })),
        game.time,
    )
}

/// 对面倒着的人数（[`enemies_down_event`]）：这一份、上一份各倒着几个，其中还要 [`DOWN_LONG`] 秒以上才复活的几个，最快的
/// 几秒复活（都算、只算久的；没有时 None）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Down {
    pub count: usize,
    pub previous: usize,
    pub long: usize,
    pub previous_long: usize,
    pub soonest: Option<f64>,
    pub soonest_long: Option<f64>,
}

/// “复活得慢”：还要几秒以上（推送“对面阵亡”只数这些——局内接口的剩余复活秒数，这时候我方才有空打大龙、推一波；复活得这么慢
/// 本身就说明是后期，不另加游戏时间的门槛；峡谷、大乱斗、海斗同一条）。
pub const DOWN_LONG: f64 = 30.0;

/// `recentMaxLongCount` 往前看几秒游戏时间（以前推送“对面阵亡”的“60 秒内只说一次”）。
pub const DOWN_RECENT: f64 = 60.0;

impl Down {
    /// 比前后两份：对面每个人死没死、还要几秒复活。看不出自己在哪边（观战）时 None。
    pub fn of(before: &Roster, game: &LiveGame) -> Option<Down> {
        if game.my_team().is_empty() {
            return None;
        }
        let mut d = Down::default();
        let min = |a: Option<f64>, b: f64| Some(a.map_or(b, |a| a.min(b)));
        for p in game.enemies() {
            if p.dead {
                d.count += 1;
                d.soonest = min(d.soonest, p.respawn);
                if p.respawn >= DOWN_LONG {
                    d.long += 1;
                    d.soonest_long = min(d.soonest_long, p.respawn);
                }
            }
            if let Some(s) = before.players.get(&p.key()).filter(|s| s.dead) {
                d.previous += 1;
                if s.respawn >= DOWN_LONG {
                    d.previous_long += 1;
                }
            }
        }
        Some(d)
    }

    /// 这一份比上一份多倒了人（倒着的多了，或者复活得慢的多了）：报一件 `lol.enemies_down`。
    pub fn more(&self) -> bool {
        self.count > self.previous || self.long > self.previous_long
    }
}

/// 对面又倒了人（`lol.enemies_down`，ADR 068 第 8a 期审查后：每多倒一个就报，门槛、间隔交给自动化）：现在倒着几个、上一份
/// 几个，其中还要 30 秒以上才复活的现在几个、上一份几个，最快的几秒复活（都算、只算久的；没有时 0）。推送“对面阵亡”是
/// `longCount` 刚到 3 个（`previousLongCount` 不到）、60 秒内只说一次，说的是 `soonestLongRespawnSeconds`。
///
/// `recent_max_long`（`recentMaxLongCount`，8b-1 审查）：这一份之前 [`DOWN_RECENT`] 秒游戏时间里（不算这一份）`longCount` 最多
/// 到过几个——自动化照它做到“一波团战说一次”（以前推送的“60 秒内只说一次”）：剩余秒数掉到 30 以下又涨回来时 `longCount` 会再
/// 跨一次门槛，看这个就不会再说。
pub fn enemies_down_event(down: &Down, game: &LiveGame, recent_max_long: usize) -> Fact {
    let secs = |s: Option<f64>| s.map_or(0, |s| s.round() as i64);
    (
        "lol.enemies_down",
        object(json!({
            "count": down.count,
            "previousCount": down.previous,
            "longCount": down.long,
            "previousLongCount": down.previous_long,
            "recentMaxLongCount": recent_max_long,
            "soonestRespawnSeconds": secs(down.soonest),
            "soonestLongRespawnSeconds": secs(down.soonest_long),
            "frame": frame_of(game),
        })),
        game.time,
    )
}

// ---------- “你阵亡时”的对面（卡片和 `lol.my_death` 同一份数据） ----------

/// 身上装备的总价（客户端的装备资料里的 `priceTotal`；没读到资料时 0）。
pub fn item_gold(p: &LivePlayer, data: Option<&GameData>) -> i64 {
    let Some(d) = data else {
        return 0;
    };
    p.items
        .iter()
        .map(|i| {
            d.item_prices
                .get(&i.id)
                .or_else(|| d.item_prices.get(&base_item(i.id)))
                .copied()
                .unwrap_or(0)
        })
        .sum()
}

/// 卡片、事件里的一个英雄：`{id, short}`。
fn champion_of(p: &LivePlayer, data: Option<&GameData>) -> Value {
    let found = data.and_then(|d| d.champion_by_alias(&p.alias));
    json!({
        "id": found.map(|c| c.id).unwrap_or(0),
        "short": crate::client::text::champion_names(p, data).1,
    })
}

/// 对面每个人 `{champion, level, kills, deaths, assists, gold, items: [{id, name, icon, new}], dead, hidden}`，按装备总价
/// 从高到低（一样多按击杀）。`new`：`before`（上次阵亡时对面每个人身上的装备）以后新出的（第一次阵亡不标）。只放数字和
/// 装备，不评价谁。阵亡那张卡片（`pushes/alerts.rs` 的 `death_card`）和 `lol.my_death` 的 `enemies` 都是它。
pub fn enemy_rows(
    game: &LiveGame,
    data: Option<&GameData>,
    before: Option<&HashMap<String, Vec<i64>>>,
) -> Vec<Value> {
    let mut enemies: Vec<&LivePlayer> = game.enemies().collect();
    enemies.sort_by(|a, b| {
        item_gold(b, data)
            .cmp(&item_gold(a, data))
            .then(b.kills.cmp(&a.kills))
            .then(a.deaths.cmp(&b.deaths))
    });
    enemies
        .iter()
        .map(|p| {
            let had = before.and_then(|b| b.get(&p.key()));
            let items: Vec<Value> = p
                .items
                .iter()
                .filter(|i| i.id > 0)
                .map(|i| {
                    let name = if i.name.is_empty() {
                        data.and_then(|d| d.items.get(&i.id)).cloned().unwrap_or_default()
                    } else {
                        i.name.clone()
                    };
                    json!({
                        "id": i.id,
                        "name": name,
                        "icon": data.and_then(|d| d.item_icons.get(&i.id)).cloned().unwrap_or_default(),
                        "new": had.is_some_and(|h| !h.contains(&i.id)),
                    })
                })
                .collect();
            json!({
                "champion": champion_of(p, data),
                "level": p.level,
                "kills": p.kills,
                "deaths": p.deaths,
                "assists": p.assists,
                "gold": item_gold(p, data),
                "items": items,
                "dead": p.dead,
                "hidden": p.hidden_identity(),
            })
        })
        .collect()
}

/// 我自己 `{champion, level, kills, deaths, assists, gold}`（阵亡那张卡片的头部、`lol.my_death` 的 `myStats`）。
pub fn my_row(game: &LiveGame, data: Option<&GameData>) -> Option<Value> {
    game.me().map(|p| {
        json!({
            "champion": champion_of(p, data),
            "level": p.level,
            "kills": p.kills,
            "deaths": p.deaths,
            "assists": p.assists,
            "gold": item_gold(p, data),
        })
    })
}

/// 装备的总价算不算得出（读到了客户端的装备资料）。
pub fn gold_known(data: Option<&GameData>) -> bool {
    data.is_some_and(|d| !d.item_prices.is_empty())
}

// ---------- 阵亡、复活：比前后两份局内数据（ADR 046 D6、D7） ----------

/// 上一份数据之前多久的 `ChampionKill` 还算这一次阵亡（同一份数据里的事件列表和 `isDead` 是一起出来的；
/// 留一点余量给两份数据的时间对不齐。复活最快也要好几秒，不会把上一次阵亡算进来）。
const KILL_SLACK: f64 = 1.0;

/// 这个人这一次阵亡的 `ChampionKill`：上一份数据以后、死的是他（[`LiveGame::find`]，隐藏了身份的人按
/// `summonerName`）的里面最晚的那件。没有时 None（接口没给，或者事件列表还没跟上）。
fn kill_of<'a>(game: &'a LiveGame, victim: &LivePlayer, after: f64) -> Option<&'a LiveEvent> {
    let key = victim.key();
    game.events
        .iter()
        .filter(|e| e.name == "ChampionKill" && e.time > after - KILL_SLACK)
        .filter(|e| game.find(&e.victim).is_some_and(|p| p.key() == key))
        .max_by(|a, b| a.time.total_cmp(&b.time))
}

/// 这局的编号、这局之前阵亡了几次（[`death_events`] 给 `lol.my_death` 的 `gameId`、`deathCount`）。
#[derive(Debug, Clone, Copy, Default)]
pub struct MyDeaths {
    /// 这局的对局 id（没有时 0）。
    pub game_id: i64,
    /// 这一次之前阵亡了几次。
    pub before: u32,
}

/// 阵亡、复活 → 游戏事件（类型，数据，游戏时间）（ADR 046 D6、D7）。和“你阵亡时”的卡片、“对面阵亡”的提醒是同一个
/// 判断：上一份数据里活着、这一份 `isDead` 的人。上一份里没有的人（刚连上、换了人）不算；中间没读到接口那段死了又
/// 复活的不补；看不出自己在哪边（观战）时什么都不报。
///
/// - `lol.death`：一人一件，按击杀时间排（没有 `ChampionKill` 的排在最后，时间算这一份的），`alliesAlive`、
///   `enemiesAlive`、`meAlive` 是“这一个死了之后”的：同一份数据里倒下的最后一个队友只有那一件是 `alliesAlive = 1`。
///   `killer` 是击杀者的英雄，塔、小兵、野怪杀的或对不上时是空的。
/// - `lol.my_death`：自己那件 `lol.death` 后面跟一件（`respawnSeconds` 一样）；ADR 068 第 8a 期加了对面装备卡片要的数据：
///   `enemies`（[`enemy_rows`]，`last_death` 是上次阵亡时对面每个人身上的装备，标出之后新出的）、`myStats`（[`my_row`]）、
///   `goldKnown`，审查后加了 `frame`（[`frame_of`]，和以前推送“你阵亡时”同一帧）；8b-1 加了 `gameId`、`deathCount`（[`MyDeaths`]）。`lol.my_respawn`：自己上一份死着、这一份活了。
///
/// `first` 是每个人这局第一次看到时的样子（按 [`LivePlayer::key`]）：英雄名都按它，佛耶戈附身时阵亡或击杀也还是佛耶戈。
/// `my_deaths` 是这局的编号、这局之前阵亡了几次（8b-1：`lol.my_death` 带上 `gameId`、`deathCount`，自带的“你阵亡时”照它放卡片）。
pub fn death_events(
    before: &Roster,
    game: &LiveGame,
    first: &HashMap<String, LivePlayer>,
    data: Option<&GameData>,
    last_death: Option<&HashMap<String, Vec<i64>>>,
    my_deaths: MyDeaths,
) -> Vec<Fact> {
    let Some(me) = game.me() else {
        return Vec::new();
    };
    let mine = me.team.as_str();
    if mine.is_empty() {
        return Vec::new();
    }
    let me_key = me.key();
    let was_dead = |p: &LivePlayer| before.players.get(&p.key()).map(|s| s.dead);
    let champion = |p: &LivePlayer| {
        let seen = first.get(&p.key()).unwrap_or(p);
        crate::client::text::champion_names(seen, data).1
    };
    let mut out = Vec::new();
    if !me.dead && was_dead(me) == Some(true) {
        out.push(("lol.my_respawn", Map::new(), game.time));
    }
    let mut died: Vec<(&LivePlayer, Option<&LiveEvent>)> = game
        .players
        .iter()
        .filter(|p| p.dead && was_dead(p) == Some(false))
        .map(|p| (p, kill_of(game, p, before.time)))
        .collect();
    let at = |kill: Option<&LiveEvent>| kill.map_or(game.time, |e| e.time);
    // 稳定排序：同一时刻的照局内接口的顺序
    died.sort_by(|a, b| at(a.1).total_cmp(&at(b.1)));
    let alive_now = |ours: bool| {
        game.players
            .iter()
            .filter(|p| (p.team == mine) == ours && !p.dead)
            .count()
    };
    for (i, &(p, kill)) in died.iter().enumerate() {
        // 排在后面的那几个这时候还活着
        let later = &died[i + 1..];
        let alive = |ours: bool| {
            alive_now(ours)
                + later
                    .iter()
                    .filter(|(q, _)| (q.team == mine) == ours)
                    .count()
        };
        let is_me = p.key() == me_key;
        let respawn = p.respawn.max(0.0).round() as i64;
        let killer = kill
            .and_then(|e| game.find(&e.killer))
            .map(champion)
            .unwrap_or_default();
        out.push((
            "lol.death",
            object(json!({
                "team": if p.team == mine { "ally" } else { "enemy" },
                "champion": champion(p),
                "me": is_me,
                "killer": killer,
                "respawnSeconds": respawn,
                "alliesAlive": alive(true),
                "enemiesAlive": alive(false),
                "meAlive": !me.dead || later.iter().any(|(q, _)| q.key() == me_key),
            })),
            at(kill),
        ));
        if is_me {
            out.push((
                "lol.my_death",
                object(json!({
                    "respawnSeconds": respawn,
                    "enemies": enemy_rows(game, data, last_death),
                    "myStats": my_row(game, data),
                    "goldKnown": gold_known(data),
                    "frame": frame_of(game),
                    "gameId": my_deaths.game_id,
                    "deathCount": my_deaths.before + 1,
                })),
                at(kill),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::live::{parse_all_game_data, tests as l};

    #[test]
    fn client_phases_map_to_the_shared_ones() {
        assert_eq!(generic_phase("None", false), "menu");
        assert_eq!(generic_phase("Lobby", false), "menu");
        assert_eq!(generic_phase("ReadyCheck", false), "queue");
        assert_eq!(generic_phase("ChampSelect", false), "pre_match");
        assert_eq!(generic_phase("InProgress", false), "loading");
        assert_eq!(generic_phase("InProgress", true), "in_match");
        assert_eq!(generic_phase("Reconnect", true), "in_match");
        assert_eq!(generic_phase("EndOfGame", false), "post_match");
        assert_eq!(generic_phase("TerminatedInError", false), "menu");
    }

    #[test]
    fn events_are_relative_to_the_player_and_only_new_ones() {
        // 我方 ORDER（艾瑞莉娅），对面 CHAOS（亚索「敌人一」、阿狸「敌人二」）
        let mut v = l::sample_json();
        v["events"]["Events"] = json!([
            {"EventID": 0, "EventName": "GameStart", "EventTime": 0.0},
            {"EventID": 1, "EventName": "FirstBlood", "EventTime": 90.0, "Recipient": "玩家"},
            {"EventID": 2, "EventName": "DragonKill", "EventTime": 300.0, "DragonType": "Fire", "Stolen": "True", "KillerName": "敌人一"},
            {"EventID": 3, "EventName": "TurretKilled", "EventTime": 400.0, "TurretKilled": "Turret_T2_L_03_A", "KillerName": "Minion_T1L1S04N0001"},
            {"EventID": 4, "EventName": "InhibKilled", "EventTime": 800.0, "InhibKilled": "Barracks_T1_C1", "KillerName": "敌人二"},
            {"EventID": 5, "EventName": "Multikill", "EventTime": 810.0, "KillerName": "敌人二", "KillStreak": 2},
            {"EventID": 6, "EventName": "Multikill", "EventTime": 812.0, "KillerName": "敌人二", "KillStreak": 3},
            {"EventID": 7, "EventName": "Ace", "EventTime": 815.0, "Acer": "敌人二", "AcingTeam": "CHAOS"},
            {"EventID": 8, "EventName": "BaronKill", "EventTime": 900.0, "Stolen": "False", "KillerName": "玩家"},
            {"EventID": 9, "EventName": "ChampionKill", "EventTime": 901.0, "KillerName": "玩家", "VictimName": "敌人一"}
        ]);
        let game = parse_all_game_data(&v).unwrap();
        let events = new_events(&v, &game, 0);
        let kinds: Vec<&str> = events.iter().map(|e| e.1).collect();
        assert_eq!(
            kinds,
            [
                "lol.first_blood",
                "lol.dragon_kill",
                "lol.turret_killed",
                "lol.inhib_killed",
                "lol.multikill",
                "lol.ace",
                "lol.baron_kill"
            ]
        );
        assert_eq!(events[0].2["team"], "ally");
        assert_eq!(events[0].2["killer"], "刀锋舞者");
        assert_eq!(
            Value::Object(events[1].2.clone()),
            json!({"team": "enemy", "dragon": "fire", "dragonName": "火龙", "stolen": true})
        );
        assert_eq!(events[1].3, 300.0);
        assert_eq!(events[2].2["team"], "ally", "推的是 T2（对面）的塔");
        assert_eq!(events[3].2["team"], "enemy", "我们的水晶被推了");
        assert_eq!(events[4].2["count"], 3);
        assert_eq!(events[4].2["killer"], "九尾妖狐");
        assert_eq!(events[5].2["team"], "enemy");
        assert_eq!(events[6].2["stolen"], false);
        // 玩家名不进数据
        assert!(!format!("{events:?}").contains("敌人"));

        assert_eq!(last_event_id(&v), 9);
        assert!(new_events(&v, &game, 9).is_empty());
        assert_eq!(new_events(&v, &game, 7).len(), 1);
    }

    /// 前后两份局内数据：按人认（不按英雄、不按顺序）；佛耶戈附身换了英雄还是同一个人；隐藏了身份的人按队伍 + 称号认；
    /// 上一份没有的人不算；装备按 id 比，海斗的 `22xxxx` 取后四位查表。
    #[test]
    fn changes_follow_the_person_not_the_champion() {
        let before_json = l::mayhem_hidden_json();
        let before = parse_all_game_data(&before_json).unwrap();
        let roster = Roster::of(&before);
        assert_eq!(roster.players.len(), 10);
        assert!(
            roster.players.contains_key("ORDER/卡牌大师"),
            "隐藏了身份的人按队伍 + 称号认"
        );
        let mut v = before_json.clone();
        let players = v["allPlayers"].as_array_mut().unwrap();
        players.reverse();
        // 我（佛耶戈）附身成了蕾欧娜、升到 10 级；卡牌（隐藏了身份）出了中娅（海斗的 id）
        let me = players
            .iter_mut()
            .find(|p| p["riotIdGameName"] == "玩家甲")
            .unwrap();
        me["rawChampionName"] = json!("game_character_displayname_Leona");
        me["level"] = json!(10);
        let tf = players
            .iter_mut()
            .find(|p| p["summonerName"] == "卡牌大师")
            .unwrap();
        tf["items"] = json!([{"itemID": 223157, "displayName": "中娅沙漏"}]);
        v["gameData"]["gameTime"] = json!(8.0);
        let after = parse_all_game_data(&v).unwrap();
        let c = changes(&roster, &after);
        assert_eq!(c.levels.len(), 1);
        assert_eq!(c.levels[0].player.alias, "Leona");
        assert_eq!(c.levels[0].from, 9);
        assert_eq!(c.items.len(), 1);
        assert_eq!(c.items[0].item.id, 223157);
        assert_eq!(base_item(223157), 3157);
        assert_eq!(base_item(3157), 3157);
        assert!(completed(223157, None), "没有装备资料：认关键装备");
        assert!(!completed(1001, None));
        // 等级：大家都从 1 级起：我升到 10 级报（自己每升一级都报，过了 6 级是 ult），对面 1 → 9 过了 6 级报；队友只报到了
        // 关键等级的（ADR 068 第 8a 期：寒冰、卡牌是远距离大招，6 级 ult），别的队友不报。卡牌出的中娅（关键装备）也报
        // （第 8a 期起队友的也报，`kind = key`）
        let mut low = before_json.clone();
        for p in low["allPlayers"].as_array_mut().unwrap() {
            p["level"] = json!(1);
        }
        let low = parse_all_game_data(&low).unwrap();
        let roster = Roster::of(&low);
        let c = changes(&roster, &after);
        let mut judge = Judge::default();
        judge.see(&low);
        let levels = judge.levels(&c, &after);
        let items = judge.items(&roster, &c, &after, None);
        let events = roster_events(&levels, &items, &after, None);
        let (level_events, item_events): (Vec<_>, Vec<_>) =
            events.iter().partition(|e| e.0 == "lol.level");
        assert_eq!(
            level_events.len(),
            8,
            "对面 5 个 + 我 + 寒冰、卡牌：{events:?}"
        );
        let mine: Vec<_> = level_events.iter().filter(|e| e.1["me"] == true).collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].1["level"], 10);
        assert_eq!(mine[0].1["team"], "ally");
        assert_eq!(mine[0].1["spike"], "ult");
        assert!(level_events
            .iter()
            .filter(|e| e.1["me"] == false && e.1["team"] == "enemy")
            .all(|e| e.1["level"] == 9));
        let allies: Vec<&str> = level_events
            .iter()
            .filter(|e| e.1["me"] == false && e.1["team"] == "ally")
            .map(|e| e.1["alias"].as_str().unwrap())
            .collect();
        let mut allies = allies;
        allies.sort();
        assert_eq!(allies, ["Ashe", "TwistedFate"]);
        assert!(level_events
            .iter()
            .filter(|e| e.1["team"] == "ally" && e.1["me"] == false)
            .all(|e| e.1["spike"] == "ult" && e.1["longUlt"] == true));
        assert_eq!(item_events.len(), 1);
        assert_eq!(item_events[0].1["team"], "ally");
        assert_eq!(item_events[0].1["kind"], "key");
        assert_eq!(item_events[0].1["itemShort"], "中娅");
        // 对面出的装备报一次：同一个人同一件再出现（佛耶戈附身完变回来）不再报
        judge.remember_items(&after, None);
        let mut enemy_item = after.clone();
        let viktor = enemy_item
            .players
            .iter_mut()
            .find(|p| p.alias == "Viktor")
            .unwrap();
        viktor.items = vec![LiveItem {
            id: 3157,
            name: "中娅沙漏".into(),
        }];
        let after_roster = Roster::of(&after);
        let c = changes(&after_roster, &enemy_item);
        let items = judge.items(&after_roster, &c, &enemy_item, None);
        let first = roster_events(&[], &items, &enemy_item, None);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, "lol.item");
        assert_eq!(first[0].1["itemId"], 3157);
        assert_eq!(first[0].1["item"], "中娅沙漏");
        assert_eq!(first[0].1["kind"], "key");
        assert_eq!(first[0].1["team"], "enemy");
        let again = judge.items(&after_roster, &c, &enemy_item, None);
        assert!(roster_events(&[], &again, &enemy_item, None).is_empty());
        // 上一份里没有的人（刚连上）不算
        let mut fewer = before_json.clone();
        fewer["allPlayers"].as_array_mut().unwrap().truncate(1);
        let c = changes(&Roster::of(&parse_all_game_data(&fewer).unwrap()), &after);
        assert!(c.items.is_empty(), "卡牌不在上一份里");
    }

    /// 阵亡测试用的一份：照录的那把海斗（[`l::mayhem_hidden_json`]：我是佛耶戈，卡牌、剑圣隐藏了身份），
    /// `dead` 里的人（英文 id）死着，`kills` 是局内接口的事件列表。
    fn mayhem_at(time: f64, dead: &[(&str, f64)], kills: Value) -> Value {
        let mut v = l::mayhem_hidden_json();
        v["gameData"]["gameTime"] = json!(time);
        v["events"]["Events"] = kills;
        for p in v["allPlayers"].as_array_mut().unwrap() {
            let raw = p["rawChampionName"].as_str().unwrap().to_string();
            if let Some((_, respawn)) = dead.iter().find(|(a, _)| raw.ends_with(a)) {
                p["isDead"] = json!(true);
                p["respawnTimer"] = json!(respawn);
            }
        }
        v
    }

    fn first_seen(game: &LiveGame) -> HashMap<String, LivePlayer> {
        game.players.iter().map(|p| (p.key(), p.clone())).collect()
    }

    fn kill(id: i64, time: f64, killer: &str, victim: &str) -> Value {
        json!({"EventID": id, "EventName": "ChampionKill", "EventTime": time,
            "KillerName": killer, "VictimName": victim, "Assisters": []})
    }

    /// ADR 046 D6：一份数据里我方倒了四个（我还活着）、对面倒了一个：按击杀时间排，一人一件；人数是“这一个死了之后”的，
    /// 逐个递减，只有最后倒下的那个队友 `alliesAlive = 1`。击杀者是隐藏了身份的人也对得上（`summonerName`）；塔、小兵杀的
    /// `killer` 是空的；上一次阵亡的 `ChampionKill` 不算进来；数据里没有玩家名。
    #[test]
    fn deaths_in_one_poll_are_ordered_and_count_down() {
        let before = parse_all_game_data(&mayhem_at(300.0, &[], json!([]))).unwrap();
        let roster = Roster::of(&before);
        let kills = json!([
            kill(5, 250.0, "对手子", "玩家乙"),
            kill(10, 300.5, "对手子", "玩家丙"),
            kill(11, 301.6, "Turret_T2_C_05_A", "卡牌大师"),
            kill(12, 300.9, "对手丑", "无极剑圣"),
            kill(13, 301.9, "Minion_T2L1S04N0001", "玩家乙"),
            kill(14, 300.7, "无极剑圣", "对手寅"),
        ]);
        let dead = [
            ("Lucian", 14.6),
            ("Ashe", 12.0),
            ("TwistedFate", 13.0),
            ("MasterYi", 11.0),
            ("Taliyah", 9.4),
        ];
        let game = parse_all_game_data(&mayhem_at(302.0, &dead, kills)).unwrap();
        let out = death_events(
            &roster,
            &game,
            &first_seen(&before),
            None,
            None,
            MyDeaths::default(),
        );
        assert!(out.iter().all(|e| e.0 == "lol.death"), "我没死：{out:?}");
        let rows: Vec<(String, String, String, i64, i64)> = out
            .iter()
            .map(|(_, d, _)| {
                (
                    d["team"].as_str().unwrap().to_string(),
                    d["champion"].as_str().unwrap().to_string(),
                    d["killer"].as_str().unwrap().to_string(),
                    d["alliesAlive"].as_i64().unwrap(),
                    d["enemiesAlive"].as_i64().unwrap(),
                )
            })
            .collect();
        let row = |team: &str, champion: &str, killer: &str, allies: i64, enemies: i64| {
            (
                team.to_string(),
                champion.to_string(),
                killer.to_string(),
                allies,
                enemies,
            )
        };
        assert_eq!(
            rows,
            [
                row("ally", "Ashe", "Locke", 4, 5),
                row("enemy", "Taliyah", "MasterYi", 4, 4),
                row("ally", "MasterYi", "Ambessa", 3, 4),
                row("ally", "TwistedFate", "", 2, 4),
                row("ally", "Lucian", "", 1, 4),
            ]
        );
        let times: Vec<f64> = out.iter().map(|e| e.2).collect();
        assert_eq!(times, [300.5, 300.7, 300.9, 301.6, 301.9]);
        assert!(out
            .iter()
            .all(|(_, d, _)| d["meAlive"] == true && d["me"] == false));
        assert_eq!(out[4].1["respawnSeconds"], 15);
        // 验收场景（队友都倒了、我还活着）只对得上一件
        let last_ally = out
            .iter()
            .filter(|(_, d, _)| {
                d["team"] == "ally" && d["meAlive"] == true && d["alliesAlive"] == 1
            })
            .count();
        assert_eq!(last_ally, 1);
        let text = format!("{out:?}");
        assert!(
            !text.contains("玩家") && !text.contains("对手") && !text.contains("卡牌大师"),
            "{text}"
        );
        // 下一份还死着：不再报
        let again = parse_all_game_data(&mayhem_at(304.0, &dead, json!([]))).unwrap();
        assert!(death_events(
            &Roster::of(&game),
            &again,
            &first_seen(&before),
            None,
            None,
            MyDeaths::default()
        )
        .is_empty());
    }

    /// 我阵亡：`lol.death`（`me = true`）后面跟一件 `lol.my_death`（同一个 `respawnSeconds`）；没有 `ChampionKill` 时
    /// 击杀者空、时间算这一份的；复活报 `lol.my_respawn`。佛耶戈附身成蕾欧娜时阵亡，英雄还是佛耶戈；附身时击杀也是。
    /// 看不出自己在哪边（观战）、上一份里没有这个人时不报。
    #[test]
    fn my_death_follows_my_death_event_and_viego_stays_viego() {
        let before_json = mayhem_at(400.0, &[], json!([]));
        let before = parse_all_game_data(&before_json).unwrap();
        let first = first_seen(&before);
        // 我（佛耶戈）附身成了蕾欧娜，杀了维克托，然后被塔打死
        let mut v = mayhem_at(
            402.0,
            &[("Viego", 20.4), ("Viktor", 8.0)],
            json!([
                kill(20, 400.6, "玩家甲", "对手辰"),
                kill(21, 401.2, "Turret_T2_L_03_A", "玩家甲")
            ]),
        );
        v["allPlayers"][0]["rawChampionName"] = json!("game_character_displayname_Leona");
        v["allPlayers"][0]["championName"] = json!("Leona");
        let game = parse_all_game_data(&v).unwrap();
        let out = death_events(
            &Roster::of(&before),
            &game,
            &first,
            None,
            None,
            MyDeaths::default(),
        );
        let kinds: Vec<&str> = out.iter().map(|e| e.0).collect();
        assert_eq!(kinds, ["lol.death", "lol.death", "lol.my_death"]);
        assert_eq!(out[0].1["champion"], "Viktor");
        assert_eq!(out[0].1["killer"], "Viego", "附身时击杀也是佛耶戈");
        assert_eq!(out[0].1["meAlive"], true, "维克托先死，那时我还活着");
        assert_eq!(
            Value::Object(out[1].1.clone()),
            json!({"team": "ally", "champion": "Viego", "me": true, "killer": "", "respawnSeconds": 20,
                "alliesAlive": 4, "enemiesAlive": 4, "meAlive": false})
        );
        // `lol.my_death`：`respawnSeconds` 照旧；ADR 068 第 8a 期加了对面装备卡片的数据（和“你阵亡时”的卡片同一份）和
        // 同帧分组的 `frame`（审查后）
        assert_eq!(out[2].1["respawnSeconds"], 20);
        let keys: Vec<&str> = out[2].1.keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 7, "{keys:?}");
        // 8b-1 加了这局的编号、第几次（`gameId`、`deathCount`）
        for key in [
            "respawnSeconds",
            "enemies",
            "myStats",
            "goldKnown",
            "frame",
            "gameId",
            "deathCount",
        ] {
            assert!(out[2].1.contains_key(key), "{key}");
        }
        let enemies = out[2].1["enemies"].as_array().unwrap();
        assert_eq!(enemies.len(), 5);
        assert_eq!(
            Value::Array(enemies.clone()),
            json!(enemy_rows(&game, None, None))
        );
        assert_eq!(out[2].1["goldKnown"], false);
        assert_eq!(
            out[2].1["myStats"]["champion"]["short"], "Leona",
            "我现在的样子（附身成蕾欧娜）"
        );
        assert_eq!(out[1].2, 401.2);
        assert_eq!(out[2].2, 401.2);
        // 没有 ChampionKill：击杀者空，时间是这一份的
        let bare = parse_all_game_data(&mayhem_at(402.0, &[("Viego", 20.0)], json!([]))).unwrap();
        let out = death_events(
            &Roster::of(&before),
            &bare,
            &first,
            None,
            None,
            MyDeaths::default(),
        );
        assert_eq!(out[0].1["killer"], "");
        assert_eq!(out[0].2, 402.0);
        // 复活
        let back = parse_all_game_data(&mayhem_at(424.0, &[], json!([]))).unwrap();
        let out = death_events(
            &Roster::of(&bare),
            &back,
            &first,
            None,
            None,
            MyDeaths::default(),
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "lol.my_respawn");
        assert!(out[0].1.is_empty());
        // 观战：看不出自己是谁、在哪边
        let mut watching = mayhem_at(402.0, &[("Viego", 20.0), ("Viktor", 8.0)], json!([]));
        watching["activePlayer"] = json!({});
        let watching = parse_all_game_data(&watching).unwrap();
        assert!(death_events(
            &Roster::of(&before),
            &watching,
            &first,
            None,
            None,
            MyDeaths::default()
        )
        .is_empty());
        // 上一份里没有的人（刚连上）不算
        let mut fewer = before_json.clone();
        fewer["allPlayers"].as_array_mut().unwrap().truncate(1);
        let out = death_events(
            &Roster::of(&parse_all_game_data(&fewer).unwrap()),
            &game,
            &first,
            None,
            None,
            MyDeaths::default(),
        );
        assert!(
            out.iter()
                .all(|e| e.1.get("champion") != Some(&json!("Viktor"))),
            "{out:?}"
        );
    }
}
