//! 静态分析：程序用到了哪些函数、输出、工具以及保存时的触发提醒。

use kotone_core::catalog::EventCatalog;

use crate::triggers::{Trigger, TriggerNotes};

use super::lexer::{global_use, tokens, used_names, Token};
use super::params::snake;
use super::types::Automation;

/// 用到游戏窗口的函数：按键、打字、发到游戏聊天、鼠标、看屏幕、`game_focused`。程序里出现其中之一就绑窗口：
/// 安排时前台要是允许自动化输入的游戏、游戏不在前台就暂停、窗口关了就结束、占名额、挡她操作游戏。
pub const WINDOW_FUNCTIONS: &[&str] = &[
    "key",
    "key_down",
    "key_up",
    "type_text",
    "chat",
    "click",
    "mouse_move",
    "mouse_down",
    "mouse_up",
    "scroll",
    "brightness",
    "color_at",
    "ocr",
    "find_text",
    "find_color",
    "find_image",
    "game_focused",
];

/// 不用游戏窗口的函数：时钟、等待、说话、弹幕、卡片 / 一行字、交给她、问玩家、调工具、日志（ADR 061：输出的名字和能力目录
/// 一样，`kotone_core::catalog::output`）。脚本引擎的测试保证白名单里每个函数都在
/// 这两张表之一里。`tool` 本身不算用到游戏窗口（ADR 046 D1）：往游戏里打字、按键的工具程序里调不了（D2）——只有
/// `tool("game.act")` 例外（ADR 060 第 3 期），写了它的程序按用到游戏窗口算（[`ProgramUses::of`]）；读游戏聊天
/// `tool("game_chat.read")` 截的是前台窗口，也按用到游戏窗口算（ADR 061 第 4 期审查后）。
pub const PLAIN_FUNCTIONS: &[&str] = &[
    "wait",
    "now",
    "every",
    "wait_until",
    // 热键的“这个键”（ADR 063）：等到松开、还按着没有、又按过没有
    "wait_release",
    "held",
    "pressed",
    // 听一句（ADR 056 第 4 期）：读麦克风，不碰游戏窗口
    "listen",
    "region",
    "default_delivery",
    "say",
    "danmaku",
    "line",
    "card",
    "ask",
    "ask_player",
    // 屏幕标注（ADR 074：`overlay.draw` / `overlay.clear` / `overlay.list` 的简写）：画在覆盖层的穿透层上，不碰游戏窗口
    "draw",
    "clear",
    "has_drawing",
    "tool",
    // 读共享世界状态（ADR 075 第 3 期：`state.get` 的简写，零延迟、只读，[`STATE_FUNCTION`]）
    "state",
    "log",
    "stop",
];

/// 程序里的 `state(path)`（ADR 075 第 3 期）：读状态表，等于调 `state.get`——权限、确认都按 `state.get` 算（[`tools_called`]
/// 把它记成调了 `state.get`）。
pub const STATE_FUNCTION: &str = "state";

/// 说出或显示文字的函数（她开口说、弹幕、卡片 / 一行字、问玩家、画标注）：她运行这样的自动化，副作用是“显示或说出文字”（ADR 046 D5）。
const SPEAK_FUNCTIONS: &[&str] = &["say", "danmaku", "line", "card", "ask_player", "draw"];

/// 程序里用到了什么：按源码保守判断，宁可多算（注释和字符串里的不算；`args.key`、`t:find`、`{ key = 1 }`
/// 不算；反引号字符串里出现的名字都算）。算漏了也不出事：窗口函数在没绑窗口的执行里一调用就报错。
/// 会调哪些工具另算（[`tools_called`]：名字要直接写，否则存不进来）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramUses {
    /// 用到游戏窗口（[`WINDOW_FUNCTIONS`]，或者调 `tool("game.act")` / `tool("game_chat.read")`）。
    pub window: bool,
    /// 会叫她（`ask`）：每次花一次 AI 调用；会叫她的自动化不当 `saved.*` 工具给她。
    pub asks: bool,
    /// 会说出或显示文字（`say` / `danmaku` / `line` / `card` / `ask_player` / `draw`）。
    pub speaks: bool,
}

impl ProgramUses {
    pub fn of(source: &str) -> Self {
        let mut uses = Self::default();
        for name in used_names(source) {
            uses.window |= WINDOW_FUNCTIONS.contains(&name);
            uses.asks |= name == "ask";
            uses.speaks |= SPEAK_FUNCTIONS.contains(&name);
        }
        // ADR 060 第 3 期：调 `game.act` 就是操作游戏——和按键一样绑窗口（安排时前台要是允许自动化输入的游戏、“停下”连等待中的
        // 一起取消、占名额、在锁上登记“在跑”）。工具名不是直接写的程序存不进来（`tools_called` 报错），这里不用管
        // ADR 061 第 4 期审查后：读游戏聊天截的是前台窗口——和看屏幕一样绑窗口（安排时前台要是游戏、读的就是那个窗口，
        // “停下”连等待中的一起取消）
        uses.window |= window_tools(source);
        uses
    }

