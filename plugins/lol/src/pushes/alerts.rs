//! 对局中的事（ADR 043 B 轮第 2 条起的“对局中的提醒”；ADR 068 第 8b-1 期起只报事实）：都从局内接口（`127.0.0.1:2999`，只读）来。
//! 主循环每 2 秒一轮，比这一份和上一份局内数据（[`events::Roster`]），报游戏事件（给自动化和她，规矩在 `client/events.rs`）：
//!
//! | 事件 | 什么时候 | 以前的推送 → 现在说话的（插件自带的自动化，`automations/*.luau`） |
//! |---|---|---|
//! | `lol.level` | 自己、对面每升一级，我方别人到了关键等级（[`events::Judge`]） | `enemy-ult`（关键等级） |
//! | `lol.item` | 双方的成装、关键装备、第一次有重伤 | `enemy-item`（出成装了） |
//! | `lol.spell_ready` | 你或她记下的召唤师技能（`lol.spell`）转好了 | `spell-ready` |
//! | `lol.objective_soon` | 峡谷资源刷新前 [`OBJECTIVE_SOON_LEAD`] 秒（[`RIFT_RULES`]，只在峡谷，快速模式不报） | `objective`（自动化等到它要的那一刻再说） |
//! | `lol.enemies_down` | 对面这一份比上一份多倒了人 | `enemies-down`（门槛在自动化里） |
//! | `lol.death`、`lol.my_death`、`lol.my_respawn` | 有人阵亡、你阵亡、你复活（ADR 046 D7） | `my-death`（对面装备的卡片，数据就是 `lol.my_death` 的） |
//!
//! 插件这边只管同一件事不重复报（同一个人到同一个关键等级只报一次、同一个人同一件装备只报一次、同一次刷新只报一次）。
//! 说法、合并、轮换、多要紧都归自动化和地基的说话队列（ADR 061、ADR 068）。大乱斗、海斗没有分路和峡谷资源。
//! 报的事先过 [`crate::pushes::Pacer`]（总线每个来源每秒 20 件）。

use std::collections::{HashMap, HashSet, VecDeque};

use crate::host::Host;

use crate::client::events::{self, Roster};
use crate::client::live::LiveGame;
use crate::client::spells::SpellUse;
use crate::client::GameData;
use crate::LolPlugin;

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

/// 资源刷新前多久报 `lol.objective_soon`（ADR 068 第 8a 期：自动化等到玩家设的那一刻再说，最早提前这么久）。
pub const OBJECTIVE_SOON_LEAD: f64 = 60.0;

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

/// 一轮看出来的：要报的游戏事件（类型，数据，游戏时间）。
#[derive(Debug, Default)]
pub struct Out {
    pub events: Vec<events::Fact>,
}

/// 这局报过什么（一局一份；换了一局从头来）。
#[derive(Debug, Default)]
pub struct Alerts {
    game: Option<i64>,
    roster: Option<Roster>,
    /// 关键等级、装备的判断（每个人第一次看到时的样子、到过的关键等级、报过的装备）。
    judge: events::Judge,
    /// 报过 `lol.objective_soon` 的峡谷资源（哪种、几点刷）。
    objective_soon_said: HashSet<String>,
    /// 这局阵亡了几次（`lol.my_death` 的 `deathCount`）。
    deaths: u32,
    /// 上一次阵亡时对面每个人身上的装备（下一次阵亡时标出新出的）。
    at_last_death: Option<HashMap<String, Vec<i64>>>,
    /// 最近 [`events::DOWN_RECENT`] 秒里每一份的（游戏时间，对面还要 30 秒以上才复活的几个）：`lol.enemies_down` 的
    /// `recentMaxLongCount`（8b-1 审查）。
    long_down: VecDeque<(f64, usize)>,
    /// 这局每种事报到第几件了（`seq`，[`SEQ_EVENTS`]；8b-1 审查：自带的自动化照它轮换说法）。
    seq: Seq,
}

