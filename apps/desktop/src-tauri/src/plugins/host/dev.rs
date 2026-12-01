//! 开发和测试时往插件桥的新宿主里装插件（ADR 065 第 4 期“在 Kotone 里跑通”）：**只在调试版里认**（`cfg(debug_assertions)`），
//! 正式版里这段代码不读任何东西，玩家看不到这些插件。
//!
//! 环境变量 [`ENV`]（`KOTONE_DEV_PLUGINS`）指向一份 JSON（路径都相对这份文件）：
//!
//! ```json
//! { "plugins": [
//!   { "dir": ".", "command": "../../../../target/debug/hello.exe", "args": [], "env": {} }
//! ] }
//! ```
//!
//! - `dir`：插件文件夹（里面有 `plugin.toml`）；
//! - `command` / `args`：独立进程（第三方那样，经标准输入输出）怎么起；`command` 相对这份文件找得到就用那个，找不到照原样
//!   （在 `PATH` 里找）；进程的工作目录是 `dir`；
//! - `env`：另给的环境变量（宿主只给白名单里的，见插件标准 5.2）。
//!
//! 仓库里 `crates/kotone-plugin/examples/hello/dev-plugins.json` 就是一份（装 `hello`），怎么用见 `docs/development.md`。
//!
//! 读配置的代码只编进调试版和测试（`cfg(any(debug_assertions, test))`）；正式版只有一个永远是空的 [`from_env`]。

#[cfg(any(debug_assertions, test))]
use std::collections::BTreeMap;
#[cfg(any(debug_assertions, test))]
use std::path::{Path, PathBuf};

use kotone_plugin::host::Launch;
use kotone_plugin::Manifest;
#[cfg(any(debug_assertions, test))]
use serde::Deserialize;

/// 指向开发配置的环境变量。
#[cfg(any(debug_assertions, test))]
pub const ENV: &str = "KOTONE_DEV_PLUGINS";

#[cfg(any(debug_assertions, test))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DevFile {
    #[serde(default)]
    plugins: Vec<DevPlugin>,
}

#[cfg(any(debug_assertions, test))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DevPlugin {
    dir: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[cfg(any(debug_assertions, test))]
/// 读一份开发配置：每个插件的清单和怎么起。有一个读不进来就整份报错（开发时早点看到）。
pub fn load(path: &Path) -> Result<Vec<(Manifest, Launch)>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("读不了开发配置 {}：{e}", path.display()))?;
    let file: DevFile = serde_json::from_str(&text)
        .map_err(|e| format!("开发配置 {} 写得不对：{e}", path.display()))?;
    let base = path.parent().unwrap_or(Path::new("."));
    file.plugins
        .into_iter()
        .map(|plugin| {
            let dir = base.join(&plugin.dir);
            let manifest_path = dir.join(kotone_plugin::MANIFEST_FILE);
            let manifest_text = std::fs::read_to_string(&manifest_path)
                .map_err(|e| format!("读不了 {}：{e}", manifest_path.display()))?;
            let manifest = Manifest::from_toml(&manifest_text)
                .map_err(|e| format!("{} 读不进来：{e}", manifest_path.display()))?;
            let local = base.join(&plugin.command);
            let command = if local.is_file() {
                dunce(local)
            } else {
                PathBuf::from(&plugin.command)
            };
            let launch = Launch::Stdio {
                command: command.to_string_lossy().into_owned(),
                args: plugin.args,
                env: plugin.env,
                cwd: Some(dunce(dir)),
            };
            Ok((manifest, launch))
        })
        .collect()
}

#[cfg(any(debug_assertions, test))]
/// 规范成绝对路径（`..` 去掉；拿不到就原样）。Windows 上不要 `\\?\` 前缀（有的程序不认）。
fn dunce(path: PathBuf) -> PathBuf {
    match path.canonicalize() {
        Ok(full) => {
            let text = full.to_string_lossy();
            match text.strip_prefix(r"\\?\") {
                Some(plain) => PathBuf::from(plain),
                None => full,
            }
        }
        Err(_) => path,
    }
}

