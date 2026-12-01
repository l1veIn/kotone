//! 游戏状态（ADR 036）：所有游戏共用的阶段、状态；把适配器的观察合成状态、变化时产生事件的 [`Hub`]。
//!
//! 这里只有纯数据和纯函数，谁来看进程、读接口（适配器）、谁来发（游戏中心 → [`crate::bus`]）在桌面端。
//! 事件格式在 [`crate::bus::Event`]，事件目录在 [`crate::catalog::events`]，自动化的事件触发在
//! `kotone_script::triggers`（ADR 057；ADR 067 第 1 期搬进 `kotone-script`）。识别、启动、切换在 ADR 069 搬进游戏库插件。
//! 照搬的做法：状态和事件分开（Overwolf GEP）。

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::bus::{Bus, Event, PublishError};
use crate::catalog::Caller;

/// 游戏库的插件 id：进程那一路（没有适配器的游戏）产生的事算它发的（锚点“游戏库也是插件”，ADR 069 搬过去）。
pub const GAME_LIBRARY: &str = "game-library";

/// 所有游戏共用的阶段（D3）。游戏自己的叫法放在 `nativePhase`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// 没在跑。
    #[default]
    Stopped,
    /// 在跑，不知道细节（没有适配器的游戏一直停在这）。
    Running,
    /// 大厅、主界面。
    Menu,
    /// 排队、确认。
    Queue,
    /// 选英雄、选角色、热身。
    PreMatch,
    /// 加载。
    Loading,
    /// 对局中。
    InMatch,
    /// 结算。
    PostMatch,
}

impl Phase {
    pub const ALL: [Phase; 8] = [
        Phase::Stopped,
        Phase::Running,
        Phase::Menu,
        Phase::Queue,
        Phase::PreMatch,
        Phase::Loading,
        Phase::InMatch,
        Phase::PostMatch,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Stopped => "stopped",
            Phase::Running => "running",
            Phase::Menu => "menu",
            Phase::Queue => "queue",
            Phase::PreMatch => "pre_match",
            Phase::Loading => "loading",
            Phase::InMatch => "in_match",
            Phase::PostMatch => "post_match",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Phase::Stopped => "没在跑",
            Phase::Running => "在跑",
            Phase::Menu => "大厅",
            Phase::Queue => "排队",
            Phase::PreMatch => "选英雄",
            Phase::Loading => "加载",
            Phase::InMatch => "对局中",
            Phase::PostMatch => "结算",
        }
    }

    /// 算不算在“一局”里（D3）：选英雄、加载、对局中；没有适配器的游戏在跑就算（进程从出现到退出算一局）。
    pub fn in_match(self) -> bool {
        matches!(
            self,
            Phase::Running | Phase::PreMatch | Phase::Loading | Phase::InMatch
        )
    }
}

/// 一个在跑的游戏现在的状态（D1）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameState {
    /// 游戏配置 id。
    pub game: String,
    pub phase: Phase,
    /// 游戏自己的阶段（英雄联盟的 `InProgress`……），没有为空。
    #[serde(default)]
    pub native_phase: String,
    /// 这一局的编号（Kotone 自己起的，一局里不变；游戏自己的对局 id 在 `attrs` 里）。不在一局里为空。
    #[serde(rename = "match", default)]
    pub match_id: String,
    /// 进入现在这个阶段的时间（毫秒）。
    pub since: u64,
    /// 游戏开始跑的时间（毫秒）。
    pub started: u64,
    /// 这一局开始的时间（毫秒），不在一局里为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_started: Option<u64>,
    /// 游戏窗口在不在前台。
    #[serde(default)]
    pub focused: bool,
    /// 各游戏自己的状态，键名以适配器 id 开头（`lol.gameTime`）。
    #[serde(default)]
    pub attrs: Map<String, Value>,
}

/// 适配器每一轮对一个游戏的观察。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Observation {
    pub phase: Phase,
    pub native_phase: String,
    pub attrs: Map<String, Value>,
    /// 谁报的（`lol/client`……）。ADR 057 起事件的来源按报它的插件记（[`Caller::Plugin`]），这一项只是说明，
    /// 插件 API 在 ADR 065 重做时去掉。
    pub source: String,
}

/// 游戏中心发事件的唯一口子（ADR 057）：每件写一行日志；`game.started` 先同步调 `switch`（切游戏配置，ADR 057
/// “风险·顺序”：订阅它的自动化触发拿到时配置已经切好了）；再发到 `bus` 上。返回没发出去的（已经写了日志）。
pub fn dispatch_on(
    bus: &Bus,
    events: Vec<Event>,
    mut switch: impl FnMut(&str),
) -> Vec<PublishError> {
    let mut failed = Vec::new();
    for event in events {
        crate::log::log(&format!(
            "game: {} {} {}",
            event.game_id(),
            event.kind,
            event.data
        ));
        if event.kind == "game.started" {
            switch(event.game_id());
        }
        if let Err(e) = bus.publish(event) {
            crate::log::log(&format!("game: 没发到总线上：{e}"));
            failed.push(e);
        }
    }
    failed
}

/// 每个游戏最多留多少件最近的事。
pub const RECENT_EVENTS: usize = 50;

/// 把适配器的观察合成状态、变化时发事件（游戏中心的纯逻辑部分，D5）。
#[derive(Debug, Default)]
pub struct Hub {
    states: BTreeMap<String, GameState>,
    recent: HashMap<String, VecDeque<Event>>,
}

