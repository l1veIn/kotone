//! 检查整个插件文件夹（`plugin validate` 用的 `bundle::validate_path`）：清单、技能、自带的自动化、文字。

use std::path::{Path, PathBuf};

use kotone_plugin::bundle::{parse_automation, parse_skill, validate_path, Level, Report};
use kotone_plugin::Rules;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/farm")
}

/// 把样例插件拷到临时文件夹（好改坏它）。
fn copy() -> tempfile::TempDir {
    fn walk(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let path = entry.unwrap().path();
            let target = to.join(path.file_name().unwrap());
            if path.is_dir() {
                walk(&path, &target);
            } else {
                std::fs::copy(&path, &target).unwrap();
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    walk(&fixture(), dir.path());
    dir
}

fn lines(report: &Report, level: Level) -> Vec<String> {
    report
        .sections
        .iter()
        .flat_map(|s| s.lines.iter().map(move |l| (s.title.clone(), l)))
        .filter(|(_, l)| l.level == level)
        .map(|(title, l)| format!("{title}：{}", l.text))
        .collect()
}

#[test]
fn the_sample_folder_passes() {
    for path in [fixture(), fixture().join("plugin.toml")] {
        let report = validate_path(&path, &Rules::default()).unwrap();
        assert_eq!(report.plugin, "farm");
        assert_eq!(
            (report.count(Level::Warn), report.count(Level::Fail)),
            (0, 0),
            "{:#?}",
            report.sections
        );
        assert_eq!(report.exit_code(true), 0);
        let titles: Vec<&str> = report.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["清单", "技能", "自动化", "文字"]);
        let ok = lines(&report, Level::Ok).join("\n");
        assert!(ok.contains("farm 0.2.0"), "{ok}");
        assert!(ok.contains("3 个工具"), "{ok}");
        assert!(ok.contains("skills/farm-basics/SKILL.md"), "{ok}");
        assert!(ok.contains("automations/ripe-reminder.luau"), "{ok}");
        assert!(ok.contains("messages/zh-CN.json"), "{ok}");
    }
}

#[test]
fn a_json_manifest_is_checked_alone() {
    let dir = tempfile::tempdir().unwrap();
    let text = std::fs::read_to_string(fixture().join("plugin.toml")).unwrap();
    let json = kotone_plugin::Manifest::from_toml(&text).unwrap().to_json();
    let file = dir.path().join("manifest.json");
    std::fs::write(&file, json).unwrap();
    let report = validate_path(&file, &Rules::default()).unwrap();
    assert_eq!(report.sections.len(), 1);
    assert_eq!(report.exit_code(true), 0, "{:#?}", report.sections);
}

#[test]
fn bad_paths_are_errors_not_reports() {
    let dir = tempfile::tempdir().unwrap();
    assert!(validate_path(&dir.path().join("nope"), &Rules::default()).is_err());
    assert!(
        validate_path(dir.path(), &Rules::default())
            .unwrap_err()
            .contains("plugin.toml"),
        "空文件夹里没有清单"
    );
    let other = dir.path().join("readme.txt");
    std::fs::write(&other, "x").unwrap();
    assert!(validate_path(&other, &Rules::default()).is_err());
}

#[test]
fn broken_parts_are_reported() {
    let dir = copy();
    let root = dir.path();
    // 清单：工具名不在自己的命名空间里
    let manifest = root.join("plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        text.replace("\r\n", "\n").replace(
            "name = \"farm.harvest_status\"\ntitle",
            "name = \"harvest_status\"\ntitle",
        ),
    )
    .unwrap();
    // 技能：名字和文件夹不一样；另一个没有 SKILL.md
    std::fs::write(
        root.join("skills/farm-basics/SKILL.md"),
        "---\nname: farm\ndescription: x\n---\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("skills/empty")).unwrap();
    // 自动化：一个没有说明，一个 id 和文件名不一样、参数没写说明
    std::fs::write(
        root.join("automations/plain.luau"),
        "say{ text = \"hi\" }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("automations/renamed.luau"),
        "--[[kotone\nid = \"other\"\nname = \"x\"\n[[params]]\nid = \"a\"\ntype = \"string\"\nlabel = \"a\"\ndescription = \"\"\n]]\n",
    )
    .unwrap();
    // 文字：坏的 JSON
    std::fs::write(root.join("messages/en.json"), "{ nope").unwrap();

    let report = validate_path(root, &Rules::default()).unwrap();
    let fails = lines(&report, Level::Fail).join("\n");
    for hint in [
        "清单：tools[0].name",
        "技能：skills/farm-basics/SKILL.md：name 要和文件夹同名",
        "技能：skills/empty/SKILL.md：没有这个文件",
        "自动化：automations/plain.luau：开头要是 --[[kotone",
        "自动化：automations/renamed.luau：id 要和文件名同名",
        "自动化：automations/renamed.luau params[0].description",
        "文字：messages/en.json：不是合法的 JSON",
    ] {
        assert!(fails.contains(hint), "缺 {hint}：\n{fails}");
    }
    assert_eq!(report.exit_code(false), 1);
}

#[test]
fn an_old_manifest_is_told_to_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("plugin.toml"),
        "id = \"farm\"\nname = \"农场\"\ndescription = \"x\"\n",
    )
    .unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    let fails = lines(&report, Level::Fail).join("\n");
    assert!(fails.contains("manifest_version"), "{fails}");
    assert!(fails.contains("0.2"), "{fails}");
    assert_eq!(report.exit_code(false), 1);
    assert!(report.manifest.is_none());
}

