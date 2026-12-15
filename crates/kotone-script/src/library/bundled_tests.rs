//! 插件自带自动化的实例在自动化库里（ADR 067 第 2 期）：装上记成实例、列表和 `get` 里有、开关和参数、升级迁移、改源码复制成
//! 普通自动化、删不掉（删就是关，桌面端做）、卸载、存盘向后兼容。

use serde_json::{json, Map, Value};

use kotone_core::catalog::EventCatalog;

use super::{AutomationDraft, AutomationLibrary, CreatedBy};
use crate::bundled::{parse, PluginBundle};

const GREET: &str = "--[[kotone\nid = \"greet-aloud\"\nname = \"打完招呼说一声\"\ndescription = \"打完招呼以后说一句\"\non = { event = [\"game.phase_changed\"] }\ndefault_enabled = true\n\n[[params]]\nid = \"how\"\ntype = \"enum\"\nlabel = \"怎么说\"\ndescription = \"say 说出来；line 只弹一行字\"\noptions = [\"say\", \"line\"]\ndefault = \"say\"\n]]\nif args.how == \"line\" then\n  line(\"打了个招呼\")\nelse\n  say(\"打了个招呼\")\nend\n";

fn bundle(version: &str, text: &str, blocked: Option<&str>) -> PluginBundle {
    PluginBundle {
        plugin: "farm".into(),
        name: "农场".into(),
        version: version.into(),
        blocked: blocked.map(str::to_string),
        automations: vec![parse("farm", "greet-aloud", text, true).unwrap()],
    }
}

