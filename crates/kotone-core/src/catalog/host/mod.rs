//! 交给桌面宿主执行的能力（ADR 058 第 3 期从 `kotone-tools` 的 `host_tools.rs` 挪进地基的目录）：人在引导页与设置页里能做的
//! 配置，Agent 都能通过这些工具完成；伙伴、自动化的那几样也在这里登记。定义是纯数据（名字、说明、参数、
//! 结果 Schema、影响分级），按 `owner` 分文件：[`foundation`]、[`companion`]、[`automation`]（游戏库的 `game.*` / `profiles.*`
//! ADR 069 第 4 期删了、语音输入的文字处理和识别记录 ADR 070 第 1 期删了：它们是插件，工具经插件桥）。工具服务只负责照目录列出、参数必须是对象、期限与取消；具体解析、校验与状态变更由桌面宿主按 `owner`
//! 交给那一块的处理函数（和设置页同一个实现）。

pub mod automation;
pub mod companion;
pub mod foundation;

pub use automation::*;
pub use companion::*;
pub use foundation::*;

use serde_json::{json, Value};

use super::capability::{Block, Capability, Effect, Route};

pub(super) fn role_patch_schema() -> Value {
    json!({
        "name": {"type": "string", "minLength": 1, "maxLength": 20},
        "summary": {"type": "string", "maxLength": 60},
        "voice": {"type": "string", "maxLength": 80, "description": "provider/voice, empty = follow the global voice"},
        "wake": {"type": "object", "additionalProperties": false, "properties": {
            "text": {"type": "string", "maxLength": 8, "description": "Chinese wake word; empty = default"},
            "readings": {"type": "array", "items": {"type": "string"}, "description": "toned pinyin per character for polyphones, e.g. [\"yín\", \"háng\"]"}
        }},
        "greeting": {"type": "string", "maxLength": 200},
        "soul": {"type": "string", "maxLength": 4000, "description": "personality, Markdown (SOUL.md)"}
    })
}

pub(super) fn none() -> Value {
    json!({"type": ["object", "null"], "additionalProperties": false, "properties": {}})
}

pub(super) fn object(required: &[&str], properties: Value) -> Value {
    json!({"type": "object", "required": required, "additionalProperties": false, "properties": properties})
}

pub(super) fn open(description: &str) -> Value {
    json!({"type": "object", "description": description})
}

/// 统一模型清单的类别参数：不传 = asr（与加入类别之前完全相同）。
pub(super) fn category() -> Value {
    json!({"type": "string", "enum": ["asr", "ocr", "tts", "search"], "default": "asr", "description": "模型类别：search 联网搜索（琴音的 web.search 用哪个，ADR 026）；asr 语音识别（缺省）/ ocr 文字识别 / tts 语音合成"})
}

pub(super) fn id(description: &str) -> Value {
    json!({"type": "string", "minLength": 1, "maxLength": 256, "description": description})
}

#[derive(Default)]
pub(super) struct Def {
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) side_effects: &'static [&'static str],
    pub(super) egress: &'static str,
    pub(super) input: Value,
    pub(super) output: Value,
    /// 结果里有别人写的字（屏幕文字、游戏聊天、窗口标题）：按不可信数据交出去。
    pub(super) untrusted: bool,
    /// 不给她（她的清单里没有）。
    pub(super) not_for_companion: bool,
    /// 只给自动化（程序里的 `tool()`、热键）：不给她、不给外部 Agent（[`Capability::programs_only`]）。
    pub(super) programs_only: bool,
    /// 影响分级不照标记算、直接定。
    pub(super) effect: Option<Effect>,
    /// 在 `system.capabilities` 里的位置（几块合在一起时照它排，和以前一样）。
    pub(super) order: usize,
}

