//! 游戏事件的登记只有一种方式（插件重构第 7 步；ADR 036 D4、ADR 038 D3 第 10 条；软件哲学原则 15、16）：
//! 本体只登记任何游戏都有的 `game.*`；游戏专用的事由带适配器的插件在 `plugins/<id>/plugin.toml` 的 `[[events]]`
//! 里登记。所以插件登记的事件名在本体的代码里一个都不出现——本体的校验、`game.state`、界面里的选择都从合并后的
//! 目录来，不另写一份名单。

use std::path::{Path, PathBuf};

use kotone_plugin_api::Manifest;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// 每个插件清单（`plugins/*/plugin.toml`）登记的事件：（事件名要以什么开头，登记的事件名）。老清单照
/// `kotone-plugin-api` 的解析（带适配器的以适配器 id 开头，没有适配器的以插件 id 开头）；插件桥的清单（`manifest_version = 2`，
/// 第 4 步起迁过来的插件，ADR 068 / 069，第一个是游戏库）照 TOML 读 `id` 和 `[[events]]` 的 `name`（以插件 id 开头）。
fn plugin_events() -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(repo().join("plugins")).unwrap() {
        let file = entry.unwrap().path().join("plugin.toml");
        if !file.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let table: toml::Table = text
            .parse()
            .unwrap_or_else(|e| panic!("{}：{e}", file.display()));
        if table.get("manifest_version").and_then(|v| v.as_integer()) == Some(2) {
            let id = table["id"].as_str().unwrap().to_string();
            let kinds = table
                .get("events")
                .and_then(|e| e.as_array())
                .map(|events| {
                    events
                        .iter()
                        .map(|e| e["name"].as_str().unwrap().to_string())
                        .collect()
                })
                .unwrap_or_default();
            out.push((id, kinds));
            continue;
        }
        let m = Manifest::parse(&text).unwrap_or_else(|e| panic!("{}：{e}", file.display()));
        out.push((
            m.event_scope().to_string(),
            m.events.iter().map(|e| e.kind.clone()).collect(),
        ));
    }
    out
}

/// 目录下（递归）后缀在 `exts` 里的文件。跳过生成的文案代码（`paraglide`）和浏览器预览里假装插件后端的
/// `*Mock.ts`（它们是插件的替身，不是本体）。
fn files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "paraglide" && name != "node_modules" && name != "target" {
                files(&path, exts, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| exts.contains(&e.to_string_lossy().as_ref()))
            && !name.ends_with("Mock.ts")
        {
            out.push(path);
        }
    }
}

/// 本体的代码：`crates/*/src`、`crates/*/tests`、桌面端的后端和界面、本体的文案。
fn body_files() -> Vec<PathBuf> {
    let root = repo();
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let krate = entry.unwrap().path();
        files(&krate.join("src"), &["rs"], &mut out);
        files(&krate.join("tests"), &["rs"], &mut out);
    }
    files(&root.join("apps/desktop/src-tauri/src"), &["rs"], &mut out);
    files(&root.join("apps/desktop/src"), &["ts", "svelte"], &mut out);
    files(&root.join("apps/desktop/messages"), &["json"], &mut out);
    out
}

/// 在这些文件里出现的（文件，事件名）。
fn mentions(files: &[PathBuf], kinds: &[String]) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for kind in kinds {
            if text.contains(kind.as_str()) {
                out.push((file.clone(), kind.clone()));
            }
        }
    }
    out
}

fn plugin_event_names() -> Vec<String> {
    plugin_events()
        .into_iter()
        .flat_map(|(_, kinds)| kinds)
        .collect()
}

#[test]
fn plugin_event_names_never_appear_in_the_body() {
    let kinds = plugin_event_names();
    assert!(
        !kinds.is_empty(),
        "英雄联盟插件应该登记了自己的事（plugins/lol/plugin.toml 的 [[events]]）"
    );
    let found = mentions(&body_files(), &kinds);
    assert!(
        found.is_empty(),
        "本体里写着插件登记的事件名（应该从合并后的事件目录读）：{:#?}",
        found
    );
    // 本体自己只登记通用的 game.*
    assert!(kotone_core::catalog::generic_events()
        .iter()
        .all(|e| e.kind.starts_with("game.")));
}

