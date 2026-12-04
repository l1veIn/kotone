//! 状态表（ADR 075，第 4 步 8d-3）：英雄联盟插件按 1 秒的节拍调桥的 `state.put`，整块覆盖命名空间 `lol`。字段在清单 `[state]`
//! 里有说明（[`snapshot`]），技能 `skills/lol/SKILL.md` 也写了。
//!
//! - **只有状态表 1 秒**（[`STATE_TICK`]）：事件判断照旧 2 秒一轮（`watcher.rs` 的 `POLL`），回放、`pacer`、同帧合并都不变。
//!   这一轮自己读一次局内接口（只在客户端说在游戏里时读），客户端的阶段、这局的编号照盯客户端那一轮记下的。
//! - **不在对局里**只写 `phase`（选人、加载、结算时再带这局的编号 `game_id`）：出局时 `me`、`players` 这些就没了。
//! - **只在这次连接读到过阶段以后写**（第 4 步 8d-3 审查）：刚连上（重连）、阶段还没读到时不写。读到阶段时盯客户端那一轮先报了
//!   “可用”，所以写过一份以后宿主那边一定是“可用”，之后的“不可用”不会被“变了才报”吞掉（插件桥那一份写快照时也把记着的
//!   “不可用”忘掉，[`crate::plugin::BridgeHost`]）。
//! - **读不到客户端**（没开、连不上）：盯客户端那一轮先放掉客户端、记下表空了，再报“读客户端数据”不可用，宿主清空命名空间（ADR 075
//!   生命周期）；这里只在连着客户端时写、写时拿着同一把锁、写之前再看一眼开关，所以不会在清空以后又写回旧的。
//! - **绝不留旧的**：这一拍没写（“读客户端数据”关了、客户端放掉了），而表里还有快照、宿主也没清空（`table_written`）时，补写一份
//!   空的 `{}`，只写一次（照 CS2）。插件关了宿主清空。
//! - **不带玩家名**：只有英雄、队伍、分路、数值，物品、技能的名字来自游戏资料；局内接口里的 `riotId`、`summonerName` 不进表。
//!   英雄联盟是 Kotone 自带的插件，命名空间不标不可信（ADR 075）；也就没有玩家写的字能借它进到伙伴或程序那里。
//! - **大小**：十个人（斗魂竞技场十六个）每人至多七件装备、两个技能，几 KB，远在 256 KB 以内（测试锁着）。

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::time::MissedTickBehavior;

use super::{enabled, events, in_game_phase, text, GameData, LiveGame, LivePlayer, SpellTracker};
use crate::host::Host;
use crate::LolPlugin;

/// 状态表的节拍（ADR 075 的 1Hz）。
pub(crate) const STATE_TICK: Duration = Duration::from_secs(1);

/// 状态表的节拍：照常每秒一拍（拍子晚了，下一拍从晚的那一拍起算：两拍之间不短于 1 秒）；测试可以换成手动的
/// （[`crate::testing::StateTicks`]）。
enum Ticks {
    Every(tokio::time::Interval),
    #[cfg(any(test, feature = "test-support"))]
    Manual(tokio::sync::mpsc::UnboundedReceiver<()>),
}

