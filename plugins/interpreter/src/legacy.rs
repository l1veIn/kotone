//! 旧的同传（ADR 021、038、043 D11）搬上插件桥的那一期的过渡（ADR 068 第 4 步 6a；ADR 071 第 2 期换掉页面、第 3 期删）。
//!
//! 以前同传是老插件表里的插件：页面上点“开始”经老宿主的 `player_says` 替玩家对她说一句（她把“听、翻、显示”交给后台），后台每翻
//! 好一句调 `interpreter.show`，插件经老宿主推送“这局的同传”；页面显示她的耳朵（`voice.listen`）在听哪些程序。插件桥上没有这几样
//! （推送拆成事件 + 自带的自动化、页面调用记为玩家，ADR 066 / 068），这一期照旧要能用，所以插件在结果里写明要外壳替它做的
//! （结构化结果里的 [`DIRECTIVE`] 那一项），外壳过渡那一层（`plugins/host/builtin.rs` 的 `apply_legacy`）照做、把结果换成以前的
//! 样子：
//!
//! - `{"say": 一句话}`：替玩家对她说这句（以前的 `Host::player_says`，只在玩家刚在这个页面上点了的那一次放行）→ `{said}`；
//! - `{"push": 推送, "off": …, "failed": …}`：推“这局的同传”（以前的 `Host::push`，照老清单 `[[pushes]] lines` 和玩家的开关）→
//!   `{shown}` / `{shown: false, note}`（关着时 note 是 `off`，推不出去时是 `failed`，`{error}` 换成原因）；
//! - `{"event": {"kind", "data"}}`（和推送一起）：把这件事报到现在在玩的游戏上（以前的 `Host::game_event`），没有在玩的游戏就不报；
//! - `{"listeners": 后台任务名, "pluginApps": [程序]}`：补上她的耳朵在听哪些程序（`listening`，以前的 `Host::listening`）和那个
//!   后台任务在听什么（`sessionListeners`，以前的 `Host::background_task_listeners`；任务在跑时）；这个插件自己在听的程序
//!   （`pluginApps`）两边都并进去——6a 里新工具也给她的后台的事，她当同传（`tongchuan`）时要是用了它们，旧页面照样显示在听。
//!
//! 6b / 6c 删：这个文件、`legacy.toml`、外壳的 `apply_legacy` 和 `Builtin::legacy`。

use serde_json::{json, Value};

/// 结构化结果里交给外壳过渡那一层的那一项。
pub const DIRECTIVE: &str = "kotone/legacy";
/// 她当同传的后台任务名（老清单 `[agent] rule` 里写的）。
pub const TASK: &str = "tongchuan";
/// 译成什么。第一个是默认。
pub const TARGETS: &[&str] = &["中文", "英语", "日语", "韩语"];
/// 停下时替玩家说的话（她的规则里写着这样说就 `agent.stop`）。
pub const STOP_TEXT: &str = "停止同传";
/// `interpreter.show` 没写 `app` 时外壳照她的耳朵补（只在听一个程序时就是它，和以前一样）：（工具，参数名）。
pub const APP_FROM_LISTENING: &[(&str, &str)] = &[(crate::TOOL_SHOW, "app")];

/// 插件自己的设置（`plugins.interpreter.settings`）。
#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    /// 听哪个程序（进程名，例如 `Discord.exe`）；空 = 现在的游戏。
    pub app: String,
    /// 译成什么。
    pub target: String,
    /// 用气泡显示：译文进悬浮窗的气泡（推送的一行，ADR 043 D11）。默认是；玩家选了弹幕（`display = "danmaku"`）
    /// 时不是。2026-11-26 以前默认弹幕：那时选的“气泡”照旧是气泡，存了 `danmaku` 的照旧是弹幕。
    pub bubble: bool,
}

impl Prefs {
    pub fn from_settings(settings: &Value) -> Self {
        let text = |key: &str| {
            settings
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string()
        };
        let target = text("target");
        Self {
            app: text("app").chars().take(64).collect(),
            target: if TARGETS.contains(&target.as_str()) {
                target
            } else {
                TARGETS[0].to_string()
            },
            bubble: settings.get("display").and_then(Value::as_str) != Some("danmaku"),
        }
    }