/// 几块的定义合在一起（带上是哪一块的），照 `order` 排（和以前一张表时的顺序一样）。
fn all_defs() -> Vec<(Block, Def)> {
    let mut all: Vec<(Block, Def)> = Vec::new();
    for (owner, list) in [foundation::defs(), companion::defs(), automation::defs()] {
        all.extend(list.into_iter().map(|d| (owner.clone(), d)));
    }
    all.sort_by_key(|(_, d)| d.order);
    all
}

/// 交给宿主的能力（目录里的这一块；顺序即 capabilities 中的顺序）：给伙伴、给外部 Agent，程序里能不能调照 ADR 046 D2。
pub fn host_capabilities() -> Vec<Capability> {
    all_defs()
        .into_iter()
        .map(|(owner, d)| {
            let cap = Capability::new(d.name, d.description, d.input, d.side_effects, Route::Host)
                .output(d.output)
                .data_egress(d.egress)
                .open_to(true, true, false)
                .owner(owner)
                .untrusted(d.untrusted);
            let cap = match d.effect {
                Some(effect) => cap.effect(effect),
                None => cap,
            };
            if d.programs_only {
                cap.programs_only()
            } else if d.not_for_companion {
                cap.not_for_companion()
            } else {
                cap
            }
        })
        .collect()
}

/// ADR 069 第 4 期（审查 4）：游戏中心的 `game.*`、游戏配置的 `profiles.*` 删了，说明里提到它们的地方换成游戏库插件的工具、
/// 各插件的清单，`kotone.state` 的 phase / match 照实说一直是空的。（工具，现在的一段，以前的一段）：四个出口的快照测试（桌面端
/// `foundation/exits_snapshot.rs`、`kotone-cli` 的 MCP 快照）照它还原回去再比，快照不重新生成。
pub static REWORDED_IN_069_4: &[(&str, &str, &str)] = &[
    (
        "automation.save",
        "game?: game id, match?: {data field: value or [values] meaning or}, for?: seconds a phase must hold (kept for old automations: nothing reports phases since 0.2.0, so it never fires), mode?:",
        "game?: profile id, match?: {data field: value or [values] meaning or}, for?: seconds a phase must hold (game.phase_changed only), mode?:",
    ),
    (
        "automation.save",
        "(ADR 036; the events each plugin registers, with their data fields, are listed in its manifest)",
        "(ADR 036; event names and data fields from game.state)",
    ),
    (
        "game.look",
        "when Kotone itself is in front (use game-library.focus first)",
        "when Kotone itself is in front (use game.focus first)",
    ),
    (
        "memory",
        "要给 game = 游戏 id，看游戏库的 game-library.state）",
        "要给 game = 游戏配置 id，看 game.list）",
    ),
    (
        "kotone.state",
        "playing = the games running now (from the game library plugin's state: game, focused, sinceUnixMs; phase and match are always empty since 0.2.0 — each game's plugin reports its own events; details of a game come from game-library.state);",
        "playing = the games running now (from the game events on the event bus: game, focused, phase, match, sinceUnixMs; details of a game come from game.state);",
    ),
];

/// ADR 070 第 1 期：文字处理、识别记录搬进语音输入插件，`settings.get` 的说明里不再列它们。（工具，现在的一段，以前的一段）：
/// 和 [`REWORDED_IN_069_4`] 一样，四个出口的快照测试照它还原回去再比。
pub static REWORDED_IN_070_1: &[(&str, &str, &str)] = &[(
    "settings.get",
    "STT engine and model, game profile, overlay, sound feedback, assistant",
    "STT engine and model, game profile, post-processing, overlay, sound feedback, history, assistant",
)];

/// 第 4 步 4a（ADR 068）：网易云音乐搬上插件桥，放歌的工具 `music` 改叫 `music.player`，`automation.run` 的说明里举的例子跟着
/// 改（照着写才调得到）。（工具，现在的一段，以前的一段）：和 [`REWORDED_IN_069_4`] 一样，四个出口的快照测试照它还原回去再比。
pub static REWORDED_IN_068_4A: &[(&str, &str, &str)] = &[
    (
        "automation.run",
        "tool(\"music.player\", {action = \"play\", query = args.song})",
        "tool(\"music\", {action = \"play\", query = args.song})",
    ),
    (
        "automation.run",
        "(music.player, third-party plugins)",
        "(music, third-party plugins)",
    ),
];

