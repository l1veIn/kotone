//! “现在的状态”（ADR 058）：地基提供的一个能力 `kotone.state`（只读，四个出口都有）。原则 4 说伙伴不订阅总线，
//! 要么被 `ask()` 叫起来，要么用它自己去查。
//!
//! - 现在在玩什么：地基记着总线上最近的游戏库事件（`game.started` / `game.stopped` / `game.focused` /
//!   `game.unfocused` / `game.phase_changed`，[`Board`]）。游戏的细节（阶段说明、最近的事）由游戏库自己的
//!   `game.state` 给（ADR 069 以后叫 `game-library.state`），这里不去调别的插件。
//! - 听在不在、谁在听：宿主（外壳）按“听”的现状填（[`state`] 的 `hearing`）。
//! - 每个插件的状态和数据源（ADR 065）：宿主（外壳）按插件桥的状态填（[`state_with_plugins`]）。
//! - 谁在干活（ADR 064）：现在还没有数据，先给空列表。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use serde_json::{json, Value};

use super::capability::{Capability, Effect, Exits, Route};
use crate::bus::{Bus, Event, Filter, Tap};

/// 能力的名字。
pub const NAME: &str = "kotone.state";

/// 目录里的那一条：只读、四个出口都有、地基实现（工具服务交给宿主执行，宿主填“听”的那部分）。
pub fn capability() -> Capability {
    Capability::new(
        NAME,
        "What Kotone is doing right now (ADR 058, read-only): playing = the games running now (from the game events on the event bus: game, focused, phase, match, sinceUnixMs; details of a game come from game.state); hearing = whether hearing (speech recognition) is ready and who is listening now (wake word, a conversation listening to a program, an automation hearing one sentence); working = who is working right now (empty until ADR 064); plugins = each plugin on the plugin bridge: id, name, status (not_started / starting / running / retrying / error / stopped), reason, and the data sources it reported (source, available, reason) — when a source is unavailable, do not make up its data.",
        json!({"type": ["object", "null"], "additionalProperties": false, "properties": {}}),
        &[],
        Route::Host,
    )
    .output(json!({
        "type": "object",
        "required": ["playing", "hearing", "working", "plugins"],
        "additionalProperties": false,
        "properties": {
            "playing": {"type": "array", "items": {
                "type": "object",
                "required": ["game", "focused", "sinceUnixMs"],
                "properties": {
                    "game": {"type": "string", "description": "游戏配置 id"},
                    "focused": {"type": "boolean", "description": "在前台"},
                    "phase": {"type": ["string", "null"], "description": "最近一次 game.phase_changed 的 to；没报过为 null"},
                    "match": {"type": ["string", "null"], "description": "这一局的编号（游戏中心起的，一局里不变）；不在一局里为 null"},
                    "sinceUnixMs": {"type": "integer", "description": "game.started 的时间"}
                }
            }},
            "hearing": {
                "type": "object",
                "required": ["ready", "listening"],
                "properties": {
                    "ready": {"type": "boolean"},
                    "listening": {"type": "array", "items": {"type": "object"}, "description": "谁在听：{by: wake} / {by: companion, session, app} / {by: automation, who}"}
                }
            },
            "working": {"type": "array", "description": "谁在干活（ADR 064 以前是空的）"},
            "plugins": {"type": "array", "description": "每个插件的状态和数据源（插件桥管的插件；ADR 065）", "items": {
                "type": "object",
                "required": ["id", "name", "status", "sources"],
                "properties": {
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "status": {"type": "string", "description": "not_started / starting / running / retrying / error / stopped"},
                    "reason": {"type": ["string", "null"], "description": "出错、重试、停下的原因"},
                    "sources": {"type": "array", "items": {"type": "object"}, "description": "数据源：{source, available, reason}"}
                }
            }}
        }
    }))
    .exits(Exits::ALL)
    .effect(Effect::Read)
}

/// 一个正在跑的游戏。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playing {
    pub game: String,
    pub focused: bool,
    pub phase: Option<String>,
    /// 这一局的编号（照游戏事件上带的 `match`；不在一局里为 None）。
    #[serde(rename = "match")]
    pub match_id: Option<String>,
    #[serde(rename = "sinceUnixMs")]
    pub since_ms: u64,
}

/// 地基记着的“现在在玩什么”：照总线上的游戏事件记。
#[derive(Debug, Default)]
pub struct Board {
    games: Mutex<BTreeMap<String, Playing>>,
}

