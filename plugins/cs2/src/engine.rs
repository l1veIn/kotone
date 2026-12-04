//! 把一份份 GSI 的 POST 变成 `cs2.*` 事件和状态表里这一局现在的样子（纯逻辑，测试直接喂）。
//!
//! - **阶段**：没有 `map` = 主菜单（`menu`），`warmup` = 热身，`live` / `intermission`（半场换边）= 对局中，`gameover` = 结算。
//!   收到第一份就算连上了（[`Engine::live`]），30 秒收不到算断了（[`Engine::tick`]）。以前还报给游戏中心（认领 `cs2`、阶段），
//!   游戏中心 ADR 069 第 4 期删了，第 4 步 7a 起阶段在插件自己的状态表里（[`Engine::state`]）。
//! - **一局**（这里叫一张图）：地图换了、上一张打完了又开始热身 / 开打、比分回到 0 : 0 都算新的一张。
//! - **事件**只在看到变化时发（前一份和这一份不一样），第一次连上时只记底、不补以前的。只给事实：比分、回合、时间、谁赢；同样的
//!   输入同样的输出。
//! - 以前的五条推送（下包倒数、还剩 10 秒、赛点、半场、比赛结束）第 4 步 7a 拆成了这里的事件 + 插件自带的自动化
//!   （`automations/*.luau`，ADR 068“推送怎么拆”）：卡片、她说的话、一行字都在 `.luau` 里照事件和状态表拼。下包倒数那张卡片的
//!   数据就是状态表里的 `bomb`（下了 / 拆了 / 炸了 / 回合结束、观战时照游戏给的倒数改了爆炸时间，都在这里更新），自动化照它
//!   原地更新卡片、到点说“还剩几秒”。

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use crate::gsi::{MatchStats, PlayerState, Side, Snapshot};
use crate::rules::{self, C4_SECONDS};

/// 游戏 id（和游戏库 `plugins/game-library/data/games.json` 里的一样；以前的游戏配置 ADR 069 第 4 期删了）。
pub const GAME: &str = "cs2";
/// 多久收不到 POST 算断了（cfg 里的心跳是 10 秒）。
pub const STALE_MS: u64 = 30_000;

/// 事件的完整名字（清单 `[[events]]`）。
pub const EV_ROUND_STARTED: &str = "cs2.round_started";
pub const EV_ROUND_ENDED: &str = "cs2.round_ended";
pub const EV_BOMB_PLANTED: &str = "cs2.bomb_planted";
pub const EV_BOMB_DEFUSED: &str = "cs2.bomb_defused";
pub const EV_BOMB_EXPLODED: &str = "cs2.bomb_exploded";
pub const EV_HALFTIME: &str = "cs2.halftime";
pub const EV_MATCH_POINT: &str = "cs2.match_point";
pub const EV_MATCH_ENDED: &str = "cs2.match_ended";
pub const EV_MY_DEATH: &str = "cs2.my_death";
/// 新的一张图（第 4 步 7a 审查加的，清单里声明 `starts_match`：“每局一次”、每局叫她的次数照它清零）。
pub const EV_MATCH_STARTED: &str = "cs2.match_started";

/// 引擎看到的一件事（插件照先后经桥报出去，`kotone/event.emit`）。
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// 事件全名（清单 `[[events]]`）。
    pub kind: &'static str,
    pub data: Map<String, Value>,
}

fn event(kind: &'static str, data: Map<String, Value>) -> Event {
    Event { kind, data }
}

/// 一回合的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct RoundResult {
    pub round: i64,
    pub winner: Side,
    /// 你这边赢了没有（不知道你在哪边时 None）。
    pub won: Option<bool>,
    pub reason: &'static str,
    pub ct: i64,
    pub t: i64,
}

/// 这一回合的炸弹。
#[derive(Debug, Clone, PartialEq)]
struct Bomb {
    round: i64,
    planted_ms: u64,
    explodes_ms: u64,
    /// `planted` / `defused` / `exploded` / `over`（回合结束了还没炸）
    state: &'static str,
    ended_ms: Option<u64>,
}

