//! 命名空间的字段说明（ADR 075：伙伴调 `state.schema` 就知道有哪些字段，不再盲猜）。
//!
//! 一个命名空间一份 JSON Schema（顶层是 object），每个字段写 `description`（字段含义），单位写进说明里，或者写在字段的
//! `unit` 上（地基自己的 `kotone` 命名空间这样写）。[`fields`] 把它摊平成一张字段表（路径、类型、说明、单位）给伙伴看。
//! 插件清单的 `[state]`（插件标准 3.4）第 2 期接进来，用的是同一个结构。

use serde::Serialize;
use serde_json::Value;

use super::Owner;

/// 一个命名空间的说明。
#[derive(Debug, Clone, PartialEq)]
pub struct NamespaceSchema {
    pub namespace: String,
    /// 谁写这个命名空间（和 [`Owner::may_write`] 对得上才登记得进去）。
    pub owner: Owner,
    /// 一句话：这个命名空间是什么。
    pub label: String,
    /// 快照的 JSON Schema（顶层 object）。
    pub schema: Value,
}

impl NamespaceSchema {
    pub fn new(
        namespace: impl Into<String>,
        owner: Owner,
        label: impl Into<String>,
        schema: Value,
    ) -> Self {
        Self {
            namespace: namespace.into(),
            owner,
            label: label.into(),
            schema,
        }
    }

    /// 摊平的字段表。
    pub fn fields(&self) -> Vec<Field> {
        fields(&self.schema)
    }
}

/// 字段表里的一行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Field {
    /// 路径：对象的字段用点连，数组的每一项写 `[]`（例如 `playing[].game`）；键里有点的写成带引号的方括号
    /// （`watches["farm.ripe"].plot`）。
    pub path: String,
    /// JSON Schema 的 `type`（几种的用 ` | ` 连；没写是空）。
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// 最多往下摊几层（再深的不列，Schema 照样整份给）。
const MAX_DEPTH: usize = 8;

/// 把一份 JSON Schema 摊平成字段表（照 `properties` 的顺序；数组照 `items` 往下）。
pub fn fields(schema: &Value) -> Vec<Field> {
    let mut out = Vec::new();
    walk(schema, "", 0, &mut out);
    out
}

fn walk(schema: &Value, prefix: &str, depth: usize, out: &mut Vec<Field>) {
    if depth > MAX_DEPTH {
        return;
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (key, child) in properties {
            let path = join(prefix, key);
            out.push(Field {
                path: path.clone(),
                kind: type_of(child),
                description: text(child, "description"),
                unit: text(child, "unit"),
            });
            walk(child, &path, depth + 1, out);
        }
    }
    if let Some(items) = schema.get("items").filter(|i| i.is_object()) {
        let path = format!("{prefix}[]");
        if items.get("properties").is_some() {
            walk(items, &path, depth + 1, out);
        }
    }
}

/// 路径接上一个键：普通的用点连；键里有点、方括号、引号（或者是空的）时写成带引号的方括号（`watches["farm.ripe"]`），和
/// `state.get` 的路径（[`super::parse_path`]）是同一种写法。
fn join(prefix: &str, key: &str) -> String {
    let plain = !key.is_empty() && !key.contains(['.', '[', ']', '"', '\'']);
    match (prefix.is_empty(), plain) {
        (true, true) => key.to_string(),
        (false, true) => format!("{prefix}.{key}"),
        (_, false) => {
            let quote = if key.contains('"') { '\'' } else { '"' };
            format!("{prefix}[{quote}{key}{quote}]")
        }
    }
}

fn type_of(schema: &Value) -> String {
    match schema.get("type") {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(types)) => types
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" | "),
        _ => String::new(),
    }
}

fn text(schema: &Value, key: &str) -> Option<String> {
    schema
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
