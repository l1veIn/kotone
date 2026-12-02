//! 交给桌面宿主执行的能力里，伙伴的那些（ADR 058 第 3 期：定义是纯数据，按 `owner` 分文件登记在地基的目录里；
//! 实现在桌面端对应的块，`foundation/catalog.rs` 的 `invoke_from` 照 `owner` 交过去）：角色（`roles.*`）、读游戏聊天和她的连接（`companion.*`），一段时间里有几条记录（`companion.activity`）。

use serde_json::json;

use super::{none, object, open, role_patch_schema, Def};
use crate::catalog::capability::Block;

pub const TOOL_ROLES_LIST: &str = "roles.list";
pub const TOOL_ROLES_GET: &str = "roles.get";
pub const TOOL_ROLES_SWITCH: &str = "roles.switch";
pub const TOOL_ROLES_CREATE: &str = "roles.create";
pub const TOOL_ROLES_UPDATE: &str = "roles.update";
pub const TOOL_ROLES_DELETE: &str = "roles.delete";
pub const TOOL_COMPANION_STATUS: &str = "companion.status";
pub const TOOL_COMPANION_CHECK: &str = "companion.check";
/// 一段时间里和她有关的记录有几条（ADR 069 第 3 期：对局复盘的自动化先看这局有没有记录，没有就不叫她）。
pub const TOOL_COMPANION_ACTIVITY: &str = "companion.activity";

/// 这一块的定义（`order` 是在 `system.capabilities` 里的位置，[`super::host_capabilities`] 照它排）。
pub(super) fn defs() -> (Block, Vec<Def>) {
    (
        Block::Companion,
        vec![
            Def {
                name: TOOL_ROLES_LIST,
                description: "List the companion's switchable roles (琴音 is the default): id, name, one-line summary, avatar file, voice (provider/voice, empty = the global voice), wake word with its pinyin check, greeting, and which one is current. Memory, skills and settings are shared by all roles.",
                side_effects: &[],
                egress: "none",
                input: none(),
                output: open("角色列表"),
                order: 37,
                ..Def::default()
            },
            Def {
                name: TOOL_ROLES_GET,
                description: "One role in full, including its personality (SOUL.md text).",
                side_effects: &[],
                egress: "none",
                input: object(&["id"], json!({"id": {"type": "string", "minLength": 1, "maxLength": 40}})),
                output: open("角色"),
                order: 38,
                ..Def::default()
            },
            Def {
                name: TOOL_ROLES_SWITCH,
                description: "Switch the current role: name, avatar, personality, voice and wake word change together, and the next message starts a new conversation (memory is shared, nothing is forgotten). Refused while the companion is answering.",
                side_effects: &["writes-settings"],
                egress: "none",
                input: object(&["id"], json!({"id": {"type": "string", "minLength": 1, "maxLength": 40}})),
                output: open("换角色结果"),
                order: 39,
                ..Def::default()
            },
            Def {
                name: TOOL_ROLES_CREATE,
                description: "Create a role. name is required; summary, voice (provider/voice from speech.voices, e.g. deepseek/tide), wake {text, readings} (Chinese, 3-8 characters; default = the name said twice), greeting and soul (personality, Markdown) are optional. The avatar is uploaded by the user in the settings window.",
                side_effects: &["writes-files"],
                egress: "none",
                input: object(&["name"], role_patch_schema()),
                output: open("新角色"),
                order: 40,
                ..Def::default()
            },
            Def {
                name: TOOL_ROLES_UPDATE,
                description: "Edit a role (fields left out are unchanged): name, summary, voice, wake {text, readings}, greeting, soul. Changes to the current role's personality take effect in the next conversation.",
                side_effects: &["writes-files"],
                egress: "none",
                input: object(&["id", "patch"], json!({"id": {"type": "string", "minLength": 1, "maxLength": 40}, "patch": {"type": "object", "additionalProperties": false, "properties": role_patch_schema()}})),
                output: open("角色"),
                order: 41,
                ..Def::default()
            },
            Def {
                name: TOOL_ROLES_DELETE,
                description: "Delete a role the user created (a built-in role is reset to its defaults instead). Deleting the current role switches back to 琴音.",
                side_effects: &["deletes-files"],
                egress: "none",
                input: object(&["id"], json!({"id": {"type": "string", "minLength": 1, "maxLength": 40}})),
                output: open("角色列表"),
                order: 42,
                ..Def::default()
            },
            Def {
                name: TOOL_COMPANION_STATUS,
                description: "Whether 琴音 can read the game chat: her AI connection and its last connection test, the selected OCR model and whether it uploads screenshots, auto-send for what she types into the game chat, quick commands and the game being played now (from the game library) with its chat region. reason says what the user must configure.",
                side_effects: &[],
                egress: "none",
                input: none(),
                output: object(&["ready"], json!({"ready": {"type": "boolean"}, "reason": {"type": ["string", "null"]}, "check": {"type": ["object", "null"]}, "ocr": open("{modelId, state}"), "quickMessages": {"type": "array"}, "profile": open("{id, chatRegion}")})),
                order: 47,
                ..Def::default()
            },
            Def {
                name: TOOL_COMPANION_ACTIVITY,
                description: "How much happened with the companion between since and until (Unix ms): the number of conversation entries (messages, tool calls and results, in any conversation) and of automation and reminder runs started in that time. Counts only, no text (programs use it to skip calling her when nothing happened, e.g. the game library's match recap). Runs of the calling automation, and runs triggered by the same event that started it, are not counted. Only for automations (programs and hotkeys). The window is at most 24 hours (an older since is moved up).",
                side_effects: &[],
                egress: "none",
                input: object(&["since", "until"], json!({
                    "since": {"type": "integer", "minimum": 0, "description": "开始（Unix 时间，毫秒）"},
                    "until": {"type": "integer", "minimum": 0, "description": "结束（Unix 时间，毫秒）"}
                })),
                output: object(&["conversation", "runs", "total"], json!({"conversation": {"type": "integer"}, "runs": {"type": "integer"}, "total": {"type": "integer"}})),
                // 只给程序（ADR 069 第 3 期审查，保守）：她和外部 Agent 有 memory.match_log、不用数条数
                programs_only: true,
                order: 43,
                ..Def::default()
            },
            Def {
                name: TOOL_COMPANION_CHECK,
                description: "Test the assistant's AI connection: reads the provider's model list (free) to confirm the address and key work and the model exists; providers without a model list get one short chat request instead. Not required before using the assistant. Returns at once with status=started; the result (also saved to settings) arrives as companion.check.finished {check} or companion.check.failed {message}.",
                side_effects: &["llm-request", "writes-settings"],
                egress: "connection-dependent",
                input: none(),
                output: object(&["status"], json!({"status": {"const": "started"}})),
                // 测试连接（付费请求、写设置）：给设置页和外部 Agent 用，不给她
                not_for_companion: true,
                order: 49,
                ..Def::default()
            },
        ],
    )
}