#[test]
fn i18n_default_without_its_file_is_a_warning() {
    let dir = copy();
    std::fs::remove_file(dir.path().join("messages/zh-CN.json")).unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    let warns = lines(&report, Level::Warn).join("\n");
    assert!(warns.contains("messages/zh-CN.json"), "{warns}");
    assert_eq!(report.exit_code(false), 0);
    assert_eq!(report.exit_code(true), 1);
}

#[test]
fn only_automation_switches_can_migrate_a_removed_choice() {
    let field = r#"id = "mine"
type = "boolean"
label = "自己"
description = "提醒自己的出装"
default = true
from_choice = { field = "whose", equals = "all" }"#;
    let source = format!("--[[kotone\nid = \"items\"\nname = \"出装\"\n[[params]]\n{field}\n]]\n");
    let header = parse_automation(&source).unwrap();
    assert_eq!(header.params[0].id, "mine");
    assert_eq!(header.params[0].default, Some(true.into()));
    assert!(toml::from_str::<kotone_plugin::FieldSpec>(field).is_err());

    for bad in [
        source.replace("boolean", "text"),
        source.replace("whose", "mine"),
        source.replace("whose", "old-name"),
        source.replace("whose", "_old"),
        source.replace("all", " "),
        source.replace("all", &"很".repeat(41)),
        source.replace("equals", "typo"),
        source.replace("equals", "extra = true, equals"),
        source.replace("from_choice", "from_choices"),
    ] {
        assert!(parse_automation(&bad).is_err(), "{bad}");
    }
}

#[test]
fn headers_parse() {
    let skill = parse_skill("---\r\nname: a\r\ndescription: \"b c\"\r\n---\r\nbody").unwrap();
    assert_eq!(
        (skill.name.as_str(), skill.description.as_str()),
        ("a", "b c")
    );
    assert!(parse_skill("# no frontmatter").is_err());
    // 多行写法：> 折成一行，| 保留换行，缩进的续行接上
    let folded = parse_skill(
        "---\nname: a\ndescription: >\n  玩家问收成时\n  先读这个。\nlicense: MIT\n---\n",
    )
    .unwrap();
    assert_eq!(folded.description, "玩家问收成时 先读这个。");
    let literal = parse_skill("---\nname: a\ndescription: |-\n  第一行\n  第二行\n---\n").unwrap();
    assert_eq!(literal.description, "第一行\n第二行");
    let plain = parse_skill("---\nname: a\ndescription: 第一段\n  接着写\n---\n").unwrap();
    assert_eq!(plain.description, "第一段 接着写");
    // 块里一行都没有：读出来是空的（文件夹检查报 ✗），不能误判成通过
    let empty = parse_skill("---\nname: a\ndescription: >\nlicense: MIT\n---\n").unwrap();
    assert_eq!((empty.name.as_str(), empty.description.as_str()), ("a", ""));
    assert!(parse_skill("---\nname: a\n").is_err());

    let header = parse_automation(
        "--[[kotone\nid = \"a\"\nname = \"A\"\non = { event = [\"x.y\"] }\n]]\nsay{}\n",
    )
    .unwrap();
    assert_eq!(header.id, "a");
    assert!(header.rest.contains_key("on"));
    assert!(
        parse_automation("--[[kotone\nid = \"a\"\nname = \"A\"\n").is_err(),
        "没收尾"
    );
    assert!(
        parse_automation("--[[kotone\nid = \"a\"; name = \"A\"\n]]\n").is_err(),
        "说明是 TOML：一行一个键"
    );
}

