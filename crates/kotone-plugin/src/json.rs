//! 两个 JSON 小工具：JSON Merge Patch（`state.patch`，RFC 7386）和脱敏（诊断、日志里把清单 `redact` 声明的键换成
//! `***`，插件标准 3.13）。

use serde_json::{Map, Value};

/// 脱敏后的值。
pub const REDACTED: &str = "***";

/// RFC 7386：`patch` 是对象就逐层合并（值是 null 的键删掉），不是对象就整个替换。
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(map) = target else {
        return;
    };
    for (key, value) in patch {
        if value.is_null() {
            map.remove(key);
        } else {
            merge_patch(map.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

/// 把任何一层叫 `keys` 里名字的键（不分大小写）的值换成 `***`。
pub fn redact(value: &mut Value, keys: &[String]) {
    if keys.is_empty() {
        return;
    }
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if keys.iter().any(|k| k.eq_ignore_ascii_case(key)) {
                    *child = Value::String(REDACTED.into());
                } else {
                    redact(child, keys);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| redact(item, keys)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// RFC 7386 附录 A 的几个例子。
    #[test]
    fn merge_patch_follows_rfc_7386() {
        let cases = [
            (json!({"a": "b"}), json!({"a": "c"}), json!({"a": "c"})),
            (
                json!({"a": "b"}),
                json!({"b": "c"}),
                json!({"a": "b", "b": "c"}),
            ),
            (json!({"a": "b"}), json!({"a": null}), json!({})),
            (
                json!({"a": "b", "b": "c"}),
                json!({"a": null}),
                json!({"b": "c"}),
            ),
            (json!({"a": ["b"]}), json!({"a": "c"}), json!({"a": "c"})),
            (
                json!({"a": {"b": "c"}}),
                json!({"a": {"b": "d", "c": null}}),
                json!({"a": {"b": "d"}}),
            ),
            (json!(["a", "b"]), json!(["c", "d"]), json!(["c", "d"])),
            (json!({"a": "b"}), json!(["c"]), json!(["c"])),
            (
                json!({"e": null}),
                json!({"a": 1}),
                json!({"e": null, "a": 1}),
            ),
            (
                json!([1, 2]),
                json!({"a": "b", "c": null}),
                json!({"a": "b"}),
            ),
            (
                json!({}),
                json!({"a": {"bb": {"ccc": null}}}),
                json!({"a": {"bb": {}}}),
            ),
        ];
        for (mut target, patch, want) in cases {
            merge_patch(&mut target, &patch);
            assert_eq!(target, want, "patch {patch}");
        }
    }

    #[test]
    fn redact_replaces_declared_keys_at_any_depth() {
        let mut value =
            json!({"token": "abc", "list": [{"Token": "x", "ok": 1}], "deep": {"save_key": 3}});
        redact(&mut value, &["token".into(), "save_key".into()]);
        assert_eq!(
            value,
            json!({"token": "***", "list": [{"Token": "***", "ok": 1}], "deep": {"save_key": "***"}})
        );
    }
}
