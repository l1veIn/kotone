//! 清单里写的 JSON Schema（工具参数、事件、`[state]`）是不是一份合法的 Schema（JSON Schema 2020-12）。
//!
//! 只查**写法**，不拿它去校验数据（那是宿主的事，ADR 057 / 075）：Schema 是对象或布尔；认识的关键字类型对
//! （`type` 是那七种之一、`properties` 里每个都是 Schema、`required` 是字符串数组……）；`$ref` 只许指向同一份 Schema 里
//! 的 `#/…` 且找得到（插件的 Schema 不许去网上拉别的 Schema）。不认识的关键字照 JSON Schema 的规矩放过。

use serde_json::{Map, Value};

/// 嵌套最多几层（防止写坏的 Schema 把检查拖死）。
pub const MAX_DEPTH: usize = 64;

const TYPES: [&str; 7] = [
    "null", "boolean", "object", "array", "number", "string", "integer",
];

/// 值是一个 Schema 的关键字。
const SCHEMA_KEYWORDS: [&str; 13] = [
    "additionalProperties",
    "items",
    "additionalItems",
    "contains",
    "not",
    "if",
    "then",
    "else",
    "propertyNames",
    "unevaluatedItems",
    "unevaluatedProperties",
    "contentSchema",
    "$recursiveRef",
];

/// 值是“名字 → Schema”的关键字。
const MAP_KEYWORDS: [&str; 5] = [
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
];

/// 值是一组 Schema 的关键字。
const LIST_KEYWORDS: [&str; 4] = ["allOf", "anyOf", "oneOf", "prefixItems"];

/// 值是非负整数的关键字。
const COUNT_KEYWORDS: [&str; 8] = [
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "minProperties",
    "maxProperties",
    "minContains",
    "maxContains",
];

/// 值是数的关键字。
const NUMBER_KEYWORDS: [&str; 5] = [
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
];

/// 值是字符串的关键字。
const STRING_KEYWORDS: [&str; 9] = [
    "$schema",
    "$id",
    "$anchor",
    "$comment",
    "title",
    "description",
    "format",
    "pattern",
    "contentMediaType",
];

/// 值是布尔的关键字。
const BOOL_KEYWORDS: [&str; 4] = ["uniqueItems", "readOnly", "writeOnly", "deprecated"];

/// 检查一份 Schema。错误里写出问题在哪（JSON Pointer，`/properties/gold/type`）。
pub fn check_schema(schema: &Value) -> Result<(), String> {
    Checker { root: schema }.schema(schema, "", 0)
}

/// 检查一份“数据是对象”的 Schema（事件的 `data`、`[state]` 的快照）：先是合法的 Schema，再要求顶层 `type = "object"`。
pub fn check_object_schema(schema: &Value) -> Result<(), String> {
    check_schema(schema)?;
    match schema.get("type") {
        Some(Value::String(t)) if t == "object" => Ok(()),
        _ => Err("顶层要写 type = \"object\"（数据是一个对象）".into()),
    }
}

struct Checker<'a> {
    root: &'a Value,
}

