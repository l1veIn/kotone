//! 清单的 JSON Schema（给插件作者的编辑器用）和 Rust 类型对得上（ADR 065 第 1 期）：
//!
//! - 仓库里的 `schema/plugin-manifest-0.2.schema.json` 就是从类型生成的那份（改了类型忘了更新会挂；
//!   `KOTONE_WRITE_PLUGIN_SCHEMA=1 cargo test -p kotone-plugin --test schema` 重写它）；
//! - 它本身是一份合法的 Schema；
//! - 对拍：一组样例清单，serde 读得进来的 Schema 也接受，serde 读不进来的 Schema 也拒绝。Schema 只管结构，
//!   命名、引用这些由 `Manifest::validate` 查，所以拒绝的样例都是结构上的错。这里用一个只认这份 Schema 用到的
//!   关键字的小校验器（离线缓存里没有 JSON Schema 校验库）。

use std::path::Path;

use kotone_plugin::{manifest_schema, schema_check::check_schema, Manifest, SCHEMA_FILE};
use serde_json::{json, Value};

const SCHEMA_PATH: &str = "schema/plugin-manifest-0.2.schema.json";

#[test]
fn the_schema_file_is_generated_from_the_types() {
    let generated = manifest_schema();
    let pretty = format!("{}\n", serde_json::to_string_pretty(&generated).unwrap());
    if std::env::var("KOTONE_WRITE_PLUGIN_SCHEMA").is_ok() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(SCHEMA_PATH);
        std::fs::write(&path, &pretty).unwrap();
        return;
    }
    let in_repo: Value = serde_json::from_str(SCHEMA_FILE).unwrap();
    assert_eq!(
        in_repo, generated,
        "{SCHEMA_PATH} 和清单的类型对不上：KOTONE_WRITE_PLUGIN_SCHEMA=1 cargo test -p kotone-plugin --test schema 重写它"
    );
}

#[test]
fn the_schema_is_a_legal_schema() {
    let schema = manifest_schema();
    check_schema(&schema).unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(
        schema["additionalProperties"], false,
        "不认识的字段一律拒绝"
    );
    let required: Vec<&str> = schema["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        required,
        [
            "manifest_version",
            "kotone",
            "bridge_api",
            "id",
            "name",
            "version"
        ]
    );
}

/// 这份 Schema 用到的关键字的小校验器。
fn valid(root: &Value, schema: &Value, value: &Value) -> bool {
    let map = match schema {
        Value::Bool(b) => return *b,
        Value::Object(map) => map,
        _ => panic!("不是 Schema：{schema}"),
    };
    for (key, rule) in map {
        let ok = match key.as_str() {
            "$ref" => {
                let pointer = rule.as_str().unwrap().strip_prefix('#').unwrap();
                valid(root, root.pointer(pointer).unwrap(), value)
            }
            "type" => {
                let types: Vec<&str> = match rule {
                    Value::String(t) => vec![t.as_str()],
                    Value::Array(list) => list.iter().map(|t| t.as_str().unwrap()).collect(),
                    _ => panic!("{rule}"),
                };
                types.iter().any(|t| match *t {
                    "null" => value.is_null(),
                    "boolean" => value.is_boolean(),
                    "object" => value.is_object(),
                    "array" => value.is_array(),
                    "string" => value.is_string(),
                    "number" => value.is_number(),
                    "integer" => value.is_i64() || value.is_u64(),
                    other => panic!("{other}"),
                })
            }
            "properties" => match value {
                Value::Object(object) => rule
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(name, sub)| object.get(name).is_none_or(|v| valid(root, sub, v))),
                _ => true,
            },
            "required" => match value {
                Value::Object(object) => rule
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|name| object.contains_key(name.as_str().unwrap())),
                _ => true,
            },
            "additionalProperties" => match value {
                Value::Object(object) => {
                    let known = map.get("properties").and_then(Value::as_object);
                    object
                        .iter()
                        .filter(|(name, _)| !known.is_some_and(|k| k.contains_key(*name)))
                        .all(|(_, v)| valid(root, rule, v))
                }
                _ => true,
            },
            "items" => match value {
                Value::Array(items) => items.iter().all(|v| valid(root, rule, v)),
                _ => true,
            },
            "minItems" => value
                .as_array()
                .is_none_or(|a| a.len() as u64 >= rule.as_u64().unwrap()),
            "maxItems" => value
                .as_array()
                .is_none_or(|a| a.len() as u64 <= rule.as_u64().unwrap()),
            "enum" => rule.as_array().unwrap().contains(value),
            "const" => rule == value,
            "anyOf" => rule
                .as_array()
                .unwrap()
                .iter()
                .any(|s| valid(root, s, value)),
            "oneOf" => {
                rule.as_array()
                    .unwrap()
                    .iter()
                    .filter(|s| valid(root, s, value))
                    .count()
                    == 1
            }
            "allOf" => rule
                .as_array()
                .unwrap()
                .iter()
                .all(|s| valid(root, s, value)),
            "minimum" => value.as_f64().is_none_or(|n| n >= rule.as_f64().unwrap()),
            "maximum" => value.as_f64().is_none_or(|n| n <= rule.as_f64().unwrap()),
            // 只是说明，不管校验
            "$schema" | "$id" | "$defs" | "title" | "description" | "default" | "format" => true,
            other => panic!("小校验器不认识关键字 {other}：加上它再对拍"),
        };
        if !ok {
            return false;
        }
    }
    true
}