fn open(dir: &tempfile::TempDir) -> AutomationLibrary {
    AutomationLibrary::open(dir.path().join("automations.json")).unwrap()
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

const ID: &str = "farm.greet-aloud";

#[test]
fn installing_a_plugin_records_an_instance_that_lists_and_runs_like_an_automation() {
    let dir = tempfile::tempdir().unwrap();
    let library = open(&dir);
    assert!(library
        .set_bundles(vec![bundle("0.1.0", GREET, None)])
        .unwrap());
    let list = library.list();
    assert_eq!(list.len(), 1);
    let item = &list[0];
    assert_eq!(item.id, ID);
    assert!(library.is_instance(ID));
    let view = item.instance.as_ref().unwrap();
    assert_eq!(
        (view.plugin.as_str(), view.plugin_version.as_str()),
        ("farm", "0.1.0")
    );
    assert!(view.enabled);
    assert_eq!(view.values["how"], "say");
    // 源码不复制：存盘里没有程序
    let stored = std::fs::read_to_string(dir.path().join("automations.json")).unwrap();
    assert!(!stored.contains("打了个招呼"), "{stored}");
    assert!(stored.contains("\"instances\""), "{stored}");
    // 运行的是说明后面那段，触发照说明、开着
    assert!(item.action.source().trim_start().starts_with("if args.how"));
    assert!(item.on.as_ref().unwrap().enabled());
    assert_eq!(item.params[0].default, Some(json!("say")));
    // 关掉：触发也关
    let off = library.set_instance(ID, Some(false), None).unwrap();
    assert!(!off.on.as_ref().unwrap().enabled());
    assert!(!off.instance.as_ref().unwrap().enabled);
    // 插件要等授权（第三方）：开着也不跑
    library.set_instance(ID, Some(true), None).unwrap();
    library
        .set_bundles(vec![bundle("0.1.0", GREET, Some("要先在授权里允许"))])
        .unwrap();
    let blocked = library.get(ID).unwrap();
    assert!(!blocked.on.as_ref().unwrap().enabled());
    assert_eq!(
        blocked.instance.unwrap().blocked.as_deref(),
        Some("要先在授权里允许")
    );
    // 插件这会儿没装上：不在列表里，但参数照留
    library.set_bundles(Vec::new()).unwrap();
    assert!(library.list().is_empty());
    assert!(library.get(ID).is_none());
}

/// ADR 067 验收：玩家调过的参数，插件升级（改了源码、加了一个参数）以后还在，新参数是默认值；类型变了的重置并写一行字。
#[test]
fn upgrading_the_plugin_keeps_what_the_player_set() {
    let dir = tempfile::tempdir().unwrap();
    let library = open(&dir);
    library
        .set_bundles(vec![bundle("0.1.0", GREET, None)])
        .unwrap();
    library
        .set_instance(ID, None, Some(&object(json!({"how": "line"}))))
        .unwrap();
    let v2 = GREET
        .replace(
            "]]\nif args.how",
            "\n[[params]]\nid = \"times\"\ntype = \"number\"\nlabel = \"说几遍\"\ndescription = \"同一句说几遍\"\nmin = 1\nmax = 3\ndefault = 1\n]]\nlog(\"0.2.0\")\nif args.how",
        );
    // 重开（Kotone 重启）以后插件已经是新版本
    drop(library);
    let library = open(&dir);
    library
        .set_bundles(vec![bundle("0.2.0", &v2, None)])
        .unwrap();
    let item = library.get(ID).unwrap();
    let view = item.instance.as_ref().unwrap();
    assert_eq!(view.plugin_version, "0.2.0");
    assert_eq!(view.values["how"], "line");
    assert_eq!(view.values["times"], 1);
    assert_eq!(view.notice, None);
    assert!(item
        .action
        .source()
        .trim_start()
        .starts_with("log(\"0.2.0\")"));
    // 0.3.0：how 改成文字——重置，「自动化」页那一条上写一行字
    let v3 = v2.replace(
        "type = \"enum\"\nlabel = \"怎么说\"\ndescription = \"say 说出来；line 只弹一行字\"\noptions = [\"say\", \"line\"]",
        "type = \"string\"\nlabel = \"怎么说\"\ndescription = \"say 说出来；line 只弹一行字\"",
    );
    library
        .set_bundles(vec![bundle("0.3.0", &v3, None)])
        .unwrap();
    let view = library.get(ID).unwrap().instance.unwrap();
    assert_eq!(view.values["how"], "say");
    let notice = view.notice.unwrap();
    assert_eq!(
        (notice.version.as_str(), notice.params.as_slice()),
        ("0.3.0", &["怎么说".to_string()][..])
    );
}

/// ADR 067 验收：改实例的源码 → 复制成一条普通自动化（作者是改的那一方，记着从哪来的），原来的实例关掉。不改源码的保存不算。
#[test]
fn editing_the_source_copies_it_into_an_ordinary_automation() {
    let dir = tempfile::tempdir().unwrap();
    let library = open(&dir);
    library
        .set_bundles(vec![bundle("0.1.0", GREET, None)])
        .unwrap();
    let instance = library.get(ID).unwrap();
    let draft = |source: &str| AutomationDraft {
        id: Some(ID.into()),
        name: instance.name.clone(),
        description: instance.description.clone(),
        params: instance.params.clone(),
        action: super::AutomationBody::Program(super::ProgramBody {
            source: source.into(),
        }),
        schedule: None,
        on: instance.on.clone(),
    };
    let events = EventCatalog::generic();
    let same = library
        .save(draft(instance.action.source()), CreatedBy::User, &events)
        .unwrap_err();
    assert!(same.contains("automation.set_params"), "{same}");
    let copy = library
        .save(draft("say(\"我自己的\")"), CreatedBy::Companion, &events)
        .unwrap();
    assert!(copy.id.starts_with("auto-"));
    assert_eq!(copy.created_by, CreatedBy::Companion);
    let from = copy.forked_from.as_ref().unwrap();
    assert_eq!(
        (from.plugin.as_str(), from.automation.as_str()),
        ("farm", "greet-aloud")
    );
    assert!(copy.instance.is_none());
    assert!(!library.get(ID).unwrap().instance.unwrap().enabled);
    assert_eq!(library.list().len(), 2);
    assert_eq!(library.copies_of("farm").len(), 1);
    // 复制出来的是普通自动化：照普通的规矩改
    assert!(library.set_instance(&copy.id, Some(true), None).is_err());
    // 重启后升级原版。更新说明只随实例走，副本和原版开关原样保留，多次同步也不重复创建。
    drop(library);
    let library = open(&dir);
    let updated = GREET
        .replace(
            "default_enabled = true",
            "default_enabled = true\nupdate = { from = [\"0.1.0\"], note = \"新的说法\" }",
        )
        .replace("打了个招呼", "新招呼");
    for invalid in [
        updated.replace("[\"0.1.0\"]", "[]"),
        updated.replace("新的说法", " "),
    ] {
        assert!(parse("farm", "greet-aloud", &invalid, true).is_err());
    }
    for _ in 0..2 {
        library
            .set_bundles(vec![bundle("0.2.0", &updated, None)])
            .unwrap();
        let original = library.get(ID).unwrap();
        assert!(original.action.source().contains("新招呼"));
        let view = original.instance.unwrap();
        assert!(!view.enabled);
        let update = view.update.unwrap();
        assert_eq!(update.from, ["0.1.0"]);
        assert_eq!(update.note, "新的说法");
        assert_eq!(library.list().len(), 2);
        let saved = library.get(&copy.id).unwrap();
        assert_eq!(saved.action.source(), copy.action.source());
        assert_eq!(saved.forked_from, copy.forked_from);
        assert_eq!(saved.on, copy.on);
    }
    // 卸载：实例没了；复制出来的默认留下，选了“不留”才删
    assert!(library.remove_plugin("farm", false).unwrap().is_empty());
    assert!(library.get(&copy.id).is_some());
    assert!(!library.is_instance(ID));
    library
        .set_bundles(vec![bundle("0.1.0", GREET, None)])
        .unwrap();
    // 重新装上是新的实例（参数、开关回到默认）
    assert!(library.get(ID).unwrap().instance.unwrap().enabled);
    assert_eq!(
        library.remove_plugin("farm", true).unwrap(),
        std::slice::from_ref(&copy.id)
    );
    assert!(library.get(&copy.id).is_none());
}

/// 存盘向后兼容：没有 `instances` 的老文件照样读、照样存成一样的字节（没装带自动化的插件时不写这个字段）；有实例的文件里
/// 普通自动化的样子不变（rc 版读得进来：它不认识的字段忽略）。
#[test]
fn the_file_stays_compatible() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = r#"{"version":1,"nextId":2,"automations":[{"id":"auto-1","name":"喝水","description":"","params":[],"action":{"kind":"program","source":"say(\"喝水\")"},"createdBy":"user","createdAtMs":1,"updatedAtMs":1}],"builtin":[]}"#;
    std::fs::write(&path, old).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    assert_eq!(library.list().len(), 1);
    library.set_bundles(Vec::new()).unwrap();
    library.forget_confirmations("nothing.").unwrap();
    // 什么都没改：文件没动
    assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    // 装上带自动化的插件：多了 instances，普通自动化那一段不变
    library
        .set_bundles(vec![bundle("0.1.0", GREET, None)])
        .unwrap();
    let now: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let was: Value = serde_json::from_str(old).unwrap();
    assert_eq!(now["automations"], was["automations"]);
    assert_eq!(now["instances"][0]["plugin"], "farm");
    assert_eq!(now["instances"][0]["pluginVersion"], "0.1.0");
    assert_eq!(now["instances"][0]["enabled"], true);
    // 再读回来，实例还在
    drop(library);
    let library = AutomationLibrary::open(path).unwrap();
    library
        .set_bundles(vec![bundle("0.1.0", GREET, None)])
        .unwrap();
    assert!(library.get(ID).is_some());
}

