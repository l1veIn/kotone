//! 英雄联盟开局战绩、这局总结、今天的状态的事实（以前是三条卡片推送 `opening`、`summary`、`today`，ADR 039 D3、ADR 043 D3；
//! 时机照调研 `docs/research/2026-11-25-lol-app-parity.md` 第五节、设计文档 `docs/design/lol-app.md` 第四节）。第 4 步 8b-2 起
//! 推送删了（ADR 068“推送怎么拆”）：插件在同样的时刻报事件，卡片在自带的自动化里（“加载时双方战绩”“这局总结”“今日胜负”），
//! 卡片只带 `{kind, key}`，页面打开时用 `lol.card` 取这里留着 / 现算的数据（`card_tool.rs`）。不叫模型：
//!
//! - **开局战绩**（`lol.scouted`，[`scouted_data`]）：进加载（游戏开始、局内接口还没有游戏时间）以后，10 个人的战绩都查完就报；
//!   进加载 20 秒还没查完也报（`pending` 写还在查几个人）。“这局”页面（`ui://kotone/lol/match`）的数据和 `lol.scout` 的一样，
//!   这局的留着给 `lol.card`。事件里每个人只有事实（连胜连败、这个英雄几局、开黑、隐藏了身份），不评价人（ADR 043 D2）。
//! - **这局总结**（`lol.game_end`，[`game_end_data`]）：从对局里进了结算（`WaitingForStats` / `PreEndOfGame` / `EndOfGame`）就去
//!   读这局的详情，拿到就报；读不到每 5 秒再试，60 秒还没有就不报（调研 G29）。卡片的页面是“单局详情”（`ui://kotone/lol/game`，
//!   带 `justEnded`，[`summary_page`]）；海斗、斗魂竞技场的详情里有每个人的海克斯，卡片上一人一行列出来（ADR 043 B 轮第 3 条）。
//!   卡片头部下面一行是一句预置的话（[`cheer`]，ADR 050 第 5 条：“C麻了”“没事，下把再来”）：插件照固定规则挑、记下（页面按
//!   语言取），事件里带上一局挑的那句（`lastCheer`），自带的自动化照同一条规矩挑得出同一句、写进给她的那句。自定义、训练、观战、
//!   重开局、60 秒还拿不到结果的不报；详情里找不到自己的不报。
//! - **今天的状态**（`lol.lobby`，[`lobby_data`]、[`today`]）：进房间或排队（`Lobby` / `Matchmaking` / `ReadyCheck`）时，用我自己的
//!   战绩（和战绩页同一段）报今天几胜几负、现在几连胜 / 连败；刚打完一局时等它出现在战绩里再报。卡片的数据（今天输了 2 局以上的
//!   英雄、按今天的连胜连败挑的预置的话，[`cheer::today_tier`]）由 `lol.card` 现算（[`today_card_data`]）。
//! - 不报：训练模式、自定义对局（队列 ≤ 0）、观战（这局里没有自己）；Kotone 开的时候已经在对局里了（没看到加载）不报开局战绩；
//!   重开局（提前投降）不报这局总结；重连、刷新不重报（这里记着）。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::host::Host;
use crate::log;
use serde_json::{json, Map, Value};

use super::MatchView;
use crate::client::history;
use crate::client::http::paths;
use crate::client::scout::{self, Summary};
use crate::client::text::{Identity, ScoutPlayer};
use crate::pages;
use crate::LolPlugin;

/// 卡片上那句预置的话（ADR 050 第 5 条）：分档、挑句子，句子在 messages 里。
pub(crate) mod cheer;
/// 今天的状态（进房间或排队时报）：只用我自己的战绩算，纯函数和页面数据在这里。
pub(crate) mod today;

/// 进加载多久还没查完也报开局战绩。
const OPENING_WAIT: Duration = Duration::from_secs(20);
/// 结算后最多等多久这局的详情。
const SUMMARY_WAIT: Duration = Duration::from_secs(60);
const SUMMARY_RETRY: Duration = Duration::from_secs(5);
/// 比这还短的一局算重开局（提前投降的“重开”在 3 分多钟）。
const REMAKE_SECONDS: i64 = 240;

/// 报过哪局的哪种事、这局什么时候进的加载。客户端重连时跟着 `State` 一起清掉（自动化放的卡片同一个 key 原地更新）。
#[derive(Debug, Default)]
pub(crate) struct CardState {
    /// （对局 id，进加载的时刻）。
    loading: Option<(i64, Instant)>,
    /// 开局战绩已经报过（或这局不报）的对局。
    opened: HashSet<i64>,
    /// 这局总结已经排上（或这局不报）的对局。
    summarized: HashSet<i64>,
    /// 最近一局打完的（不算自定义、训练、观战）：回到房间报今天的状态时，等它出现在战绩里再算。
    ended: Option<i64>,
    /// 上一局这局总结挑的那句预置的话（档，第几句）：同一档连着两局时不挑同一句（ADR 050 第 5 条）。不落盘。
    last_cheer: Option<(cheer::Tier, usize)>,
    /// 最近几局这局总结挑的那句（对局 id，页面数据里的 `{tier, index}`），新的在后：卡片的页面用 `lol.card` 取这局总结时带上
    /// （第 4 步 8b-2）。最多 [`OPENINGS_KEPT`] 局，不落盘。
    cheers: std::collections::VecDeque<(i64, Value)>,
    /// 最近几局开局战绩的数据（对局 id，“这局”页面的数据），新的在后：卡片的页面晚点打开也按 key 取得到（`lol.card`，ADR 068
    /// 第 8a 期审查后）。最多 [`OPENINGS_KEPT`] 局，不落盘。
    openings: std::collections::VecDeque<(i64, Value)>,
}

/// 开局战绩的数据留最近几局（[`CardState::openings`]）。
pub(crate) const OPENINGS_KEPT: usize = 5;

impl CardState {
    /// 记下这局开局战绩的数据（同一局再记换成新的）。
    pub(crate) fn keep_opening(&mut self, game_id: i64, page: Value) {
        self.openings.retain(|(id, _)| *id != game_id);
        self.openings.push_back((game_id, page));
        while self.openings.len() > OPENINGS_KEPT {
            self.openings.pop_front();
        }
    }

    /// 记下的那局开局战绩的数据。
    pub(crate) fn opening(&self, game_id: i64) -> Option<Value> {
        self.openings
            .iter()
            .find(|(id, _)| *id == game_id)
            .map(|(_, page)| page.clone())
    }

    /// 记下这局总结挑的那句（同一局再记换成新的）。
    pub(crate) fn keep_cheer(&mut self, game_id: i64, cheer: Value) {
        self.cheers.retain(|(id, _)| *id != game_id);
        self.cheers.push_back((game_id, cheer));
        while self.cheers.len() > OPENINGS_KEPT {
            self.cheers.pop_front();
        }
    }

    /// 记下的那局这局总结挑的那句（页面数据里的 `{tier, index}`）。
    pub(crate) fn cheer(&self, game_id: i64) -> Option<Value> {
        self.cheers
            .iter()
            .find(|(id, _)| *id == game_id)
            .map(|(_, cheer)| cheer.clone())
    }