fn data(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

impl Hub {
    /// 现在在跑的游戏（按游戏配置 id 排）。
    pub fn states(&self) -> Vec<GameState> {
        self.states.values().cloned().collect()
    }

    pub fn state(&self, game: &str) -> Option<&GameState> {
        self.states.get(game)
    }

    /// 这个游戏最近的事，旧的在前，最多 `limit` 件。
    pub fn recent(&self, game: &str, limit: usize) -> Vec<Event> {
        let Some(list) = self.recent.get(game) else {
            return Vec::new();
        };
        list.iter()
            .skip(list.len().saturating_sub(limit))
            .cloned()
            .collect()
    }

    /// 一件事（`id`、`seq` 由总线发的时候填）；记进这个游戏最近的事。
    fn event(
        &mut self,
        game: &str,
        kind: &str,
        source: &Caller,
        data: Map<String, Value>,
        game_time: Option<f64>,
        now: u64,
    ) -> Event {
        let match_id = self
            .states
            .get(game)
            .map(|s| s.match_id.clone())
            .unwrap_or_default();
        let event = Event::new(kind, source.clone())
            .in_game(game)
            .in_match(match_id)
            .at(now)
            .at_game_time(game_time)
            .with_data(data);
        let list = self.recent.entry(game.to_string()).or_default();
        list.push_back(event.clone());
        while list.len() > RECENT_EVENTS {
            list.pop_front();
        }
        event
    }

    /// 一个游戏这一轮的样子（`source` 是报它的：进程那一路是游戏库，英雄联盟客户端开着时是英雄联盟插件）；返回由此
    /// 发生的事（启动、阶段变了、一局开始 / 结束、退出）。阶段没变时只更新状态，不发事件（值没变不通知）。
    pub fn observe(
        &mut self,
        game: &str,
        seen: Observation,
        source: &Caller,
        now: u64,
    ) -> Vec<Event> {
        let before = self.states.get(game).map(|s| s.phase).unwrap_or_default();
        let after = seen.phase;
        let source = source.clone();
        let mut out = Vec::new();
        if before == after {
            if let Some(state) = self.states.get_mut(game) {
                state.native_phase = seen.native_phase;
                state.attrs = seen.attrs;
            }
            return out;
        }
        if before == Phase::Stopped {
            self.states.insert(
                game.to_string(),
                GameState {
                    game: game.to_string(),
                    phase: Phase::Stopped,
                    native_phase: String::new(),
                    match_id: String::new(),
                    since: now,
                    started: now,
                    match_started: None,
                    focused: false,
                    attrs: Map::new(),
                },
            );
            out.push(self.event(game, "game.started", &source, Map::new(), None, now));
        }
        if before.in_match() && !after.in_match() {
            let started = self
                .states
                .get(game)
                .and_then(|s| s.match_started)
                .unwrap_or(now);
            let seconds = now.saturating_sub(started) / 1000;
            out.push(self.event(
                game,
                "game.match_ended",
                &source,
                data(&[("elapsedSeconds", seconds.into())]),
                None,
                now,
            ));
        }
        if let Some(state) = self.states.get_mut(game) {
            state.phase = after;
            state.native_phase = seen.native_phase.clone();
            state.since = now;
            state.attrs = seen.attrs;
            if !before.in_match() && after.in_match() {
                state.match_started = Some(now);
                state.match_id = format!("{game}-{now}");
            } else if !after.in_match() {
                state.match_started = None;
                state.match_id.clear();
            }
        }
        out.push(self.event(
            game,
            "game.phase_changed",
            &source,
            data(&[
                ("from", before.as_str().into()),
                ("to", after.as_str().into()),
                ("native", seen.native_phase.into()),
            ]),
            None,
            now,
        ));
        if !before.in_match() && after.in_match() {
            out.push(self.event(game, "game.match_started", &source, Map::new(), None, now));
        }
        if after == Phase::Stopped {
            let started = self.states.get(game).map(|s| s.started).unwrap_or(now);
            let seconds = now.saturating_sub(started) / 1000;
            out.push(self.event(
                game,
                "game.stopped",
                &source,
                data(&[("elapsedSeconds", seconds.into())]),
                None,
                now,
            ));
            self.states.remove(game);
        }
        out
    }

    /// 前台是哪个游戏（None = 不是游戏）；返回切进 / 切出的事。
    pub fn focus(&mut self, game: Option<&str>, now: u64) -> Vec<Event> {
        let changes: Vec<(String, bool)> = self
            .states
            .values()
            .filter(|s| s.focused != (Some(s.game.as_str()) == game))
            .map(|s| (s.game.clone(), !s.focused))
            .collect();
        let game_library = Caller::plugin(GAME_LIBRARY);
        let mut out = Vec::new();
        for (id, focused) in changes {
            if let Some(state) = self.states.get_mut(&id) {
                state.focused = focused;
            }
            let kind = if focused {
                "game.focused"
            } else {
                "game.unfocused"
            };
            out.push(self.event(&id, kind, &game_library, Map::new(), None, now));
        }
        out
    }

    /// 游戏专用的事（`<适配器>.<名字>`，插件在清单里登记过的），由适配器报；游戏没在跑时不收。
    pub fn push(
        &mut self,
        game: &str,
        kind: &str,
        source: &Caller,
        data: Map<String, Value>,
        game_time: Option<f64>,
        now: u64,
    ) -> Option<Event> {
        if !self.states.contains_key(game) {
            return None;
        }
        Some(self.event(game, kind, source, data, game_time, now))
    }

    /// 这个游戏这一局的编号（不在跑、不在一局里为空）：第三方插件的事带上它（ADR 047 D5）。
    pub fn match_of(&self, game: &str) -> String {
        self.states
            .get(game)
            .map(|s| s.match_id.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
