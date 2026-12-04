//! 插件和本体之间的边界写成测试（锚点文件夹规矩 2、5，ADR 068；软件哲学原则 13、16）：只写在文档里的规则会被悄悄违反。
//! 068 收尾从老插件契约 `kotone-plugin-api` 的 `tests/boundaries.rs` 搬来（那个 crate 要删）。
//!
//! - 每个插件只依赖插件桥 `kotone-plugin`（和自己的第三方库）：不依赖本体的任何别的 crate（`kotone-core`、系统适配层、
//!   老的插件契约……），不碰 Tauri，也不依赖别的插件（插件之间不直接调用）；
//! - `crates/` 不依赖任何插件：依赖插件 crate 的只有外壳 `kotone-tauri`，也没有谁依赖外壳（ADR 068 验收的
//!   “`cargo tree -i` 对每个插件，依赖它的只有外壳”）；
//! - 全进程只有一份的东西（Esc 和呼叫键的低级钩子、输入闸门）只经宿主，插件的源码里不出现；
//! - 往游戏里打字、模拟按键鼠标只经宿主（所有按键共用一把输入锁，插件直接调系统的打字注入就绕开了它）。

use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read_table(file: &Path) -> toml::Table {
    let text = std::fs::read_to_string(file).unwrap();
    text.parse()
        .unwrap_or_else(|e| panic!("{}：{e}", file.display()))
}

