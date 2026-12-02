//! 内置插件带的自动化（ADR 050 第 6 条的实现情况）。ADR 067 第 5 期起不再是清单里的 `[[automations]]`（外壳转成本体的内置自动化
//! 装进玩家库），而是插件的 `automations/<名字>.luau`（插件桥 3b 的说明块格式），编译进插件交给宿主
//! （[`kotone_plugin_api::Plugin::automations`]），外壳照插件桥那一套读（[`super::bundled::load_builtin`]）、记成实例。
//!
//! - `builtin_automations_are_parsed_and_checked`：以前测清单 `[[automations]]` 读得出参数、程序、触发，查 id、触发的范围、游戏、
//!   拼错的字段、重名；现在测同样的规矩落在 `.luau` 上（id 的写法换成插件桥的：和文件名同名；不写 `default_enabled` = 关，这是
//!   插件桥的规矩，英雄联盟的两条都明写了）。清单里再写 `[[automations]]` 读不进来。
//! - `every_builtin_plugin_automation_converts`：所有内置插件带的每一条都读得进来（写错了在测试里抓到），读不进来的写明哪个插件、
//!   哪个文件。

use std::sync::Arc;

use kotone_core::settings::Settings;
use kotone_plugin_api::{Manifest, Plugin};
use serde_json::Value;

use super::bundled::{builtin_bundles, load_builtin};

const SAMPLE: &str = r#"
id = "lol"
name = "英雄联盟"
description = "这局和任何玩家的战绩"
games = ["lol"]
adapter = "lol"

[[sources]]
id = "client"
name = "读客户端数据"
risk = "国服可能违反用户协议"

[[sources]]
id = "stats"
name = "用网上的统计"
enabled_by_default = false

[[pages]]
uri = "ui://kotone/lol/match"
title = "这局"
needs = ["client"]

[[events]]
type = "lol.done"
label = "这局完了"
data.win = "赢没赢"

[agent]
overview = "英雄联盟里查战绩"
rule = "- 英雄联盟：……"
"#;

/// 一个只有清单和自带自动化的内置插件（照旧插件表里的样子交给外壳）。
struct Sample {
    manifest: Manifest,
    files: &'static [(&'static str, &'static str)],
}

impl Plugin for Sample {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn tools(&self) -> Vec<kotone_plugin_api::ToolSpec> {
        Vec::new()
    }

    fn call<'a>(
        &'a self,
        _host: Arc<dyn kotone_plugin_api::Host>,
        tool: &'a str,
        _arguments: &'a Value,
    ) -> kotone_plugin_api::BoxFuture<'a, Result<kotone_plugin_api::ToolResult, String>> {
        Box::pin(async move { Err(format!("没有 {tool}")) })
    }

    fn automations(&self) -> &'static [(&'static str, &'static str)] {
        self.files
    }
}

fn sample(files: Vec<(String, String)>) -> Arc<dyn Plugin> {
    let files: Vec<(&'static str, &'static str)> = files
        .into_iter()
        .map(|(stem, text)| (&*stem.leak(), &*text.leak()))
        .collect();
    Arc::new(Sample {
        manifest: Manifest::parse(SAMPLE).unwrap(),
        files: files.leak(),
    })
}

fn events(manifest: &Manifest) -> kotone_core::catalog::EventCatalog {
    kotone_plugin_api::event_catalog([manifest], &Settings::default())
}