/// 第 4 步 8d-2b（ADR 068）审查：英雄联盟搬上插件桥，插件桥的页面、卡片不给外部宿主（工具结果不带 `_meta.ui.resourceUri`），
/// `ui.open` 的说明不再说“插件的页面列在每个工具的 resourceUri 里”，例子换成清单里的新地址（旧地址照旧能开，落到新地址）。
/// （工具，现在的一段，以前的一段）：和 [`REWORDED_IN_069_4`] 一样，四个出口的快照测试照它还原回去再比。
pub static REWORDED_IN_068_8D: &[(&str, &str, &str)] = &[(
    "ui.open",
    "Plugin pages (e.g. ui://lol/match this match, ui://lol/player a player's match history with params {puuid} or {riotId: \"name#tag\"}, ui://lol/game one game with params {gameId}; the older ui://kotone/<plugin>/<page> addresses still open the page they moved to) open in the right sidebar",
    "Plugin pages (ui://kotone/<plugin>/<page>, listed with each plugin tool as _meta.ui.resourceUri; e.g. ui://kotone/lol/match this match, ui://kotone/lol/player a player's match history with params {puuid} or {riotId: \"name#tag\"}, ui://kotone/lol/game one game with params {gameId}) open in the right sidebar",
)];

/// 发版前收尾小修（玩家 2026-12-05 定）加进说明的几句：第 11b 期 `line` / `card` 可选 `tone`（第一批审查补的半句）、第 11e 期
/// `automation.run` 发起方那一行也算（第二批审查后写准：没设成完全信任的外部 Agent 跑会发游戏聊天的自动化被拒）、第 11c 期
/// `config.search` / `config.set` 认插件带的自动化那一条的开关（第二批审查补：外部 Agent 那条路漏了）。（工具，现在的一段，以前的一段）：最先照它还原，再照更早的几层（[`REWORDED_IN_068_9E`]……）
/// 还原，四个出口的快照测试照它还原回去再比，快照不重新生成。
pub static REWORDED_IN_11: &[(&str, &str, &str)] = &[
    (
        "automation.run",
        "line(text) is card{summary = text}; both take an optional tone = \"good\" | \"ok\" | \"bad\" (card{…, tone = …}, line(text, {tone = …})) that colors the line good / ok / bad, uncolored without it;",
        "line(text) is card{summary = text};",
    ),
    (
        "automation.run",
        "external Agents can. When 琴音 or an external Agent runs an automation (this tool or saved.*), its game chat, game voice and ask() are also checked against that caller's own permission row and the stricter of that row and the automation's own rules wins: a refusal there is the caller's row, not a broken automation. A row set to ask first counts as refused (a run cannot stop to ask), so by default an external Agent that is not set to full trust cannot run an automation that sends to the game chat, speaks in game voice or asks 琴音: it is refused before it starts (PERMISSION_DENIED) until the player allows it in 设置 → 权限; automations it runs from inside carry the same caller; hotkeys, game events, ▶ and plugin page clicks are unaffected.",
        "external Agents can.",
    ),
    (
        "config.search",
        "automation.<plugin>.<automation>.<param> for the params of automations that came with a plugin, e.g. automation.<plugin>.<automation>.volume; automation.<plugin>.<automation>.enabled is the on/off switch of such an automation, the same switch as on the automations page: off stops the whole automation and keeps its params), label,",
        "automation.<plugin>.<automation>.<param> for the params of automations that came with a plugin, e.g. automation.<plugin>.<automation>.volume), label,",
    ),
    (
        "config.set",
        "Plugin settings (plugin.*), the params of automations that came with a plugin (automation.*) and the on/off switch of such an automation (automation.<plugin>.<automation>.enabled, the same switch as on the automations page; the receipt names the automation and Undo turns it back) can be changed too,",
        "Plugin settings (plugin.*) and the params of automations that came with a plugin (automation.*) can be changed too,",
    ),
];