    /// 点“开始”时替玩家说的话（开头和玩家平时说的一样：“帮我盯着队友”）。
    pub fn start_text(&self) -> String {
        let app = if self.app.is_empty() {
            "现在的游戏".to_string()
        } else {
            self.app.clone()
        };
        let display = if self.bubble { "气泡" } else { "弹幕" };
        format!(
            "帮我盯着队友说的话，当同传：听 {app}，每句外语翻成{}，用{display}显示。",
            self.target
        )
    }
}

/// 同传页面的状态（`interpreter.page.status`）：设置、最近一句；她的耳朵在听什么由外壳补（`listeners`）。
/// `plugin_apps`：这个插件自己开着的“听程序”那几路在听的程序（[`crate::listen::Listening::speaker_apps`]）：外壳并进“她的耳朵在听
/// 哪些”和那个后台任务在听什么，她当同传时要是用了新工具（`interpreter.speaker.start`）旧页面也照样显示“正在听”。
pub fn page_status(prefs: &Prefs, recent: Option<Value>, plugin_apps: &[String]) -> Value {
    json!({
        "recent": recent,
        "app": prefs.app,
        "target": prefs.target,
        "display": if prefs.bubble { "bubble" } else { "danmaku" },
        "targets": TARGETS,
        DIRECTIVE: {"listeners": TASK, "pluginApps": plugin_apps},
    })
}

/// 替玩家对她说这一句（`interpreter.page.start / stop`，外壳照做）。
pub fn player_says(text: &str) -> Value {
    json!({ DIRECTIVE: {"say": text} })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 搬上插件桥以前在 `lib.rs` 里（`the_start_sentence_says_what_the_page_set`），原样搬过来。
    #[test]
    fn the_start_sentence_says_what_the_page_set() {
        // 2026-11-26 起默认气泡（悬浮窗的一行，ADR 043 D11）；存了弹幕的照旧弹幕
        let p = Prefs::from_settings(&json!({}));
        assert_eq!(
            p.start_text(),
            "帮我盯着队友说的话，当同传：听 现在的游戏，每句外语翻成中文，用气泡显示。"
        );
        assert!(!Prefs::from_settings(&json!({"display": "danmaku"})).bubble);
        assert_eq!(
            Prefs::from_settings(&json!({"display": "danmaku"})).start_text(),
            "帮我盯着队友说的话，当同传：听 现在的游戏，每句外语翻成中文，用弹幕显示。"
        );
        let p = Prefs::from_settings(
            &json!({"app": " Discord.exe ", "target": "日语", "display": "bubble"}),
        );
        assert_eq!(
            p.start_text(),
            "帮我盯着队友说的话，当同传：听 Discord.exe，每句外语翻成日语，用气泡显示。"
        );
        // 不认识的语言按默认
        assert_eq!(
            Prefs::from_settings(&json!({"target": "火星文"})).target,
            "中文"
        );
    }

    /// 页面的状态带着设置、能选的语言，和要外壳补上“在听什么”的那一项（插件自己在听的程序一起给）；开始 / 停止是要外壳替玩家
    /// 说的那一句。
    #[test]
    fn page_answers_ask_the_shell_for_what_only_it_has() {
        let prefs = Prefs::from_settings(&json!({"app": "KOOK.exe", "display": "danmaku"}));
        let status = page_status(&prefs, None, &[]);
        assert_eq!(status["app"], "KOOK.exe");
        assert_eq!(status["display"], "danmaku");
        assert_eq!(status["targets"], json!(TARGETS));
        assert_eq!(
            status[DIRECTIVE],
            json!({"listeners": "tongchuan", "pluginApps": []})
        );
        // 插件自己在听的程序也交给外壳并进去（她当同传时用了新工具，旧页面照样显示在听）
        let status = page_status(&prefs, None, &["Discord.exe".to_string()]);
        assert_eq!(status[DIRECTIVE]["pluginApps"], json!(["Discord.exe"]));
        assert_eq!(
            player_says(STOP_TEXT),
            json!({DIRECTIVE: {"say": "停止同传"}})
        );
    }
}
