//! 插件的边界写成测试（ADR 038 D6、“怎么定的” 2026-11-24；软件哲学原则 13、16）：只写在文档里的规则会被悄悄违反。
//!
//! - 插件依赖插件契约、`kotone-core`、自己的第三方库；可以用系统适配层 `kotone-platform-windows` 里没有状态的系统调用，
//!   和 MCP 客户端 `kotone-mcp`（2026-11-25）；
//! - 不碰 Tauri、桌面端、她（`kotone-agent`、`kotone-ai`）、本体的其他部分（工具服务、识别、语音、文字识别……），
//!   也不依赖别的插件（插件之间不直接调用）；
//! - 全进程只有一份的东西（Esc 和呼叫键的低级钩子、输入闸门）只经宿主，插件的源码里不出现；
//! - 往游戏里打字、模拟按键鼠标只经宿主的“发到游戏”入口（ADR 041 D4：所有按键共用一把输入锁，插件直接调
//!   系统适配层的打字注入就绕开了它）。

use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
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
        let text = std::fs::read_to_string(&manifest).unwrap();
        let table: toml::Table = text.parse().unwrap();
        out.push((
            dir.file_name().unwrap().to_string_lossy().into_owned(),
            table,
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// 一个 Cargo.toml 里所有依赖的名字（普通、按平台、开发用的都算；`package = ` 改名的按真名）。
fn dependencies(table: &toml::Table) -> Vec<String> {
    fn names(deps: Option<&toml::Value>, out: &mut Vec<String>) {
        let Some(toml::Value::Table(deps)) = deps else {
            return;
        };
        for (name, spec) in deps {
            let real = spec.get("package").and_then(|p| p.as_str()).unwrap_or(name);
            out.push(real.to_string());
        }
    }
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

/// 本体里插件可以直接用的 crate。
const ALLOWED_CORE: &[&str] = &[
    "kotone-plugin-api",
    "kotone-core",
    "kotone-platform-windows",
    // MCP 客户端（2026-11-25，MCP 方案第 1 期）：只是一个协议客户端库，连接归调用方自己，不碰本体的状态
    // （窗口、全进程只有一份的钩子、停下琴音、免问），放在哪个进程都一样能用；英雄联盟插件经它连 OP.GG。
    "kotone-mcp",
    // 插件桥（ADR 065 / 068，第 4 步起）：新的插件契约。走桥的插件**只**依赖它（[`BRIDGE`]，下面的测试锁着）
    BRIDGE,
];

/// 插件桥的 crate：第 4 步起迁过来的插件只依赖它（锚点文件夹规矩 2、ADR 068），不碰本体。
const BRIDGE: &str = "kotone-plugin";

#[test]
fn plugins_depend_only_on_the_contract_core_and_stateless_system_calls() {
    let all = plugins();
    assert!(
        all.len() >= 4,
        "插件目录里应该有英雄联盟、游戏语音、音乐、同传……"
    );
    let plugin_crates: Vec<String> = all
        .iter()
        .filter_map(|(_, t)| t.get("package")?.get("name")?.as_str().map(str::to_string))
        .collect();
    for (dir, table) in &all {
        for dep in dependencies(table) {
            assert!(
                !dep.starts_with("tauri"),
                "插件 {dir} 依赖了 {dep}：插件不碰 Tauri（经宿主）"
            );
            assert!(
                !plugin_crates.contains(&dep),
                "插件 {dir} 依赖了别的插件 {dep}：插件之间不直接调用"
            );
            if dep.starts_with("kotone-") && !dep.starts_with("kotone-plugin-") {
                assert!(
                    ALLOWED_CORE.contains(&dep.as_str()),
                    "插件 {dir} 依赖了本体的 {dep}：只能用插件契约、kotone-core、系统适配层和 MCP 客户端（ADR 038 D6）"
                );
            }
        }
    }
}

/// 走插件桥的插件（第 4 步起，依赖 `kotone-plugin` 的；第一个是 ADR 069 的游戏库）只依赖插件桥：不依赖本体的任何 crate
/// （`kotone-core`、系统适配层、老的插件契约），平台的那一小段在自己的 `src/` 里用通用的第三方库（ADR 068“插件只依赖
/// kotone-plugin”）。
#[test]
fn bridge_plugins_depend_only_on_the_bridge() {
    let bridged: Vec<(String, Vec<String>)> = plugins()
        .into_iter()
        .map(|(dir, table)| (dir, dependencies(&table)))
        .filter(|(_, deps)| deps.iter().any(|d| d == BRIDGE))
        .collect();
    assert!(
        bridged.iter().any(|(dir, _)| dir == "game-library"),
        "游戏库走插件桥"
    );
    // 第 4 步 6a：同传也走插件桥（以前只依赖老插件契约，[`CONTRACT_ONLY`]）
    assert!(
        bridged.iter().any(|(dir, _)| dir == "interpreter"),
        "同传走插件桥"
    );
    for (dir, deps) in bridged {
        let transition = BRIDGE_TRANSITION
            .iter()
            .find(|(name, _)| *name == dir)
            .map_or(&[][..], |(_, deps)| *deps);
        for dep in deps {
            assert!(
                dep == BRIDGE || !dep.starts_with("kotone-") || transition.contains(&dep.as_str()),
                "插件 {dir} 走插件桥，却依赖了本体的 {dep}：只能依赖 {BRIDGE}"
            );
        }
    }
}

/// 过渡（第 4 步 8d-2a，ADR 068 英雄联盟上桥第 2 份）：英雄联盟写好了插件桥的入口，外壳 8d-2b 才切过来，这之间旧插件表的入口
/// （`plugins/lol/src/legacy.rs`）还在，所以还依赖旧契约、`kotone-core`、`kotone-mcp`（开发用）。只认这几个，8d-2b 删旧入口时
/// 删掉这条（不许加别的插件、别的依赖）。
const BRIDGE_TRANSITION: &[(&str, &[&str])] =
    &[("lol", &["kotone-plugin-api", "kotone-core", "kotone-mcp"])];

/// 只依赖插件契约的插件（2026-11-27）：ADR 043 D1“插件要用本体的东西……只能经过宿主（`Host`）”。别的插件还直接用着
/// `kotone-core`（日志、设置说明、语音输入的编排器……，ADR 038 D6 允许），这几个只依赖 `kotone-plugin-api`，不许倒回去
/// （B 轮同传为了记日志、在测试里查设置说明加过一次 `kotone-core`，改成了宿主记日志、宿主那边对所有插件查设置说明）。
/// 第 4 步 6a 同传搬上插件桥：契约换成插件桥 `kotone-plugin`（更严的那条在 [`bridge_plugins_depend_only_on_the_bridge`]），这里
/// 照旧不许它依赖本体的别的 crate。
const CONTRACT_ONLY: &[&str] = &["interpreter"];

#[test]
fn contract_only_plugins_depend_on_nothing_else_of_kotone() {
    let all = plugins();
    for name in CONTRACT_ONLY {
        let (_, table) = all
            .iter()
            .find(|(dir, _)| dir == name)
            .unwrap_or_else(|| panic!("没有插件 {name}"));
        for dep in dependencies(table) {
            assert!(
                !dep.starts_with("kotone-") || dep == "kotone-plugin-api" || dep == BRIDGE,
                "插件 {name} 依赖了 {dep}：它只用插件契约，本体的东西经宿主（ADR 043 D1）"
            );
        }
    }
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