/// 第 4 步 9e-1（ADR 068 收尾，锚点文件夹规矩 3）：本体的工具说明里举的英雄联盟的例子（工具名、页面地址）换成通用的。（工具，现在的
/// 一段，以前的一段）：先照它还原，再照更早的几层（[`REWORDED_IN_068_8D`]、[`REWORDED_IN_061`]……）还原，四个出口的快照测试照它
/// 还原回去再比，快照不重新生成。以前的一段是已经发出去的原文（长期留在这里，`no_game_ids` 的长期例外）。
pub static REWORDED_IN_068_9E: &[(&str, &str, &str)] = &[
    (
        "automation.run",
        "game_chat.send, game.act and plugin tools that send to the game chat for the player — use chat()",
        "game_chat.send, lol.shout, game.act — use chat()",
    ),
    (
        "automation.run",
        "(ocr.recognize, game.look, a plugin's lookup of other players; game_chat.read is the exception",
        "(ocr.recognize, game.look, lol.scout; game_chat.read is the exception",
    ),
    (
        "automation.save",
        "on {event: [types or a plugin's prefix like <plugin id>.*],",
        "on {event: [types or prefix like lol.*],",
    ),
    (
        "ui.open",
        "Plugin pages (ui://<plugin id>/<page>, the pages a plugin's manifest declares, some with params such as {gameId}; the older ui://kotone/<plugin>/<page> addresses still open the page they moved to) open in the right sidebar",
        "Plugin pages (e.g. ui://lol/match this match, ui://lol/player a player's match history with params {puuid} or {riotId: \"name#tag\"}, ui://lol/game one game with params {gameId}; the older ui://kotone/<plugin>/<page> addresses still open the page they moved to) open in the right sidebar",
    ),
];

/// 第 4 步 9e-1：`ui.open` 的参数 `page` 的说明里的例子换成通用的（和 [`REWORDED_IN_068_9E`] 同一期）：（现在的，以前的）。
pub static UI_OPEN_PAGE_068_9E: (&str, &str) = (
    "页面地址，如 ui://<插件 id>/<页面>、ui://kotone/settings/plugins",
    "页面地址，如 ui://kotone/lol/match、ui://kotone/settings/plugins",
);

/// 第 4 步 9e-1 审查：`ui.open` 的参数 `params` 的说明里的例子（英雄联盟战绩页的 puuid）换成通用的，各页的参数写在插件自己的
/// 说明（SKILL.md 的“页面”）里：（现在的，以前的）。
pub static UI_OPEN_PARAMS_068_9E: (&str, &str) = (
    "页面的参数（可选，哪一页要什么写在那个插件的说明里），如 {\"id\": \"…\"}",
    "页面的参数（可选），如 {\"puuid\": \"…\"}",
);

/// 第 4 步 9e-1：`automation.save` 的 `on.event` 参数说明里举的前缀换成通用的（和 [`REWORDED_IN_068_9E`] 同一期）：（现在的，
/// 以前的 = [`ON_EVENT_069_4`] 那一期的“现在的”）。先照它还原，再照 [`ON_EVENT_069_4`] 还原。
pub static ON_EVENT_068_9E: (&str, &str) = (
    "游戏事件类型（各插件在清单里登记的），或某个插件的前缀如 <插件 id>.*",
    ON_EVENT_069_4.0,
);