/// 调试版：照 [`ENV`] 读开发配置（没设就没有）。读不进来写日志、一个都不装。正式版：永远没有。
pub fn from_env() -> Vec<(Manifest, Launch)> {
    #[cfg(debug_assertions)]
    {
        let Some(path) = std::env::var_os(ENV).filter(|p| !p.is_empty()) else {
            return Vec::new();
        };
        match load(Path::new(&path)) {
            Ok(plugins) => plugins,
            Err(why) => {
                kotone_core::log::log(&format!("插件桥：开发配置没读进来：{why}"));
                Vec::new()
            }
        }
    }
    #[cfg(not(debug_assertions))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    /// 仓库里给 hello 的那一份读得进来：清单是 hello 的，独立进程起 target/debug/hello.exe（**真的有这个文件**），工作目录
    /// 是它的文件夹。hello.exe 由 `cargo build -p hello` 编出（`cargo test --workspace` 编 hello 的测试时也会编它）。
    #[test]
    fn the_hello_dev_config_loads() {
        let path = repo().join("crates/kotone-plugin/examples/hello/dev-plugins.json");
        let plugins = load(&path).unwrap();
        assert_eq!(plugins.len(), 1);
        let (manifest, launch) = &plugins[0];
        assert_eq!(manifest.id, "hello");
        let Launch::Stdio { command, cwd, .. } = launch else {
            panic!("开发配置里的插件是独立进程（第三方那样）");
        };
        assert!(
            Path::new(command).is_file(),
            "开发配置里的命令 {command} 不存在：先 `cargo build -p hello`"
        );
        let command = command.replace('\\', "/");
        assert!(
            command.ends_with(&format!(
                "target/debug/hello{}",
                std::env::consts::EXE_SUFFIX
            )),
            "{command}"
        );
        assert!(cwd
            .as_ref()
            .unwrap()
            .join(kotone_plugin::MANIFEST_FILE)
            .is_file());
        assert!(!launch.builtin(), "开发配置装的插件按第三方算");
    }

    /// 在 Steam 插件的仓库里跑 cargo（它有自己的 target，不和这边抢锁）：`cargo <args[0]> --manifest-path … <其余>`。
    fn cargo_in(steam_repo: &Path, args: &[&str]) -> String {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = std::process::Command::new(cargo)
            .arg(args[0])
            .arg("--manifest-path")
            .arg(steam_repo.join("Cargo.toml"))
            .args(&args[1..])
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_TARGET_DIR")
            .output()
            .expect("起不来 cargo");
        assert!(
            out.status.success(),
            "cargo {args:?} 没成功：{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// 数据开关能开关的服务（别的照默认）。
    #[derive(Default)]
    struct Switch(std::sync::atomic::AtomicBool);

    impl kotone_plugin::host::Services for Switch {
        fn source_enabled(&self, _plugin: &str, _source: &str) -> bool {
            self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// ADR 065 验收“Steam 插件 0.2 版本：事件能触发自动化”：照 0.2 标准、不用 SDK 升级的 Steam 插件（单独的仓库）经开发配置
    /// 以第三方方式（独立进程）装进新宿主；它的事件由宿主照清单的 `[[watches]]` 定时调只读工具、变了替它发（第 5 期，插件自己
    /// 不轮询），结果写进它的状态快照；事件要的数据开关关着时宿主不收（默认关），玩家打开以后，事件过了宿主的检查（登记、
    /// Schema）上了总线，一条 `on.event` 的自动化被它触发。
    ///
    /// 要本机有那个仓库：设 `KOTONE_STEAM_PLUGIN_DIR` 指向它（`scripts/prepush.mjs` 在 `target/kotone-plugin-steam` 存在时
    /// 带上，`--ignored` 只跑这一条）。测试先在那个仓库里从源码编出 exe 和它的小命令 `fixture`；假 Steam 怎么造、怎么“玩一会儿”
    /// 都由那个小命令做，这边不碰 Steam 的文件（锚点文件夹规矩 3）。
    #[test]
    #[ignore = "需要 Steam 插件仓库（KOTONE_STEAM_PLUGIN_DIR）"]
    fn the_steam_plugin_on_0_2_triggers_an_automation() {
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use kotone_core::automation::triggers::{validate_trigger, Armed, EventTrigger, Triggers};
        use kotone_core::bus::{Bus, Filter};
        use kotone_core::catalog::{Caller, EventCatalog};
        use kotone_plugin::host::{HostConfig, PluginHost, Status};
        use serde_json::json;

        let steam_repo = PathBuf::from(
            std::env::var_os("KOTONE_STEAM_PLUGIN_DIR")
                .expect("要设 KOTONE_STEAM_PLUGIN_DIR（Steam 插件仓库的路径）"),
        );
        assert!(
            steam_repo.join("Cargo.toml").is_file(),
            "KOTONE_STEAM_PLUGIN_DIR={} 不是 Steam 插件的仓库",
            steam_repo.display()
        );
        // 从源码新编：插件的 exe 和造假 Steam 的小命令
        cargo_in(
            &steam_repo,
            &[
                "build",
                "--offline",
                "--quiet",
                "--bin",
                "kotone-plugin-steam",
                "--example",
                "fixture",
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("fake");
        let root_text = root.to_string_lossy().into_owned();
        let fixture = |what: &str| {
            cargo_in(
                &steam_repo,
                &[
                    "run",
                    "--offline",
                    "--quiet",
                    "--example",
                    "fixture",
                    "--",
                    what,
                    &root_text,
                ],
            )
        };
        // 造假 Steam，拿一份开发配置（插件文件夹 + 刚编的 exe + 指向假 Steam 的环境变量）
        let config = PathBuf::from(fixture("make"));
        let mut plugins = load(&config).unwrap();
        assert_eq!(plugins.len(), 1);
        let (manifest, launch) = plugins.remove(0);
        assert_eq!(manifest.id, "steam");
        assert_eq!(manifest.manifest_version, 2);
        let Launch::Stdio { command, .. } = &launch else {
            panic!("按第三方（独立进程）装");
        };
        assert!(Path::new(command).is_file(), "{command}");

        tauri::async_runtime::block_on(async move {
            let bus = Arc::new(Bus::default().checking_schema(true));
            // 事件要的数据开关先关着（清单里默认关）
            let switch = Arc::new(Switch::default());
            // 观察项（清单 `[[watches]]` 每 120 秒）由宿主替插件跑：测试里把宿主的“一秒”调成 10 毫秒
            let mut config = HostConfig::new(dir.path().join("home"), "0.2.0-test");
            config.limits.watch_second = Duration::from_millis(10);
            config.limits.watch_floor = Duration::from_millis(100);
            let host = PluginHost::new(config, switch.clone(), bus.clone());
            host.add(manifest, launch).unwrap();
            let mut catalog = EventCatalog::generic();
            for entry in host.catalog_entries() {
                catalog.add(entry).unwrap();
            }
            // 玩家写的一条自动化：“玩了一个 Steam 游戏的时候”
            let trigger: EventTrigger =
                serde_json::from_value(json!({"event": ["steam.recently_played"]})).unwrap();
            let trigger = validate_trigger(&trigger, &catalog).unwrap();
            let catalog = Arc::new(catalog);
            let lookup = catalog.clone();
            bus.set_lookup(Arc::new(move |kind: &str| lookup.info(kind)));
            // 自动化的 `on` 收能触发自动化的事（同 `automation/on_event.rs` 的订阅）
            let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
            let _tap = bus.tap(
                Filter::triggerable(),
                Box::new(move |event| {
                    let _ = tx.send(event.clone());
                }),
            );
            // 一直开着：起来以后观察项先记底，结果写进状态
            let _games = host.start(Vec::new).await;
            assert_eq!(host.status("steam").unwrap().status, Status::Running);
            let start = Instant::now();
            while host.state_of("steam").is_none() {
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "{:?}",
                    host.status("steam")
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                host.state_of("steam").unwrap()[kotone_plugin::host::WATCH_STATE_KEY]
                    ["steam.recently_played"]
                    .is_object(),
                "观察项的结果写进状态"
            );

            // 开关关着时玩了一会儿：宿主照观察项查到变了，但数据开关关着不发（source_off），总线上什么都没有
            fixture("play");
            assert!(
                tokio::time::timeout(Duration::from_secs(3), seen.recv())
                    .await
                    .is_err(),
                "数据开关关着不该上总线"
            );
            // 玩家打开开关，又玩了一会儿
            switch.0.store(true, Ordering::SeqCst);
            fixture("play");
            let event = tokio::time::timeout(Duration::from_secs(20), seen.recv())
                .await
                .ok()
                .flatten()
                .expect("总线上收到 steam.recently_played");
            assert_eq!(event.kind, "steam.recently_played");
            assert_eq!(event.source, Caller::plugin("steam"));
            // 第三方插件的事件交给伙伴时当数据（不可信）
            assert!(catalog.info("steam.recently_played").unwrap().untrusted);
            let armed = [Armed {
                id: "steam-played",
                trigger: &trigger,
            }];
            let fired = Triggers::default().on_event(&armed, &event, 1);
            assert_eq!(fired.len(), 1, "自动化被触发");
            assert_eq!(fired[0].automation, "steam-played");
            host.shutdown().await;
        });
    }

    /// 065 第 5 期审查：Steam 插件 0.2 照玩家的 `mcp.json` 一项进来（不经开发配置）：第一次连上读到 0.2 清单、换成完整走桥；
    /// 它的数据开关（`activity`，默认关）带进插件卡片（玩家能打开）；信任以后宿主照它的 `[[watches]]` 查，开关打开以后玩了一会儿，
    /// 事件上了总线、触发了自动化。
    #[test]
    #[ignore = "需要 Steam 插件仓库（KOTONE_STEAM_PLUGIN_DIR）"]
    fn the_steam_plugin_on_0_2_from_mcp_json_triggers_an_automation() {
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use kotone_core::automation::triggers::{validate_trigger, Armed, EventTrigger, Triggers};
        use kotone_core::bus::{Bus, Filter};
        use kotone_core::catalog::{Caller, EventCatalog};
        use kotone_plugin::host::third_party::{Kind, Server, ServerSpec};
        use kotone_plugin::host::{HostConfig, PluginHost};
        use kotone_plugin_api::Plugin;
        use serde_json::{json, Value};

        let steam_repo = PathBuf::from(
            std::env::var_os("KOTONE_STEAM_PLUGIN_DIR")
                .expect("要设 KOTONE_STEAM_PLUGIN_DIR（Steam 插件仓库的路径）"),
        );
        cargo_in(
            &steam_repo,
            &[
                "build",
                "--offline",
                "--quiet",
                "--bin",
                "kotone-plugin-steam",
                "--example",
                "fixture",
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("fake");
        let root_text = root.to_string_lossy().into_owned();
        let fixture = |what: &str| {
            cargo_in(
                &steam_repo,
                &[
                    "run",
                    "--offline",
                    "--quiet",
                    "--example",
                    "fixture",
                    "--",
                    what,
                    &root_text,
                ],
            )
        };
        // 开发配置只拿来借它的命令和假 Steam 的环境变量：照 mcp.json 的写法起
        let made: Value =
            serde_json::from_str(&std::fs::read_to_string(fixture("make")).unwrap()).unwrap();
        let entry = &made["plugins"][0];
        let spec =
            ServerSpec::parse(&json!({"command": entry["command"], "env": entry["env"]})).unwrap();

        tauri::async_runtime::block_on(async move {
            let bus = Arc::new(Bus::default().checking_schema(true));
            let switch = Arc::new(Switch::default());
            let mut config = HostConfig::new(dir.path().join("home"), "0.2.0-test");
            config.limits.watch_second = Duration::from_millis(10);
            config.limits.watch_floor = Duration::from_millis(100);
            config.limits.startup = Duration::from_secs(30);
            let host = PluginHost::new(config, switch.clone(), bus.clone());
            let lookup = host.clone();
            bus.set_lookup(Arc::new(move |kind: &str| {
                let mut catalog = EventCatalog::generic();
                for entry in lookup.catalog_entries() {
                    let _ = catalog.add(entry);
                }
                catalog.info(kind)
            }));
            let server = Server::attach(&host, "steam", Ok(spec), Arc::new(|_: &str| None));
            server.set_trusted(true);
            server.connect(false).await.unwrap();
            let start = Instant::now();
            while server.kind() != Kind::Bridge || host.state_of("steam").is_none() {
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "{:?}",
                    server.error()
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            // 数据开关带进插件卡片（默认关）
            let plugin = super::super::third_party::RemotePlugin::new("steam", server.clone());
            let source = plugin
                .manifest()
                .sources
                .iter()
                .find(|s| s.id == "activity")
                .cloned()
                .expect("卡片上有数据开关 activity");
            assert!(!source.enabled_by_default);
            let mut catalog = EventCatalog::generic();
            for entry in host.catalog_entries() {
                catalog.add(entry).unwrap();
            }
            let trigger: EventTrigger =
                serde_json::from_value(json!({"event": ["steam.recently_played"]})).unwrap();
            let trigger = validate_trigger(&trigger, &catalog).unwrap();
            let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
            let _tap = bus.tap(
                Filter::triggerable(),
                Box::new(move |event| {
                    let _ = tx.send(event.clone());
                }),
            );
            // 玩家打开开关，玩了一会儿
            switch.0.store(true, Ordering::SeqCst);
            fixture("play");
            let event = tokio::time::timeout(Duration::from_secs(30), seen.recv())
                .await
                .ok()
                .flatten()
                .expect("总线上收到 steam.recently_played");
            assert_eq!(event.kind, "steam.recently_played");
            assert_eq!(event.source, Caller::plugin("steam"));
            let armed = [Armed {
                id: "steam-played",
                trigger: &trigger,
            }];
            assert_eq!(Triggers::default().on_event(&armed, &event, 1).len(), 1);
            host.shutdown().await;
        });
    }

    /// ADR 065 验收“Steam 插件 0.1 版本：工具能用，插件页提示升级”：Steam 插件 `main` 分支那一版（fe30159，插件标准 0.1，
    /// 单独的 worktree：`KOTONE_STEAM_PLUGIN_01_DIR`，`scripts/prepush.mjs` 在 `target/tmp/steam-0.1` 建好、带上）照玩家的
    /// `mcp.json` 一项以第三方方式起：认出是 0.1（插件页 `needsUpgrade`），工具名和 0.2 版一样（玩家存的自动化不用改）、
    /// 调得通，事件不进目录。假 Steam 由 0.2 仓库的小命令 `fixture` 造（同一份编出来的数据，这边不碰 Steam 的文件）。
    #[test]
    #[ignore = "需要 Steam 插件两个版本的仓库（KOTONE_STEAM_PLUGIN_DIR、KOTONE_STEAM_PLUGIN_01_DIR）"]
    fn the_steam_plugin_on_0_1_keeps_its_tools_and_is_told_to_upgrade() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use kotone_plugin::host::third_party::{Kind, Server, ServerSpec};
        use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
        use kotone_plugin_api::Plugin;
        use serde_json::{json, Value};

        let repo = |var: &str| {
            let path = PathBuf::from(
                std::env::var_os(var)
                    .unwrap_or_else(|| panic!("要设 {var}（Steam 插件仓库的路径）")),
            );
            assert!(
                path.join("Cargo.toml").is_file(),
                "{var}={} 不是 Steam 插件的仓库",
                path.display()
            );
            path
        };
        let current = repo("KOTONE_STEAM_PLUGIN_DIR");
        let old = repo("KOTONE_STEAM_PLUGIN_01_DIR");
        assert!(
            !old.join("plugin.toml").is_file(),
            "KOTONE_STEAM_PLUGIN_01_DIR 要是 0.1 那一版（没有 plugin.toml）"
        );
        cargo_in(
            &old,
            &[
                "build",
                "--offline",
                "--quiet",
                "--bin",
                "kotone-plugin-steam",
            ],
        );
        cargo_in(
            &current,
            &[
                "build",
                "--offline",
                "--quiet",
                "--bin",
                "kotone-plugin-steam",
                "--example",
                "fixture",
            ],
        );
        let exe = old.join("target").join("debug").join(format!(
            "kotone-plugin-steam{}",
            std::env::consts::EXE_SUFFIX
        ));
        assert!(exe.is_file(), "{}", exe.display());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("fake");
        let made = cargo_in(
            &current,
            &[
                "run",
                "--offline",
                "--quiet",
                "--example",
                "fixture",
                "--",
                "make",
                &root.to_string_lossy(),
            ],
        );
        // 0.2 仓库的开发配置里有指向假 Steam 的环境变量：0.1 的 exe 照样认 STEAM_DIR
        let config: Value = serde_json::from_str(&std::fs::read_to_string(made).unwrap()).unwrap();
        let env = config["plugins"][0]["env"].clone();
        assert!(env["STEAM_DIR"].is_string());
        let spec =
            ServerSpec::parse(&json!({"command": exe.to_string_lossy(), "env": env})).unwrap();
        let tool_names_on_0_2: Vec<String> = kotone_plugin::Manifest::from_toml(
            &std::fs::read_to_string(current.join("plugin.toml")).unwrap(),
        )
        .unwrap()
        .tools
        .into_iter()
        .map(|t| t.name)
        .collect();

        tauri::async_runtime::block_on(async move {
            let host = PluginHost::new(
                HostConfig::new(dir.path().join("home"), "0.2.0-test"),
                Arc::new(NoServices),
                Arc::new(kotone_core::bus::Bus::default()),
            );
            let server = Server::attach(&host, "steam", Ok(spec), Arc::new(|_: &str| None));
            server.connect(false).await.unwrap();
            let start = Instant::now();
            while server.kind() != Kind::Legacy {
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "{:?}",
                    server.error()
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let plugin = super::super::third_party::RemotePlugin::new("steam", server.clone());
            // 插件页提示升级
            let card = super::super::third_party::describe(&plugin);
            assert_eq!(card["needsUpgrade"], true, "{card}");
            assert_eq!(card["kotoneManifest"]["needsUpgrade"], true);
            assert_eq!(
                card["kotoneManifest"]["manifest"]["events"],
                json!([]),
                "事件不加载"
            );
            let legacy: Vec<&str> = card["kotoneManifest"]["legacyEvents"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|e| e["name"].as_str())
                .collect();
            assert_eq!(legacy, ["recently_played", "achievement_unlocked"]);
            // 工具能用：名字和 0.2 版的一样
            let mut names: Vec<String> = plugin.tools().into_iter().map(|t| t.name).collect();
            names.sort();
            let mut want = tool_names_on_0_2.clone();
            want.sort();
            assert_eq!(names, want, "升级前后工具名一样，玩家存的自动化不用改");
            let result = server
                .call("steam.recent", &json!({"limit": 1}))
                .await
                .unwrap();
            assert_eq!(result.structured_content.as_ref().unwrap()["name"], "Hades");
            assert!(host.catalog_entries().is_empty(), "0.1 的事件不进目录");
            host.shutdown().await;
        });
    }

    #[test]
    fn a_broken_dev_config_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dev.json");
        std::fs::write(&path, r#"{"plugins": [{"dir": "nope", "command": "x"}]}"#).unwrap();
        let error = |path: &Path| load(path).expect_err("读不进来");
        assert!(error(&path).contains("plugin.toml"));
        std::fs::write(&path, r#"{"plugins": [{"dir": ".", "cmd": "x"}]}"#).unwrap();
        assert!(error(&path).contains("写得不对"));
    }
}