    /// 用到游戏窗口的只有 `chat()`（没有别的窗口函数、不调 `game.act` / `game_chat.read`）。玩家按热键触发的、Kotone 自带
    /// 插件带的自动化这样的不绑窗口：`chat()` 照玩家自己的语音输入发（ADR 070 第 2 期）。
    pub fn window_only_for_chat(source: &str) -> bool {
        let mut chat = false;
        for name in used_names(source) {
            if name == "chat" {
                chat = true;
            } else if WINDOW_FUNCTIONS.contains(&name) {
                return false;
            }
        }
        chat && !window_tools(source)
    }
}

/// 调了要绑窗口的工具（`game.act`、`game_chat.read`）。
fn window_tools(source: &str) -> bool {
    tools_called(source).is_ok_and(|tools| {
        tools.iter().any(|t| {
            t == kotone_core::permissions::GAME_ACT
                || t == kotone_core::catalog::output::GAME_CHAT_READ
        })
    })
}

/// 程序自己往游戏里按键、打字、点鼠标的函数（[`kotone_core::permissions::PROGRAM_INPUT`]）。
pub const INPUT_FUNCTIONS: &[&str] = &[
    "key",
    "key_down",
    "key_up",
    "type_text",
    "click",
    "mouse_move",
    "mouse_down",
    "mouse_up",
    "scroll",
];

/// 程序里有没有自己按键、打字、点鼠标（[`INPUT_FUNCTIONS`]）：插件带的自动化要玩家确认这一条（ADR 067 第 3 期）。
pub fn presses_keys(source: &str) -> bool {
    used_names(source)
        .into_iter()
        .any(|name| INPUT_FUNCTIONS.contains(&name))
}

/// 程序里用到了哪些输出（ADR 061 的名字，`kotone_core::catalog::output`），按先后、不重复：`say`、`danmaku`、`card`（`card{}` /
/// `line()`）、`ask_player`、`overlay.draw`（`draw{}` / `clear()`）、`game_chat.send`（`chat()`）、`ask`。插件带的自动化的
/// 弹窗、权限表照它列“会用到”（ADR 067 第 3 期）。说到游戏语音里是调工具（`tool("game-voice.say")`），宿主按工具认。
pub fn outputs_used(source: &str) -> Vec<&'static str> {
    use kotone_core::catalog::output as o;
    let mut out: Vec<&'static str> = Vec::new();
    for name in used_names(source) {
        let output = match name {
            "say" => o::SAY,
            "danmaku" => o::DANMAKU,
            "card" | "line" => o::CARD,
            "ask_player" => o::ASK_PLAYER,
            "draw" | "clear" | "has_drawing" => o::OVERLAY_DRAW,
            "chat" => o::GAME_CHAT,
            "ask" => o::ASK,
            _ => continue,
        };
        if !out.contains(&output) {
            out.push(output);
        }
    }
    out
}

/// 工具名的格式：字母开头，只有字母、数字、`_`、`-`、`.`，最多 64 个字符，不以 `.` 结尾、没有连着的 `..`
/// （没有点的 `music`、第三方的大写和连字符都认）。和脚本引擎的 [`crate::is_tool_name`] 同一条规矩
/// （那边的测试对着查）。
pub fn is_tool_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !name.ends_with('.')
        && !name.contains("..")
}

const NOT_A_LITERAL: &str =
    "tool() 的第一个参数要直接写工具名，例如 tool(\"music.player\", { action = \"play\" })：\
     不能用变量或拼出来的名字，也别拿 tool 当变量名";