/// 正在打的这一张图。
#[derive(Debug, Clone)]
struct Track {
    /// 这一张图的编号（`<地图>-<开始的毫秒>`）：卡片照它分开每张图（以前推送的 key 里也是它）。
    key: String,
    /// 插件这次运行收到的第几张图（从 1 数）：自带的自动化照它在每张图之间轮着换说法。
    number: u64,
    map: String,
    mode: String,
    started_ms: u64,
    ct: i64,
    t: i64,
    rounds: Vec<RoundResult>,
    /// 正在打第几回合（冻结时间结束时记）
    current: Option<i64>,
    my_team: Option<Side>,
    stats: Option<MatchStats>,
    state: Option<PlayerState>,
    bomb: Option<Bomb>,
    halftimes: HashSet<i64>,
    /// 上一回合结束时哪边是赛点（连着几回合都是同一边的赛点只说一次）
    match_point: Option<Side>,
    died_in: Option<i64>,
    ended: bool,
}

impl Track {
    fn new(map: &str, mode: &str, now_ms: u64, number: u64) -> Self {
        Self {
            key: format!("{map}-{now_ms}"),
            number,
            map: map.to_string(),
            mode: mode.to_string(),
            started_ms: now_ms,
            ct: 0,
            t: 0,
            rounds: Vec::new(),
            current: None,
            my_team: None,
            stats: None,
            state: None,
            bomb: None,
            halftimes: HashSet::new(),
            match_point: None,
            died_in: None,
            ended: false,
        }
    }

    fn score(&self, side: Side) -> i64 {
        match side {
            Side::Ct => self.ct,
            Side::T => self.t,
        }
    }

    /// 比分里你这边、对面（不知道你在哪边时 None）。
    fn mine(&self) -> Option<(i64, i64)> {
        self.my_team
            .map(|me| (self.score(me), self.score(me.other())))
    }

    /// 一行、一句话里的比分：知道你在哪边时“我们 7 : 5 对面”，不知道时“CT 7 : 5 T”。
    fn score_text(&self) -> String {
        match self.mine() {
            Some((mine, theirs)) => format!("我们 {mine} : {theirs} 对面"),
            None => format!("CT {} : {} T", self.ct, self.t),
        }
    }

    fn result(&self) -> &'static str {
        match self.mine() {
            Some((a, b)) if a > b => "win",
            Some((a, b)) if a < b => "loss",
            Some(_) => "tie",
            None => "",
        }
    }
}

/// 引擎。
#[derive(Debug, Default)]
pub struct Engine {
    prev: Option<Snapshot>,
    track: Option<Track>,
    /// 上一张打完的图（比赛结束卡片的数据）。
    last_match: Option<Value>,
    /// 收到过数据、还没断。
    claimed: bool,
    last_ms: u64,
    /// 游戏报的 `map.phase`（主菜单是 `menu`；没连上时为空）。
    native: String,
    /// 这次运行收到过几张图（新的一张图的 `matchNumber`）。
    maps: u64,
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// 游戏报的比分：总数没变少就照它（半场换边以后 CT / T 两边的比分跟着队换过来，不能按边取大的）。
fn sync_scores(track: &mut Track, ct: i64, t: i64) {
    if ct + t >= track.ct + track.t {
        track.ct = ct;
        track.t = t;
    }
}

/// 这份 POST 是哪个阶段：游戏报的 `map.phase`，没有 `map` 是 `menu`（主菜单）。
pub fn phase_of(snap: &Snapshot) -> String {
    match &snap.map {
        None => "menu".into(),
        Some(map) => map.phase.clone(),
    }
}

/// 阶段给人看的名字（给她的那一份）。以前照游戏中心的阶段名（热身也叫“选英雄”，那是英雄联盟的叫法），第 4 步 7a 起用 CS2
/// 自己的说法。
pub fn phase_label(native: &str) -> &'static str {
    match native {
        "menu" => "主菜单",
        "warmup" => "热身",
        "live" => "对局中",
        "intermission" => "半场换边",
        "gameover" => "结算",
        _ => "",
    }
}

impl Engine {
    /// 收到过数据、还没断。
    pub fn live(&self) -> bool {
        self.claimed
    }

    /// 最后一次收到 POST 的时间（毫秒，0 = 没收到过）。
    pub fn last_ms(&self) -> u64 {
        self.last_ms
    }

    /// 喂一份（令牌已经对过的）POST，回这一份里看到的事（按先后）。
    pub fn feed(&mut self, snap: Snapshot, now_ms: u64) -> Vec<Event> {
        let mut out = Vec::new();
        self.claimed = true;
        self.last_ms = now_ms;
        let prev = self.prev.take();
        self.follow_match(&snap, prev.as_ref(), now_ms, &mut out);
        self.native = phase_of(&snap);
        self.prev = Some(snap);
        out
    }

