//! 看进程认游戏（ADR 069 第 1 期从本体游戏中心的 2 秒轮询搬进来）：每一轮拿进程表和前台进程，对照游戏库认得的游戏
//! （自带的加玩家自己加的，[`crate::library`]；每一轮前换上最新的，[`Tracker::set_known`]），算出“开了 / 关了 / 切到前台 /
//! 切到后台”和状态表里的那一份。纯逻辑，假进程表就能测。
//!
//! 状态表里还有一份 `known`：游戏库认得的游戏（id、名字、进程名、两个兼容标记）。地基从这里读（ADR 069 第 2 期：热键的“只在
//! 游戏里”、提权提示、独占全屏保护），游戏库关了、崩了宿主清空这个命名空间，这些就不生效。

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// 每个游戏最近的事最多记几条。
pub const RECENT_PER_GAME: usize = 20;

/// 游戏库认得的一个游戏（看进程用的那几项和地基照着做的两个标记，[`crate::library::Game::known`]；状态表 `known` 里的一项）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownGame {
    pub id: String,
    pub name: String,
    pub process_names: Vec<String>,
    /// [`crate::library::Game::needs_elevated_input`]
    #[serde(default)]
    pub needs_elevated_input: bool,
    /// [`crate::library::Game::exclusive_fullscreen`]
    #[serde(default)]
    pub exclusive_fullscreen: bool,
    /// [`crate::library::Game::chat_region`]：地基读聊天时只识别这一块。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_region: Option<crate::chat::Region>,
}

impl KnownGame {
    pub fn matches(&self, process: &str) -> bool {
        self.process_names
            .iter()
            .any(|p| p.eq_ignore_ascii_case(process))
    }
}

/// 自带的游戏表（`data/games.json`）。
pub fn known_games() -> Vec<KnownGame> {
    crate::library::builtin_games()
        .iter()
        .map(crate::library::Game::known)
        .collect()
}

/// 一轮看出来的变化（按这个顺序发：先切到后台、再关、再开、再切到前台）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Started {
        game: String,
        name: String,
    },
    Stopped {
        game: String,
        name: String,
        /// 这次开了多久（秒）：从 `started_at` 算到看到它关了。
        played_seconds: i64,
        /// 这次是什么时候开的（Unix 毫秒）：游戏进程真正开始的时间（[`crate::system::System::started_ms`]，游戏库中途重启过也不变），
        /// 读不到时是游戏库第一次看到它的时刻。
        started_at: i64,
    },
    Focused {
        game: String,
    },
    Unfocused {
        game: String,
    },
}

impl Change {
    pub fn game(&self) -> &str {
        match self {
            Self::Started { game, .. }
            | Self::Stopped { game, .. }
            | Self::Focused { game }
            | Self::Unfocused { game } => game,
        }
    }

    /// 事件短名（`game-library.<短名>`）。
    pub fn short(&self) -> &'static str {
        match self {
            Self::Started { .. } => "started",
            Self::Stopped { .. } => "stopped",
            Self::Focused { .. } => "focused",
            Self::Unfocused { .. } => "unfocused",
        }
    }

    /// 事件数据（照清单里的 schema）。
    pub fn data(&self) -> Value {
        match self {
            Self::Started { game, name } => json!({"game": game, "name": name}),
            Self::Stopped {
                game,
                name,
                played_seconds,
                started_at,
            } => {
                // elapsedSeconds：同 playedSeconds。0.2.0 以前游戏中心的 game.stopped 叫这个名字，玩家的自动化升级时触发改名成
                // 游戏库的 stopped（ADR 069 第 4 期），读 elapsedSeconds 的（参数 elapsed_seconds）照旧拿得到（审查 5，保守）
                json!({"game": game, "name": name, "playedSeconds": played_seconds, "elapsedSeconds": played_seconds, "startedAt": started_at})
            }
            Self::Focused { game } | Self::Unfocused { game } => json!({"game": game}),
        }
    }
}

/// 现在在玩什么、每个游戏最近的事。
#[derive(Debug, Clone)]
pub struct Tracker {
    known: Vec<KnownGame>,
    /// 在运行的（游戏 id，开始的时间），按开始的先后。
    running: Vec<(String, i64)>,
    foreground: Option<String>,
    recent: BTreeMap<String, VecDeque<(&'static str, i64)>>,
    /// 开着的游戏开的时候叫什么（玩家这时去掉了它，关的时候照样报名字）。
    names: BTreeMap<String, String>,
    /// 每个游戏发聊天的按键数据（状态表 `chat`，[`crate::library::Library::chat_methods`]）。
    chat: Value,
    /// 每个游戏现在选的频道（`game-library.channel.next` 切的；状态表 `channel`）。
    channel: BTreeMap<String, String>,
}

impl Tracker {
    pub fn new(known: Vec<KnownGame>) -> Self {
        Self {
            known,
            running: Vec::new(),
            foreground: None,
            recent: BTreeMap::new(),
            names: BTreeMap::new(),
            chat: json!({}),
            channel: BTreeMap::new(),
        }
    }

