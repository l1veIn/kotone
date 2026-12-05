//! 内置插件带的自动化（ADR 050 第 6 条的实现情况）。ADR 067 第 5 期起不再是清单里的 `[[automations]]`（外壳转成本体的内置自动化
//! 装进玩家库），而是插件的 `automations/<名字>.luau`（插件桥 3b 的说明块格式），编进插件交给插件桥的宿主，外壳照插件桥那一套读
//! （[`super::bundled::read_files`]）、记成实例。
//!
//! - `builtin_automations_are_parsed_and_checked`：以前测清单 `[[automations]]` 读得出参数、程序、触发，查 id、触发的范围、游戏、
//!   拼错的字段、重名；ADR 067 第 5 期起测同样的规矩落在 `.luau` 上、经旧插件表那条路（`load_builtin`，拿一个旧插件表样子的替身
//!   `Sample`）读。第 9c 期（ADR 068 收尾）旧插件表和那条路删了，改成照插件桥那条路读（假的 0.2 清单）：两条路共用的规矩（参数、
//!   程序、触发按事件目录查、id 和文件名同名、写法、拼错的字段、缺名字、缺程序；读不进来的那条跳过、别的照收）照旧查；只有旧那条路
//!   才有的三条（触发只能是 `game.*` 或自己登记的、`game` 要写在旧清单的 `games` 里、同一个文件名交两次只认第一条）跟着删——插件桥
//!   这边触发的事要在合并后的事件目录里（目录只收清单登记的），文件名在插件的文件夹里不会重。
//! - `every_builtin_plugin_automation_converts`：所有内置插件带的每一条都读得进来（写错了在测试里抓到），读不进来的写明哪个插件、
//!   哪个文件。

use kotone_core::settings::Settings;
use serde_json::Value;

use super::bundled::read_files;

/// 一个带“这局完了”事件的假的 0.2 清单（照内置插件的样子）。
const MANIFEST: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "lol"
name = "英雄联盟"
version = "0.2.0"

[[events]]
name = "lol.done"
label = "这局完了"
schema = { type = "object", properties = { win = { type = "boolean", description = "赢没赢" } } }
"#;

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(MANIFEST).unwrap()
}

/// 本体的事件加上这个清单登记的。
fn events(manifest: &kotone_plugin::Manifest) -> kotone_core::catalog::EventCatalog {
    let mut catalog = kotone_core::catalog::EventCatalog::generic();
    for entry in kotone_plugin::host::catalog_entries(manifest, true) {
        catalog.add(entry).unwrap();
    }
    catalog
}

/// 读一个文件：读进来的那一条（读不进来是 None，原因写进日志）。
fn read_one(
    manifest: &kotone_plugin::Manifest,
    events: &kotone_core::catalog::EventCatalog,
    stem: &str,
    text: &str,
) -> Option<kotone_script::bundled::Bundled> {
    read_files(manifest, [(stem.to_string(), Ok(text.to_string()))], events)
        .into_iter()
        .next()
}

/// 内置插件带的自动化（以前清单 `[[automations]]`，现在 `automations/<名字>.luau`）：读得出参数、程序、触发；id 要和文件名同名、
/// 写法对，要有名字和程序，触发的事要在事件目录里，拼错的字段拒；读不进来的那条跳过、别的照收。
#[test]
fn builtin_automations_are_parsed_and_checked() {
    let automation = |id: &str, extra: &str, on: &str| {
        format!(
            "--[[kotone\nid = \"{id}\"\nname = \"示例\"\n{extra}{on}\n\
             [[params]]\nid = \"win\"\ntype = \"boolean\"\nlabel = \"赢没赢\"\ndescription = \"这局赢没赢\"\ndefault = false\n]]\nask(\"x\")\n"
        )
    };
    let on = "on = { event = [\"lol.done\"] }\n";
    let manifest = manifest();
    let events = events(&manifest);
    let a = read_one(&manifest, &events, "cheer", &automation("cheer", "", on)).unwrap();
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
    let on_by_default = read_one(
        &manifest,
        &events,
        "cheer",
        &automation("cheer", "default_enabled = true\n", on),
    )
    .unwrap();
    assert!(on_by_default.default_enabled);
    assert!(read_one(
        &manifest,
        &events,
        "cheer",
        &automation("cheer", "", "on = { event = [\"game.match_ended\"] }\n"),
    )
    .is_some());
    for (stem, text) in [
        ("cheer", automation("lol-cheer", "", on)),
        ("cheer", automation("Cheer", "", on)),
        ("cheer", automation("", "", on)),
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
            automation("cheer", "", "on = { event = [\"cs2.round\"] }\n"),
        ),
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
        assert!(
            read_one(&manifest, &events, stem, &text).is_none(),
            "{text}"
        );
    }
    // 读不进来的那条跳过，别的照收
    let read = read_files(
        &manifest,
        [
            ("cheer".to_string(), Ok(automation("cheer", "", on))),
            (
                "bad".to_string(),
                Ok(automation("bad", "colour = \"red\"\n", on)),
            ),
            ("gone".to_string(), Err("读不了".to_string())),
        ],
        &events,
    );
    let names: Vec<&str> = read.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["示例"]);
}

/// 所有内置插件带的自动化（`automations/*.luau`）都读得进来（写错了要在这里抓到，不等玩家启动时才在日志里看到），插件开着、关着都
/// 一样（关着的标“插件关着”，不跑）。英雄联盟至少有两条（进加载界面播报突破口、这局打得特别好或特别差时她说几句）。
///
/// 第 4 步 8d-2b：英雄联盟搬上插件桥，旧插件表空了。这里改查走插件桥的内置插件（`BUILTINS`）：启动早期不经宿主读的那一份
/// （[`super::bundled::builtin_bridge_bundles`]，以前本体内置的自动化处理一次时用）和宿主里读的那一份（照启动时那样装上，
/// [`super::bundled::tests::builtin_host`]）一条不少。读不进来的那一条跳过（原因写明哪个插件、哪个文件，写进日志），由上面那条
/// 查着（以前这里拿英雄联盟的旧清单再查一遍同一句）。
#[test]
fn every_builtin_plugin_automation_converts() {
    let builtins = crate::plugins::host::builtin::BUILTINS;
    let mut total = 0;
    for off in [false, true] {
        let mut settings = Settings::default();
        for b in builtins {
            let id = kotone_plugin::Manifest::from_toml(b.manifest).unwrap().id;
            settings.plugins.entry(id).or_default().enabled = Some(!off);
        }
        let bundles = super::bundled::builtin_bridge_bundles(&settings);
        let in_host = super::bundled::tests::builtin_bundles_for(
            &settings,
            &kotone_core::permissions::Table::default(),
        );
        total = 0;
        for b in builtins {
            let id = kotone_plugin::Manifest::from_toml(b.manifest).unwrap().id;
            let files = b.automations;
            if files.is_empty() {
                assert!(bundles.iter().all(|x| x.plugin != id), "{id}");
                continue;
            }
            let bundle = bundles.iter().find(|x| x.plugin == id).unwrap();
            assert_eq!(bundle.automations.len(), files.len(), "{id}");
            assert_eq!(bundle.blocked.is_some(), off, "{id}");
            let hosted = in_host.iter().find(|x| x.plugin == id).unwrap();
            assert_eq!(hosted.automations.len(), files.len(), "{id}（宿主里）");
            total += files.len();
        }
    }
    assert!(total >= 2, "英雄联盟带着两条自动化");
}