    /// 隔一会儿调一次：[`STALE_MS`] 收不到算断了（[`Engine::release`]），回 true。以前还在这里到点推“炸弹还剩 10 秒”：第 4 步
    /// 7a 起是自带的自动化“下包倒数”照状态表里的 `bomb` 自己到点说。
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if self.claimed && now_ms.saturating_sub(self.last_ms) > STALE_MS {
            self.release();
            return true;
        }
        false
    }

    /// 断了（收不到数据、插件停了）：没打完的那张图不算结束、不报。上一张打完的留着。
    pub fn release(&mut self) {
        self.claimed = false;
        self.prev = None;
        self.track = None;
        self.native.clear();
    }

    /// 状态表（清单 `[state]`）里这一局现在的样子：连没连上、阶段、地图和模式、比分、第几回合、你在哪边、你的血量 / 钱、
    /// 这张图的数据、这回合的炸弹。只放变得不快的（不放“收到的时间”这类每份都变的），插件变了才写。
    pub fn state(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("connected".into(), json!(self.claimed));
        if !self.claimed {
            return out;
        }
        out.insert("phase".into(), json!(self.native));
        if let Some(prev) = &self.prev {
            if prev.map.is_some() && !prev.round_phase.is_empty() {
                out.insert("roundPhase".into(), json!(prev.round_phase));
            }
        }
        let Some(track) = &self.track else {
            return out;
        };
        out.insert("matchId".into(), json!(track.key));
        out.insert("map".into(), json!(track.map));
        out.insert("mapName".into(), json!(rules::map_name(&track.map)));
        out.insert("mode".into(), json!(track.mode));
        out.insert("modeName".into(), json!(rules::mode_name(&track.mode)));
        out.insert("ctScore".into(), json!(track.ct));
        out.insert("tScore".into(), json!(track.t));
        out.insert("over".into(), json!(track.ended));
        if let Some(round) = track.current {
            out.insert("round".into(), json!(round));
        }
        if let (Some(me), Some((mine, theirs))) = (track.my_team, track.mine()) {
            out.insert("myTeam".into(), json!(me.as_str()));
            out.insert("myScore".into(), json!(mine));
            out.insert("enemyScore".into(), json!(theirs));
        }
        if let Some(s) = &track.state {
            out.insert(
                "me".into(),
                json!({"health": s.health, "armor": s.armor, "helmet": s.helmet, "money": s.money, "roundKills": s.round_kills, "equipValue": s.equip_value}),
            );
        }
        if let Some(s) = &track.stats {
            out.insert(
                "stats".into(),
                json!({"kills": s.kills, "deaths": s.deaths, "assists": s.assists, "mvps": s.mvps, "score": s.score}),
            );
        }
        if let Some(bomb) = &track.bomb {
            out.insert("bomb".into(), bomb_data(track, bomb));
        }
        out
    }

    fn follow_match(
        &mut self,
        snap: &Snapshot,
        prev: Option<&Snapshot>,
        now_ms: u64,
        out: &mut Vec<Event>,
    ) {
        let Some(map) = &snap.map else {
            // 回到菜单：没打完的这张图就这样了（不推结束）
            self.track = None;
            return;
        };
        let fresh = match &self.track {
            None => true,
            Some(t) => {
                t.map != map.name
                    || (t.ended && map.phase != "gameover")
                    || (map.ct_score + map.t_score == 0
                        && !t.rounds.is_empty()
                        && matches!(map.phase.as_str(), "warmup" | "live"))
            }
        };
        // 新的一张图：之前的那份不算“前一份”（不拿上一张的炸弹、回合当变化）
        let prev = if fresh {
            self.maps += 1;
            let mut track = Track::new(&map.name, &map.mode, now_ms, self.maps);
            track.ct = map.ct_score;
            track.t = map.t_score;
            // 刚连上时已经在打了：比分里的回合数就是打过的
            if map.phase == "live" && snap.round_phase == "live" {
                track.current = Some(map.ct_score + map.t_score + 1);
            }
            // 新的一张图（第 4 步 7a 审查加的事件）：刚连上时已经在打的也算（Kotone 这边从这里开始算这一张）
            out.push(event(
                EV_MATCH_STARTED,
                obj(json!({
                    "matchId": track.key,
                    "matchNumber": track.number,
                    "map": track.map,
                    "mode": track.mode,
                    "ctScore": track.ct,
                    "tScore": track.t,
                })),
            ));
            self.track = Some(track);
            // 第一次连上、换了一张图：只记底
            None
        } else {
            prev
        };
        let track = self.track.as_mut().expect("上面刚放进去");
        track.mode = map.mode.clone();

        // 你在哪边、你的数据：只在 player 是自己时更新；死了在看队友时，哪边照队友的（竞技里只能看队友）
        if snap.is_me() {
            if snap.player_team.is_some() {
                track.my_team = snap.player_team;
            }
            if snap.stats.is_some() {
                track.stats = snap.stats;
            }
            if snap.state.is_some() {
                track.state = snap.state.clone();
            }
        } else if track.my_team.is_none() {
            track.my_team = snap.player_team;
        }

        let Some(prev) = prev else {
            // 只记底
            sync_scores(track, map.ct_score, map.t_score);
            return;
        };
        let prev_map_phase = prev.map.as_ref().map(|m| m.phase.as_str()).unwrap_or("");
        let live = map.phase == "live";

        // 阵亡：上一份是活着的自己，这一份是 0 血的自己，或者已经换成在看别人（死了马上切过去）
        let was_alive_me = prev.is_me() && prev.state.as_ref().is_some_and(|s| s.health > 0);
        let dead_now = if snap.is_me() {
            snap.state.as_ref().is_some_and(|s| s.health <= 0)
        } else {
            !snap.player.is_empty() && snap.round_phase == "live"
        };
        if live && was_alive_me && dead_now {
            let round = track.current.unwrap_or(track.ct + track.t + 1);
            if track.died_in != Some(round) {
                track.died_in = Some(round);
                out.push(event(EV_MY_DEATH, obj(json!({"round": round}))));
            }
        }

        // 回合开始：冻结时间结束
        if live && prev.round_phase != "live" && snap.round_phase == "live" {
            let round = (map.ct_score + map.t_score).max(track.ct + track.t) + 1;
            track.current = Some(round);
            track.bomb = None;
            let mut data = obj(json!({
                "round": round,
                "ctScore": track.ct,
                "tScore": track.t,
                "myTeam": track.my_team.map(Side::as_str).unwrap_or(""),
            }));
            data.retain(|_, v| !v.is_null());
            out.push(event(EV_ROUND_STARTED, data));
        }

        // 炸弹：下了 / 拆了 / 炸了
        let round_now = track.current.unwrap_or(track.ct + track.t + 1);
        if prev.round_bomb != "planted" && snap.round_bomb == "planted" {
            let seconds = snap
                .countdown
                .as_ref()
                .filter(|(phase, _)| phase == "bomb")
                .map(|(_, left)| *left)
                .unwrap_or(C4_SECONDS);
            let bomb = Bomb {
                round: round_now,
                planted_ms: now_ms,
                explodes_ms: now_ms + (seconds * 1000.0).round().max(0.0) as u64,
                state: "planted",
                ended_ms: None,
            };
            // 这颗包（下包倒数卡片的数据，第 4 步 7a 加的字段）：之后拆了、炸了、回合结束、爆炸时间改了都在状态表的 `bomb` 里
            out.push(event(
                EV_BOMB_PLANTED,
                obj(json!({"round": round_now, "seconds": seconds.round() as i64, "bomb": bomb_data(track, &bomb)})),
            ));
            track.bomb = Some(bomb);
        } else if snap.round_bomb == "planted" {
            // 观战时游戏给倒数：差得多就照它改（状态表里的 `bomb.explodesAtMs` 跟着变，下包倒数的卡片照它改）
            if let (Some(bomb), Some((phase, left))) = (&mut track.bomb, &snap.countdown) {
                let explodes = now_ms + (left * 1000.0).round().max(0.0) as u64;
                if phase == "bomb"
                    && bomb.state == "planted"
                    && explodes.abs_diff(bomb.explodes_ms) > 2_000
                {
                    bomb.explodes_ms = explodes;
                }
            }
        }
        for (state, kind) in [("defused", EV_BOMB_DEFUSED), ("exploded", EV_BOMB_EXPLODED)] {
            if prev.round_bomb != state && snap.round_bomb == state {
                let round = track.bomb.as_ref().map_or(round_now, |b| b.round);
                out.push(event(kind, obj(json!({"round": round}))));
                if let Some(bomb) = track.bomb.as_mut().filter(|b| b.state == "planted") {
                    bomb.state = if state == "defused" {
                        "defused"
                    } else {
                        "exploded"
                    };
                    bomb.ended_ms = Some(now_ms);
                }
            }
        }

        // 回合结束
        if prev.round_phase != "over" && snap.round_phase == "over" {
            // 没写谁赢：看比分谁多了
            let by_score = if map.ct_score > track.ct {
                Some(Side::Ct)
            } else if map.t_score > track.t {
                Some(Side::T)
            } else {
                None
            };
            let winner = snap.round_winner.or(by_score);
            if let Some(winner) = winner {
                let round = track.current.unwrap_or(track.ct + track.t + 1);
                let (mut ct, mut t) = (track.ct, track.t);
                match winner {
                    Side::Ct => ct += 1,
                    Side::T => t += 1,
                }
                // 游戏报的比分已经算上这回合了就用游戏的
                if map.ct_score + map.t_score >= ct + t {
                    ct = map.ct_score;
                    t = map.t_score;
                }
                track.ct = ct;
                track.t = t;
                let raw = map
                    .round_wins
                    .iter()
                    .find(|(n, _)| *n as i64 == round)
                    .map(|(_, r)| rules::win_reason(r))
                    .unwrap_or("");
                let reason = match (raw, snap.round_bomb.as_str()) {
                    ("", "exploded") => "bomb",
                    ("", "defused") => "defuse",
                    (r, _) => r,
                };
                let won = track.my_team.map(|me| me == winner);
                track.rounds.retain(|r| r.round != round);
                track.rounds.push(RoundResult {
                    round,
                    winner,
                    won,
                    reason,
                    ct,
                    t,
                });
                let mut data = obj(json!({
                    "round": round,
                    "winner": winner.as_str(),
                    "reason": reason,
                    "ctScore": ct,
                    "tScore": t,
                }));
                if let (Some(won), Some((mine, theirs))) = (won, track.mine()) {
                    data.insert("won".into(), json!(won));
                    data.insert("myScore".into(), json!(mine));
                    data.insert("enemyScore".into(), json!(theirs));
                }
                out.push(event(EV_ROUND_ENDED, data));
                // 回合结束了包还没炸（CT 全灭）：状态表里的这颗包写回合结束（卡片照它改）
                if let Some(bomb) = track.bomb.as_mut().filter(|b| b.state == "planted") {
                    bomb.state = "over";
                    bomb.ended_ms = Some(now_ms);
                }
                // 赛点（这张图还没完）：一边刚到赛点时说一次，连着几回合都是它的赛点不再说
                if map.phase == "live" {
                    let side = rules::rules(&track.mode).and_then(|r| rules::match_point(r, ct, t));
                    let changed = side.is_some() && side != track.match_point;
                    track.match_point = side;
                    if let (true, Some(side)) = (changed, side) {
                        let ours = track.my_team.map(|me| me == side);
                        // matchId / matchNumber 同半场（第 4 步 7a 审查加的字段）
                        let mut data = obj(json!({
                            "team": side.as_str(),
                            "ctScore": ct,
                            "tScore": t,
                            "matchId": track.key,
                            "matchNumber": track.number,
                        }));
                        if let Some(ours) = ours {
                            data.insert("ours".into(), json!(ours));
                        }
                        // 你这边、对面的比分（第 4 步 7a 加的字段：自带的自动化“赛点”拼“我们 12 : 5 对面”用）
                        if let Some((mine, theirs)) = track.mine() {
                            data.insert("myScore".into(), json!(mine));
                            data.insert("enemyScore".into(), json!(theirs));
                        }
                        out.push(event(EV_MATCH_POINT, data));
                    }
                }
            }
        }
        // 游戏后来补上的比分（不在回合结束那一份里）；半场换边以后两边的比分跟着队换过来
        sync_scores(track, map.ct_score, map.t_score);
        // round_wins 后来才写上的：补上怎么赢的
        for r in track.rounds.iter_mut().filter(|r| r.reason.is_empty()) {
            if let Some((_, raw)) = map.round_wins.iter().find(|(n, _)| *n as i64 == r.round) {
                r.reason = rules::win_reason(raw);
            }
        }

        // 半场换边
        if prev_map_phase != "intermission" && map.phase == "intermission" {
            let total = track.ct + track.t;
            if track.halftimes.insert(total) {
                // matchId / matchNumber 是第 4 步 7a 审查加的字段：自带的自动化“半场”照它在每张图之间轮着换说法
                let mut data = obj(
                    json!({"ctScore": track.ct, "tScore": track.t, "matchId": track.key, "matchNumber": track.number}),
                );
                if let Some((mine, theirs)) = track.mine() {
                    data.insert("myScore".into(), json!(mine));
                    data.insert("enemyScore".into(), json!(theirs));
                }
                out.push(event(EV_HALFTIME, data));
            }
        }

        // 比赛结束
        if prev_map_phase != "gameover" && map.phase == "gameover" && !track.ended {
            track.ended = true;
            let stats = track.stats.unwrap_or_default();
            let mut data = obj(json!({
                "map": track.map,
                "mode": track.mode,
                "ctScore": track.ct,
                "tScore": track.t,
                "result": track.result(),
                "kills": stats.kills,
                "deaths": stats.deaths,
                "assists": stats.assists,
                "mvps": stats.mvps,
                "score": stats.score,
            }));
            if let Some((mine, theirs)) = track.mine() {
                data.insert("myScore".into(), json!(mine));
                data.insert("enemyScore".into(), json!(theirs));
            }
            // 这一张图的全部（比赛结束卡片的数据，第 4 步 7a 加的字段：每回合谁赢、你的数据……）
            let card = match_data(track, now_ms, true);
            data.insert("match".into(), card.clone());
            out.push(event(EV_MATCH_ENDED, data));
            self.last_match = Some(card);
        }
    }

    /// 现在这一局给页面的数据（`cs2.state` 的 `structuredContent`）：没在打时 `playing: false`，带上一张打完的。
    pub fn match_view(&self, now_ms: u64) -> Value {
        match &self.track {
            Some(track) if self.claimed => {
                let mut v = match_data(track, now_ms, track.ended);
                v["phase"] = json!(self.native);
                v["phaseName"] = json!(phase_label(&self.native));
                v["updatedAtMs"] = json!(self.last_ms);
                v
            }
            _ => json!({
                "playing": false,
                "connected": self.claimed,
                "phase": if self.claimed { self.native.as_str() } else { "" },
                "updatedAtMs": self.last_ms,
                "lastMatch": self.last_match,
            }),
        }
    }

    /// 结果卡片的一句摘要（`cs2.state` 在打的时候给她的字的第一行；悬浮窗、游戏里只显示它）：“荒漠迷城 我们 1 : 1 对面 · 第 3 回合”，
    /// 打完了写赢了还是输了。没在打时 None（没有卡片）。
    pub fn card_summary(&self) -> Option<String> {
        let track = self.track.as_ref().filter(|_| self.claimed)?;
        let map = rules::map_label(&track.map);
        let score = track.score_text();
        let tail = match (track.ended, track.current) {
            (true, _) => match result_label(track.result()) {
                "" => "打完了".to_string(),
                result => result.to_string(),
            },
            (false, Some(round)) => format!("第 {round} 回合"),
            (false, None) => phase_label(&self.native).to_string(),
        };
        Some(format!("{map} {score} · {tail}"))
    }

    /// 给她的一份（`cs2.state` 的 `content`）：短、中文、只有事实。`off` = 收不到数据时为什么（插件给的一句）。
    pub fn state_for_her(&self, now_ms: u64, off: &str) -> Value {
        if !self.claimed {
            let mut v = json!({"status": "no_data", "text": off});
            if let Some(last) = &self.last_match {
                v["lastMatch"] = brief(last);
            }
            return v;
        }
        let Some(track) = &self.track else {
            let mut v = json!({"status": "menu", "text": "CS2 开着，在主菜单，没在对局里"});
            if let Some(last) = &self.last_match {
                v["lastMatch"] = brief(last);
            }
            return v;
        };
        let mut v = json!({
            "status": "ok",
            "map": rules::map_label(&track.map),
            "mode": rules::mode_label(&track.mode),
            "phase": phase_label(&self.native),
            "score": track.score_text(),
            "secondsSinceUpdate": now_ms.saturating_sub(self.last_ms) / 1000,
        });
        if let Some(round) = track.current {
            v["round"] = json!(round);
        }
        if let Some(me) = track.my_team {
            v["myTeam"] = json!(me.as_str());
        }
        if let Some(s) = &track.stats {
            v["myStats"] = json!({"kills": s.kills, "deaths": s.deaths, "assists": s.assists, "mvps": s.mvps, "score": s.score});
        }
        if let Some(s) = &track.state {
            v["me"] = json!({"health": s.health, "armor": s.armor, "helmet": s.helmet, "money": s.money, "roundKills": s.round_kills});
        }
        if let Some(bomb) = &track.bomb {
            v["bomb"] = json!(match bomb.state {
                "planted" => {
                    let left = bomb.explodes_ms.saturating_sub(now_ms) as f64 / 1000.0;
                    format!(
                        "第 {} 回合下了包，约 {:.0} 秒后爆炸",
                        bomb.round,
                        left.ceil()
                    )
                }
                "defused" => format!("第 {} 回合的包拆了", bomb.round),
                "exploded" => format!("第 {} 回合的包炸了", bomb.round),
                _ => format!("第 {} 回合下了包，回合已经结束", bomb.round),
            });
        }
        if track.ended {
            v["result"] = json!(result_label(track.result()));
        }
        v
    }

    /// 这张图每回合的结果（`cs2.rounds`）。
    pub fn rounds_for_her(&self, off: &str) -> Value {
        let Some(track) = self.track.as_ref().filter(|_| self.claimed) else {
            return json!({"status": "no_data", "text": if self.claimed { "CS2 开着，在主菜单，没在对局里" } else { off }});
        };
        json!({
            "status": "ok",
            "map": rules::map_label(&track.map),
            "score": track.score_text(),
            "myTeam": track.my_team.map(Side::as_str),
            "rounds": rounds_json(track),
        })
    }
}