/// [`REWORDED_IN_069_4`] 那一期 `automation.save` 的 `on.event` 参数说明：（那一期的，以前的）。第 4 步 9e-1 起现在的是
/// [`ON_EVENT_068_9E`]。
pub static ON_EVENT_069_4: (&str, &str) = (
    "游戏事件类型（各插件在清单里登记的），或某个插件的前缀如 lol.*",
    "游戏事件类型，如 game.phase_changed，或某个游戏的前缀如 lol.*（全部名字见 game.state 的事件目录）",
);

/// ADR 061 第 2 期：自动化的几条说明里，程序里的输出函数改了名（第 4 期：`companion.read_chat` 改名 `game_chat.read`，几条说明里
/// 跟着改）（`toast` → `danmaku`、`push` → `line` / `card`，加了
/// `ask_player`，`say` 多了 urgency / expires / fallback）。（工具，现在的一段，以前的一段）：四个出口的快照测试（桌面端
/// `foundation/exits_snapshot.rs`、`kotone-cli` 的 MCP 快照）照它还原回改名前再比，快照不重新生成。
pub static REWORDED_IN_061: &[(&str, &str, &str)] = &[
    (
        "automation.run",
        "A program that only speaks, shows danmaku or a card, asks the player, asks",
        "A program that only speaks, shows danmaku, pushes, asks",
    ),
    (
        "automation.run",
        "say(text, {urgency = 0-3, expires = seconds, fallback = true, danmaku = true}) speaks (≤300 chars; waits until said, in Kotone's one speech queue behind her own speech, at most 240 s; waits while the mic is recording; urgency (default 1) of 2 or more may cut off a less urgent line being spoken; not said within expires seconds (default 10) or voice fails → shown as danmaku when fallback (default true); danmaku = true also shows the same line as danmaku at the same time); danmaku(text) danmaku only (≤300, doesn't wait); card{summary = text, key = k, tell_her = true} puts a card in the current conversation and shows the summary in the floating window (summary ≤40 chars, one line, no voice, no model call; the same key updates that card in place; with tell_her = true the summary also goes into her context so she sees it next turn, otherwise she doesn't; at least 1 s apart), line(text) is card{summary = text}; ask_player(text, {choices = {…}, timeout = seconds}) asks the player and waits for a button on the card (default 可以 / 不要) or, in a call, the spoken answer → the chosen choice, or nil after timeout (default 30 s);",
        "say(text, {toast = true}) speaks (≤300 chars; waits until said, queued behind her other speech, at most 240 s; waits while the mic is recording and falls back to danmaku when voice fails; toast = true also shows the same line as danmaku at the same time); toast(text) danmaku only (≤300, doesn't wait); push(text) records one line in the Kotone chat and shows it in the floating window (≤40 chars, one line, no voice, no model call; at least 1 s apart);",
    ),
    (
        "automation.stop",
        "(reminders, programs that only speak or show a card)",
        "(reminders, programs that only speak or push)",
    ),
    (
        "automation.save",
        "to tell the player write say / danmaku / line / card in the program",
        "to tell the player write say / toast / push in the program",
    ),
    (
        "automation.save",
        "(say / danmaku with the params joined in,",
        "(say / toast with the params joined in,",
    ),
    (
        "automation.save",
        "fine for say / danmaku / line / card, refused inside ask",
        "fine for say / toast / push, refused inside ask",
    ),
    // ADR 061 第 4 期：companion.read_chat 改名 game_chat.read（读游戏聊天成了地基输出的入口），自动化也能用
    (
        "automation.run",
        "read-only tools whose results are other people's text (ocr.recognize, game.look, lol.scout; game_chat.read is the exception: like ocr() it gives an opaque object — .status, .messages (how many), .new (how many are new this read), :has(text) / :count(text) / :find(text) (which message) / :fresh() (only the new ones) — never the text itself)",
        "read-only tools whose results are other people's text (ocr.recognize, companion.read_chat, game.look, lol.scout)",
    ),
    (
        "models.activate",
        "(game_chat.read and the screen at speech;",
        "(companion.read_chat and the screen at speech;",
    ),
    // （`game.focus` 那一段随工具删了：ADR 069 第 4 期 `game.*` 交给游戏库插件）
];

