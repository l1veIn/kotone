//! 内置插件清单里的 `[[automations]]`（ADR 067 第 1 期审查后）：插件契约（`kotone-plugin-api`）不再依赖自动化的 crate，把每条读成
//! 不透明的值；外壳装的时候转成 `kotone_script::library::BuiltinAutomation`（[`super::builtin_automation`]）。
//!
//! - `builtin_automations_are_parsed_and_checked` 从插件契约的测试原样搬来（测试名和断言不变）：字段的样子（拼错的字段、参数、
//!   触发）现在是外壳转的时候查，所以这里的 [`Manifest`] 是“外壳读一份内置插件清单”的样子——契约的 `Manifest::parse`，再转
//!   `[[automations]]`；`SAMPLE` 照契约测试里那一份抄过来。
//! - 新加 `every_builtin_plugin_automation_converts`：所有内置插件清单里的每一条都转得过（写错了在测试里抓到）。

use kotone_script::library::BuiltinAutomation;
use serde_json::Value;

/// 外壳读一份内置插件清单：插件契约查清单（`kotone_plugin_api::Manifest::parse`），再把 `[[automations]]` 每条转成自动化库的
/// 类型（[`super::builtin_automations`]，转不过就整份不收，和以前契约里直接读成这个类型时一样）。发给界面的样子照契约那一份。
struct Manifest {
    inner: kotone_plugin_api::Manifest,
    automations: Vec<BuiltinAutomation>,
}

impl Manifest {
    fn parse(text: &str) -> Result<Self, String> {
        let inner = kotone_plugin_api::Manifest::parse(text)?;
        let automations = super::builtin_automations(&inner)?;
        Ok(Self { inner, automations })
    }
}

impl serde::Serialize for Manifest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.inner.serialize(serializer)
    }
}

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

[agent]
overview = "英雄联盟里查战绩"
rule = "- 英雄联盟：……"
"#;

/// 内置自动化（`[[automations]]`，ADR 050 第 6 条的实现情况）：读得出参数、程序、触发（不写 enabled = 开）；不发给界面；
/// id 要以 `builtin-<插件 id>-` 开头、不重名，要有名字和程序，触发只写 `game.*` 和自己的事、游戏是自己挂的，拼错的字段拒。
#[test]
fn builtin_automations_are_parsed_and_checked() {
    let automation = |id: &str, extra: &str, on: &str| {
        format!(
            "{SAMPLE}\n[[automations]]\nid = \"{id}\"\nname = \"示例\"\nsource = '''\nask(\"x\")\n'''\n{extra}{on}\n\
             [[automations.params]]\nname = \"win\"\ntype = \"boolean\"\ndefault = false\n"
        )
    };
    let on = "on = { event = [\"lol.done\"], game = \"lol\" }\n";
    let m = Manifest::parse(&automation("builtin-lol-cheer", "", on)).unwrap();
    let a = &m.automations[0];
    assert_eq!(a.id, "builtin-lol-cheer");
    assert_eq!(a.source.trim(), "ask(\"x\")");
    assert_eq!(a.params[0].name, "win");
    assert_eq!(a.params[0].default, Some(Value::Bool(false)));
    let trigger = a.on.as_ref().unwrap();
    assert_eq!(trigger.event, ["lol.done"]);
    assert!(trigger.enabled, "不写 enabled = 开");
    assert!(serde_json::to_value(&m)
        .unwrap()
        .get("automations")
        .is_none());
    let off = Manifest::parse(&automation(
        "builtin-lol-cheer",
        "",
        "on = { event = [\"game.match_ended\"], enabled = false }\n",
    ))
    .unwrap();
    assert!(!off.automations[0].on.as_ref().unwrap().enabled);
    assert!(Manifest::parse(SAMPLE).unwrap().automations.is_empty());
    for text in [
        automation("lol-cheer", "", on),
        automation("builtin-cs2-cheer", "", on),
        automation("builtin-lol-", "", on),
        automation("builtin-lol-Cheer", "", on),
        automation("builtin-lol-cheer", "", "on = { event = [\"cs2.round\"] }\n"),
        automation(
            "builtin-lol-cheer",
            "",
            "on = { event = [\"lol.x\"], game = \"cs2\" }\n",
        ),
        automation("builtin-lol-cheer", "colour = \"red\"\n", on),
        automation(
            "builtin-lol-cheer",
            "",
            "on = { event = [\"lol.x\"], once = true }\n",
        ),
        format!(
            "{}\n[[automations]]\nid = \"builtin-lol-cheer\"\nname = \"又一个\"\nsource = \"ask('y')\"\n",
            automation("builtin-lol-cheer", "", on)
        ),
    ] {
        assert!(Manifest::parse(&text).is_err(), "{text}");
    }
}

/// 所有内置插件清单里的 `[[automations]]` 都转得成自动化库的 `BuiltinAutomation`（ADR 067 第 1 期审查后：契约只读成不透明的值，
/// 写错了要在这里抓到，不等玩家启动时才在日志里看到）。英雄联盟至少有一条（对局结束的夸夸）。
#[test]
fn every_builtin_plugin_automation_converts() {
    let mut total = 0;
    for plugin in crate::plugins::plugins::registry() {
        let manifest = plugin.manifest();
        let converted = super::builtin_automations(manifest).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            converted.len(),
            manifest.automations.len(),
            "{}",
            manifest.id
        );
        total += converted.len();
    }
    assert!(total >= 1, "英雄联盟的清单里有内置自动化");
    // 转不过的写明哪个插件、哪一条
    let bad = serde_json::json!({"id": "builtin-lol-x", "name": "x", "source": "say('x')", "colour": "red"});
    let error = super::builtin_automation("lol", &bad).unwrap_err();
    assert!(
        error.contains("lol") && error.contains("builtin-lol-x"),
        "{error}"
    );
}