#[test]
fn multi_line_skill_descriptions() {
    let dir = copy();
    let skill = dir.path().join("skills/farm-basics/SKILL.md");
    // > 块写法：读得出来，通过
    std::fs::write(
        &skill,
        "---\nname: farm-basics\ndescription: >\n  玩家问农场收成时\n  先读这个。\n---\n",
    )
    .unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    assert_eq!(report.count(Level::Fail), 0, "{:#?}", report.sections);
    // > 后面什么都没有：✗，不能当成通过
    std::fs::write(&skill, "---\nname: farm-basics\ndescription: >\n---\n").unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    let fails = lines(&report, Level::Fail).join("\n");
    assert!(fails.contains("要写 description"), "{fails}");
}

/// 共享资源（ADR 065 第 3 期）：自带自动化用热键触发，清单里要声明热键；声明了就过。
#[test]
fn a_hotkey_automation_needs_a_declared_hotkey() {
    let dir = copy();
    std::fs::write(
        dir.path().join("automations/harvest-key.luau"),
        "--[[kotone\nid = \"harvest-key\"\nname = \"一键收菜\"\ndescription = \"按热键收菜\"\nhotkey = { press = \"tap\" }\n]]\nlog(\"收\")\n",
    )
    .unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    let fails = lines(&report, Level::Fail).join("\n");
    assert!(
        fails.contains("automations/harvest-key.luau：用热键触发") && fails.contains("hotkey"),
        "{fails}"
    );
    // 声明了热键：过
    let manifest = dir.path().join("plugin.toml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str("\n[[resources]]\nkind = \"hotkey\"\nid = \"harvest\"\nlabel = \"收菜\"\ndescription = \"按一下收菜\"\n");
    std::fs::write(&manifest, text).unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    assert_eq!(report.count(Level::Fail), 0, "{:#?}", report.sections);
}