    /// 换上每个游戏发聊天的按键数据。
    pub fn set_chat(&mut self, chat: Value) {
        self.chat = chat;
    }

    /// 这个游戏现在选的频道（没切过是 None：用默认频道）。
    pub fn channel(&self, game: &str) -> Option<&str> {
        self.channel.get(game).map(String::as_str)
    }

    /// 记下这个游戏现在选的频道。
    pub fn set_channel(&mut self, game: &str, channel: &str) {
        self.channel.insert(game.to_string(), channel.to_string());
    }

    pub fn known(&self) -> &[KnownGame] {
        &self.known
    }

    /// 换上游戏库现在认得的游戏（玩家加了、改了、去掉了游戏）。不再认得的游戏下一轮当关了。
    pub fn set_known(&mut self, known: Vec<KnownGame>) {
        self.known = known;
    }

    pub fn get(&self, id: &str) -> Option<&KnownGame> {
        self.known.iter().find(|g| g.id == id)
    }

    fn name_of(&self, id: &str) -> String {
        self.get(id)
            .map(|g| g.name.clone())
            .or_else(|| self.names.get(id).cloned())
            .unwrap_or_default()
    }

    /// 看一轮：进程表、前台进程名、现在（Unix 毫秒）。刚开的游戏从这一刻算起（[`Tracker::step_with`] 能问进程真正开始的时间）。
    pub fn step(
        &mut self,
        processes: &[String],
        foreground: Option<&str>,
        now: i64,
    ) -> Vec<Change> {
        self.step_with(processes, foreground, now, &|_| None)
    }

    /// [`Tracker::step`]，刚开的游戏问一下它的进程真正是什么时候开始的（`started`：Unix 毫秒，读不到是 None）。
    ///
    /// 为什么要问（第 1a 期记下的坑）：游戏库重启（玩家关了又开、崩了被宿主拉起来）时，仍在跑的游戏会被当成“刚开”再报一次
    /// `started`；只按“第一次看到”算，关的时候 `playedSeconds` 就从重启那一刻算，一局 30 分钟的会被当成几分钟（对局复盘就不整理）。
    /// 问到了就用进程的开始时间（不会比现在晚），问不到才用现在。
    pub fn step_with(
        &mut self,
        processes: &[String],
        foreground: Option<&str>,
        now: i64,
        started: &dyn Fn(&KnownGame) -> Option<i64>,
    ) -> Vec<Change> {
        let foreground_game = foreground
            .and_then(|p| self.known.iter().find(|g| g.matches(p)))
            .map(|g| g.id.clone());
        let now_running: Vec<String> = self
            .known
            .iter()
            .filter(|g| {
                processes.iter().any(|p| g.matches(p)) || foreground_game.as_ref() == Some(&g.id)
            })
            .map(|g| g.id.clone())
            .collect();
        let mut changes = Vec::new();
        if self.foreground.is_some() && self.foreground != foreground_game {
            changes.push(Change::Unfocused {
                game: self.foreground.clone().unwrap_or_default(),
            });
        }
        for (game, since) in &self.running {
            if !now_running.contains(game) {
                changes.push(Change::Stopped {
                    game: game.clone(),
                    name: self.name_of(game),
                    played_seconds: ((now - since) / 1000).max(0),
                    started_at: *since,
                });
            }
        }
        self.running.retain(|(g, _)| now_running.contains(g));
        self.names
            .retain(|g, _| self.running.iter().any(|(r, _)| r == g));
        for game in now_running {
            if !self.running.iter().any(|(g, _)| *g == game) {
                let name = self.name_of(&game);
                self.names.insert(game.clone(), name.clone());
                changes.push(Change::Started {
                    game: game.clone(),
                    name,
                });
                let since = self
                    .get(&game)
                    .and_then(started)
                    .filter(|t| *t > 0 && *t <= now)
                    .unwrap_or(now);
                self.running.push((game, since));
            }
        }
        if foreground_game.is_some() && self.foreground != foreground_game {
            changes.push(Change::Focused {
                game: foreground_game.clone().unwrap_or_default(),
            });
        }
        self.foreground = foreground_game;
        for change in &changes {
            let list = self.recent.entry(change.game().to_string()).or_default();
            list.push_back((change.short(), now));
            while list.len() > RECENT_PER_GAME {
                list.pop_front();
            }
        }
        changes
    }