fn schema_accepts(text: &str) -> bool {
    let root = manifest_schema();
    let value: Value = toml::from_str(text).unwrap();
    valid(&root, &root, &value)
}

fn serde_accepts(text: &str) -> bool {
    Manifest::from_toml(text).is_ok()
}

const BASE: &str = "manifest_version = 2\nkotone = \">=0.2\"\nbridge_api = 1\nid = \"farm\"\nname = \"农场\"\nversion = \"0.2.0\"\n";

#[test]
fn schema_and_types_agree_on_samples() {
    let full = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/farm/plugin.toml"),
    )
    .unwrap();
    let tool =
        "[[tools]]\nname = \"farm.a\"\ndescription = \"x\"\neffect = \"read\"\nvisible_to = []\n";
    let accepted = [
        full.clone(),
        BASE.to_string(),
        format!("{BASE}{tool}"),
        format!("{BASE}[activation]\nalways = true\n"),
        format!("{BASE}activation = \"always\"\n"),
        format!("{BASE}activation = \"on_demand\"\n"),
        format!("{BASE}activation = {{ on_game = [\"farmsim\"] }}\n"),
        format!("{BASE}\"$schema\" = \"https://example.com/s.json\"\nredact = [\"token\"]\n"),
        format!("{BASE}[[resources]]\nkind = \"screen_region\"\nid = \"m\"\ndescription = \"x\"\nrect = [0, 0, 1, 1]\nspace = \"screen\"\n"),
        format!("{BASE}[[methods]]\nname = \"farm.m\"\nentry = \"game_voice.say\"\ntool = \"farm.a\"\nscene = \"inGame\"\n"),
    ];
    let rejected = [
        // 少了必填
        BASE.replace("name = \"农场\"\n", ""),
        BASE.replace("manifest_version = 2\n", ""),
        // 不认识的字段
        format!("{BASE}colour = 1\n"),
        format!("{BASE}{tool}side_effects = []\n"),
        format!("{BASE}[declares]\nregistry = []\n"),
        // 类型不对
        BASE.replace("bridge_api = 1", "bridge_api = \"1\""),
        BASE.replace("bridge_api = 1", "bridge_api = -1"),
        format!("{BASE}requires = \"music\"\n"),
        format!("{BASE}[activation]\nalways = \"yes\"\n"),
        format!("{BASE}activation = \"sometimes\"\n"),
        format!("{BASE}activation = true\n"),
        format!("{BASE}activation = {{ on_game = \"farmsim\" }}\n"),
        format!("{BASE}redact = \"token\"\n"),
        // 取值不在枚举里
        format!("{BASE}{}", tool.replace("\"read\"", "\"dangerous\"")),
        format!("{BASE}{}", tool.replace("visible_to = []", "visible_to = [\"she\"]")),
        format!("{BASE}[[methods]]\nname = \"farm.m\"\nentry = \"game_chat.write\"\ntool = \"farm.a\"\n"),
        format!("{BASE}[[methods]]\nname = \"farm.m\"\nentry = \"game_voice.say\"\ntool = \"farm.a\"\nscene = \"lobby\"\n"),
        format!("{BASE}[[resources]]\nkind = \"camera\"\nid = \"m\"\ndescription = \"x\"\n"),
        format!("{BASE}[[settings.fields]]\nid = \"a\"\ntype = \"color\"\nlabel = \"a\"\ndescription = \"a\"\n"),
        format!("{BASE}[[watches]]\nevent = \"farm.e\"\ntool = \"farm.a\"\ncompare = \"diff\"\n"),
        // 数组长度
        format!("{BASE}[[resources]]\nkind = \"screen_region\"\nid = \"m\"\ndescription = \"x\"\nrect = [0, 0, 1]\n"),
        // 设置字段没写说明
        format!("{BASE}[[settings.fields]]\nid = \"a\"\ntype = \"string\"\nlabel = \"a\"\n"),
    ];
    for text in &accepted {
        assert!(serde_accepts(text), "类型应该接受：\n{text}");
        assert!(schema_accepts(text), "Schema 应该接受：\n{text}");
    }
    for text in &rejected {
        assert!(!serde_accepts(text), "类型应该拒绝：\n{text}");
        assert!(!schema_accepts(text), "Schema 应该拒绝：\n{text}");
    }
    // JSON 来源也一样（同一份类型）
    let json = Manifest::from_toml(&full).unwrap().to_json();
    let root = manifest_schema();
    assert!(valid(&root, &root, &serde_json::from_str(&json).unwrap()));
    assert!(!valid(&root, &root, &json!({"manifest_version": 2})));
}