/// 审查：复制出来的那条，触发开不开照实例自己开没开，不带上“被挡住”（第三方插件要等权限、插件关着）的状态。
#[test]
fn a_copy_takes_the_instances_own_switch_not_the_block() {
    let events = EventCatalog::generic();
    for (enabled, want) in [(true, true), (false, false)] {
        let dir = tempfile::tempdir().unwrap();
        let library = open(&dir);
        library
            .set_bundles(vec![bundle("0.1.0", GREET, Some("needsPermission"))])
            .unwrap();
        library.set_instance(ID, Some(enabled), None).unwrap();
        let instance = library.get(ID).unwrap();
        assert!(
            !instance.on.as_ref().unwrap().enabled(),
            "挡住了：实例的触发是关的"
        );
        let copy = library
            .save(
                AutomationDraft {
                    id: Some(ID.into()),
                    name: instance.name.clone(),
                    description: instance.description.clone(),
                    params: instance.params.clone(),
                    action: super::AutomationBody::Program(super::ProgramBody {
                        source: "say(\"自己的\")".into(),
                    }),
                    schedule: None,
                    on: instance.on.clone(),
                },
                CreatedBy::User,
                &events,
            )
            .unwrap();
        assert_eq!(copy.on.unwrap().enabled(), want, "实例 enabled = {enabled}");
    }
}

/// ADR 073 第 3 期：配置目录里的自动化参数跟着装着的插件走（键 `automation.<插件>.<自动化>.<参数>`，位置是「自动化」页那一条），
/// 读“现在的值”只给改过的；能不能调参数的话和 `set_instance` 一样。
#[test]
fn config_entries_follow_the_installed_plugins() {
    let dir = tempfile::tempdir().unwrap();
    let library = open(&dir);
    assert!(library.config_entries().is_empty());
    library
        .set_bundles(vec![bundle("0.1.0", GREET, None)])
        .unwrap();
    let entries = library.config_entries();
    // 一个参数，加上这条的开关（收尾小修 11c，排在参数后面）
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].key(), "automation.farm.greet-aloud.how");
    assert_eq!(
        entries[0].page.as_deref(),
        Some("自动化 → 农场 → 打完招呼说一声")
    );
    assert_eq!(
        entries[0].store,
        kotone_core::config::registry::Store::AutomationParams {
            automation: ID.into()
        }
    );
    assert_eq!(entries[1].key(), "automation.farm.greet-aloud.enabled");
    assert!(entries[1].is_switch());
    assert_eq!(
        entries[1].store,
        kotone_core::config::registry::Store::AutomationSwitch {
            automation: ID.into()
        }
    );
    assert_eq!(entries[1].spec.label, "打完招呼说一声");
    assert_eq!(entries[1].spec.default, Some(json!(true)));
    assert_eq!(entries[1].page, entries[0].page);
    assert!(library.changed_params().is_empty());
    assert_eq!(library.switches(), object(json!({ID: true})));
    library.set_instance(ID, Some(false), None).unwrap();
    assert_eq!(library.switches(), object(json!({ID: false})));
    library
        .set_instance(ID, None, Some(&object(json!({"how": "line"}))))
        .unwrap();
    assert_eq!(
        library.changed_params(),
        object(json!({ID: {"how": "line"}}))
    );
    assert!(library.check_instance(ID).is_ok());
    assert_eq!(
        library.check_instance("farm.nothing").unwrap_err(),
        library
            .set_instance("farm.nothing", None, None)
            .unwrap_err()
    );
    // 卸载：目录里没了
    library.remove_plugin("farm", false).unwrap();
    assert!(library.config_entries().is_empty());
    assert!(library.changed_params().is_empty());
    assert!(library.switches().is_empty());
}