/// 内置插件带的自动化（以前清单 `[[automations]]`，现在 `automations/<名字>.luau`）：读得出参数、程序、触发；不发给界面（清单里
/// 没有这一项）；id 要和文件名同名、写法对，要有名字和程序，触发只写 `game.*` 和自己的事、游戏是自己挂的，拼错的字段拒，重名的
/// 只认第一条。
#[test]
fn builtin_automations_are_parsed_and_checked() {
    let automation = |id: &str, extra: &str, on: &str| {
        format!(
            "--[[kotone\nid = \"{id}\"\nname = \"示例\"\n{extra}{on}\n\
             [[params]]\nid = \"win\"\ntype = \"boolean\"\nlabel = \"赢没赢\"\ndescription = \"这局赢没赢\"\ndefault = false\n]]\nask(\"x\")\n"
        )
    };
    let on = "on = { event = [\"lol.done\"], game = \"lol\" }\n";
    let manifest = Manifest::parse(SAMPLE).unwrap();
    let events = events(&manifest);
    let a = load_builtin(&manifest, "cheer", &automation("cheer", "", on), &events).unwrap();
    assert_eq!(a.id, "cheer");
    assert_eq!(a.body.trim(), "ask(\"x\")");
    assert_eq!(a.params[0].short(), "win");
    assert_eq!(a.params[0].default, Some(Value::Bool(false)));
    let trigger = a.on.as_ref().unwrap().as_event().unwrap();
    assert_eq!(trigger.event, ["lol.done"]);
    assert!(
        !a.default_enabled,
        "不写 default_enabled = 关（插件桥的规矩）"
    );
    let on_by_default = load_builtin(
        &manifest,
        "cheer",
        &automation("cheer", "default_enabled = true\n", on),
        &events,
    )
    .unwrap();
    assert!(on_by_default.default_enabled);
    assert!(load_builtin(
        &manifest,
        "cheer",
        &automation("cheer", "", "on = { event = [\"game.match_ended\"] }\n"),
        &events,
    )
    .is_ok());
    // 不发给界面：清单里没有这一项，写了读不进来
    assert!(serde_json::to_value(&manifest)
        .unwrap()
        .get("automations")
        .is_none());
    assert!(Manifest::parse(&format!(
        "{SAMPLE}\n[[automations]]\nid = \"builtin-lol-cheer\"\nname = \"示例\"\nsource = \"ask('x')\"\n"
    ))
    .is_err());
    for (stem, text) in [
        ("cheer", automation("lol-cheer", "", on)),
        ("cheer", automation("Cheer", "", on)),
        ("cheer", automation("", "", on)),
        (
            "cheer",
            automation("cheer", "", "on = { event = [\"cs2.round\"] }\n"),
        ),
        (
            "cheer",
            automation(
                "cheer",
                "",
                "on = { event = [\"lol.done\"], game = \"cs2\" }\n",
            ),
        ),
        ("cheer", automation("cheer", "colour = \"red\"\n", on)),
        (
            "cheer",
            automation(
                "cheer",
                "",
                "on = { event = [\"lol.done\"], once = true }\n",
            ),
        ),
        // 目录里没有的事
        (
            "cheer",
            automation("cheer", "", "on = { event = [\"lol.nothing\"] }\n"),
        ),
        (
            "cheer",
            automation("cheer", "", on).replace("name = \"示例\"\n", ""),
        ),
        (
            "cheer",
            automation("cheer", "", on).replace("ask(\"x\")\n", ""),
        ),
    ] {
        let error = load_builtin(&manifest, stem, &text, &events).unwrap_err();
        assert!(
            error.contains("lol") && error.contains("automations/cheer.luau"),
            "{error}"
        );
    }
    // 重名（同一个文件名交了两次）：只认第一条；读不进来的那条跳过，别的照收
    let plugin = sample(vec![
        ("cheer".into(), automation("cheer", "", on)),
        (
            "cheer".into(),
            automation("cheer", "", on).replace("示例", "又一个"),
        ),
        ("bad".into(), automation("bad", "colour = \"red\"\n", on)),
    ]);
    let bundles = builtin_bundles(&[plugin], &Settings::default(), &events);
    assert_eq!(bundles.len(), 1);
    let names: Vec<&str> = bundles[0]
        .automations
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, ["示例"]);
}

/// 所有内置插件带的自动化（`automations/*.luau`）都读得进来（写错了要在这里抓到，不等玩家启动时才在日志里看到），插件开着、关着都
/// 一样（关着的标“插件关着”，不跑）。英雄联盟至少有两条（进加载界面播报突破口、这局打得特别好或特别差时她说几句）。
#[test]
fn every_builtin_plugin_automation_converts() {
    let registry = crate::plugins::plugins::registry();
    let mut total = 0;
    for off in [false, true] {
        let mut settings = Settings::default();
        for plugin in registry {
            settings
                .plugins
                .entry(plugin.manifest().id.clone())
                .or_default()
                .enabled = Some(!off);
        }
        let events = crate::plugins::game_library::games::event_catalog(&settings);
        let bundles = builtin_bundles(registry, &settings, &events);
        total = 0;
        for plugin in registry {
            let files = plugin.automations();
            let id = &plugin.manifest().id;
            for (stem, text) in files {
                load_builtin(plugin.manifest(), stem, text, &events)
                    .unwrap_or_else(|e| panic!("{e}"));
            }
            if files.is_empty() {
                assert!(bundles.iter().all(|b| &b.plugin != id), "{id}");
                continue;
            }
            let bundle = bundles.iter().find(|b| &b.plugin == id).unwrap();
            assert_eq!(bundle.automations.len(), files.len(), "{id}");
            assert_eq!(bundle.blocked.is_some(), off, "{id}");
            total += files.len();
        }
    }
    assert!(total >= 2, "英雄联盟带着两条自动化");
    // 读不进来的写明哪个插件、哪个文件
    let lol = registry.iter().find(|p| p.manifest().id == "lol").unwrap();
    let error = load_builtin(
        lol.manifest(),
        "x",
        "--[[kotone\nid = \"x\"\nname = \"x\"\ncolour = \"red\"\n]]\nsay('x')\n",
        &kotone_core::catalog::EventCatalog::generic(),
    )
    .unwrap_err();
    assert!(
        error.contains("lol") && error.contains("automations/x.luau"),
        "{error}"
    );
}