    /// 这一轮在对局里（`in_game`）：该不该报这局的开局战绩。`live_ready` = 局内接口已经有游戏时间（不是加载了）；
    /// `fetched` = 10 个人都查完了。返回 true 时已经记成发过。
    pub(crate) fn opening_due(
        &mut self,
        game_id: i64,
        live_ready: bool,
        fetched: bool,
        now: Instant,
    ) -> bool {
        if self.opened.contains(&game_id) {
            return false;
        }
        let since = match self.loading {
            Some((id, since)) if id == game_id => since,
            _ if live_ready => {
                // 第一次看到这局时已经开打了（Kotone 晚开、重连）：不是“开局”，不报
                self.opened.insert(game_id);
                return false;
            }
            _ => {
                self.loading = Some((game_id, now));
                now
            }
        };
        if fetched || now.duration_since(since) >= OPENING_WAIT {
            self.opened.insert(game_id);
            return true;
        }
        false
    }

    /// 这局刚结束：该不该去报这局总结（一局一次）。
    pub(crate) fn summary_due(&mut self, game_id: i64) -> bool {
        self.summarized.insert(game_id)
    }
}

/// 这局报不报：自定义、训练（队列 ≤ 0）不报；观战（这局里没有自己）不报。
pub(crate) fn eligible(queue_id: i64, mode: &str, players: &[ScoutPlayer]) -> bool {
    queue_id > 0 && !mode.eq_ignore_ascii_case("PRACTICETOOL") && players.iter().any(|p| p.me)
}

fn summaries(view: &MatchView) -> Vec<Option<Summary>> {
    view.players
        .iter()
        .map(|p| {
            p.history
                .as_ref()
                .map(|h| scout::summarize(&h.games, p.champion_id, view.queue_id))
        })
        .collect()
}

/// 这局总结那张卡片的页面数据：单局详情的页面数据（[`pages::game_page_for`]）带上“刚结束”的头部（设计文档第三节 3）和卡片上
/// 那句预置的话（ADR 050 第 5 条，`cheer` 是 [`cheer::Cheer::page`] 的样子；没挑出来时没有）。
pub(crate) fn summary_page(mut page: Value, cheer: Option<Value>) -> Value {
    page["justEnded"] = json!(true);
    if let Some(cheer) = cheer {
        page["cheer"] = cheer;
    }
    page
}

/// 这局总结挑哪句预置的话（ADR 050 第 5 条）：按这局我的事实分档（[`cheer::game_tier`]），对局 id 取模，`last` 是上一局挑的。
/// 详情里找不到我时 None。自带的自动化照 `lol.game_end` 的事实用同一条规矩挑得出同一句。
pub(crate) fn pick_cheer(
    page: &Value,
    me: &str,
    game_id: i64,
    last: Option<(cheer::Tier, usize)>,
) -> Option<cheer::Cheer> {
    cheer::MyGame::of(page, me).and_then(|g| cheer::pick_game(cheer::game_tier(&g), game_id, last))
}

/// 这局是不是重开局（提前投降、有人没进）。
pub(crate) fn remake(detail: &Value) -> bool {
    let early = detail["participants"].as_array().is_some_and(|ps| {
        ps.iter().any(|p| {
            p["stats"]["gameEndedInEarlySurrender"]
                .as_bool()
                .unwrap_or(false)
        })
    });
    let seconds = detail["gameDuration"].as_i64().unwrap_or(0);
    early || (seconds > 0 && seconds < REMAKE_SECONDS)
}

/// 详情是不是出来了（结算后一会儿才有：没有人或没有数据时还不算）。
fn detail_ready(detail: &Value) -> bool {
    detail["participants"]
        .as_array()
        .is_some_and(|ps| !ps.is_empty() && ps.iter().all(|p| p["stats"].is_object()))
}

/// `lol.game_end` 的数据（ADR 050 第 6 条；清单 `[[events]]` 里登记的字段，camelCase）：只放事实。`streak` 是算上这局
/// 今天现在几连胜（正）/ 几连败（负），读不到今天的战绩时 None（两个字段都不给）；结算详情里没有五杀这一项时不给 `pentaKill`。
pub(crate) fn game_end_data(
    page: &Value,
    g: &cheer::MyGame,
    streak: Option<i64>,
    last_cheer: Option<(cheer::Tier, usize)>,
) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("win".into(), json!(g.win));
    data.insert("queue".into(), json!(page["queue"].as_str().unwrap_or("")));
    data.insert(
        "durationSeconds".into(),
        json!(page["durationS"].as_i64().unwrap_or(0)),
    );
    data.insert("champion".into(), json!(g.champion));
    data.insert("kills".into(), json!(g.kills));
    data.insert("deaths".into(), json!(g.deaths));
    data.insert("assists".into(), json!(g.assists));
    data.insert("damageRank".into(), json!(g.damage_rank));
    if let Some(penta) = g.penta {
        data.insert("pentaKill".into(), json!(penta));
    }
    if let Some(streak) = streak {
        data.insert("todayWinStreak".into(), json!(streak.max(0)));
        data.insert("todayLossStreak".into(), json!((-streak).max(0)));
    }
    // ADR 068 第 8a 期：卡片的页面拿它取这局总结的数据（`lol.card`）
    data.insert("gameId".into(), page["gameId"].clone());
    // 第 8a 期审查后：自动化挑预置的那句要的依据（自动化不记东西）——上一局按同一条规矩挑的那句（档、第几句；这局之前没有时
    // null）。规矩：档按这局的事实（[`cheer::game_tier`]），第几句 = gameId 对这一档的句数取模，和上一局同一档同一句时换下一句
    data.insert(
        "lastCheer".into(),
        last_cheer.map_or(
            Value::Null,
            |(tier, index)| json!({"tier": tier.id(), "index": index}),
        ),
    );
    data
}

/// `lol.scouted` 的数据（ADR 068 第 8a 期）：这局的编号、队列，还没查完的、隐藏了身份查不到的有几个人。和开局战绩的页面数据
/// 同一时刻、同一份。
pub(crate) fn scouted_data(view: &MatchView) -> Map<String, Value> {
    let count = |f: &dyn Fn(&ScoutPlayer) -> bool| view.players.iter().filter(|p| f(p)).count();
    let mut data = Map::new();
    data.insert("gameId".into(), json!(view.game_id));
    data.insert("queueId".into(), json!(view.queue_id));
    data.insert(
        "pending".into(),
        json!(count(
            &|p| p.identity == Identity::Known && p.history.is_none()
        )),
    );
    data.insert(
        "hidden".into(),
        json!(count(&|p| p.identity == Identity::Hidden)),
    );
    // 第 8a 期审查后：每个人不带玩家名的事实（以前开局战绩给她的那句要的都在这里，自带的自动化“加载时双方战绩”照它拼）
    data.insert("mode".into(), json!(view.mode));
    data.insert("randomPick".into(), json!(view.random));
    let summaries = summaries(view);
    let players: Vec<Value> = view
        .players
        .iter()
        .zip(&summaries)
        .map(|(p, s)| scouted_player(p, s.as_ref(), view.random))
        .collect();
    data.insert("players".into(), Value::Array(players));
    data
}

