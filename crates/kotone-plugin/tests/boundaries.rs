//! 插件桥的边界写成测试（锚点文件夹规矩 2、ADR 065）：插件只依赖 `kotone-plugin`，所以 `kotone-plugin` 的默认特性
//! 不能把 Kotone 本体带进来——不依赖 `kotone-core`，也不依赖任何别的 `kotone-*` crate。
//!
//! `host` 特性（第 2 期起）依赖 `kotone-core`、`kotone-mcp`、`kotone-platform-windows`：它们必须是 `optional = true`、
//! 只由 `host` 打开，默认特性不打开。

use std::path::Path;

fn cargo_toml() -> toml::Table {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    text.parse().unwrap()
}

/// 一张依赖表里的（名字，是不是 optional）。`package = ` 改名的按真名。
fn deps(table: Option<&toml::Value>) -> Vec<(String, bool)> {
    let Some(table) = table.and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    table
        .iter()
        .map(|(key, spec)| {
            let name = spec
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(key)
                .to_string();
            let optional = spec
                .get("optional")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            (name, optional)
        })
        .collect()
}

#[test]
fn default_features_never_pull_in_kotone_core() {
    let cargo = cargo_toml();
    let mut normal = deps(cargo.get("dependencies"));
    if let Some(targets) = cargo.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            normal.extend(deps(target.get("dependencies")));
        }
    }
    let defaults: Vec<String> = cargo
        .get("features")
        .and_then(|f| f.get("default"))
        .and_then(toml::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    for (name, optional) in &normal {
        if name.starts_with("kotone") {
            assert!(
                *optional,
                "kotone-plugin 直接依赖了 {name}：本体的 crate 只能是 optional，由 host 特性打开"
            );
            assert!(
                !defaults.iter().any(|d| d == name
                    || d == &format!("dep:{name}")
                    || d.starts_with(&format!("{name}/"))),
                "默认特性打开了 {name}"
            );
        }
    }
    // 默认特性也不能顺带打开 host（host 以后会带 kotone-core）
    assert!(!defaults.iter().any(|d| d == "host"), "默认特性打开了 host");
    // 本体的 crate 只由 host 打开（第 1 期这里断言“一个 kotone-* 都没有”；第 2 期加了 host 的依赖，改成只许 host 带）
    let host: Vec<String> = cargo
        .get("features")
        .and_then(|f| f.get("host"))
        .and_then(toml::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    for (name, _) in normal.iter().filter(|(name, _)| name.starts_with("kotone")) {
        assert!(
            host.iter().any(|f| f == &format!("dep:{name}")),
            "{name} 要由 host 特性打开（dep:{name}）"
        );
    }
}

/// 只有 `host` 特性可以带本体的 crate（`dep:kotone-*`、`kotone-*/…`）：别的特性（`testing`……）不许顺带把本体拉进来。
#[test]
fn only_the_host_feature_brings_kotone_crates() {
    let cargo = cargo_toml();
    let features = cargo
        .get("features")
        .and_then(toml::Value::as_table)
        .unwrap();
    for (feature, list) in features {
        let brings: Vec<&str> = list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .filter(|f| f.starts_with("dep:kotone") || f.starts_with("kotone"))
            .collect();
        if feature == "host" {
            assert!(brings.contains(&"dep:kotone-core"), "{brings:?}");
        } else {
            assert!(
                brings.is_empty(),
                "特性 {feature} 带了本体的 crate：{brings:?}"
            );
        }
    }
    // 开发依赖也不带本体（`cargo tree -p kotone-plugin` 默认把开发依赖也算上）
    let mut dev = deps(cargo.get("dev-dependencies"));
    if let Some(targets) = cargo.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            dev.extend(deps(target.get("dev-dependencies")));
        }
    }
    assert!(
        dev.iter().all(|(name, _)| !name.starts_with("kotone")),
        "{dev:?}"
    );
}

#[test]
fn the_reserved_feature_names_exist() {
    let cargo = cargo_toml();
    let features = cargo
        .get("features")
        .and_then(toml::Value::as_table)
        .unwrap();
    for name in ["host", "testing"] {
        assert!(
            features.contains_key(name),
            "特性 {name} 要占着名字（ADR 065）"
        );
    }
}