fn result_label(result: &str) -> &'static str {
    match result {
        "win" => "赢了",
        "loss" => "输了",
        "tie" => "平了",
        _ => "",
    }
}

/// 上一张打完的图，给她的一句。
fn brief(card: &Value) -> Value {
    json!({
        "map": card["mapName"],
        "score": card["scoreText"],
        "result": result_label(card["result"].as_str().unwrap_or("")),
    })
}

fn rounds_json(track: &Track) -> Vec<Value> {
    track
        .rounds
        .iter()
        .map(|r| {
            let mut v = json!({"round": r.round, "winner": r.winner.as_str(), "reason": r.reason, "ctScore": r.ct, "tScore": r.t});
            if let Some(won) = r.won {
                v["won"] = json!(won);
            }
            v
        })
        .collect()
}

/// 这一张图给页面、卡片的数据。
fn match_data(track: &Track, now_ms: u64, over: bool) -> Value {
    let mut v = json!({
        "playing": true,
        "over": over,
        "matchId": track.key,
        "map": track.map,
        "mapName": rules::map_name(&track.map),
        "mode": track.mode,
        "modeName": rules::mode_name(&track.mode),
        "startedAtMs": track.started_ms,
        "atMs": now_ms,
        "ctScore": track.ct,
        "tScore": track.t,
        "scoreText": track.score_text(),
        "result": if over { track.result() } else { "" },
        "rounds": rounds_json(track),
    });
    if let Some(round) = track.current {
        v["round"] = json!(round);
    }
    if let Some(me) = track.my_team {
        v["myTeam"] = json!(me.as_str());
        let (mine, theirs) = track.mine().unwrap_or_default();
        v["myScore"] = json!(mine);
        v["enemyScore"] = json!(theirs);
    }
    if let Some(s) = &track.stats {
        v["stats"] = json!({"kills": s.kills, "deaths": s.deaths, "assists": s.assists, "mvps": s.mvps, "score": s.score});
    }
    if let Some(s) = &track.state {
        v["me"] = json!({"health": s.health, "armor": s.armor, "helmet": s.helmet, "money": s.money, "roundKills": s.round_kills, "equipValue": s.equip_value});
    }
    if let Some(b) = &track.bomb {
        v["bomb"] = bomb_data(track, b);
    }
    v
}

fn bomb_data(track: &Track, bomb: &Bomb) -> Value {
    let mut v = json!({
        "matchId": track.key,
        "round": bomb.round,
        "state": bomb.state,
        "plantedAtMs": bomb.planted_ms,
        "explodesAtMs": bomb.explodes_ms,
        "map": track.map,
        "mapName": rules::map_name(&track.map),
    });
    if let Some(at) = bomb.ended_ms {
        v["endedAtMs"] = json!(at);
    }
    v
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