/// 这局每种事报到第几件了：给 [`SEQ_EVENTS`] 里的事件写上 `seq`（这局第几件这种事，从 1 数）。
#[derive(Debug, Default)]
pub(crate) struct Seq(HashMap<&'static str, u64>);

impl Seq {
    pub(crate) fn number(&mut self, facts: &mut [events::Fact]) {
        for (kind, data, _) in facts {
            if let Some(kind) = SEQ_EVENTS.iter().find(|k| **k == *kind) {
                let n = self.0.entry(kind).or_default();
                *n += 1;
                data.insert("seq".into(), (*n).into());
            }
        }
    }
}

/// 带 `seq`（这局第几件这种事，从 1 数）的事件：自带的自动化照它在几种说法里轮着挑（8b-1 审查：以前的推送由宿主轮）。
pub const SEQ_EVENTS: &[&str] = &[
    "lol.level",
    "lol.item",
    "lol.spell_ready",
    "lol.objective_soon",
    "lol.enemies_down",
];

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
            self.judge.remember_items(game, data);
            return Out::default();
        };
        let changes = events::changes(&before, game);
        let levels = self.judge.levels(&changes, game);
        let items = self.judge.items(&before, &changes, game, data);
        let mut out = Out {
            events: events::death_events(
                &before,
                game,
                self.judge.first_seen(),
                data,
                self.at_last_death.as_ref(),
                events::MyDeaths {
                    game_id,
                    before: self.deaths,
                },
            ),
        };
        self.judge.remember_items(game, data);
        // 你阵亡了（报了 `lol.my_death`：带上这局的编号、第几次，自带的“你阵亡时”照它放卡片，一局一张、原地更新）：数一次，
        // 记下对面现在身上的装备（下一次阵亡时标出新出的）
        if out.events.iter().any(|e| e.0 == "lol.my_death") {
            self.deaths += 1;
            self.at_last_death = Some(
                game.enemies()
                    .map(|p| (p.key(), p.items.iter().map(|i| i.id).collect()))
                    .collect(),
            );
        }
        let spell_events = spells
            .iter()
            .filter(|u| before.time < u.ready_at && u.ready_at <= game.time)
            .map(|u| events::spell_ready_event(u, game));
        let mut objective_events = Vec::new();
        if rift_timers(game, queue) {
            for (objective, at) in next_spawns(game, &RIFT_RULES) {
                let soon = at - OBJECTIVE_SOON_LEAD <= game.time && game.time < at;
                let said = format!("{}:{}", objective.id(), at.round() as i64);
                if soon && self.objective_soon_said.insert(said) {
                    objective_events.push(events::objective_soon_event(
                        objective.id(),
                        at,
                        game,
                        game_id,
                    ));
                }
            }
        }
        // 对面阵亡（[`events::Down`]）：这一份多倒了人就报一件事（门槛交给自动化）
        // `recentMaxLongCount`：这一份之前 60 秒里（不算这一份）最多几个；每一份都记（不只报了事的那几份）
        let down = events::Down::of(&before, game);
        while self
            .long_down
            .front()
            .is_some_and(|(t, _)| *t < game.time - events::DOWN_RECENT)
        {
            self.long_down.pop_front();
        }
        let recent = self.long_down.iter().map(|(_, n)| *n).max().unwrap_or(0);
        if let Some(down) = &down {
            self.long_down.push_back((game.time, down.long));
        }
        let down_event = down
            .filter(|down| down.more())
            .map(|down| events::enemies_down_event(&down, game, recent));
        // 事件的顺序：阵亡（上面已经在了）、对面阵亡、技能转好、资源快刷、等级、装备——一帧太多时排在后面的晚一轮发
        // （`crate::pushes::Pacer`），晚一点也不要紧的放后面
        out.events.extend(down_event);
        out.events.extend(spell_events);
        out.events.extend(objective_events);
        out.events
            .extend(events::roster_events(&levels, &items, game, data));
        self.seq.number(&mut out.events);
        out
    }
}

impl LolPlugin {
    /// 后台每一轮（客户端开着时）：对局里（局内接口有游戏时间）看一眼有什么要报的事；不在对局里时清掉这局的记录。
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
    }
}

/// 测试数据（录的海斗、拼的峡谷）：本插件的测试和外壳的总线回放（`test-support`）共用。
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod testdata;
#[cfg(test)]
pub(crate) mod tests;