#[cfg(test)]
mod tests {
    /// 每个委托工具只定义一次（ADR 058：清单就是目录，不再另写一张名单），都交给宿主执行。
    #[test]
    fn every_host_tool_has_exactly_one_definition() {
        let caps = super::host_capabilities();
        let names: std::collections::BTreeSet<&str> =
            caps.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.len(), caps.len(), "有名字定义了两次");
        // ADR 067 第 2 期加了 automation.set_params（66 → 67）；ADR 073 第 2 期加了 config.search / set / diff / revert、
        // output.recent（67 → 72）；ADR 069 第 4 期删了游戏中心的 game.list / focus / launch / close / installed / state 和
        // profiles.list / save / delete（72 → 63，游戏库的工具经插件桥）；ADR 070 第 1 期删了识别记录的三个（看、删一条、清空）
        // 和文字处理的两个（列处理器、试跑）（63 → 58，语音输入插件的工具经插件桥）；3C 删掉过渡期地基切频道 game_chat.channel_next
        // （切频道完全由 voice-input.channel.next 承担，回到 58）
        assert_eq!(caps.len(), 58);
        assert!(caps.iter().all(|c| c.route == crate::catalog::Route::Host));
    }

    /// ADR 061 第 2 期改了名的那几段（快照测试照它还原）都在现在的说明里、各一次，以前那段不在了。
    #[test]
    fn the_061_rewording_is_in_the_descriptions() {
        let defs: Vec<super::Def> = super::all_defs().into_iter().map(|(_, d)| d).collect();
        for (tool, now, before) in super::REWORDED_IN_061 {
            let def = defs.iter().find(|d| d.name == *tool).unwrap();
            // 第 4 步 9e-1 又改过的那几段先照 REWORDED_IN_068_9E 还原（061 的那几段照 9e-1 以前的说明比）
            let mut description = def.description.to_string();
            // 收尾小修第 11 期加的几句（REWORDED_IN_11）最先还原
            for (t, now_11, was_11) in super::REWORDED_IN_11 {
                if t == tool {
                    description = description.replacen(now_11, was_11, 1);
                }
            }
            for (t, now_9e, was_9e) in super::REWORDED_IN_068_9E {
                if t == tool {
                    description = description.replacen(now_9e, was_9e, 1);
                }
            }
            assert_eq!(description.matches(now).count(), 1, "{tool}: {now}");
            assert!(!description.contains(before), "{tool}: {before}");
        }
    }

    /// 第 4 步 9e-1 换成通用例子的那几段（快照测试照它还原）都在现在的说明里、各一次，以前那段（举英雄联盟的例子）不在了；
    /// 参数说明的两段也是。
    #[test]
    fn the_9e_rewording_is_in_the_descriptions() {
        let defs: Vec<super::Def> = super::all_defs().into_iter().map(|(_, d)| d).collect();
        for (tool, now, before) in super::REWORDED_IN_068_9E {
            let def = defs.iter().find(|d| d.name == *tool).unwrap();
            assert_eq!(def.description.matches(now).count(), 1, "{tool}: {now}");
            assert!(!def.description.contains(before), "{tool}: {before}");
        }
        let caps = super::host_capabilities();
        let cap = |name: &str| caps.iter().find(|c| c.name == name).unwrap();
        assert_eq!(
            cap(super::TOOL_UI_OPEN).input["properties"]["page"]["description"],
            super::UI_OPEN_PAGE_068_9E.0
        );
        assert_eq!(
            cap(super::TOOL_UI_OPEN).input["properties"]["params"]["description"],
            super::UI_OPEN_PARAMS_068_9E.0
        );
        assert_eq!(
            cap(super::TOOL_AUTOMATION_SAVE).input["properties"]["on"]["properties"]["event"]
                ["description"],
            super::ON_EVENT_068_9E.0
        );
    }

    /// ADR 045：自动化只剩程序。说明里有通知和交给她的函数、“用不用游戏窗口”的规矩和停下的范围；
    /// 旧写法 speak / prompt 照旧收（已发布的入参不收窄），不用窗口的 `target` 是 null。
    #[test]
    fn automation_tools_describe_programs_only() {
        let defs: Vec<super::Def> = super::all_defs().into_iter().map(|(_, d)| d).collect();
        let def = |name: &str| defs.iter().find(|d| d.name == name).unwrap();
        let run = def(super::TOOL_AUTOMATION_RUN);
        for text in [
            "say(text, {urgency = 0-3, expires = seconds, fallback = true, danmaku = true})",
            "danmaku(text)",
            "card{summary = text, key = k, tell_her = true}",
            "line(text)",
            "ask_player(text, {choices",
            // ADR 074 第 2 期：屏幕标注
            "draw{shapes = {{type = \"rect\"",
            "clear(key) / clear()",
            "ask(text)",
            "USES THE GAME WINDOW",
            "binds NO window",
            "delay_seconds",
            "cannot run a saved automation that asks her",
            // ADR 046：tool()、调不了的三类、不可信只回 status、30 秒和 1 秒、要玩家在「自动化」页允许
            "tool(name, args)",
            "literal string",
            "at most 30 s per call",
            "at least 1 s apart",
            "nil, reason",
            "only {status = \"…\"}",
            "automation's own tools",
            "use chat() / key() / click()",
            "other people's text",
            "clicked 允许 (Allow)",
            "does not run at all",
            "can only call tools that need no confirmation",
        ] {
            assert!(run.description.contains(text), "{text}");
        }
        assert_eq!(
            run.output["properties"]["target"]["type"],
            serde_json::json!(["string", "null"])
        );
        let save = def(super::TOOL_AUTOMATION_SAVE);
        assert_eq!(
            save.input["properties"]["action"]["properties"]["kind"]["enum"],
            serde_json::json!(["program", "speak", "prompt"])
        );
        assert!(save.description.contains("saved as the equivalent program"));
        for name in [
            super::TOOL_AUTOMATION_SAVE,
            super::TOOL_AUTOMATION_GET,
            super::TOOL_AUTOMATION_LIST,
        ] {
            let d = def(name);
            assert!(
                d.description.contains("usesWindow") && d.description.contains("asks"),
                "{name}"
            );
            // ADR 046：每个工具的状态和要不要玩家允许；不带确认的原文（外部 Agent 抄回 automation.save 会被拒）
            assert!(
                d.description.contains("tools") && d.description.contains("needsConfirm"),
                "{name}"
            );
            assert!(!d.description.contains("confirmed"), "{name}");
        }
        assert!(def(super::TOOL_AUTOMATION_SAVE)
            .description
            .contains("ready (callable) / confirm"));
        // ADR 046 的 2026-11-27 修订：条件写进 on.match（程序里 return 的那次也算触发），保存结果的 triggerNotes
        for text in [
            "Put every condition the event data can express into on.match",
            "still counts as a trigger and uses up oncePerMatch and cooldownSeconds",
            "triggerNotes",
            "reads event-filled args",
        ] {
            assert!(save.description.contains(text), "{text}");
        }
        assert!(
            save.input["properties"]["on"]["properties"]["match"]["description"]
                .as_str()
                .unwrap()
                .contains("也算触发")
        );
        let stop = def(super::TOOL_AUTOMATION_STOP);
        assert!(stop
            .description
            .contains("cancel every pending run bound to a game window"));
        assert!(stop.description.contains("are kept"));
        let runs = def(super::TOOL_AUTOMATION_RUNS);
        assert!(!runs.description.contains("kind speak"));
    }
}