/// 每个插件的（目录名，Cargo.toml）。
fn plugins() -> Vec<(String, toml::Table)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(repo().join("plugins")).unwrap() {
        let dir = entry.unwrap().path();
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        out.push((
            dir.file_name().unwrap().to_string_lossy().into_owned(),
            read_table(&manifest),
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// 一个 Cargo.toml 的包名。
fn package_name(table: &toml::Table) -> Option<String> {
    Some(table.get("package")?.get("name")?.as_str()?.to_string())
}

/// 根 `Cargo.toml` 的 `[workspace.dependencies]`（成员写 `x.workspace = true` 时，真名看这里的 `package =`）。
fn workspace_dependencies() -> toml::Table {
    read_table(&repo().join("Cargo.toml"))
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default()
}

/// 一个 Cargo.toml 里所有依赖的名字（普通、按平台、开发用的都算；`package = ` 改名的按真名，`x.workspace = true` 的照工作区
/// 那一条的 `package =`）。工作区那张表照仓库根的 `Cargo.toml`。
fn dependencies(table: &toml::Table) -> Vec<String> {
    dependencies_with(table, &workspace_dependencies())
}

/// [`dependencies`]，工作区的 `[workspace.dependencies]` 由调用方给（反例用）。
fn dependencies_with(table: &toml::Table, workspace: &toml::Table) -> Vec<String> {
    let names = |deps: Option<&toml::Value>, out: &mut Vec<String>| {
        let Some(toml::Value::Table(deps)) = deps else {
            return;
        };
        for (name, spec) in deps {
            let inherited = spec.get("workspace").and_then(toml::Value::as_bool) == Some(true);
            let renamed = if inherited {
                workspace.get(name).and_then(|w| w.get("package"))
            } else {
                spec.get("package")
            };
            let real = renamed.and_then(toml::Value::as_str).unwrap_or(name);
            out.push(real.to_string());
        }
    };
    let mut out = Vec::new();
    for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
        names(table.get(key), &mut out);
    }
    if let Some(toml::Value::Table(targets)) = table.get("target") {
        for target in targets.values() {
            for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                names(target.get(key), &mut out);
            }
        }
    }
    out
}

/// 插件桥的 crate：插件只依赖它（锚点文件夹规矩 2、ADR 068）。
const BRIDGE: &str = "kotone-plugin";

/// 每个插件只依赖插件桥（锚点文件夹规矩 2、ADR 068“插件只依赖 kotone-plugin”）：不依赖本体的任何别的 crate（`kotone-core`、
/// 系统适配层、老的插件契约……），平台的那一小段在自己的 `src/` 里用通用的第三方库；不碰 Tauri；不依赖别的插件。
///
/// 068 收尾以前这里是三条：所有插件“只依赖契约、`kotone-core` 和没有状态的系统调用”、走插件桥的插件只依赖插件桥、只依赖契约的
/// 插件（同传）不依赖本体别的 crate。第 4 步把插件全搬上了桥，前后两条没有对象了，合进这一条，并且加严：每个插件都要依赖
/// 插件桥，除了它不依赖任何 `kotone*` crate。
#[test]
fn every_plugin_depends_only_on_the_bridge() {
    let all = plugins();
    assert!(
        all.len() >= 4,
        "插件目录里应该有英雄联盟、游戏语音、音乐、同传……"
    );
    for name in ["game-library", "interpreter", "lol"] {
        assert!(all.iter().any(|(dir, _)| dir == name), "没有插件 {name}");
    }
    let plugin_crates: Vec<String> = all.iter().filter_map(|(_, t)| package_name(t)).collect();
    assert_eq!(plugin_crates.len(), all.len(), "每个插件都有包名");
    for (dir, table) in &all {
        let deps = dependencies(table);
        assert!(
            deps.iter().any(|d| d == BRIDGE),
            "插件 {dir} 没依赖插件桥 {BRIDGE}"
        );
        for dep in deps {
            assert!(
                !dep.starts_with("tauri"),
                "插件 {dir} 依赖了 {dep}：插件不碰 Tauri（经宿主）"
            );
            assert!(
                !plugin_crates.contains(&dep),
                "插件 {dir} 依赖了别的插件 {dep}：插件之间不直接调用"
            );
            assert!(
                dep == BRIDGE || !dep.starts_with("kotone"),
                "插件 {dir} 依赖了本体的 {dep}：插件只依赖 {BRIDGE}（锚点文件夹规矩 2）"
            );
        }
    }
}

/// 外壳：本体里唯一可以依赖插件的（它把内置插件装进宿主）。
const SHELL: &str = "kotone-tauri";

/// 工作区的成员（根 `Cargo.toml` 的 `[workspace] members`，`dir/*` 展开成下面的每个文件夹）：（包名，Cargo.toml）。读漏了这个测试就
/// 空过了，所以不认识的写法（别的通配符、`exclude`）、成员文件夹里没有 Cargo.toml 都直接失败，不跳过。
fn workspace_members() -> Vec<(String, toml::Table)> {
    let root = repo();
    let workspace = read_table(&root.join("Cargo.toml"));
    assert!(
        workspace["workspace"].get("exclude").is_none(),
        "工作区写了 exclude：这个测试还不认，要先教会它"
    );
    let members = workspace["workspace"]["members"].as_array().unwrap();
    let mut dirs = Vec::new();
    for member in members {
        let member = member.as_str().unwrap();
        let (parent, glob) = match member.strip_suffix("/*") {
            Some(parent) => (parent, true),
            None => (member, false),
        };
        assert!(
            !parent.contains(['*', '?', '[', ']', '{', '}', '!']),
            "工作区成员 {member} 的写法这个测试不认（只认“文件夹”和“文件夹/*”），要先教会它"
        );
        if glob {
            for entry in std::fs::read_dir(root.join(parent))
                .unwrap_or_else(|e| panic!("读不了 {parent}：{e}"))
            {
                let path = entry.unwrap().path();
                // `dir/*` 只配文件夹（文件不是成员）
                if path.is_dir() {
                    dirs.push(path);
                }
            }
        } else {
            dirs.push(root.join(member));
        }
    }
    let mut out: Vec<(String, toml::Table)> = dirs
        .into_iter()
        .map(|dir| dir.join("Cargo.toml"))
        .inspect(|file| {
            assert!(
                file.is_file(),
                "工作区成员 {} 里没有 Cargo.toml",
                file.parent().unwrap().display()
            )
        })
        .map(|file| {
            let table = read_table(&file);
            let name =
                package_name(&table).unwrap_or_else(|| panic!("{} 没有包名", file.display()));
            (name, table)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// 违反“`crates/` 不依赖任何插件”的：（谁，依赖了什么）。除外壳以外依赖插件 crate 的，和依赖外壳的（依赖外壳就间接依赖了
/// 插件，`cargo tree -i` 会看到它）。
fn plugin_dependents_besides_the_shell(
    members: &[(String, toml::Table)],
    plugin_crates: &[String],
    workspace: &toml::Table,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, table) in members {
        if name == SHELL {
            continue;
        }
        for dep in dependencies_with(table, workspace) {
            if dep == SHELL || plugin_crates.contains(&dep) {
                out.push((name.clone(), dep));
            }
        }
    }
    out
}

/// 锚点文件夹规矩 5“`crates/` 不依赖任何插件”、ADR 068 验收“`cargo tree -i` 对每个插件，依赖它的只有外壳”：工作区里依赖插件
/// crate 的只有外壳（普通、按平台、开发用的依赖都算），也没有谁依赖外壳；内置插件都由外壳带进来。
#[test]
fn crates_never_depend_on_plugins() {
    let plugin_crates: Vec<String> = plugins()
        .iter()
        .filter_map(|(_, t)| package_name(t))
        .collect();
    let members = workspace_members();
    for name in ["kotone-core", "kotone-agent", "kotone-cli", SHELL] {
        assert!(
            members.iter().any(|(n, _)| n == name),
            "工作区里应该有 {name}"
        );
    }
    let found =
        plugin_dependents_besides_the_shell(&members, &plugin_crates, &workspace_dependencies());
    assert!(
        found.is_empty(),
        "依赖插件的只能是外壳 {SHELL}（锚点文件夹规矩 5）：{found:#?}"
    );
    let shell = members
        .iter()
        .find(|(n, _)| n == SHELL)
        .map(|(_, t)| dependencies(t))
        .unwrap();
    for plugin in &plugin_crates {
        assert!(shell.contains(plugin), "外壳没带插件 {plugin}");
    }
}

/// 规则真能抓到违反：`crates/` 里的 crate 在开发依赖里（按平台、改了名）依赖插件，经工作区改了名的依赖（`[workspace.dependencies]`
/// 里 `package =`、成员写 `x.workspace = true`）依赖插件，或者依赖外壳。
#[test]
fn crates_never_depend_on_plugins_catches_a_violation() {
    let table = |text: &str| -> toml::Table { text.parse().unwrap() };
    let workspace = table(
        r#"
        farm = { package = "kotone-plugin-lol", path = "plugins/lol" }
        kotone-plugin = { path = "crates/kotone-plugin" }
        "#,
    );
    let members = vec![
        (
            "kotone-script".to_string(),
            table(
                r#"
                [package]
                name = "kotone-script"
                [dependencies]
                farm.workspace = true
                kotone-plugin.workspace = true
                "#,
            ),
        ),
        (
            "kotone-agent".to_string(),
            table(
                r#"
                [package]
                name = "kotone-agent"
                [target.'cfg(windows)'.dev-dependencies]
                lol = { package = "kotone-plugin-lol", path = "x" }
                "#,
            ),
        ),
        (
            "kotone-cli".to_string(),
            table(
                r#"
                [package]
                name = "kotone-cli"
                [dependencies]
                kotone-tauri = { path = "x" }
                kotone-plugin = { workspace = true }
                "#,
            ),
        ),
        (
            SHELL.to_string(),
            table(
                r#"
                [package]
                name = "kotone-tauri"
                [dependencies]
                kotone-plugin-lol.workspace = true
                "#,
            ),
        ),
    ];
    let found = plugin_dependents_besides_the_shell(
        &members,
        &["kotone-plugin-lol".to_string()],
        &workspace,
    );
    assert_eq!(
        found,
        vec![
            ("kotone-script".to_string(), "kotone-plugin-lol".to_string()),
            ("kotone-agent".to_string(), "kotone-plugin-lol".to_string()),
            ("kotone-cli".to_string(), SHELL.to_string()),
        ],
        "外壳依赖插件不算；插件桥 kotone-plugin 不是插件"
    );
}

/// 全进程只有一份的东西：低级钩子（Esc、呼叫键）、输入闸门。插件的源码里不出现，要用就经宿主。
const PROCESS_GLOBAL: &[&str] = &["hotkey_ll", "input_gate", "SetWindowsHookEx"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn plugins_never_touch_process_global_hooks() {
    for (dir, _) in plugins() {
        let mut files = Vec::new();
        rust_files(&repo().join("plugins").join(&dir).join("src"), &mut files);
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for word in PROCESS_GLOBAL {
                assert!(
                    !text.contains(word),
                    "{} 用了 {word}：全进程只有一份的钩子 / 闸门只经宿主（ADR 038“怎么定的”）",
                    file.display()
                );
            }
        }
    }
}

/// 往游戏里按键的原语和注入器（ADR 041 D4、ADR 038 2026-11-25 修订）。插件要往游戏聊天里发话经宿主的入口
/// （语音输入：`Orchestrator::send_to_game`），自己调这些就和别人的按键交错了。
const INPUT_PRIMITIVES: &[&str] = &[
    "inject::send_unicode",
    "inject::key_down_up",
    "inject::key_down",
    "inject::key_up",
    "inject::mouse_",
    "send_sequence",
    "WindowsInjector",
    "KeysMethod",
    "KeyPorts",
    "PlatformInject",
    "SendInput",
    "keybd_event",
    "dyn Injector",
    "impl Injector",
    "injector()",
];

#[test]
fn plugins_never_press_keys_themselves() {
    for (dir, _) in plugins() {
        let mut files = Vec::new();
        rust_files(&repo().join("plugins").join(&dir).join("src"), &mut files);
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for word in INPUT_PRIMITIVES {
                assert!(
                    !text.contains(word),
                    "{} 用了 {word}：往游戏里打字 / 按键只经宿主的“发到游戏”入口（ADR 041 D4，一把输入锁）",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn the_rule_catches_a_violation() {
    let bad: toml::Table = r#"
        [package]
        name = "kotone-plugin-bad"
        [dependencies]
        kotone-agent = { workspace = true }
        [target.'cfg(windows)'.dependencies]
        tauri = "2"
        renamed = { package = "kotone-ai", path = "x" }
    "#
    .parse()
    .unwrap();
    let deps = dependencies(&bad);
    assert!(deps.contains(&"kotone-agent".to_string()));
    assert!(deps.contains(&"tauri".to_string()));
    assert!(deps.contains(&"kotone-ai".to_string()), "改名的按真名");
}