/// 程序里会调哪些工具（按出现的先后，不重复）。和“用到游戏窗口”用同一个记号器：注释、字符串里的不算，
/// `t.tool`、`{ tool = 1 }` 不算。`tool` 只能这样用：`tool("名字", …)` / `tool "名字"`（名字直接写成 `"…"` 或 `'…'`
/// 字符串）；别的用法（变量、拼出来的名字、`local f = tool`、写进反引号字符串）一律报错——存不进来、也不让跑。
/// 运行时宿主再查一遍名字在不在这张单子上（`_G["to" .. "ol"]` 这类绕过记号器的写法到那里就报错）。
pub fn tools_called(source: &str) -> Result<Vec<String>, String> {
    let tokens = tokens(source);
    let mut out: Vec<String> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        // `state(…)` 就是调 `state.get`（ADR 075 第 3 期）：用到全局 `state` 就算（保守：当值传来传去的也算）
        if matches!(*token, Token::Name(STATE_FUNCTION) if global_use(&tokens, i)) {
            let get = kotone_core::catalog::state::GET;
            if !out.iter().any(|n| n == get) {
                out.push(get.to_string());
            }
            continue;
        }
        let name = match *token {
            Token::Quoted("tool") | Token::Interpolated("tool") => return Err(NOT_A_LITERAL.into()),
            Token::Name("tool") if global_use(&tokens, i) => {
                match (tokens.get(i + 1), tokens.get(i + 2), tokens.get(i + 3)) {
                    (
                        Some(Token::Open),
                        Some(Token::Str(name)),
                        Some(Token::Comma | Token::Close),
                    ) => *name,
                    (Some(Token::Str(name)), _, _) => *name,
                    _ => return Err(NOT_A_LITERAL.into()),
                }
            }
            _ => continue,
        };
        if !is_tool_name(name) {
            return Err(format!(
                "tool(\"{}\") 的工具名不对：工具名是 music、game-library.focus 这样的（字母开头，只有字母、数字、_ - .，\
                 最多 64 个字符）",
                name.chars().take(64).collect::<String>()
            ));
        }
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    Ok(out)
}

/// 程序里读的入参名字（`args.<名字>`，按出现的先后、不重复）。和“用到游戏窗口”同一个记号器：注释、字符串里的不算，
/// `t.args.x` 不算；`args["x"]`、`local a = args` 这类读法认不出（只用来提醒，认漏了不出事）。
fn args_read(source: &str) -> Vec<&str> {
    let tokens = tokens(source);
    let mut out: Vec<&str> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if *token != Token::Name("args") || !global_use(&tokens, i) {
            continue;
        }
        if let (Some(Token::Dot), Some(Token::Name(name))) = (tokens.get(i + 1), tokens.get(i + 2))
        {
            if !out.contains(name) {
                out.push(name);
            }
        }
    }
    out
}

/// 保存时给她的提醒（不拦）：按事件触发、开了“一局一次”或冷却，程序里又读了由事件自动填的参数（[`super::event_args`] 的规矩：
/// 参数名对上触发里那几种事的 `data` 字段，camelCase 字段对 snake_case 参数；已经写进 `on.match` 的字段不算）。
/// 程序拿它判断、不满足就 `return` 的那一次也算触发，会占掉次数和冷却，真到该触发的时候可能就不触发了——玩家
/// 2026-11-27 让她写的“队友都倒了放首歌”就是这样：触发只写了 `team: ally`，第一个倒下的队友就用掉了一局一次。
/// 读事件的值只拿来说话（`say(args.champion .. "倒了")`）的也会提醒，所以话说成让她自己判断，不当错误。
/// 触发关着、没开次数和冷却、没读事件填的参数时为空。桌面端放进保存结果的 `triggerNotes`。
pub fn trigger_hints(automation: &Automation, events: &EventCatalog) -> Vec<String> {
    let Some(on) = automation
        .on
        .as_ref()
        .and_then(Trigger::as_event)
        .filter(|on| on.enabled)
    else {
        return Vec::new();
    };
    if !on.once_per_match && on.cooldown_seconds == 0 {
        return Vec::new();
    }
    let fields = events.data_fields(on);
    let read = args_read(automation.action.source());
    let filled: Vec<String> = automation
        .params
        .iter()
        .filter(|p| read.contains(&p.name.as_str()))
        .filter_map(|p| {
            let field = fields
                .iter()
                .find(|f| **f == p.name || snake(f) == p.name)?;
            (!on.matches.contains_key(*field)).then(|| {
                if *field == p.name {
                    format!("args.{}", p.name)
                } else {
                    format!("args.{}（{field}）", p.name)
                }
            })
        })
        .collect();
    if filled.is_empty() {
        return Vec::new();
    }
    let limits = match (on.once_per_match, on.cooldown_seconds) {
        (true, 0) => "一局一次".to_string(),
        (true, s) => format!("一局一次和冷却（{s} 秒）"),
        (false, s) => format!("冷却（{s} 秒）"),
    };
    vec![format!(
        "这个触发开了{limits}，程序里又读了事件填进来的 {}：要是程序拿它判断、不满足就 return，那一次也算触发，\
         会占掉{limits}，真该触发时可能就不触发了。能写进 on.match 的条件写进去（对事件 data 的子集匹配，数组表示“或”）；\
         只是拿来说话的不用改。",
        filled.join("、")
    )]
}