/// `lol.scouted` 的 `players` 里的一个人：哪边、英雄、开黑分组、看不看得到、还在不在查，查到了的最近战绩（几局、胜几局、
/// 连胜连败、这个英雄几局胜几局、单双排段位）和两个照固定规则的标记（这个英雄最近没玩过、常玩；随机英雄的模式都是 false）。
/// 没有玩家名。
fn scouted_player(p: &ScoutPlayer, s: Option<&Summary>, random: bool) -> Value {
    let rank = p.history.as_ref().and_then(|h| h.rank.clone());
    let mut row = json!({
        "team": if p.ally { "ally" } else { "enemy" },
        "me": p.me,
        "championId": p.champion_id,
        "champion": p.short,
        "position": p.position,
        "party": p.party.filter(|id| *id > 0),
        "hidden": p.identity == Identity::Hidden,
        "pending": p.pending(),
        "rank": rank,
    });
    if let Some(s) = s.filter(|s| s.games > 0) {
        row["games"] = json!(s.games);
        row["wins"] = json!(s.wins);
        row["streak"] = json!(s.streak);
        row["champGames"] = json!(s.champ_games);
        row["champWins"] = json!(s.champ_wins);
        row["firstTime"] = json!(!random && scout::first_time(s));
        row["mainChampion"] = json!(!random && !scout::first_time(s) && scout::main_champion(s));
    }
    row
}

/// `lol.lobby` 的数据（ADR 068 第 8a 期）：今天几局、几胜几负、现在几连胜（正）/ 几连败（负），客户端给的是不是全是今天的。
/// `list` 是我的战绩列表（客户端的原样），和“今天的状态”那张卡片同一份（[`today_card_data`]）。
pub(crate) fn lobby_data(
    list: &Value,
    date: &str,
    date_of: impl Fn(i64) -> String,
) -> Map<String, Value> {
    let games = history::parse_match_list(list);
    let todays = today::today_games(&games, date, date_of);
    let wins = todays.iter().filter(|g| g.win).count();
    let listed = today::listed_ids(list).len();
    let capped = !todays.is_empty() && todays.len() == games.len() && listed >= today::CAPPED_FROM;
    let mut data = Map::new();
    data.insert("date".into(), json!(date));
    data.insert("games".into(), json!(todays.len()));
    data.insert("wins".into(), json!(wins));
    data.insert("losses".into(), json!(todays.len() - wins));
    data.insert("streak".into(), json!(today::streak(&todays)));
    data.insert("capped".into(), json!(capped));
    data
}

impl LolPlugin {
    /// 后台每一轮的最后：按阶段决定报不报开局战绩、这局总结、今天的状态（`previous` 是上一轮的客户端阶段）。
    pub(super) fn auto_cards(
        &self,
        host: &Arc<dyn Host>,
        previous: &str,
        phase: &str,
        live_ready: bool,
    ) {
        if crate::client::in_game_phase(phase) {
            self.opening_card(host.as_ref(), live_ready);
        } else if crate::client::in_game_phase(previous)
            && matches!(phase, "WaitingForStats" | "PreEndOfGame" | "EndOfGame")
        {
            self.summary_card(host);
        }
        // 进房间或排队（从别的阶段进来：打完一局回来、Kotone 刚连上客户端）：今天的状态
        if today::lobby_phase(phase) && !today::lobby_phase(previous) {
            self.today_card(host);
        }
    }

    fn opening_card(&self, host: &dyn Host, live_ready: bool) {
        let due = {
            let mut s = self.state();
            let Some((game_id, fetched)) = s.current.as_ref().map(|m| {
                // 只等查得到的人：隐藏了身份的、电脑不查（ADR 043 D9）
                let fetched = m.members.len() >= 2
                    && m.pending.is_empty()
                    && m.members
                        .iter()
                        .filter(|x| x.identity == Identity::Known)
                        .all(|x| m.histories.contains_key(&x.puuid));
                (m.game_id, fetched)
            }) else {
                return;
            };
            s.cards
                .opening_due(game_id, live_ready, fetched, Instant::now())
                .then_some(game_id)
        };
        let Some(game_id) = due else { return };
        let data = self.loaded_data();
        let Some(view) = self.match_view(data.as_deref()) else {
            return;
        };
        let native_mode = self
            .state()
            .current
            .as_ref()
            .map(|m| m.mode.clone())
            .unwrap_or_default();
        if !eligible(view.queue_id, &native_mode, &view.players) {
            log::log(&format!(
                "lol: 这局（队列 {}）不报开局战绩（自定义、训练或观战）",
                view.queue_id
            ));
            return;
        }
        let page = pages::match_page_in(
            &view.players,
            &view.puuids,
            view.game_id,
            view.queue_id,
            &view.mode,
            view.random,
            data.as_deref(),
            &view.stage,
        );
        // 这局的页面数据留着给 `lol.card`（自带的自动化放的卡片只带 key；存一份快照，重启以后、挤出内存以后照样是这一刻的，
        // ADR 066），再报 `lol.scouted`（ADR 068 第 8a 期）
        self.card_store(host).save(
            "opening",
            &game_id.to_string(),
            &page,
            crate::pushes::now_ms(),
        );
        self.state().cards.keep_opening(game_id, page);
        host.game_event(
            super::LOL,
            "lol.scouted",
            "lol/client",
            scouted_data(&view),
            None,
        );
    }

    fn summary_card(&self, host: &Arc<dyn Host>) {
        let (game_id, lcu, me) = {
            let mut s = self.state();
            let Some(m) = s.current.as_ref() else { return };
            let game_id = m.game_id;
            let me = s
                .client
                .as_ref()
                .and_then(|c| c.me.clone())
                .unwrap_or_default();
            let custom = m.queue_id <= 0 || m.mode.eq_ignore_ascii_case("PRACTICETOOL");
            let watching = !me.is_empty() && !m.members.iter().any(|x| x.puuid == me);
            let Some(lcu) = s.client.as_ref().map(|c| c.lcu.clone()) else {
                return;
            };
            if !s.cards.summary_due(game_id) {
                return;
            }
            if custom || watching {
                log::log(&format!(
                    "lol: 这局（{game_id}）不报这局总结（自定义、训练或观战）"
                ));
                return;
            }
            s.cards.ended = Some(game_id);
            (game_id, lcu, me)
        };
        let data = self.loaded_data();
        let task_host = host.clone();
        let state = self.state.clone();
        let store = self.card_store(host.as_ref());
        host.spawn(Box::pin(async move {
            let deadline = Instant::now() + SUMMARY_WAIT;
            let detail = loop {
                match lcu.get(&paths::game(game_id)).await {
                    Ok(detail) if detail_ready(&detail) => break detail,
                    _ => {}
                }
                if Instant::now() >= deadline {
                    log::log(&format!(
                        "lol: 这局（{game_id}）结算后 60 秒还拿不到结果，不报这局总结"
                    ));
                    return;
                }
                tokio::time::sleep(SUMMARY_RETRY).await;
            };
            if remake(&detail) {
                log::log(&format!("lol: 这局（{game_id}）是重开局，不报这局总结"));
                return;
            }
            let Some(page) = pages::game_page_for(&detail, data.as_deref(), Some(&me)) else {
                return;
            };
            // “这局”页面结算时的“刚结束”（调研 G29）：我那一队赢没赢、时长
            if let Some(mine) = page["teams"]
                .as_array()
                .and_then(|t| t.iter().find(|t| t["ally"] == json!(true)))
            {
                let result = pages::MatchResult {
                    win: mine["win"].as_bool().unwrap_or(false),
                    duration_s: page["durationS"].as_i64().unwrap_or(0),
                    game_id,
                };
                if let Some(m) = state
                    .lock()
                    .unwrap()
                    .current
                    .as_mut()
                    .filter(|m| m.game_id == game_id)
                {
                    m.result = Some(result);
                }
            }
            // 卡片上那句预置的话（ADR 050 第 5 条）：按这局的事实分档，上一局挑的那句记在插件状态里；这局挑的记下给 `lol.card`
            let (last_cheer, picked) = {
                let mut s = state.lock().unwrap();
                let last = s.cards.last_cheer;
                let picked = pick_cheer(&page, &me, game_id, last).map(|line| {
                    s.cards.last_cheer = Some((line.tier, line.index));
                    s.cards.keep_cheer(game_id, line.page());
                    line.page()
                });
                (last, picked)
            };
            let mine = cheer::MyGame::of(&page, &me);
            // lol.game_end 的“今天几连胜 / 连败”：读一次我的战绩（这一局多半还没进去，按这局的结果接上）
            let streak = match &mine {
                Some(g) => match lcu.get(&paths::matches(&me)).await {
                    Ok(list) => Some(today::streak_after(
                        &list,
                        game_id,
                        page["createdMs"].as_i64().unwrap_or(0),
                        g.win,
                        today::local_date,
                    )),
                    Err(error) => {
                        log::log(&format!(
                            "lol: 读不到自己的战绩，这局结算的事里没有今天的连胜连败：{error}"
                        ));
                        None
                    }
                },
                None => None,
            };
            let event = mine
                .as_ref()
                .map(|g| game_end_data(&page, g, streak, last_cheer));
            match event {
                Some(data) => {
                    // 卡片那一刻的样子（单局详情 + 刚结束 + 挑的那句）存下来：重启以后、客户端没开时照样打得开（ADR 066 快照）
                    store.save(
                        "summary",
                        &game_id.to_string(),
                        &summary_page(page.clone(), picked),
                        crate::pushes::now_ms(),
                    );
                    task_host.game_event(super::LOL, "lol.game_end", "lol/client", data, None)
                }
                None => log::log(&format!(
                    "lol: 这局（{game_id}）的结算详情里找不到自己，不报 lol.game_end"
                )),
            }
        }));
    }