impl Ticks {
    fn every() -> Self {
        let mut tick = tokio::time::interval(STATE_TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Self::Every(tick)
    }

    /// 等下一拍；手动的那一头没了（测试结束）回 false。
    async fn next(&mut self) -> bool {
        match self {
            Self::Every(tick) => {
                tick.tick().await;
                true
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::Manual(ticks) => ticks.recv().await.is_some(),
        }
    }
}

/// 这一拍写没写。
enum Wrote {
    /// 写了一份。
    Snapshot,
    /// 没写：插件关着、“读客户端数据”关着、没连上客户端、这次连接还没读到阶段。
    Nothing,
}

impl LolPlugin {
    /// 每秒写一次状态表；插件桥断了就停。
    pub(super) fn watch_state(self: Arc<Self>, host: Arc<dyn Host>) {
        let task_host = host.clone();
        host.spawn(Box::pin(async move {
            let mut ticks = self.state_ticks();
            while ticks.next().await && !task_host.closed() {
                if let Wrote::Nothing = self.write_state(task_host.as_ref()).await {
                    self.empty_table(task_host.as_ref());
                }
            }
        }));
    }

    fn state_ticks(&self) -> Ticks {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(manual) = self.manual_ticks.lock().unwrap().take() {
            return Ticks::Manual(manual);
        }
        Ticks::every()
    }

    /// 写这一拍的一份。读局内接口不拿锁；写的时候拿着状态的锁、再看一眼开关还开着、还连着客户端、这次连接读到过阶段（盯客户端
    /// 那一轮先放掉客户端、再报“不可用”，所以这一份不会排在宿主清空之后；读局内接口的时候开关被关了的，这一份不写）。
    async fn write_state(&self, host: &dyn Host) -> Wrote {
        if !enabled(host) {
            return Wrote::Nothing;
        }
        let native = {
            let s = self.state();
            if s.client.is_none() || s.phase.is_empty() {
                return Wrote::Nothing;
            }
            s.phase.clone()
        };
        let live = if in_game_phase(&native) {
            self.poll_live().await
        } else {
            None
        };
        let s = self.state();
        if !enabled(host) || s.client.is_none() || s.phase.is_empty() {
            return Wrote::Nothing;
        }
        // 阶段照最新的（读局内接口的时候盯客户端那一轮可能刚换了阶段）：不在游戏里了就不用这次读到的局内数据
        let live = live.filter(|_| in_game_phase(&s.phase));
        host.state_put(snapshot(
            &s.phase,
            s.current.as_ref().map(|m| m.game_id),
            live.as_ref().map(|(raw, game)| (raw, game)),
            s.data.as_deref(),
            &s.tracker,
        ));
        self.table_written.store(true, Ordering::SeqCst);
        Wrote::Snapshot
    }

    /// 这一拍没写：表里还有快照、宿主也没清空（数据开关关了、客户端放掉了但没报“不可用”）时补写一份空的，只写一次。拿着状态的
    /// 锁：和报“不可用”（[`LolPlugin::client_unavailable`]）排好先后。
    fn empty_table(&self, host: &dyn Host) {
        let _s = self.state();
        if self.table_written.swap(false, Ordering::SeqCst) {
            host.state_put(json!({}));
        }
    }
}

/// 一份状态（字段名和清单 `[state]` 一一对应，和英雄联盟事件的字段一样用下划线）：
///
/// - `phase`：`menu` / `queue` / `pre_match`（选人）/ `loading` / `in_match` / `post_match`（和 `lol.*` 事件、游戏库的通用阶段一样）；
/// - `game_id`：这局的编号（选人、加载、对局中、结算时有；不知道时 0，和事件里的一样）；
/// - 对局中（局内接口有游戏时间了）再有：`mode`、`game_time`（秒，取整）、`score`、`alive`、`me`、`players`。
pub(crate) fn snapshot(
    native: &str,
    game_id: Option<i64>,
    live: Option<(&Value, &LiveGame)>,
    data: Option<&GameData>,
    tracker: &SpellTracker,
) -> Value {
    let ready = live.is_some_and(|(_, game)| game.time > 0.0);
    let phase = events::generic_phase(native, ready);
    let mut out = Map::new();
    out.insert("phase".into(), json!(phase));
    if !matches!(phase, "menu" | "queue") {
        // 不知道时 0（和 `lol.*` 事件里的 `game_id` 一样：自带的“资源刷新提醒”拿它对是不是同一局）
        out.insert("game_id".into(), json!(game_id.unwrap_or(0)));
    }
    let Some((raw, game)) = live.filter(|_| ready) else {
        return Value::Object(out);
    };
    let (ours, theirs) = game.score();
    out.insert("mode".into(), json!(game.mode));
    out.insert("game_time".into(), json!(seconds(game.time)));
    out.insert("score".into(), json!({"ally": ours, "enemy": theirs}));
    out.insert(
        "alive".into(),
        json!({
            "ally": game.allies().filter(|p| !p.dead).count(),
            "enemy": game.enemies().filter(|p| !p.dead).count(),
        }),
    );
    let me = game.me().map(LivePlayer::key);
    if let Some(player) = game.me() {
        let active = &raw["activePlayer"];
        let stats = &active["championStats"];
        let mut mine = Map::new();
        mine.insert("alive".into(), json!(!player.dead));
        mine.insert("champion".into(), json!(champion(player, data)));
        mine.insert("level".into(), json!(player.level));
        if let Some(gold) = active["currentGold"].as_f64() {
            mine.insert("gold".into(), json!(gold.max(0.0).floor() as i64));
        }
        if let Some(health) = stats["currentHealth"].as_f64() {
            mine.insert("health".into(), json!(health.max(0.0).round() as i64));
        }
        if let Some(max) = stats["maxHealth"].as_f64() {
            mine.insert("max_health".into(), json!(max.max(0.0).round() as i64));
        }
        mine.insert("kills".into(), json!(player.kills));
        mine.insert("deaths".into(), json!(player.deaths));
        mine.insert("assists".into(), json!(player.assists));
        mine.insert("cs".into(), json!(player.cs));
        mine.insert("respawn_seconds".into(), json!(respawn(player)));
        out.insert("me".into(), Value::Object(mine));
    }
    let player = |p: &LivePlayer, ally: bool| {
        let position = p.position.trim().to_ascii_uppercase();
        json!({
            "champion": champion(p, data),
            "alias": p.alias,
            "team": if ally { "ally" } else { "enemy" },
            "me": me.as_deref() == Some(p.key().as_str()),
            "bot": p.bot,
            "level": p.level,
            "kills": p.kills,
            "deaths": p.deaths,
            "assists": p.assists,
            "cs": p.cs,
            "alive": !p.dead,
            "respawn_seconds": respawn(p),
            "position": if position == "NONE" { String::new() } else { position },
            "spells": spells(p, game.time, tracker),
            "items": items(p, data),
        })
    };
    let players: Vec<Value> = game
        .allies()
        .map(|p| player(p, true))
        .chain(game.enemies().map(|p| player(p, false)))
        .collect();
    out.insert("players".into(), Value::Array(players));
    Value::Object(out)
}

fn seconds(time: f64) -> i64 {
    time.max(0.0).round() as i64
}

/// 英雄的名字（游戏资料里的简称；没有游戏资料时是局内接口的 `championName`）。
fn champion(p: &LivePlayer, data: Option<&GameData>) -> String {
    text::champion_names(p, data).1
}

/// 还要几秒复活（活着是 0）。
fn respawn(p: &LivePlayer) -> i64 {
    if p.dead {
        seconds(p.respawn)
    } else {
        0
    }
}

/// 两个召唤师技能：不随语言变的 `key`（`SummonerFlash`）、名字、记着的冷却好的时间（游戏时间，秒；没记着、已经好了的没有）。
fn spells(p: &LivePlayer, now: f64, tracker: &SpellTracker) -> Vec<Value> {
    p.spells
        .iter()
        .enumerate()
        .map(|(slot, name)| {
            // 名字缺了一格时对不上是哪一格，只给名字（和 `lol.match` 一样）
            let key = if p.spells.len() == p.spell_keys.len() {
                p.spell_keys[slot].as_str()
            } else {
                ""
            };
            let mut spell = json!({"key": key, "name": name});
            if let Some(ready) = tracker.ready_at(&p.alias, name, now) {
                spell["ready_at"] = json!(seconds(ready));
            }
            spell
        })
        .collect()
}

/// 身上的装备（空格不列）：id、名字（局内接口没给名字时照游戏资料）。
fn items(p: &LivePlayer, data: Option<&GameData>) -> Vec<Value> {
    p.items
        .iter()
        .filter(|i| i.id > 0)
        .map(|i| {
            let name = if i.name.is_empty() {
                data.and_then(|d| d.items.get(&i.id))
                    .cloned()
                    .unwrap_or_default()
            } else {
                i.name.clone()
            };
            json!({"id": i.id, "name": name})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::client::http::paths;
    use crate::client::live::{parse_all_game_data, tests as frames};
    use crate::client::{Lcu, Live};
    use crate::test_host::{until, RecordingHost};

    fn live(raw: &Value) -> (Value, LiveGame) {
        (raw.clone(), parse_all_game_data(raw).unwrap())
    }

    /// 不在对局里只有阶段（选人、结算带这局的编号）；加载时（局内接口还没有游戏时间）也只有阶段和编号。
    #[test]
    fn outside_a_match_only_the_phase_is_written() {
        let none = SpellTracker::default();
        assert_eq!(
            snapshot("None", Some(7), None, None, &none),
            json!({"phase": "menu"})
        );
        assert_eq!(
            snapshot("Matchmaking", None, None, None, &none),
            json!({"phase": "queue"})
        );
        assert_eq!(
            snapshot("ChampSelect", None, None, None, &none),
            json!({"phase": "pre_match", "game_id": 0}),
            "不知道这局的编号时 0（和事件一样）"
        );
        assert_eq!(
            snapshot("ChampSelect", Some(7), None, None, &none),
            json!({"phase": "pre_match", "game_id": 7})
        );
        assert_eq!(
            snapshot("InProgress", Some(7), None, None, &none),
            json!({"phase": "loading", "game_id": 7})
        );
        assert_eq!(
            snapshot("EndOfGame", Some(7), None, None, &none),
            json!({"phase": "post_match", "game_id": 7})
        );
    }

    /// 对局中：时间、比分、活着几个、我（金币、血量取整）、十个人（不带名字），字段和清单 `[state]` 对得上、在 256 KB 以内。
    #[test]
    fn in_a_match_the_snapshot_has_me_and_the_players_but_no_names() {
        let mut raw = frames::sample_json();
        raw["gameData"]["gameTime"] = json!(812.4);
        raw["activePlayer"]["currentGold"] = json!(3050.7);
        raw["activePlayer"]["championStats"] =
            json!({"currentHealth": 1234.5, "maxHealth": 2000.0});
        let (raw, game) = live(&raw);
        let value = snapshot(
            "InProgress",
            Some(7),
            Some((&raw, &game)),
            None,
            &SpellTracker::default(),
        );
        assert_eq!(value["phase"], "in_match");
        assert_eq!(value["game_id"], 7);
        assert_eq!(value["game_time"], 812);
        assert_eq!(value["me"]["gold"], 3050);
        assert_eq!(value["me"]["alive"], true);
        assert_eq!(value["me"]["health"], 1235);
        assert_eq!(value["me"]["max_health"], 2000);
        let players = value["players"].as_array().unwrap();
        assert_eq!(players.len(), game.players.len());
        assert_eq!(players.iter().filter(|p| p["me"] == true).count(), 1);
        assert_eq!(
            players[0]["team"], "ally",
            "我方在前、对面在后（和 lol.match 一样）"
        );
        // 不带玩家名：局内接口里的名字一个都不在表里
        let text = value.to_string();
        for p in &game.players {
            for name in [&p.riot_id, &p.name, &p.summoner] {
                if !name.is_empty() && name != &p.champion {
                    assert!(!text.contains(name.as_str()), "{name} 进了状态表：{text}");
                }
            }
        }
        assert!(text.len() < 256 * 1024);
        // 照清单 `[state]` 的 Schema 对得上（Schema 不许多出没说明的字段：两边一起改）
        let schema = &crate::plugin::manifest().state.as_ref().unwrap().schema;
        kotone_plugin::json_schema::validate(schema, &value).unwrap();
        for outside in ["None", "ChampSelect", "InProgress", "EndOfGame"] {
            let value = snapshot(outside, Some(7), None, None, &SpellTracker::default());
            kotone_plugin::json_schema::validate(schema, &value).unwrap();
        }
    }

    /// 技能里写了状态表的每个顶层字段和 `me` 的字段（伙伴写自动化时照它写 `on.when`）。
    #[test]
    fn the_skill_names_every_field() {
        let (_, skill) = crate::SKILLS[0];
        let schema = &crate::plugin::manifest().state.as_ref().unwrap().schema;
        let top = schema["properties"].as_object().unwrap();
        let me = top["me"]["properties"].as_object().unwrap();
        for field in top.keys().chain(me.keys()) {
            assert!(skill.contains(&format!("`{field}`")), "技能里没写 {field}");
        }
        assert!(skill.contains("state(\"lol\")"));
    }

    /// 节拍（ADR 075 的 1Hz）：第一拍马上、之后每秒一拍；这一拍写得慢（读局内接口卡了 1.5 秒）时下一拍马上补、再往后从补的那一拍起
    /// 每秒一拍——两拍之间从不短于 1 秒，4.5 秒里有 5 拍。在暂停的时钟上走（第 4 步 8d-3 审查：以前这几条断言靠真时间睡 4.5 秒，
    /// 满负载下会偶尔挂；断言照旧：至少 3 份、两份之间不短于 1 秒）。
    #[tokio::test(start_paused = true)]
    async fn the_tick_is_one_second_and_never_faster() {
        let start = tokio::time::Instant::now();
        let mut ticks = Ticks::every();
        let mut at = Vec::new();
        for n in 0..5 {
            assert!(ticks.next().await);
            at.push(start.elapsed().as_millis());
            if n == 1 {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        }
        assert_eq!(at, [0, 1000, 2500, 3500, 4500]);
        assert!(at.windows(2).all(|w| w[1] - w[0] >= 1000), "{at:?}");
        assert_eq!(STATE_TICK, Duration::from_secs(1));
    }

    /// 本机的假局内接口：海斗那一局，游戏时间和金币每问一次涨一点（盯客户端那一轮、状态表那一拍都问，照样一直涨）。
    async fn rising_live() -> String {
        let asked = Arc::new(std::sync::atomic::AtomicU64::new(0));
        crate::testing::serve(Arc::new(move |path: &str| {
            (path == "/liveclientdata/allgamedata").then(|| {
                let n = asked.fetch_add(1, Ordering::SeqCst) as f64;
                let mut raw = frames::sample_json();
                raw["gameData"]["gameTime"] = json!(600.0 + n);
                raw["activePlayer"]["currentGold"] = json!(1000.0 + 100.0 * n);
                raw
            })
        }))
        .await
    }

    /// 走真的循环（ADR 075 验收，第 4 步 8d-3）：一拍写一份、没有拍子不写（节拍是 1 秒，上一条测）、金币跟着局内接口；结算时只剩
    /// 阶段和这局的编号；“读客户端数据”关了写一份空的、只写一次。本机的假客户端和假局内接口，不连真的。拍子手动走（审查：以前按
    /// 真的 1 秒睡 4.5 秒数份数，满负载下会偶尔挂；份数、先后、金币、结算、空的只写一次的断言照旧）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_loop_writes_one_snapshot_a_tick_and_empties_when_leaving() {
        let phase = Arc::new(Mutex::new("InProgress"));
        let now = phase.clone();
        let client = crate::testing::serve(Arc::new(move |path: &str| {
            (path == paths::PHASE).then(|| json!(*now.lock().unwrap()))
        }))
        .await;
        let live = rising_live().await;
        let plugin = Arc::new(LolPlugin::with_live(Live::with_base(&live).unwrap()));
        let ticks = plugin.manual_state_ticks();
        crate::watcher::connect_for_test(&plugin, 7, Lcu::with_base(&client, "tok"));
        let host = RecordingHost::new(&[]);
        *host.client_pid.lock().unwrap() = Some(7);
        plugin.clone().watch(host.clone());
        until(|| plugin.state().phase == "InProgress").await;

        let mut written = Vec::new();
        for n in 1..=3 {
            ticks.tick();
            until(|| host.states().len() == n).await;
            written.push(host.states().last().cloned().unwrap());
        }
        assert!(
            written.iter().all(|(_, v)| v["phase"] == "in_match"),
            "{written:?}"
        );
        assert!(written.windows(2).all(|w| w[1].0 > w[0].0), "按先后写");
        let golds: Vec<i64> = written
            .iter()
            .map(|(_, v)| v["me"]["gold"].as_i64().unwrap())
            .collect();
        assert!(
            golds.windows(2).all(|g| g[1] > g[0]),
            "金币跟着局内接口涨：{golds:?}"
        );
        // 没有拍子就不写（盯客户端那一轮照旧 2 秒一轮，它不写状态表）
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(host.states().len(), 3, "一拍一份");

        // 打完了：结算时只剩阶段和这局的编号
        *phase.lock().unwrap() = "EndOfGame";
        until(|| plugin.state().phase == "EndOfGame").await;
        ticks.tick();
        until(|| host.states().len() == 4).await;
        let (_, last) = host.states().last().cloned().unwrap();
        assert_eq!(last, json!({"phase": "post_match", "game_id": 0}));

        // “读客户端数据”关了：写一份空的，之后不再写
        host.turn_off(crate::SOURCE_CLIENT);
        ticks.tick();
        until(|| host.states().len() == 5).await;
        for _ in 0..3 {
            ticks.tick();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let empties = host
            .states()
            .iter()
            .filter(|(_, v)| *v == json!({}))
            .count();
        assert_eq!(empties, 1, "空的只写一次");
        assert_eq!(host.states().len(), 5);
        assert_eq!(host.states().last().unwrap().1, json!({}));
    }

    /// 第 4 步 8d-3 审查（a）：这一拍读局内接口时（回得慢）“读客户端数据”被关了、盯客户端那一轮把状态整个清了——这一拍不写旧的
    /// 对局，补写一份空的，之后也不再写。以前这一拍看到没连着客户端就当表已经空了，`lol` 里一直留着对局快照。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn switching_off_while_the_live_api_is_slow_leaves_no_match_behind() {
        use std::sync::atomic::AtomicBool;
        let slow = Arc::new(AtomicBool::new(false));
        let asked = Arc::new(AtomicBool::new(false));
        let (is_slow, was_asked) = (slow.clone(), asked.clone());
        let live = crate::testing::serve_slow(
            Arc::new(|path: &str| {
                (path == "/liveclientdata/allgamedata").then(frames::sample_json)
            }),
            Arc::new(move |_: &str| {
                if is_slow.load(Ordering::SeqCst) {
                    was_asked.store(true, Ordering::SeqCst);
                    Duration::from_millis(800)
                } else {
                    Duration::ZERO
                }
            }),
        )
        .await;
        let plugin = Arc::new(LolPlugin::with_live(Live::with_base(&live).unwrap()));
        let ticks = plugin.manual_state_ticks();
        // 只起状态表那个循环；盯客户端那一轮由测试来做（读到了阶段、开关关了时整个清掉）
        crate::watcher::connect_for_test(&plugin, 7, Lcu::with_base("http://127.0.0.1:9", "tok"));
        plugin.state().phase = "InProgress".into();
        let host = RecordingHost::new(&[]);
        plugin.clone().watch_state(host.clone());
        ticks.tick();
        until(|| host.states().len() == 1).await;
        assert_eq!(host.states()[0].1["phase"], "in_match");

        slow.store(true, Ordering::SeqCst);
        ticks.tick();
        until(|| asked.load(Ordering::SeqCst)).await;
        // 局内接口还没回：开关关了，盯客户端那一轮整个清掉（[`LolPlugin::tick`] 开头那样）
        host.turn_off(crate::SOURCE_CLIENT);
        plugin.reset_all(host.as_ref());
        until(|| host.states().len() == 2).await;
        assert_eq!(host.states()[1].1, json!({}), "补写空的，不写旧的对局");
        for _ in 0..3 {
            ticks.tick();
        }
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(host.states().len(), 2, "{:?}", host.states());
    }

    /// 第 4 步 8d-3 审查（b）的一半：刚连上（重连）、这次连接还没读到阶段时一拍也不写（以前写一份 `{"phase":"menu"}`，阶段再读不到
    /// 而原因和上次一样时宿主不清空，留着它）；读到了阶段才写。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nothing_is_written_before_the_connection_has_read_the_phase() {
        let plugin = Arc::new(LolPlugin::new());
        let ticks = plugin.manual_state_ticks();
        crate::watcher::connect_for_test(&plugin, 7, Lcu::with_base("http://127.0.0.1:9", "tok"));
        let host = RecordingHost::new(&[]);
        plugin.clone().watch_state(host.clone());
        for _ in 0..3 {
            ticks.tick();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(host.states().is_empty(), "{:?}", host.states());
        plugin.state().phase = "None".into();
        ticks.tick();
        until(|| host.states().len() == 1).await;
        assert_eq!(host.states()[0].1, json!({"phase": "menu"}));
    }
}
