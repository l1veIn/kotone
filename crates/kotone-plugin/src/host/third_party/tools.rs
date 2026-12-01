//! 第三方服务器的工具在 Kotone 里叫什么、给谁、算不算只读（MCP 方案 4.3、第七节第 3 条；ADR 065 第 5 期照旧）。
//!
//! - **工具名**：只给工具的（0.1 清单、没有清单）是 `<插件 id>.<原来的名字>`；接桥的（0.2 清单）就是清单 `[[tools]]` 里的
//!   全名（本来就以 `<id>.` 开头）。原来的名字照 MCP 规范只能有字母、数字和 `_-.`（1 到 128 个字），不合规矩的不要。
//! - **给谁**：`_meta.ui.visibility` 只写了 `app` 的只给它自己的页面用（0.2 清单：`visible_to` 只有 `page`）。
//! - **只读**：服务器说的 `annotations.readOnlyHint`（0.2 清单：`effect = "read"`）。注解是服务器自己说的，只改善体验、
//!   不当安全边界：询问规则（没标只读的第一次问；标了只读的，信任服务器之前也问）在外壳。
//!
//! 这里只放和 Kotone 本体无关的部分；变成伙伴的工具清单（`ToolSpec`、询问规则、结果不可信）在外壳的第三方插件那一层。

use kotone_mcp::Tool;
use serde_json::Value;

use super::sanitize::strip_invisible;

/// 工具说明最多几个字（照 Claude Code 的 MCP 说明上限的量级）。
pub const MAX_DESCRIPTION: usize = 1_500;
/// 给伙伴的结果最多几个字（约 25k token 以内，照 Claude Code 的 MCP 结果上限）。
pub const MAX_RESULT: usize = 20_000;
/// 全部第三方工具加起来不超过这么多个时主会话也拿；多了只给后台（`tools.find` 找）。
pub const MAX_MAIN_TOOLS: usize = 20;

/// Kotone 里的工具名（只给工具的插件）。
pub fn kotone_name(id: &str, tool: &str) -> String {
    format!("{id}.{tool}")
}

/// Kotone 里的工具名 → 服务器上原来的名字（不是这个插件的给 None）。
pub fn server_name<'a>(id: &str, kotone: &'a str) -> Option<&'a str> {
    kotone
        .strip_prefix(id)
        .and_then(|rest| rest.strip_prefix('.'))
        .filter(|rest| !rest.is_empty())
}

/// MCP 规范的工具名：1 到 128 个字，字母、数字和 `_-.`。
pub fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// 服务器说这个工具只读（`annotations.readOnlyHint: true`）。
pub fn read_only(tool: &Tool) -> bool {
    tool.annotations
        .as_ref()
        .and_then(|a| a.get("readOnlyHint"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// 给谁。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visible {
    /// 伙伴（模型）。
    Model,
    /// 它自己的页面。
    App,
}

/// `_meta.ui`：给谁（不写 = 模型和页面都给）和结果用哪个页面显示（`resourceUri`，也认旧的扁平键 `ui/resourceUri`）。
pub fn ui_meta(tool: &Tool) -> (Vec<Visible>, Option<String>) {
    let meta = tool.meta.as_ref();
    let ui = meta.and_then(|m| m.get("ui"));
    let mut visibility: Vec<Visible> = ui
        .and_then(|u| u.get("visibility"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| match v.as_str() {
                    Some("model") => Some(Visible::Model),
                    Some("app") => Some(Visible::App),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    visibility.dedup();
    if visibility.is_empty() {
        visibility = vec![Visible::Model, Visible::App];
    }
    let uri = ui
        .and_then(|u| u.get("resourceUri"))
        .or_else(|| meta.and_then(|m| m.get("ui/resourceUri")))
        .and_then(Value::as_str)
        .filter(|u| u.starts_with("ui://"))
        .map(str::to_string);
    (visibility, uri)
}

/// 服务器给的名字、说明这类短字：剥掉看不见的字符、去掉换行、限长。
pub fn short_text(text: &str, max: usize) -> String {
    let one_line: String = strip_invisible(text)
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let trimmed = one_line.trim();
    match trimmed.char_indices().nth(max) {
        None => trimmed.to_string(),
        Some((cut, _)) => format!("{}…", &trimmed[..cut]),
    }
}

/// 全部第三方工具（给伙伴的）加起来有 `count` 个时，主会话拿不拿它们。
pub fn fits_main(count: usize) -> bool {
    count <= MAX_MAIN_TOOLS
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(value: Value) -> Tool {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn names() {
        assert_eq!(kotone_name("everything", "echo"), "everything.echo");
        assert_eq!(
            server_name("everything", "everything.get.sum"),
            Some("get.sum")
        );
        assert_eq!(server_name("everything", "everything."), None);
        assert_eq!(server_name("everything", "everythingx.echo"), None);
        assert_eq!(server_name("everything", "lol.scout"), None);
        assert!(valid_tool_name("get_tiny-image.v2"));
        assert!(!valid_tool_name("has space") && !valid_tool_name("") && !valid_tool_name("中文"));
    }

    /// `_meta.ui`：只给页面的、结果用哪个页面显示（新旧两种写法）；不写 = 都给。
    #[test]
    fn ui_meta_reads_visibility_and_page() {
        let only_app = tool(json!({"name": "refresh", "inputSchema": {},
            "_meta": {"ui": {"visibility": ["app"], "resourceUri": "ui://x/page"}}}));
        assert_eq!(
            ui_meta(&only_app),
            (vec![Visible::App], Some("ui://x/page".into()))
        );
        let old = tool(
            json!({"name": "a", "inputSchema": {}, "_meta": {"ui/resourceUri": "ui://x/old"}}),
        );
        assert_eq!(ui_meta(&old).1.as_deref(), Some("ui://x/old"));
        let plain = tool(json!({"name": "a", "inputSchema": {}}));
        assert_eq!(ui_meta(&plain).0, vec![Visible::Model, Visible::App]);
        assert!(read_only(&tool(
            json!({"name": "a", "inputSchema": {}, "annotations": {"readOnlyHint": true}})
        )));
        assert!(!read_only(&plain));
        assert_eq!(short_text("a\u{200b}b\n c", 10), "ab  c");
        assert_eq!(short_text("abcdef", 3), "abc…");
    }
}