    /// 进房间或排队：报 `lol.lobby`（ADR 068 第 8a 期；读的是本机客户端的接口）。读我自己的战绩（和战绩页同一段）；刚打完一局时
    /// 等它出现在战绩里（每 5 秒看一次，最多 60 秒，到了照样用读到的报）。今天还没打过照报（`games = 0`，自带的自动化不放卡片）。
    fn today_card(&self, host: &Arc<dyn Host>) {
        self.today_card_at(host, crate::pushes::now_ms);
    }

    /// [`Self::today_card`]，“今天”照 `now` 算（测试给固定时间，068 收尾：以前测试用真时间，00:00–00:02 跑会把 2 分钟前那局
    /// 算成昨天）。
    fn today_card_at(&self, host: &Arc<dyn Host>, now: fn() -> i64) {
        let (lcu, me, ended) = {
            let s = self.state();
            let Some(c) = s.client.as_ref() else { return };
            (c.lcu.clone(), c.me.clone(), s.cards.ended)
        };
        let task_host = host.clone();
        let state = self.state.clone();
        let store = self.card_store(host.as_ref());
        let data = self.loaded_data();
        host.spawn(Box::pin(async move {
            let me = match me {
                Some(me) => me,
                None => {
                    let read = lcu.get(paths::ME).await.ok();
                    let Some(me) = read
                        .as_ref()
                        .and_then(|v| v["puuid"].as_str())
                        .filter(|p| !p.is_empty())
                        .map(str::to_string)
                    else {
                        log::log("lol: 读不到自己是谁，不报今天的状态");
                        return;
                    };
                    if let Some(c) = state.lock().unwrap().client.as_mut() {
                        c.me = Some(me.clone());
                    }
                    me
                }
            };
            let deadline = Instant::now() + SUMMARY_WAIT;
            let list = loop {
                let late = Instant::now() >= deadline;
                match lcu.get(&paths::matches(&me)).await {
                    // 刚打完的那一局已经在战绩里了（或者这次没有刚打完的）
                    Ok(list)
                        if late
                            || !matches!(ended, Some(id) if !today::listed_ids(&list).contains(&id)) =>
                    {
                        break list
                    }
                    Err(error) if late => {
                        log::log(&format!("lol: 读不到自己的战绩，不报今天的状态：{error}"));
                        return;
                    }
                    _ => {}
                }
                tokio::time::sleep(SUMMARY_RETRY).await;
            };
            let date = today::local_date(now());
            // 这一刻今天的状态存下来（同一天再回到房间换成新的；过了几天打开老对话里的卡片照样是那天的，ADR 066 快照）
            if let Some(card) = today_card_data(&list, &date, today::local_date, data.as_deref()) {
                store.save("today", &date, &card, now());
            }
            task_host.game_event(
                super::LOL,
                "lol.lobby",
                "lol/client",
                lobby_data(&list, &date, today::local_date),
                None,
            );
        }));
    }
}

