//! 插件桥的边界写成测试（锚点文件夹规矩 2、ADR 065）：插件只依赖 `kotone-plugin`，所以 `kotone-plugin` 的默认特性
//! 不能把 Kotone 本体带进来——不依赖 `kotone-core`，也不依赖任何别的 `kotone-*` crate。
//!
//! 以后 `host` 特性（第 2 期）要依赖 `kotone-core`：那时它必须是 `optional = true`、只由 `host` 打开，默认特性不打开。
//! 这个测试照这个规矩写，到时不用改。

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
    // 现在这一期一个 kotone-* 都没有
    assert!(
        normal.iter().all(|(name, _)| !name.starts_with("kotone")),
        "{normal:?}"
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