    /// 在运行的游戏（id，开始的时间）。
    pub fn running(&self) -> &[(String, i64)] {
        &self.running
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.running.iter().any(|(g, _)| g == id)
    }

    pub fn foreground(&self) -> Option<&str> {
        self.foreground.as_deref()
    }

    /// 状态表里游戏库那一份（清单 `[state]`）。
    pub fn state(&self) -> Value {
        let mut value = json!({
            "known": self.known,
            "running": self.running.iter().map(|(g, _)| g.clone()).collect::<Vec<_>>(),
            "startedAt": self.running.iter().map(|(g, t)| (g.clone(), json!(t))).collect::<Map<_, _>>(),
            "chat": self.chat,
            "channel": self.channel,
        });
        if let Some(fg) = &self.foreground {
            value["foreground"] = json!(fg);
        }
        value
    }

    /// 工具 `game-library.state` 回的。
    pub fn report(&self, only: Option<&str>) -> Value {
        let recent: Map<String, Value> = self
            .recent
            .iter()
            .filter(|(g, _)| only.is_none_or(|o| o == g.as_str()))
            .map(|(g, list)| {
                (
                    g.clone(),
                    list.iter()
                        .map(|(e, t)| json!({"event": e, "atMs": t}))
                        .collect(),
                )
            })
            .collect();
        json!({
            "running": self.running.iter().map(|(g, t)| json!({
                "game": g,
                "name": self.name_of(g),
                "sinceMs": t,
                "focused": self.foreground.as_deref() == Some(g.as_str()),
            })).collect::<Vec<_>>(),
            "foreground": self.foreground,
            "known": self.known.iter().map(|g| json!({
                "id": g.id, "name": g.name, "processNames": g.process_names,
            })).collect::<Vec<_>>(),
            "recent": recent,
        })
    }
}

/// 状态从 `old` 变成 `new` 的合并补丁（RFC 7386：去掉的字段写 null；`running` 整个换）。没变返回 None。
pub fn state_patch(old: &Value, new: &Value) -> Option<Value> {
    if old == new {
        return None;
    }
    let mut patch = Map::new();
    for key in ["known", "running", "foreground"] {
        if old.get(key) != new.get(key) {
            patch.insert(key.into(), new.get(key).cloned().unwrap_or(Value::Null));
        }
    }
    // 对象一层层合并（RFC 7386）：去掉的游戏、去掉的字段写 null，不然会留在表里
    for key in ["chat", "channel"] {
        if old.get(key) != new.get(key) {
            patch.insert(
                key.into(),
                merge_diff(
                    old.get(key).unwrap_or(&Value::Null),
                    new.get(key).unwrap_or(&Value::Null),
                ),
            );
        }
    }
    let empty = Map::new();
    let before = old["startedAt"].as_object().unwrap_or(&empty);
    let after = new["startedAt"].as_object().unwrap_or(&empty);
    let mut started = Map::new();
    for (game, at) in after {
        if before.get(game) != Some(at) {
            started.insert(game.clone(), at.clone());
        }
    }
    for game in before.keys() {
        if !after.contains_key(game) {
            started.insert(game.clone(), Value::Null);
        }
    }
    if !started.is_empty() {
        patch.insert("startedAt".into(), Value::Object(started));
    }
    Some(Value::Object(patch))
}

/// `old` 变成 `new` 的合并补丁（两边都是对象时逐个键比，去掉的键写 null；别的整个换）。
fn merge_diff(old: &Value, new: &Value) -> Value {
    match (old, new) {
        (Value::Object(before), Value::Object(after)) => {
            let mut out = Map::new();
            for (key, value) in after {
                match before.get(key) {
                    Some(was) if was == value => {}
                    Some(was) => {
                        out.insert(key.clone(), merge_diff(was, value));
                    }
                    None => {
                        out.insert(key.clone(), value.clone());
                    }
                }
            }
            for key in before.keys() {
                if !after.contains_key(key) {
                    out.insert(key.clone(), Value::Null);
                }
            }
            Value::Object(out)
        }
        _ => new.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn procs(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// 状态表里的 `known`（自带的五个游戏，地基照它认游戏、做兼容检查）。
    fn known_json() -> Value {
        let game = |id: &str, name: &str, processes: &[&str]| json!({"id": id, "name": name, "processNames": processes, "needsElevatedInput": true, "exclusiveFullscreen": true});
        json!([
            game("lol", "League of Legends", &["League of Legends.exe"]),
            game("dota2", "Dota 2", &["dota2.exe"]),
            game("cs2", "Counter-Strike 2", &["cs2.exe"]),
            game("genshin", "原神", &["YuanShen.exe", "GenshinImpact.exe"]),
            game("zzz", "绝区零", &["ZenlessZoneZero.exe"]),
        ])
    }

    /// 自带的游戏表和本体内置的游戏配置的进程名一致（第 1 期照抄；通用配置不算游戏）。
    #[test]
    fn known_games_carry_the_built_in_process_names() {
        let known = known_games();
        let ids: Vec<&str> = known.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["lol", "dota2", "cs2", "genshin", "zzz"]);
        let lol = &known[0];
        assert!(lol.matches("league of legends.EXE"));
        assert_eq!(
            known[3].process_names,
            ["YuanShen.exe", "GenshinImpact.exe"]
        );
    }

    /// 开了 → 切到前台 → 切走 → 关了；最近的事、状态表那一份跟着变。
    #[test]
    fn follows_processes_and_the_foreground() {
        let mut t = Tracker::new(known_games());
        assert!(t
            .step(&procs(&["explorer.exe"]), Some("explorer.exe"), 0)
            .is_empty());
        assert_eq!(
            t.state(),
            json!({"known": known_json(), "running": [], "startedAt": {}, "chat": {}, "channel": {}})
        );
        let c = t.step(
            &procs(&["League of Legends.exe"]),
            Some("explorer.exe"),
            1_000,
        );
        assert_eq!(
            c,
            [Change::Started {
                game: "lol".into(),
                name: "League of Legends".into()
            }]
        );
        let before = t.state();
        let c = t.step(
            &procs(&["League of Legends.exe"]),
            Some("League of Legends.exe"),
            2_000,
        );
        assert_eq!(c, [Change::Focused { game: "lol".into() }]);
        assert_eq!(
            t.state(),
            json!({"known": known_json(), "running": ["lol"], "startedAt": {"lol": 1000}, "foreground": "lol", "chat": {}, "channel": {}})
        );
        assert_eq!(
            state_patch(&before, &t.state()),
            Some(json!({"foreground": "lol"}))
        );
        // 第二个游戏开着、切到它
        let c = t.step(
            &procs(&["League of Legends.exe", "cs2.exe"]),
            Some("cs2.exe"),
            3_000,
        );
        assert_eq!(
            c,
            [
                Change::Unfocused { game: "lol".into() },
                Change::Started {
                    game: "cs2".into(),
                    name: "Counter-Strike 2".into()
                },
                Change::Focused { game: "cs2".into() },
            ]
        );
        // 英雄联盟关了：玩了 60 秒
        let before = t.state();
        let c = t.step(&procs(&["cs2.exe"]), Some("cs2.exe"), 61_000);
        assert_eq!(
            c,
            [Change::Stopped {
                game: "lol".into(),
                name: "League of Legends".into(),
                played_seconds: 60,
                started_at: 1_000
            }]
        );
        assert_eq!(
            state_patch(&before, &t.state()),
            Some(json!({"running": ["cs2"], "startedAt": {"lol": null}}))
        );
        // 前台的游戏关了：先切到后台再关；状态表去掉 foreground
        let before = t.state();
        let c = t.step(&procs(&[]), None, 62_000);
        assert_eq!(
            c,
            [
                Change::Unfocused { game: "cs2".into() },
                Change::Stopped {
                    game: "cs2".into(),
                    name: "Counter-Strike 2".into(),
                    played_seconds: 59,
                    started_at: 3_000
                },
            ]
        );
        assert_eq!(
            state_patch(&before, &t.state()),
            Some(json!({"running": [], "foreground": null, "startedAt": {"cs2": null}}))
        );
        assert_eq!(state_patch(&t.state(), &t.state()), None);
        let report = t.report(Some("lol"));
        let events: Vec<&str> = report["recent"]["lol"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["event"].as_str().unwrap())
            .collect();
        assert_eq!(events, ["started", "focused", "unfocused", "stopped"]);
        assert!(report["recent"].get("cs2").is_none());
    }

    /// 第 1a 期记下的坑（ADR 069 第 3 期要用）：游戏库重启时游戏已经开了很久——问得到进程真正开始的时间就从那时算，关的时候
    /// `playedSeconds` / `startedAt` 是真的这一局（不是从重启算）；问不到才从第一次看到算；问到的比现在晚的不信。
    #[test]
    fn a_restarted_library_counts_from_when_the_game_process_started() {
        let started = |game: &KnownGame| (game.id == "lol").then_some(10_000);
        // 游戏库在第 30 分钟才（重新）起来
        let mut t = Tracker::new(known_games());
        let now = 10_000 + 30 * 60_000;
        let c = t.step_with(&procs(&["League of Legends.exe"]), None, now, &started);
        assert!(matches!(&c[..], [Change::Started { game, .. }] if game == "lol"));
        assert_eq!(t.state()["startedAt"], json!({"lol": 10_000}));
        let c = t.step_with(&procs(&[]), None, now + 60_000, &started);
        assert_eq!(
            c,
            [Change::Stopped {
                game: "lol".into(),
                name: "League of Legends".into(),
                played_seconds: 31 * 60,
                started_at: 10_000
            }]
        );
        // ADR 069 第 4 期审查 5：同时带 elapsedSeconds（以前游戏中心 game.stopped 的名字），和 playedSeconds 一样
        assert_eq!(
            c[0].data(),
            json!({"game": "lol", "name": "League of Legends", "playedSeconds": 31 * 60, "elapsedSeconds": 31 * 60, "startedAt": 10_000})
        );
        // 问不到：从第一次看到算
        let c = t.step_with(&procs(&["cs2.exe"]), None, 5_000_000, &started);
        assert_eq!(c.len(), 1);
        assert_eq!(t.state()["startedAt"], json!({"cs2": 5_000_000}));
        // 问到的比现在晚（时钟不对）：不信
        let mut t = Tracker::new(known_games());
        t.step_with(&procs(&["League of Legends.exe"]), None, 5_000, &started);
        assert_eq!(t.state()["startedAt"], json!({"lol": 5_000}));
    }

    /// 玩家加了、改了、去掉了游戏：状态表的 `known` 整个换掉（patch 里只有它）。
    #[test]
    fn known_games_follow_the_library() {
        let mut t = Tracker::new(known_games());
        let before = t.state();
        let mut known = known_games();
        known.push(KnownGame {
            id: "mine".into(),
            name: "我的游戏".into(),
            process_names: vec!["Mine.exe".into()],
            needs_elevated_input: false,
            exclusive_fullscreen: true,
            chat_region: None,
        });
        t.set_known(known);
        let mut expected = known_json();
        expected.as_array_mut().unwrap().push(json!({"id": "mine", "name": "我的游戏", "processNames": ["Mine.exe"], "needsElevatedInput": false, "exclusiveFullscreen": true}));
        assert_eq!(
            state_patch(&before, &t.state()),
            Some(json!({"known": expected}))
        );
    }

    /// 最近的事每个游戏最多留 20 条（最旧的先丢）。
    #[test]
    fn recent_events_are_capped() {
        let mut t = Tracker::new(known_games());
        for i in 0..30 {
            t.step(&procs(&["dota2.exe"]), None, i * 2);
            t.step(&procs(&[]), None, i * 2 + 1);
        }
        let report = t.report(None);
        let list = report["recent"]["dota2"].as_array().unwrap();
        assert_eq!(list.len(), RECENT_PER_GAME);
        assert_eq!(list.last().unwrap()["atMs"], 59);
    }

    /// 按键数据、选的频道按对象一层层补：去掉的游戏、去掉的字段写 null（不会留在状态表里）。
    #[test]
    fn chat_and_channel_patches_remove_what_is_gone() {
        let mut t = Tracker::new(known_games());
        t.set_chat(json!({"*": {"open": "Enter", "send": "Enter"}, "x": {"open": "U", "send": "Enter", "console": {"cfg_dir": "game/cfg"}}}));
        let before = t.state();
        t.set_chat(
            json!({"*": {"open": "Enter", "send": "Enter"}, "y": {"open": "U", "send": "Enter"}}),
        );
        t.set_channel("lol", "all");
        assert_eq!(
            state_patch(&before, &t.state()),
            Some(json!({
                "chat": {"x": null, "y": {"open": "U", "send": "Enter"}},
                "channel": {"lol": "all"}
            }))
        );
        let before = t.state();
        t.set_chat(json!({"*": {"open": "Enter", "send": "Enter"}, "y": {"open": "U", "send": "Enter", "paste": true}}));
        assert_eq!(
            state_patch(&before, &t.state()),
            Some(json!({"chat": {"y": {"paste": true}}}))
        );
    }
}