#[test]
fn every_plugin_event_name_is_unique_and_under_its_scope() {
    let mut seen = std::collections::HashSet::new();
    let all = plugin_events();
    // 插件桥的清单也读到了（游戏库登记了游戏开了 / 关了……）
    assert!(all
        .iter()
        .any(|(scope, kinds)| scope == "game-library" && !kinds.is_empty()));
    for (scope, kinds) in all {
        for kind in kinds {
            // 带适配器的以适配器 id 开头，没有适配器的（语音输入）、走插件桥的以插件 id 开头
            assert!(kind.starts_with(&format!("{scope}.")), "{kind}");
            assert!(seen.insert(kind.clone()), "两个插件都登记了 {kind}");
        }
    }
}

/// 规则真能抓到违反：插件自己的源码里当然写着这些名字。
#[test]
fn the_scan_catches_a_mention() {
    let kinds = plugin_event_names();
    let mut plugin_files = Vec::new();
    files(&repo().join("plugins/lol/src"), &["rs"], &mut plugin_files);
    assert!(!mentions(&plugin_files, &kinds).is_empty());
}

/// ADR 057“怎么验收”：全仓库只有 `bus::publish` 一个发领域事件的口子——没有别的广播通道发领域事件，没有第三方事件的
/// 旁路，工具服务（和替它转发的外壳）不再往自己的对外事件流里直接发。要找的写法拼起来写，免得这个测试自己对上。
#[test]
fn the_bus_is_the_only_way_to_publish_events() {
    let root = repo();
    let mut sources = Vec::new();
    for dir in ["crates", "plugins"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let krate = entry.unwrap().path();
            files(&krate.join("src"), &["rs"], &mut sources);
            files(&krate.join("tests"), &["rs"], &mut sources);
        }
    }
    files(
        &root.join("apps/desktop/src-tauri/src"),
        &["rs"],
        &mut sources,
    );
    let banned = [
        concat!("broadcast", "::channel"),
        concat!("push_", "third_party"),
        concat!("tool_service", "::publish("),
    ];
    let found = mentions(&sources, &banned.map(str::to_string));
    assert!(found.is_empty(), "{found:#?}");
    let mut tools = Vec::new();
    files(&root.join("crates/kotone-tools/src"), &["rs"], &mut tools);
    assert!(!tools.is_empty());
    let found = mentions(&tools, &[concat!("events", ".publish(").to_string()]);
    assert!(
        found.is_empty(),
        "工具服务里还有直接发进对外事件流的：{found:#?}"
    );
}

/// ADR 057 第 4 期：事件里没有“私有字段”了（伙伴能不能看由权限定）。清单里不再有 `private = […]`，写了也读不进来；
/// 本体里也没有“给她看的那份数据”（去字段）的逻辑。要找的写法拼起来写，免得这个测试自己对上。
#[test]
fn events_have_no_private_fields() {
    let root = repo();
    for entry in std::fs::read_dir(root.join("plugins")).unwrap() {
        let file = entry.unwrap().path().join("plugin.toml");
        if let Ok(text) = std::fs::read_to_string(&file) {
            assert!(
                !text
                    .lines()
                    .any(|l| l.trim_start().starts_with(concat!("private", " ="))),
                "{} 里还有 private",
                file.display()
            );
        }
    }
    let spec = toml::from_str::<kotone_core::catalog::EventSpec>(
        "type = \"demo.said\"\nlabel = \"说了一句\"\ndata.text = \"原话\"\nprivate = [\"text\"]",
    );
    assert!(spec.is_err(), "private 不再是清单里的字段");
    let mut sources = Vec::new();
    for dir in ["crates", "plugins"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            files(&entry.unwrap().path().join("src"), &["rs"], &mut sources);
        }
    }
    files(
        &root.join("apps/desktop/src-tauri/src"),
        &["rs"],
        &mut sources,
    );
    let found = mentions(&sources, &[concat!("data_for", "_her").to_string()]);
    assert!(found.is_empty(), "{found:#?}");
}