/// 自带自动化的说明（ADR 067 第 2 期）：`on.when` 写错（ADR 075 第 3 期起能用，这一条以前是“还不能用”）、不认识的键、参数 id
/// 里有 `-`、`secret` 参数、触发写错，都是 ✗，不悄悄忽略；写对的过（`on.when` 写对的也过）。
#[test]
fn automation_headers_follow_the_standard() {
    let dir = copy();
    let write = |name: &str, header: &str| {
        std::fs::write(
            dir.path().join(format!("automations/{name}.luau")),
            format!("--[[kotone\nid = \"{name}\"\nname = \"试试\"\ndescription = \"试试\"\n{header}\n]]\nsay(\"x\")\n"),
        )
        .unwrap();
    };
    let cases = [
        ("gold", "on = { state = \"farm\" }", "on.when 要写一条条件"),
        (
            "mixed",
            "on = { state = \"farm\", when = \"gold >= 3000\", event = [\"farm.ripe\"] }",
            "不和 event",
        ),
        ("space", "on = { state = \"Farm Two\", when = \"gold >= 3000\" }", "on.state"),
        ("under", "on = { state = \"my_plugin\", when = \"gold >= 3000\" }", "on.state"),
        ("trail", "on = { state = \"farm-\", when = \"gold >= 3000\" }", "on.state"),
        ("long", "on = { state = \"farm\", when = \"gold >= 3000\", for_secs = -1 }", "on.for_secs"),
        ("colour", "colour = \"red\"", "不认识的键 colour"),
        ("versions", "update = { from = [], note = '有更新' }", "update.from"),
        ("note", "update = { from = ['0.1.0'], note = ' ' }", "update.note"),
        ("typo", "on = { evnt = [\"farm.ripe\"] }", "on 里不认识的键 evnt"),
        ("empty", "on = { event = [] }", "至少要写一种事件"),
        ("mode", "on = { event = [\"farm.ripe\"], mode = \"twice\" }", "on.mode"),
        ("cron", "schedule = 8", "schedule"),
        ("press", "hotkey = { press = \"double\" }", "hotkey"),
        ("nokey", "hotkey = { press = \"hold\", default_key = \"\" }", "hotkey"),
        (
            "dash",
            "[[params]]\nid = \"how-to\"\ntype = \"string\"\nlabel = \"怎么\"\ndescription = \"说明\"",
            "args.<id>",
        ),
        (
            "token",
            "[[params]]\nid = \"token\"\ntype = \"secret\"\nlabel = \"口令\"\ndescription = \"说明\"",
            "不能是 secret",
        ),
        (
            "nodefault",
            "[[params]]\nid = \"n\"\ntype = \"number\"\nlabel = \"几\"\ndescription = \"几次\"",
            "要写 default",
        ),
    ];
    for (name, header, _) in &cases {
        write(name, header);
    }
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    let fails = lines(&report, Level::Fail).join("\n");
    for (name, _, want) in &cases {
        assert!(
            fails
                .lines()
                .any(|l| l.contains(&format!("automations/{name}.luau")) && l.contains(want)),
            "{name}: {want}\n{fails}"
        );
    }
    // 写对的（一个事件直接写字符串、定时、按住的热键要声明热键资源——这里只写定时）过
    let dir = copy();
    std::fs::write(
        dir.path().join("automations/morning.luau"),
        "--[[kotone\nid = \"morning\"\nname = \"早上提醒\"\ndescription = \"每天早上说一句\"\nschedule = \"0 8 * * *\"\non = { event = \"farm.ripe\", once_per_match = true }\n]]\nsay(\"早\")\n",
    )
    .unwrap();
    // on.when 写对的（ADR 075 第 3 期）
    std::fs::write(
        dir.path().join("automations/rich.luau"),
        "--[[kotone
id = \"rich\"
name = \"钱够了\"
description = \"存款够了说一句\"
on = { state = \"farm\", when = \"me.gold >= 3000\", for_secs = 3, reset_when = \"me.gold < 2500\" }
]]
say(\"钱够了\")
",
    )
    .unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    assert_eq!(report.count(Level::Fail), 0, "{:#?}", report.sections);
}

/// 事件触发时事件 `data` 的字段也在 `args` 里（ADR 067 第 2 期审查）：程序读事件的字段、读参数都不提醒；读了两样都不是的提醒（!）。
#[test]
fn reading_args_that_are_neither_params_nor_event_fields_is_a_warning() {
    let dir = copy();
    // 样例插件的 farm.ripe 带 to、from 两个字段
    let field = "to";
    std::fs::write(
        dir.path().join("automations/ripe-reminder.luau"),
        format!("--[[kotone\nid = \"ripe-reminder\"\nname = \"地熟了提醒\"\ndescription = \"说一句\"\non = {{ event = [\"farm.ripe\"] }}\n[[params]]\nid = \"how\"\ntype = \"enum\"\nlabel = \"怎么提醒\"\ndescription = \"说还是弹\"\noptions = [\"say\", \"line\"]\ndefault = \"say\"\n]]\nif args.how == \"say\" then say(tostring(args.{field})) end\nlog(args.nope)\n"),
    )
    .unwrap();
    let report = validate_path(dir.path(), &Rules::default()).unwrap();
    assert_eq!(report.count(Level::Fail), 0, "{:#?}", report.sections);
    let warns = lines(&report, Level::Warn).join("\n");
    assert!(warns.contains("args.nope"), "{warns}");
    assert!(!warns.contains(&format!("args.{field}")), "{warns}");
    assert!(!warns.contains("args.how"), "{warns}");
}
