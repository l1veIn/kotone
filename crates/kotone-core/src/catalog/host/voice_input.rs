//! 交给桌面宿主执行的能力里，语音输入插件（ADR 070 重写以前登记在这里）的那些（ADR 058 第 3 期：定义是纯数据，按 `owner` 分文件登记在地基的目录里；
//! 实现在桌面端对应的块，`foundation/catalog.rs` 的 `invoke_from` 照 `owner` 交过去）：文字处理（`postprocess.*`）。

use serde_json::json;

use super::{none, object, open, Def};
use crate::catalog::capability::Block;

pub const TOOL_POSTPROCESS_PROCESSORS: &str = "postprocess.processors";
pub const TOOL_POSTPROCESS_TEST: &str = "postprocess.test";

/// 这一块的定义（`order` 是在 `system.capabilities` 里的位置，[`super::host_capabilities`] 照它排）。
pub(super) fn defs() -> (Block, Vec<Def>) {
    (
        Block::plugin("voice-input"),
        vec![
            Def {
                name: TOOL_POSTPROCESS_PROCESSORS,
                description: "List registered text post-processing modules (built-in rules, blocklist, online AI rewrite …) with their config schemas.",
                side_effects: &[],
                egress: "none",
                input: none(),
                output: object(&["processors"], json!({"processors": {"type": "array"}})),
                order: 45,
                ..Def::default()
            },
            Def {
                name: TOOL_POSTPROCESS_TEST,
                description: "Run a post-processing pipeline on sample text without sending or recording anything (defaults to the active pipeline, even when post-processing is off). Online steps send the text to their configured connection.",
                side_effects: &[],
                egress: "connection-dependent",
                input: object(&["text"], json!({"text": {"type": "string", "minLength": 1, "maxLength": 4000}, "pipeline": {"type": "object", "description": "可选：试跑的流程配置；缺省用当前流程"}})),
                output: open("每一步的输入输出与耗时"),
                order: 46,
                ..Def::default()
            },
        ],
    )
}