fn at(path: &str, key: &str) -> String {
    // JSON Pointer 的转义：~ → ~0，/ → ~1
    format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn place(path: &str) -> &str {
    if path.is_empty() {
        "（顶层）"
    } else {
        path
    }
}

impl Checker<'_> {
    fn schema(&self, value: &Value, path: &str, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(format!("{}：嵌套太深（最多 {MAX_DEPTH} 层）", place(path)));
        }
        match value {
            Value::Bool(_) => Ok(()),
            Value::Object(map) => self.object(map, path, depth),
            _ => Err(format!("{}：Schema 要是对象或 true / false", place(path))),
        }
    }

    fn object(&self, map: &Map<String, Value>, path: &str, depth: usize) -> Result<(), String> {
        for (key, value) in map {
            let here = at(path, key);
            let key = key.as_str();
            if key == "type" {
                check_type(value, &here)?;
            } else if key == "$ref" {
                self.reference(value, &here)?;
            } else if key == "required" {
                strings(value, &here)?;
            } else if key == "enum" {
                if !value.is_array() {
                    return Err(format!("{here}：enum 要是数组"));
                }
            } else if SCHEMA_KEYWORDS.contains(&key) {
                // 老写法：items 可以是一组 Schema
                if key == "items" {
                    if let Value::Array(list) = value {
                        for (i, item) in list.iter().enumerate() {
                            self.schema(item, &at(&here, &i.to_string()), depth + 1)?;
                        }
                        continue;
                    }
                }
                self.schema(value, &here, depth + 1)?;
            } else if MAP_KEYWORDS.contains(&key) {
                let Value::Object(entries) = value else {
                    return Err(format!("{here}：{key} 要是对象（名字 → Schema）"));
                };
                for (name, item) in entries {
                    self.schema(item, &at(&here, name), depth + 1)?;
                }
            } else if LIST_KEYWORDS.contains(&key) {
                let Value::Array(list) = value else {
                    return Err(format!("{here}：{key} 要是数组（一组 Schema）"));
                };
                if list.is_empty() {
                    return Err(format!("{here}：{key} 不能是空数组"));
                }
                for (i, item) in list.iter().enumerate() {
                    self.schema(item, &at(&here, &i.to_string()), depth + 1)?;
                }
            } else if key == "dependentRequired" {
                let Value::Object(entries) = value else {
                    return Err(format!(
                        "{here}：dependentRequired 要是对象（名字 → 字符串数组）"
                    ));
                };
                for (name, item) in entries {
                    strings(item, &at(&here, name))?;
                }
            } else if COUNT_KEYWORDS.contains(&key) {
                if value.as_u64().is_none() {
                    return Err(format!("{here}：{key} 要是非负整数"));
                }
            } else if NUMBER_KEYWORDS.contains(&key) {
                let ok = match key {
                    "multipleOf" => value.as_f64().is_some_and(|n| n > 0.0),
                    // draft 4 的 exclusiveMinimum / exclusiveMaximum 是布尔，也放过
                    "exclusiveMinimum" | "exclusiveMaximum" => {
                        value.is_number() || value.is_boolean()
                    }
                    _ => value.is_number(),
                };
                if !ok {
                    return Err(format!("{here}：{key} 要是数"));
                }
            } else if STRING_KEYWORDS.contains(&key) {
                if !value.is_string() {
                    return Err(format!("{here}：{key} 要是字符串"));
                }
            } else if BOOL_KEYWORDS.contains(&key) && !value.is_boolean() {
                return Err(format!("{here}：{key} 要是 true / false"));
            }
        }
        Ok(())
    }

    fn reference(&self, value: &Value, here: &str) -> Result<(), String> {
        let Some(target) = value.as_str() else {
            return Err(format!("{here}：$ref 要是字符串"));
        };
        let Some(fragment) = target.strip_prefix('#') else {
            return Err(format!(
                "{here}：$ref 只许指向同一份 Schema 里的 #/… 或 #<锚点>（写的是 {target}）"
            ));
        };
        let found = if fragment.is_empty() {
            true
        } else if fragment.starts_with('/') {
            // URI 片段里的 JSON Pointer 先做百分号解码（%25 → %，%20 → 空格），再按 ~0 / ~1 找
            percent_decode(fragment).is_some_and(|pointer| self.root.pointer(&pointer).is_some())
        } else {
            has_anchor(self.root, fragment, 0)
        };
        if found {
            Ok(())
        } else {
            Err(format!("{here}：$ref 指向的 {target} 找不到"))
        }
    }
}

/// URI 片段的百分号解码；写坏了（% 后面不是两位十六进制、解出来不是 UTF-8）是 None。
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Schema 里有没有 `"$anchor": name`（任意一层）。
fn has_anchor(value: &Value, name: &str, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match value {
        Value::Object(map) => {
            map.get("$anchor").and_then(Value::as_str) == Some(name)
                || map.values().any(|v| has_anchor(v, name, depth + 1))
        }
        Value::Array(items) => items.iter().any(|v| has_anchor(v, name, depth + 1)),
        _ => false,
    }
}