impl Board {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一件事（不是游戏事件、没写是哪个游戏的不管）。
    pub fn observe(&self, event: &Event) {
        let Some(game) = event.game.as_deref() else {
            return;
        };
        let mut games = self.games.lock().unwrap_or_else(|p| p.into_inner());
        let entry = |games: &mut BTreeMap<String, Playing>| {
            games
                .entry(game.to_string())
                .or_insert_with(|| Playing {
                    game: game.to_string(),
                    focused: false,
                    phase: None,
                    match_id: None,
                    since_ms: event.time_ms,
                })
                .clone()
        };
        match event.kind.as_str() {
            "game.started" => {
                games.insert(
                    game.to_string(),
                    Playing {
                        game: game.to_string(),
                        focused: false,
                        phase: None,
                        match_id: None,
                        since_ms: event.time_ms,
                    },
                );
            }
            "game.stopped" => {
                games.remove(game);
                return;
            }
            "game.focused" | "game.unfocused" => {
                let mut playing = entry(&mut games);
                playing.focused = event.kind == "game.focused";
                games.insert(game.to_string(), playing);
            }
            "game.phase_changed" => {
                let mut playing = entry(&mut games);
                playing.phase = event
                    .data
                    .get("to")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                games.insert(game.to_string(), playing);
            }
            _ => {}
        }
        // 这一局的编号照游戏事件上带的走（游戏中心发的每件事都带着当时的那一局；一局结束后的阶段变化不带）
        if let Some(playing) = games.get_mut(game) {
            playing.match_id = event.match_id.clone();
        }
    }

    /// 现在在玩的（按游戏配置 id 排）。
    pub fn playing(&self) -> Vec<Playing> {
        self.games
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// 挂到一条总线上（直接收，只要 `game.*`）；drop 返回的把手就不再记。
    pub fn watch(self: &Arc<Self>, bus: &Bus) -> Tap {
        let board = self.clone();
        bus.tap(
            Filter::types(["game.*"]),
            Box::new(move |event| board.observe(event)),
        )
    }
}

/// 进程里那一份（挂在进程里那一条总线上，第一次用时挂上）。
pub fn board() -> &'static Arc<Board> {
    static BOARD: OnceLock<Arc<Board>> = OnceLock::new();
    static TAP: OnceLock<Tap> = OnceLock::new();
    let board = BOARD.get_or_init(|| Arc::new(Board::new()));
    TAP.get_or_init(|| board.watch(crate::bus::global()));
    board
}

/// `kotone.state` 的结果：`hearing` 由宿主按“听”的现状填（`{ready, listening}`）。没有插件的那一份。
pub fn state(playing: &[Playing], hearing: Value) -> Value {
    state_with_plugins(playing, hearing, json!([]))
}

/// `kotone.state` 的结果，带上每个插件的状态和数据源（ADR 065：插件桥的宿主填，`[{id, name, status, reason, sources}]`）。
pub fn state_with_plugins(playing: &[Playing], hearing: Value, plugins: Value) -> Value {
    json!({
        "playing": playing,
        "hearing": hearing,
        "working": [],
        "plugins": plugins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Caller;

    fn event(kind: &str, game: &str, at: u64) -> Event {
        Event::new(kind, Caller::Kotone).in_game(game).at(at)
    }

    #[test]
    fn the_board_follows_game_events_on_the_bus() {
        let bus = Bus::default();
        let board = Arc::new(Board::new());
        let _tap = board.watch(&bus);
        bus.publish(event("game.started", "lol", 100)).unwrap();
        bus.publish(event("game.focused", "lol", 200)).unwrap();
        let mut phase = event("game.phase_changed", "lol", 300).in_match("lol-300");
        phase.data = json!({"from": "running", "to": "in_match", "native": "InProgress"});
        bus.publish(phase).unwrap();
        bus.publish(event("game.started", "cs2", 400)).unwrap();
        assert_eq!(
            board.playing(),
            vec![
                Playing {
                    game: "cs2".into(),
                    focused: false,
                    phase: None,
                    match_id: None,
                    since_ms: 400
                },
                Playing {
                    game: "lol".into(),
                    focused: true,
                    phase: Some("in_match".into()),
                    match_id: Some("lol-300".into()),
                    since_ms: 100
                },
            ]
        );
        bus.publish(event("game.unfocused", "lol", 500).in_match("lol-300"))
            .unwrap();
        bus.publish(event("game.stopped", "cs2", 600)).unwrap();
        let playing = board.playing();
        assert_eq!(playing.len(), 1);
        assert!(!playing[0].focused);
        assert_eq!(playing[0].match_id.as_deref(), Some("lol-300"));
        // 一局结束以后的阶段变化不带这一局
        let mut over = event("game.phase_changed", "lol", 700);
        over.data = json!({"from": "in_match", "to": "post_match", "native": "EndOfGame"});
        bus.publish(over).unwrap();
        assert_eq!(board.playing()[0].match_id, None);
        // 别的事、没写游戏的事不管
        bus.publish(Event::new("automation.saved", Caller::Kotone))
            .ok();
        assert_eq!(board.playing().len(), 1);
    }

    #[test]
    fn the_state_capability_is_read_only_and_on_every_exit() {
        let cap = capability();
        assert_eq!(cap.name, NAME);
        assert_eq!(cap.effect, Effect::Read);
        assert_eq!(cap.exits, Exits::ALL);
        assert!(!cap.companion_only && cap.visible_to_model);
        let value = state(&[], json!({"ready": true, "listening": []}));
        assert_eq!(value["working"], json!([]));
        assert_eq!(value["plugins"], json!([]));
        assert_eq!(value["hearing"]["ready"], true);
    }
}