/// 今天的状态那张卡片的数据（页面 `ui://kotone/lol/today`，`lol.card` kind = today）：`list` 是我的战绩列表（客户端的原样）。
/// 今天还没打过时 None。
pub(crate) fn today_card_data(
    list: &Value,
    date: &str,
    date_of: impl Fn(i64) -> String,
    data: Option<&crate::client::GameData>,
) -> Option<Value> {
    let games = history::parse_match_list(list);
    let todays = today::today_games(&games, date, date_of);
    if todays.is_empty() {
        return None;
    }
    // 客户端给的这几局全是今天的：今天可能还有更早的
    let listed = today::listed_ids(list).len();
    let capped = (todays.len() == games.len() && listed >= today::CAPPED_FROM).then_some(listed);
    Some(today::today_page(date, &todays, capped, data))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 三张卡片的页面是清单里的、要“读客户端数据”（8b-2 起推送删了：卡片在自带的自动化里，页面照旧）；报的三种事要“读客户端
    /// 数据”。8d-2b 起查 0.2 清单（没有推送这一节）：旧地址照 `OLD_PAGES` 换到清单里的页面或卡片，整页要“读客户端数据”（卡片
    /// 跟着发它的自动化，自己不写开关）。
    #[test]
    fn the_card_pages_and_events_are_declared_in_the_manifest() {
        let m = crate::plugin::manifest();
        for kind in ["lol.scouted", "lol.game_end", "lol.lobby"] {
            let spec = crate::event_spec(kind).expect(kind);
            assert_eq!(spec.needs, ["client"], "{kind}");
        }
        for page in [pages::PAGE_MATCH, pages::PAGE_GAME, pages::PAGE_TODAY] {
            let new = crate::moved_page(page).unwrap_or_else(|| panic!("{page}"));
            if let Some(p) = m.pages.iter().find(|p| p.uri == new) {
                assert_eq!(p.needs, ["client"], "{page}");
            }
        }
    }

    /// 战绩列表（客户端的原样，新的在前）：`(id, 开局时间, 英雄, 赢没赢)`；每局 20 分钟。
    pub(crate) fn match_list(games: &[(i64, i64, i64, bool)]) -> Value {
        json!({"games": {"games": games.iter().map(|(id, at, champion, win)| json!({
            "gameId": id, "queueId": 2400, "gameMode": "KIWI", "gameType": "MATCHED_GAME",
            "gameCreation": at, "gameDuration": 1200,
            "participants": [{"championId": champion, "stats": {"win": win, "kills": 4, "deaths": 2, "assists": 9}}],
        })).collect::<Vec<_>>()}})
    }

    /// 日期按 UTC（测试不依赖本机时区；分界的细节见 `today::tests`）。
    pub(crate) fn utc(ms: i64) -> String {
        if ms >= 86_400_000 {
            "2026-11-26".into()
        } else {
            "2026-11-25".into()
        }
    }

    /// 今天的状态那张卡片的数据：同样的战绩算出来一模一样，多打一局内容才变；今天还没打过没有；客户端给的 20 局以上全是今天的时
    /// 标出来。（一天一个 key、不给她留话在自带的自动化“今日胜负”里，外壳的 `automation/lol_tests.rs` 查。）
    #[test]
    fn the_today_card_data_follows_todays_games() {
        let day = 86_400_000;
        let list = match_list(&[
            (3, day + 7_200_000, 157, false),
            (2, day + 3_600_000, 157, false),
            (1, day - 3_600_000, 103, true),
        ]);
        let card = today_card_data(&list, "2026-11-26", utc, None).expect("今天打过");
        assert_eq!(card["games"], 2, "昨天那一局不算");
        assert_eq!(card["streak"], -2);
        assert_eq!(card["lostOften"][0]["champion"]["id"], 157);
        assert_eq!(card["capped"], false);
        // 同样的战绩：一模一样
        assert_eq!(
            today_card_data(&list, "2026-11-26", utc, None).unwrap(),
            card
        );
        // 又打了一局：同一个 key，内容变了
        let more = match_list(&[
            (4, day + 9_000_000, 103, true),
            (3, day + 7_200_000, 157, false),
            (2, day + 3_600_000, 157, false),
        ]);
        let next = today_card_data(&more, "2026-11-26", utc, None).unwrap();
        assert_ne!(next, card);
        assert_eq!(next["streak"], 1);
        // 第二天还没打：没有
        assert!(today_card_data(&list, "2026-11-27", utc, None).is_none());
        assert!(today_card_data(&json!({}), "2026-11-26", utc, None).is_none());
        // 客户端给的 20 局全是今天的：只看了最近 20 局
        let busy: Vec<(i64, i64, i64, bool)> = (0..20)
            .map(|i| (100 - i, day + 3_000_000 - i * 60_000, 22, i % 2 == 0))
            .collect();
        let capped = today_card_data(&match_list(&busy), "2026-11-26", utc, None).unwrap();
        let data = &capped;
        assert_eq!(
            (data["capped"].as_bool(), data["limit"].as_u64()),
            (Some(true), Some(20))
        );
    }
    use crate::client::history::{GameRecord, PlayerHistory};

    pub(crate) fn player(
        short: &str,
        ally: bool,
        me: bool,
        party: Option<i64>,
        games: &[bool],
    ) -> ScoutPlayer {
        ScoutPlayer {
            champion: short.into(),
            alias: String::new(),
            short: short.into(),
            champion_id: 1,
            name: format!("{short}的玩家"),
            ally,
            me,
            party,
            history: Some(PlayerHistory {
                privacy: "PUBLIC".into(),
                games: games
                    .iter()
                    .enumerate()
                    .map(|(i, win)| GameRecord {
                        game_id: i as i64,
                        queue_id: 2400,
                        champion_id: 2,
                        win: *win,
                        kills: if *win { 8 } else { 1 },
                        deaths: if *win { 3 } else { 12 },
                        assists: 10,
                        damage: if *win { 40_000 } else { 9_000 },
                        duration_s: 1200,
                        ..GameRecord::default()
                    })
                    .collect(),
                ..PlayerHistory::default()
            }),
            profile_icon_id: None,
            spells: [0, 0],
            position: String::new(),
            identity: Identity::Known,
        }
    }

    pub(crate) fn view(players: Vec<ScoutPlayer>) -> MatchView {
        MatchView {
            puuids: (0..players.len()).map(|i| format!("p{i}")).collect(),
            players,
            game_id: 42,
            queue_id: 2400,
            mode: "海克斯大乱斗".into(),
            random: true,
            stage: pages::MatchStage::default(),
        }
    }

    /// 这十个人的“这局”页面数据（开局战绩那张卡片的页面，`lol.card` kind = opening；`pushes/before_068.rs` 拿它对照冻结的推送）。
    pub(crate) fn opening_page(view: &MatchView) -> Value {
        pages::match_page_in(
            &view.players,
            &view.puuids,
            view.game_id,
            view.queue_id,
            &view.mode,
            view.random,
            None,
            &view.stage,
        )
    }

    #[test]
    fn opening_waits_for_the_histories_or_twenty_seconds_and_only_once() {
        let t0 = Instant::now();
        let mut s = CardState::default();
        // 进加载，还在查：不发
        assert!(!s.opening_due(42, false, false, t0));
        assert!(!s.opening_due(42, false, false, t0 + Duration::from_secs(10)));
        // 查完了：发；之后（对局中、重连）不再发
        assert!(s.opening_due(42, false, true, t0 + Duration::from_secs(12)));
        assert!(!s.opening_due(42, true, true, t0 + Duration::from_secs(30)));
        // 下一局：20 秒还没查完也发（开打了也算，进加载时看到过）
        assert!(!s.opening_due(43, false, false, t0));
        assert!(s.opening_due(43, true, false, t0 + OPENING_WAIT));
        // Kotone 开的时候已经开打了：不发
        assert!(!s.opening_due(44, true, true, t0));
        assert!(!s.opening_due(44, true, true, t0 + Duration::from_secs(60)));
        // 这局总结一局一次
        assert!(s.summary_due(42));
        assert!(!s.summary_due(42));
    }

    #[test]
    fn customs_practice_and_spectating_get_no_cards() {
        let me = vec![player("寒冰", true, true, None, &[true])];
        let watcher = vec![player("寒冰", true, false, None, &[true])];
        assert!(eligible(2400, "KIWI", &me));
        assert!(!eligible(0, "CLASSIC", &me));
        assert!(!eligible(-1, "CLASSIC", &me));
        assert!(!eligible(2400, "PRACTICETOOL", &me));
        assert!(!eligible(2400, "KIWI", &watcher));
    }

    pub(crate) fn page(my_damage: i64, win: bool) -> Value {
        json!({
            "gameId": 42, "queue": "海克斯大乱斗", "durationS": 1112,
            "teams": [
                {"teamId": 100, "win": win, "players": [
                    {"puuid": "me", "champion": {"short": "寒冰"}, "kills": 12, "deaths": 3, "assists": 20, "damage": my_damage},
                    {"puuid": "a", "champion": {"short": "锤石"}, "kills": 1, "deaths": 5, "assists": 25, "damage": 30_000},
                ]},
                {"teamId": 200, "win": !win, "players": [
                    {"puuid": "b", "champion": {"short": "亚索"}, "kills": 9, "deaths": 9, "assists": 2, "damage": 90_000},
                ]},
            ],
        })
    }

    /// ADR 050 第 5 条：这局总结的那句预置的话放进卡片的页面数据（页面按语言取），带“刚结束”的头部；赢了、伤害第一、KDA 5
    /// 以上是“C麻了”那一档。找不到我时挑不出。
    #[test]
    fn the_summary_card_carries_the_preset_line() {
        let won = page(50_000, true);
        let g = cheer::MyGame::of(&won, "me").unwrap();
        assert_eq!(cheer::game_tier(&g), cheer::Tier::Carry);
        let line = pick_cheer(&won, "me", 42, None).unwrap();
        assert_eq!(
            line,
            cheer::pick_game(cheer::Tier::Carry, 42, None).unwrap()
        );
        assert_eq!(line.page()["tier"], "carry");
        let card = summary_page(won.clone(), Some(line.page()));
        assert_eq!(card["justEnded"], true);
        assert_eq!(card["cheer"], line.page());
        assert_eq!(card["teams"], won["teams"]);
        assert!(pick_cheer(&won, "someone", 42, None).is_none());
        assert!(summary_page(won, None).get("cheer").is_none());
        // 输了、伤害第二：“输了”那一档
        let lost = page(10_000, false);
        let g = cheer::MyGame::of(&lost, "me").unwrap();
        assert_eq!(cheer::game_tier(&g), cheer::Tier::Loss);
    }

    /// ADR 050 第 6 条：`lol.game_end` 只放事实，字段都在清单里登记过；读不到今天的战绩时不给连胜连败，
    /// 详情里没有五杀这一项时不给 `pentaKill`。
    #[test]
    fn the_game_end_event_states_the_facts_registered_in_the_manifest() {
        let mut won = page(50_000, true);
        won["teams"][0]["players"][0]["pentaKills"] = json!(1);
        let g = cheer::MyGame::of(&won, "me").unwrap();
        let data = game_end_data(&won, &g, Some(-3), Some((cheer::Tier::Win, 4)));
        assert_eq!(
            Value::Object(data.clone()),
            json!({"win": true, "queue": "海克斯大乱斗", "durationSeconds": 1112, "champion": "寒冰",
                   "kills": 12, "deaths": 3, "assists": 20, "damageRank": 1, "pentaKill": true,
                   "todayWinStreak": 0, "todayLossStreak": 3, "gameId": 42,
                   "lastCheer": {"tier": "win", "index": 4}})
        );
        let spec = crate::event_spec("lol.game_end").expect("lol.game_end 登记了");
        assert_eq!(spec.needs, ["client"]);
        for field in data.keys() {
            assert!(spec.data.contains_key(field), "data.{field} 没登记");
        }
        for field in spec.data.keys() {
            assert!(data.contains_key(field), "登记了 data.{field} 却不报");
        }
        // 读不到今天的战绩、详情里没有五杀
        let plain = page(10_000, false);
        let g = cheer::MyGame::of(&plain, "me").unwrap();
        let data = game_end_data(&plain, &g, None, None);
        assert_eq!(data["lastCheer"], Value::Null, "这局之前没挑过");
        assert_eq!(data["win"], false);
        assert_eq!(data["damageRank"], 2);
        for missing in ["pentaKill", "todayWinStreak", "todayLossStreak"] {
            assert!(!data.contains_key(missing), "{missing}");
        }
        assert_eq!(
            game_end_data(&plain, &g, Some(2), None)["todayWinStreak"],
            2,
            "连胜时连败是 0"
        );
    }

    /// ADR 068 第 8a 期审查后：自动化不记东西，只看 `lol.game_end` 的事实（输赢、KDA、伤害第几、五杀、gameId、lastCheer）
    /// 照同一条规矩挑得出和推送卡片上同一句（档、第几句）——连打几局、同一档连着时换句也一样。
    #[test]
    fn the_game_end_facts_pick_the_same_preset_line_as_the_summary_card() {
        // 自动化那边的挑法：只用事件里的字段
        fn pick(
            data: &Map<String, Value>,
            messages: &Map<String, Value>,
        ) -> Option<(String, usize)> {
            let (k, d, a) = (
                data["kills"].as_i64()?,
                data["deaths"].as_i64()?,
                data["assists"].as_i64()?,
            );
            let top = data["damageRank"] == 1;
            let win = data["win"] == true;
            let tier = if data.get("pentaKill") == Some(&json!(true)) {
                cheer::Tier::Penta
            } else if win && top && (k + a) as f64 / d.max(1) as f64 >= cheer::CARRY_KDA {
                cheer::Tier::Carry
            } else if win {
                cheer::Tier::Win
            } else if top {
                cheer::Tier::LostTop
            } else {
                cheer::Tier::Loss
            };
            let n = cheer::lines_in(messages, tier).len();
            let mut index = data["gameId"].as_i64()?.rem_euclid(n as i64) as usize;
            let last = &data["lastCheer"];
            if last["tier"] == tier.id() && last["index"] == index {
                index = (index + 1) % n;
            }
            Some((tier.id().to_string(), index))
        }
        let messages: Map<String, Value> =
            serde_json::from_str(include_str!("../../app/messages/zh-CN.json")).unwrap();
        let count = |damage: i64, win: bool| {
            let g = cheer::MyGame::of(&page(damage, win), "me").unwrap();
            cheer::lines_in(&messages, cheer::game_tier(&g)).len() as i64
        };
        let mut last = None;
        let mut switched = 0;
        // 每一档连打两局，第二局的 gameId 和第一局对句数取模一样：规矩要换下一句
        for (damage, win) in [
            (50_000, true),
            (10_000, false),
            (10_000, true),
            (50_000, false),
        ] {
            let n = count(damage, win);
            for game_id in [7_000 + n, 7_000 + 2 * n, 7_001] {
                let mut game = page(damage, win);
                game["gameId"] = json!(game_id);
                let g = cheer::MyGame::of(&game, "me").unwrap();
                let data = game_end_data(&game, &g, None, last);
                let line = pick_cheer(&game, "me", game_id, last).unwrap();
                assert_eq!(
                    pick(&data, &messages),
                    Some((line.tier.id().to_string(), line.index)),
                    "{damage} {win} {game_id}"
                );
                assert_ne!(last, Some((line.tier, line.index)), "同一档同一句不连着");
                if line.index != game_id.rem_euclid(n) as usize {
                    switched += 1;
                }
                last = Some((line.tier, line.index));
            }
        }
        assert!(switched >= 4, "每一档第二局都换了句：{switched}");
    }

    #[test]
    fn remakes_and_unfinished_details_are_recognized() {
        let full = json!({"gameDuration": 1112, "participants": [{"stats": {"win": true}}]});
        assert!(detail_ready(&full) && !remake(&full));
        assert!(remake(
            &json!({"gameDuration": 200, "participants": [{"stats": {}}]})
        ));
        assert!(remake(&json!({"gameDuration": 900, "participants": [
            {"stats": {"gameEndedInEarlySurrender": true}}
        ]})));
        assert!(!detail_ready(&json!({"participants": []})));
        assert!(!detail_ready(&json!({"httpStatus": 404})));
    }

    // ---------- 走真实流程（ADR 068 第 8a 期审查后）：宿主记下报了什么，本机客户端是本机的一个端口 ----------

    mod flow {
        use std::collections::HashMap;
        use std::sync::Arc;
        use std::time::Instant;

        use crate::host::Host;
        use serde_json::{json, Value};

        use super::super::cheer;
        use super::{match_list, page};
        use crate::client::history::PlayerHistory;
        use crate::client::http::paths;
        use crate::client::GameData;
        use crate::test_host::{serve, until, RecordingHost};
        use crate::watcher::{Client, Match, Member};
        use crate::LolPlugin;

        fn plugin_with(lcu: crate::client::Lcu) -> LolPlugin {
            let plugin = LolPlugin::new();
            {
                let mut s = plugin.state();
                s.client = Some(Client {
                    pid: 0,
                    lcu,
                    me: Some("me".into()),
                });
                s.data = Some(Arc::new(GameData::default()));
            }
            plugin
        }

        /// 固定的“现在”：本机时区 2026-12-05 中午（068 收尾：以前用真时间，00:00–00:02 跑时 2 分钟前那局算成昨天，测试挂）。
        fn noon() -> i64 {
            use chrono::TimeZone;
            chrono::Local
                .with_ymd_and_hms(2026, 12, 5, 12, 0, 0)
                .single()
                .unwrap()
                .timestamp_millis()
        }

        /// 进房间：读战绩、报 `lol.lobby`（今天两局一胜一负），只报这一件（8b-2 起推送删了，卡片在自带的自动化里）。
        #[tokio::test]
        async fn the_lobby_is_reported() {
            let now = noon();
            let list = match_list(&[(3, now - 60_000, 157, false), (2, now - 120_000, 157, true)]);
            let routes = HashMap::from([(paths::matches("me"), list)]);
            let plugin = plugin_with(serve(routes.clone()).await);
            let fake = RecordingHost::new(&[]);
            let host: Arc<dyn Host> = fake.clone();
            plugin.today_card_at(&host, noon);
            until(|| !fake.events().is_empty()).await;
            let events = fake.events();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].0, "lol.lobby");
            assert_eq!(events[0].1["games"], 2);
            assert_eq!(events[0].1["wins"], 1);
            assert_eq!(events[0].1["streak"], -1);
            assert_eq!(events[0].1["date"], "2026-12-05", "今天照给的时间算");
            assert_eq!(fake.order(), ["event:lol.lobby"]);
            // 8b-2 审查后（ADR 066 快照）：这一刻今天的状态存下了，重启以后（新的插件、客户端没开）按日期照样取得到
            let date = events[0].1["date"].as_str().unwrap().to_string();
            let restarted = LolPlugin::new();
            let again: Arc<dyn Host> = RecordingHost::sharing(&fake, &[]);
            let card = restarted
                .card_tool(&again, &json!({"kind": "today", "key": date}))
                .await;
            let data = card.structured_content.unwrap();
            assert_eq!(data["date"], json!(date));
            assert_eq!(data["games"], 2);
            assert_eq!(data["wins"], 1);
        }

        /// 单局详情：我（me，100 队）赢了、伤害全队第一、10/1/5（“带飞”那一档），另外一个队友、一个对面。
        fn detail(game_id: i64) -> Value {
            json!({
                "gameId": game_id, "queueId": 2400, "gameMode": "KIWI", "gameDuration": 1200,
                "gameCreation": crate::pushes::now_ms() - 1_300_000,
                "participantIdentities": [
                    {"participantId": 1, "player": {"gameName": "我", "tagLine": "1", "puuid": "me"}},
                    {"participantId": 2, "player": {"gameName": "乙", "tagLine": "1", "puuid": "b"}},
                    {"participantId": 3, "player": {"gameName": "丙", "tagLine": "1", "puuid": "c"}}
                ],
                "participants": [
                    {"participantId": 1, "teamId": 100, "championId": 22,
                     "stats": {"win": true, "kills": 10, "deaths": 1, "assists": 5, "totalDamageDealtToChampions": 30000}},
                    {"participantId": 2, "teamId": 100, "championId": 157,
                     "stats": {"win": true, "kills": 1, "deaths": 5, "assists": 2, "totalDamageDealtToChampions": 1000}},
                    {"participantId": 3, "teamId": 200, "championId": 103,
                     "stats": {"win": false, "kills": 2, "deaths": 4, "assists": 1, "totalDamageDealtToChampions": 9000}}
                ]
            })
        }

        fn in_match(plugin: &LolPlugin, game_id: i64) {
            plugin.state().current = Some(Match {
                game_id,
                queue_id: 2400,
                mode: "KIWI".into(),
                members: vec![Member {
                    puuid: "me".into(),
                    champion_id: 22,
                    team: 1,
                    ..Member::default()
                }],
                ..Match::default()
            });
        }

        /// 这局总结连打三局（同一档、gameId 对句数取模一样）：第二局卡片上（插件记下给 `lol.card` 的那句）换了一句；`lol.game_end`
        /// 的 `lastCheer` 是上一局卡片上那句（第三局的是第二局那句：规矩的依据照样记着）。
        #[tokio::test]
        async fn two_summaries_in_a_row_switch_the_line_and_the_event_carries_the_last_one() {
            let messages: serde_json::Map<String, Value> =
                serde_json::from_str(include_str!("../../app/messages/zh-CN.json")).unwrap();
            let g = cheer::MyGame::of(&page(50_000, true), "me").unwrap();
            assert_eq!(cheer::game_tier(&g), cheer::Tier::Carry);
            let n = cheer::lines_in(&messages, cheer::Tier::Carry).len() as i64;
            let ids = [9_000 + n, 9_000 + 2 * n, 9_000 + 3 * n];
            let now = crate::pushes::now_ms();
            let mut routes: HashMap<String, Value> = ids
                .iter()
                .map(|id| (paths::game(*id), detail(*id)))
                .collect();
            routes.insert(
                paths::matches("me"),
                match_list(&[(1, now - 60_000, 22, true)]),
            );
            let lcu = serve(routes).await;
            let plugin = plugin_with(lcu.clone());
            let on = RecordingHost::new(&[]);
            let host: Arc<dyn Host> = on.clone();
            for (n, id) in ids.iter().enumerate() {
                in_match(&plugin, *id);
                plugin.summary_card(&host);
                until(|| on.events().len() > n).await;
            }
            let events = on.events();
            let cheer_of = |id: i64| plugin.state().cards.cheer(id).expect("这局挑的那句记下了");
            assert_eq!(cheer_of(ids[0])["tier"], "carry");
            assert_ne!(cheer_of(ids[0]), cheer_of(ids[1]), "同一档连着两局换一句");
            assert_eq!(events[0].1["lastCheer"], Value::Null);
            assert_eq!(events[1].1["lastCheer"], cheer_of(ids[0]));
            assert_eq!(events[1].1["gameId"], ids[1]);
            assert_eq!(events[2].1["lastCheer"], cheer_of(ids[1]));
            assert_eq!(
                on.order(),
                [
                    "event:lol.game_end",
                    "event:lol.game_end",
                    "event:lol.game_end"
                ]
            );
        }

        /// 开局战绩：10 个人（这里 2 个）都查完了，报 `lol.scouted`（每个人不带玩家名的事实），这局的数据留着给 `lol.card`。
        #[tokio::test]
        async fn the_opening_reports_scouted_facts_and_keeps_the_page() {
            {
                let plugin = plugin_with(serve(HashMap::new()).await);
                let game_id = 7_700;
                {
                    let mut s = plugin.state();
                    let history = |riot: &str| PlayerHistory {
                        riot_id: riot.into(),
                        privacy: "PUBLIC".into(),
                        rank: Some("黄金 2".into()),
                        ..PlayerHistory::default()
                    };
                    s.current = Some(Match {
                        game_id,
                        queue_id: 2400,
                        mode: "KIWI".into(),
                        members: vec![
                            Member {
                                puuid: "me".into(),
                                champion_id: 22,
                                team: 1,
                                ..Member::default()
                            },
                            Member {
                                puuid: "b".into(),
                                champion_id: 157,
                                team: 2,
                                party: Some(3),
                                ..Member::default()
                            },
                        ],
                        histories: HashMap::from([
                            ("me".to_string(), history("我#1")),
                            ("b".to_string(), history("乙#1")),
                        ]),
                        ..Match::default()
                    });
                    s.cards.loading = Some((game_id, Instant::now()));
                }
                let fake = RecordingHost::new(&[]);
                plugin.opening_card(fake.as_ref(), false);
                let events = fake.events();
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].0, "lol.scouted");
                let data = &events[0].1;
                assert_eq!(data["gameId"], game_id);
                assert_eq!(data["pending"], 0);
                let players = data["players"].as_array().unwrap();
                assert_eq!(players.len(), 2);
                assert_eq!(players[0]["me"], true);
                assert_eq!(players[1]["team"], "enemy");
                assert_eq!(players[1]["rank"], "黄金 2");
                assert!(
                    !serde_json::to_string(data).unwrap().contains("乙"),
                    "没有玩家名"
                );
                let kept = plugin
                    .state()
                    .cards
                    .opening(game_id)
                    .expect("这局的数据留着");
                assert_eq!(kept["gameId"], game_id);
                assert_eq!(fake.order(), ["event:lol.scouted"]);
            }
        }

        /// 第 4 步 8b-2 审查后（ADR 066“聊天里的卡片是那一刻的快照”）：`lol.card` 先读存下的那一刻。这局总结结算时存下（单局
        /// 详情 + 刚结束 + 挑的那句）；重启以后（新的插件、同一个目录、客户端没开）照样取得到，带着那句；key 写成数字、字都认。
        /// 没存过的局：客户端没开时说 client_closed；没写 key、kind 不对照旧。
        #[tokio::test]
        async fn lol_card_reads_the_summary_saved_at_the_end_after_a_restart() {
            let id = 9_123;
            let now = crate::pushes::now_ms();
            let routes = HashMap::from([
                (paths::game(id), detail(id)),
                (
                    paths::matches("me"),
                    match_list(&[(1, now - 60_000, 22, true)]),
                ),
            ]);
            let plugin = plugin_with(serve(routes).await);
            let first = RecordingHost::new(&[]);
            let host: Arc<dyn Host> = first.clone();
            in_match(&plugin, id);
            plugin.summary_card(&host);
            until(|| !first.events().is_empty()).await;
            let picked = plugin.state().cards.cheer(id).expect("挑了一句");
            let restarted = LolPlugin::new();
            let again: Arc<dyn Host> = RecordingHost::sharing(&first, &[]);
            let card = restarted
                .card_tool(&again, &json!({"kind": "summary", "key": id}))
                .await;
            let data = card.structured_content.unwrap();
            assert_eq!(data["justEnded"], true);
            assert_eq!(data["cheer"], picked, "带着当时挑的那句");
            assert_eq!(data["gameId"], id);
            assert!(data["teams"].is_array());
            let by_text = restarted
                .card_tool(&again, &json!({"kind": "summary", "key": id.to_string()}))
                .await;
            assert_eq!(by_text.structured_content.unwrap(), data);
            let reason = |result: crate::host::ToolResult| {
                result.structured_content.unwrap()["reason"].clone()
            };
            assert_eq!(
                reason(
                    restarted
                        .card_tool(&again, &json!({"kind": "summary", "key": id + 1}))
                        .await
                ),
                "client_closed"
            );
            assert_eq!(
                reason(
                    restarted
                        .card_tool(&again, &json!({"kind": "summary"}))
                        .await
                ),
                "no_key"
            );
            assert_eq!(
                reason(
                    restarted
                        .card_tool(&again, &json!({"kind": "nope", "key": id}))
                        .await
                ),
                "bad_kind"
            );
        }

        /// 开局战绩：内存里只留最近 5 局，挤掉了的照样从存下的取（8b-2 审查后）；存下的没了（太早的、存不进去的）时，内存里有的用
        /// 内存里的（以前的路），内存里也没有的说 not_kept（页面换成卡片上那一行字），不是现在这局又没写 key 的说 no_match。
        #[tokio::test]
        async fn lol_card_opening_survives_eviction_and_falls_back_to_memory() {
            let plugin = plugin_with(serve(HashMap::new()).await);
            let game_id = 7_701;
            {
                let mut s = plugin.state();
                s.current = Some(Match {
                    game_id,
                    queue_id: 2400,
                    mode: "KIWI".into(),
                    members: vec![
                        Member {
                            puuid: "me".into(),
                            champion_id: 22,
                            team: 1,
                            ..Member::default()
                        },
                        Member {
                            puuid: "b".into(),
                            champion_id: 157,
                            team: 2,
                            ..Member::default()
                        },
                    ],
                    histories: ["me", "b"]
                        .into_iter()
                        .map(|p| {
                            (
                                p.to_string(),
                                PlayerHistory {
                                    riot_id: format!("{p}#1"),
                                    privacy: "PUBLIC".into(),
                                    ..PlayerHistory::default()
                                },
                            )
                        })
                        .collect(),
                    ..Match::default()
                });
                s.cards.loading = Some((game_id, Instant::now()));
            }
            let fake = RecordingHost::new(&[]);
            let host: Arc<dyn Host> = fake.clone();
            plugin.opening_card(fake.as_ref(), false);
            assert_eq!(fake.events().len(), 1, "报了 lol.scouted");
            let original = plugin.state().cards.opening(game_id).unwrap();
            // 后面又打了 5 局：这局挤出内存，也不是现在这局了
            for later in 1..=5 {
                plugin
                    .state()
                    .cards
                    .keep_opening(game_id + later, json!({"gameId": game_id + later}));
            }
            plugin.state().current = None;
            assert!(plugin.state().cards.opening(game_id).is_none(), "挤掉了");
            let card = plugin
                .card_tool(&host, &json!({"kind": "opening", "key": game_id}))
                .await;
            assert_eq!(card.structured_content.unwrap(), original, "存下的那一刻");
            // 存下的没了
            std::fs::remove_dir_all(fake.data_dir().join("cards")).unwrap();
            let reason = |result: crate::host::ToolResult| {
                result.structured_content.unwrap()["reason"].clone()
            };
            assert_eq!(
                reason(
                    plugin
                        .card_tool(&host, &json!({"kind": "opening", "key": game_id}))
                        .await
                ),
                "not_kept"
            );
            let kept = plugin
                .card_tool(&host, &json!({"kind": "opening", "key": game_id + 5}))
                .await;
            assert_eq!(
                kept.structured_content.unwrap(),
                json!({"gameId": game_id + 5}),
                "内存里的"
            );
            assert_eq!(
                reason(plugin.card_tool(&host, &json!({"kind": "opening"})).await),
                "no_match"
            );
        }
    }
}
