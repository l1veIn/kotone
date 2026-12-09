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
        // （切频道完全由 voice-input.channel.next 承担，回到 58）；加入 llm.complete（58 → 59）；加入 radial.list / radial.set_slot / radial.clear_slot（59 → 62）；加入 system.rig + plugins.list / market / install / set_enabled（62 → 67）
        assert_eq!(caps.len(), 67);
        assert!(caps.iter().all(|c| c.route == crate::catalog::Route::Host));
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
        let on_variants = save.input["properties"]["on"]["oneOf"]
            .as_array()
            .expect("on should be a oneOf schema");
        assert!(on_variants[0]["properties"]["match"]["description"]
            .as_str()
            .unwrap()
            .contains("也算触发"));
        assert!(on_variants[1]["properties"]
            .get("cooldownSeconds")
            .is_some());
        assert!(on_variants[1]["properties"].get("oncePerMatch").is_some());
        let stop = def(super::TOOL_AUTOMATION_STOP);
        assert!(stop
            .description
            .contains("cancel every pending run bound to a game window"));
        assert!(stop.description.contains("are kept"));
        let runs = def(super::TOOL_AUTOMATION_RUNS);
        assert!(!runs.description.contains("kind speak"));
    }
}