fn check_type(value: &Value, here: &str) -> Result<(), String> {
    let known = |t: &Value| t.as_str().is_some_and(|t| TYPES.contains(&t));
    match value {
        Value::String(_) if known(value) => Ok(()),
        Value::Array(list) if !list.is_empty() && list.iter().all(known) => {
            let mut seen: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
            seen.sort_unstable();
            seen.dedup();
            if seen.len() == list.len() {
                Ok(())
            } else {
                Err(format!("{here}：type 里有重复的"))
            }
        }
        _ => Err(format!(
            "{here}：type 只能是 {} 之一（或它们组成的数组）",
            TYPES.join(" / ")
        )),
    }
}

fn strings(value: &Value, here: &str) -> Result<(), String> {
    match value {
        Value::Array(list) if list.iter().all(Value::is_string) => Ok(()),
        _ => Err(format!("{here}：要是字符串数组")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_ordinary_schemas() {
        for ok in [
            json!(true),
            json!({}),
            json!({"type": "object", "properties": {"gold": {"type": "integer", "minimum": 0, "description": "当前金币"}}, "required": ["gold"]}),
            json!({"type": ["string", "null"]}),
            json!({"$defs": {"p": {"type": "string"}}, "type": "object", "properties": {"a": {"$ref": "#/$defs/p"}}}),
            json!({"anyOf": [{"type": "string"}, {"type": "number"}], "x-extra": 1}),
            json!({"$defs": {"a b": {"type": "string"}}, "properties": {"x": {"$ref": "#/$defs/a%20b"}}}),
            json!({"$defs": {"p": {"$anchor": "point", "type": "object"}}, "properties": {"x": {"$ref": "#point"}}}),
            json!({"$defs": {"a/b": true}, "properties": {"x": {"$ref": "#/$defs/a~1b"}}}),
            json!({"type": "array", "items": {"type": "string"}, "maxItems": 10}),
        ] {
            assert!(check_schema(&ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn rejects_broken_schemas() {
        for (bad, hint) in [
            (json!(1), "（顶层）"),
            (json!({"type": "obj"}), "/type"),
            (json!({"type": ["string", "string"]}), "重复"),
            (
                json!({"properties": {"a": {"type": 3}}}),
                "/properties/a/type",
            ),
            (json!({"properties": []}), "/properties"),
            (json!({"required": "a"}), "/required"),
            (json!({"anyOf": []}), "空数组"),
            (json!({"minLength": -1}), "/minLength"),
            (json!({"multipleOf": 0}), "/multipleOf"),
            (json!({"$ref": "https://example.com/s.json"}), "#/"),
            (json!({"$ref": "#/$defs/nope"}), "找不到"),
            (json!({"$ref": "#nowhere"}), "找不到"),
            (
                json!({"$defs": {"a": true}, "$ref": "#/$defs/%zz"}),
                "找不到",
            ),
            (json!({"enum": "a"}), "/enum"),
            (json!({"description": 3}), "/description"),
        ] {
            let err = check_schema(&bad).unwrap_err();
            assert!(err.contains(hint), "{bad} → {err}");
        }
    }

    #[test]
    fn object_schemas_need_type_object() {
        assert!(check_object_schema(&json!({"type": "object"})).is_ok());
        assert!(check_object_schema(&json!({"type": "array"})).is_err());
        assert!(check_object_schema(&json!({})).is_err());
        assert!(check_object_schema(&json!({"type": "object", "properties": {"a": 1}})).is_err());
    }

    #[test]
    fn depth_is_limited() {
        let mut deep = json!({"type": "string"});
        for _ in 0..(MAX_DEPTH + 2) {
            deep = json!({"not": deep});
        }
        assert!(check_schema(&deep).unwrap_err().contains("太深"));
    }
}
