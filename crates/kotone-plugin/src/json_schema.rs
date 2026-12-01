//! 拿清单里的 JSON Schema 校验数据（宿主按 `[[events]]` 的 `schema` 查事件数据、按 `[state]` 的 `schema` 查状态，
//! ADR 065 / 075）。[`crate::schema_check`] 只查 Schema 本身的写法，这里查数据合不合它。
//!
//! 只认插件常用的那部分 JSON Schema 2020-12（不连网、不拉别的 Schema）：
//! `type`、`enum`、`const`、`properties`、`required`、`additionalProperties`、`minProperties` / `maxProperties`、
//! `items`、`prefixItems`、`minItems` / `maxItems`、`minimum` / `maximum` / `exclusiveMinimum` / `exclusiveMaximum`、
//! `minLength` / `maxLength`（按字数）、`allOf` / `anyOf` / `oneOf` / `not`、`if` / `then` / `else`、
//! 指向同一份 Schema 里 `#/…` 的 `$ref`。别的关键字（`pattern`、`format`、`uniqueItems`……）照 JSON Schema 的规矩放过。

use serde_json::{Map, Value};

/// 嵌套最多几层（`$ref` 转圈的 Schema 也停得下来）。
const MAX_DEPTH: usize = 64;

/// `data` 合不合 `schema`：不合的返回第一处的说明（`/plot：要是 integer`）。
pub fn validate(schema: &Value, data: &Value) -> Result<(), String> {
    Checker { root: schema }.check(schema, data, "", 0)
}

struct Checker<'a> {
    root: &'a Value,
}

fn at(path: &str) -> String {
    if path.is_empty() {
        "整个值".to_string()
    } else {
        path.to_string()
    }
}

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(n) if n.as_f64().is_some_and(|f| f.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn type_matches(want: &str, value: &Value) -> bool {
    let have = type_of(value);
    want == have || (want == "number" && have == "integer")
}

fn as_count(value: Option<&Value>) -> Option<usize> {
    value.and_then(Value::as_u64).map(|n| n as usize)
}

/// JSON 里两个值是不是一样（数字按数值比，`1` 和 `1.0` 一样）。
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

impl<'a> Checker<'a> {
    fn resolve(&self, reference: &str) -> Option<&'a Value> {
        let pointer = reference.strip_prefix('#')?;
        if pointer.is_empty() {
            return Some(self.root);
        }
        self.root.pointer(pointer)
    }

    fn check(&self, schema: &Value, data: &Value, path: &str, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(format!("{}：Schema 嵌套太深", at(path)));
        }
        let rules = match schema {
            Value::Bool(true) => return Ok(()),
            Value::Bool(false) => return Err(format!("{}：这里不许有值", at(path))),
            Value::Object(rules) => rules,
            _ => return Ok(()),
        };
        if let Some(reference) = rules.get("$ref").and_then(Value::as_str) {
            let target = self
                .resolve(reference)
                .ok_or_else(|| format!("{}：Schema 里的 $ref {reference} 找不到", at(path)))?;
            self.check(target, data, path, depth + 1)?;
        }
        self.check_type(rules, data, path)?;
        if let Some(options) = rules.get("enum").and_then(Value::as_array) {
            if !options.iter().any(|o| same(o, data)) {
                return Err(format!(
                    "{}：只能是 {}",
                    at(path),
                    Value::Array(options.clone())
                ));
            }
        }
        if let Some(constant) = rules.get("const") {
            if !same(constant, data) {
                return Err(format!("{}：只能是 {constant}", at(path)));
            }
        }
        match data {
            Value::Object(map) => self.check_object(rules, map, path, depth)?,
            Value::Array(items) => self.check_array(rules, items, path, depth)?,
            Value::String(text) => self.check_string(rules, text, path)?,
            Value::Number(_) => self.check_number(rules, data, path)?,
            _ => {}
        }
        self.check_combinators(rules, data, path, depth)
    }

    fn check_type(
        &self,
        rules: &Map<String, Value>,
        data: &Value,
        path: &str,
    ) -> Result<(), String> {
        let ok = match rules.get("type") {
            None => true,
            Some(Value::String(want)) => type_matches(want, data),
            Some(Value::Array(wants)) => wants
                .iter()
                .filter_map(Value::as_str)
                .any(|want| type_matches(want, data)),
            Some(_) => true,
        };
        if ok {
            Ok(())
        } else {
            let want = match rules.get("type") {
                Some(Value::String(w)) => w.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            Err(format!(
                "{}：要是 {want}，给的是 {}",
                at(path),
                type_of(data)
            ))
        }
    }

    fn check_object(
        &self,
        rules: &Map<String, Value>,
        map: &Map<String, Value>,
        path: &str,
        depth: usize,
    ) -> Result<(), String> {
        let properties = rules.get("properties").and_then(Value::as_object);
        if let Some(required) = rules.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(name) {
                    return Err(format!("{path}/{name}：必须有"));
                }
            }
        }
        for (key, value) in map {
            let child = format!("{path}/{key}");
            match properties.and_then(|p| p.get(key)) {
                Some(schema) => self.check(schema, value, &child, depth + 1)?,
                None => match rules.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        return Err(format!("{child}：Schema 里没有这个字段"));
                    }
                    Some(schema @ Value::Object(_)) => {
                        self.check(schema, value, &child, depth + 1)?
                    }
                    _ => {}
                },
            }
        }
        if let Some(min) = as_count(rules.get("minProperties")) {
            if map.len() < min {
                return Err(format!("{}：至少要有 {min} 个字段", at(path)));
            }
        }
        if let Some(max) = as_count(rules.get("maxProperties")) {
            if map.len() > max {
                return Err(format!("{}：最多 {max} 个字段", at(path)));
            }
        }
        Ok(())
    }

    fn check_array(
        &self,
        rules: &Map<String, Value>,
        items: &[Value],
        path: &str,
        depth: usize,
    ) -> Result<(), String> {
        let prefix = rules
            .get("prefixItems")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        for (i, item) in items.iter().enumerate() {
            let child = format!("{path}/{i}");
            match prefix.get(i) {
                Some(schema) => self.check(schema, item, &child, depth + 1)?,
                None => {
                    if let Some(schema) = rules.get("items") {
                        self.check(schema, item, &child, depth + 1)?;
                    }
                }
            }
        }
        if let Some(min) = as_count(rules.get("minItems")) {
            if items.len() < min {
                return Err(format!("{}：至少要有 {min} 项", at(path)));
            }
        }
        if let Some(max) = as_count(rules.get("maxItems")) {
            if items.len() > max {
                return Err(format!("{}：最多 {max} 项", at(path)));
            }
        }
        Ok(())
    }

    fn check_string(
        &self,
        rules: &Map<String, Value>,
        text: &str,
        path: &str,
    ) -> Result<(), String> {
        let chars = text.chars().count();
        if let Some(min) = as_count(rules.get("minLength")) {
            if chars < min {
                return Err(format!("{}：至少 {min} 个字", at(path)));
            }
        }
        if let Some(max) = as_count(rules.get("maxLength")) {
            if chars > max {
                return Err(format!("{}：最多 {max} 个字", at(path)));
            }
        }
        Ok(())
    }

    fn check_number(
        &self,
        rules: &Map<String, Value>,
        data: &Value,
        path: &str,
    ) -> Result<(), String> {
        let Some(n) = data.as_f64() else {
            return Ok(());
        };
        let bound = |key: &str| rules.get(key).and_then(Value::as_f64);
        if let Some(min) = bound("minimum") {
            if n < min {
                return Err(format!("{}：不能小于 {min}", at(path)));
            }
        }
        if let Some(max) = bound("maximum") {
            if n > max {
                return Err(format!("{}：不能大于 {max}", at(path)));
            }
        }
        if let Some(min) = bound("exclusiveMinimum") {
            if n <= min {
                return Err(format!("{}：要大于 {min}", at(path)));
            }
        }
        if let Some(max) = bound("exclusiveMaximum") {
            if n >= max {
                return Err(format!("{}：要小于 {max}", at(path)));
            }
        }
        Ok(())
    }

    fn check_combinators(
        &self,
        rules: &Map<String, Value>,
        data: &Value,
        path: &str,
        depth: usize,
    ) -> Result<(), String> {
        let list = |key: &str| rules.get(key).and_then(Value::as_array);
        if let Some(all) = list("allOf") {
            for schema in all {
                self.check(schema, data, path, depth + 1)?;
            }
        }
        if let Some(any) = list("anyOf") {
            if !any
                .iter()
                .any(|s| self.check(s, data, path, depth + 1).is_ok())
            {
                return Err(format!("{}：anyOf 里一个都对不上", at(path)));
            }
        }
        if let Some(one) = list("oneOf") {
            let matched = one
                .iter()
                .filter(|s| self.check(s, data, path, depth + 1).is_ok())
                .count();
            if matched != 1 {
                return Err(format!(
                    "{}：oneOf 要正好对上一个，对上了 {matched} 个",
                    at(path)
                ));
            }
        }
        if let Some(not) = rules.get("not") {
            if self.check(not, data, path, depth + 1).is_ok() {
                return Err(format!("{}：不能合 not 里的 Schema", at(path)));
            }
        }
        if let Some(condition) = rules.get("if") {
            let branch = if self.check(condition, data, path, depth + 1).is_ok() {
                rules.get("then")
            } else {
                rules.get("else")
            };
            if let Some(schema) = branch {
                self.check(schema, data, path, depth + 1)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn objects_types_and_required_fields() {
        let schema = json!({
            "type": "object",
            "properties": {"plot": {"type": "integer", "minimum": 1}, "name": {"type": "string", "maxLength": 3}},
            "required": ["plot"],
            "additionalProperties": false
        });
        assert!(validate(&schema, &json!({"plot": 2, "name": "白菜"})).is_ok());
        assert!(
            validate(&schema, &json!({"plot": 2.0})).is_ok(),
            "2.0 算整数"
        );
        assert!(validate(&schema, &json!({})).unwrap_err().contains("/plot"));
        assert!(validate(&schema, &json!({"plot": "2"}))
            .unwrap_err()
            .contains("integer"));
        assert!(validate(&schema, &json!({"plot": 0})).is_err());
        assert!(validate(&schema, &json!({"plot": 1, "x": 1}))
            .unwrap_err()
            .contains("/x"));
        assert!(validate(&schema, &json!({"plot": 1, "name": "大白菜呀"})).is_err());
        assert!(validate(&schema, &json!([1])).is_err());
    }

    #[test]
    fn open_objects_and_number_types() {
        let schema = json!({"type": "object", "properties": {"hp": {"type": "number"}}});
        assert!(validate(&schema, &json!({"hp": 3, "other": true})).is_ok());
        assert!(validate(&schema, &json!({"hp": 3.5})).is_ok());
        assert!(validate(&json!({"type": ["string", "null"]}), &json!(null)).is_ok());
        assert!(validate(&json!({"type": ["string", "null"]}), &json!(1)).is_err());
    }

    #[test]
    fn arrays_enums_and_combinators() {
        let schema = json!({
            "type": "array",
            "items": {"enum": ["a", "b"]},
            "maxItems": 2
        });
        assert!(validate(&schema, &json!(["a", "b"])).is_ok());
        assert!(validate(&schema, &json!(["c"])).is_err());
        assert!(validate(&schema, &json!(["a", "a", "a"])).is_err());
        let one = json!({"oneOf": [{"type": "integer"}, {"type": "number"}]});
        assert!(validate(&one, &json!(1.5)).is_ok());
        assert!(validate(&one, &json!(1)).is_err(), "两个都对上");
        let not = json!({"not": {"const": 0}});
        assert!(validate(&not, &json!(0)).is_err());
        let cond =
            json!({"if": {"properties": {"k": {"const": "x"}}}, "then": {"required": ["v"]}});
        assert!(validate(&cond, &json!({"k": "x"})).is_err());
        assert!(validate(&cond, &json!({"k": "y"})).is_ok());
    }

    #[test]
    fn local_refs_and_loops() {
        let schema = json!({
            "$defs": {"pos": {"type": "integer", "minimum": 0}},
            "type": "object",
            "properties": {"x": {"$ref": "#/$defs/pos"}}
        });
        assert!(validate(&schema, &json!({"x": 1})).is_ok());
        assert!(validate(&schema, &json!({"x": -1})).is_err());
        let looping = json!({"$ref": "#"});
        assert!(validate(&looping, &json!(1)).unwrap_err().contains("太深"));
        assert!(validate(&json!({"$ref": "https://x"}), &json!(1)).is_err());
        assert!(validate(&json!(false), &json!(1)).is_err());
        assert!(validate(&json!(true), &json!(1)).is_ok());
    }
}
