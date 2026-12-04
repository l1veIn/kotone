//! ADR 067 第 2 期的验收（Rust 这一半；界面那一半在 `e2e/plugin-automations.spec.ts`）：`hello` 带的那条自动化
//! （`crates/kotone-plugin/examples/hello/automations/greet-aloud.luau`）装上以后记成实例、在「自动化」页和插件页用的数据里都有、
//! 能开关、能调参数；插件升级（改了源码、加了一个参数）后玩家调过的参数还在、新参数是默认值；类型变了重置并写一行字；改源码
//! 复制成普通自动化（标“不再跟着插件更新”的数据）、原实例关掉；第三方 / 关着的插件的实例不跑；`automation.set_params` 照权限表走；
//! 插件标准的检查（`plugin validate`）和 Kotone 读这些文件的规矩对得上。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_core::settings::Settings;
use kotone_plugin::host::{HostConfig, Launch, NoServices, PluginHost};
use kotone_plugin::Manifest;
use kotone_script::library::{
    AutomationBody, AutomationDraft, AutomationLibrary, CreatedBy, ProgramBody,
};
use kotone_script::triggers::{Armed, Triggers};
use serde_json::{json, Map, Value};

use super::{blocked, bundles_in, Blocked};

const ID: &str = "hello.greet-aloud";

pub(crate) fn hello_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates/kotone-plugin/examples/hello")
}

/// hello 的清单和自动化拷一份（好改版本、改源码），返回临时文件夹。
fn hello_copy() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        hello_dir().join("plugin.toml"),
        dir.path().join("plugin.toml"),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("automations")).unwrap();
    std::fs::copy(
        hello_dir().join("automations/greet-aloud.luau"),
        dir.path().join("automations/greet-aloud.luau"),
    )
    .unwrap();
    dir
}

/// 一个宿主，hello 像 Kotone 自己带的那样进程内装上，文件夹是 `folder`。
pub(crate) fn host_with_hello(home: &Path, folder: &Path, in_process: bool) -> PluginHost {
    let host = PluginHost::with_runtime(
        HostConfig::new(home, "0.2.0-test"),
        Arc::new(NoServices),
        Arc::new(Bus::default()),
        tauri::async_runtime::handle().inner().clone(),
    );
    let manifest =
        Manifest::from_toml(&std::fs::read_to_string(folder.join("plugin.toml")).unwrap()).unwrap();
    let launch = if in_process {
        Launch::in_process(hello::server)
    } else {
        Launch::stdio("hello.exe", Vec::new())
    };
    host.add(manifest, launch).unwrap();
    host.set_folder("hello", folder.to_path_buf());
    host
}

/// 合并后的事件目录（本体的 + 宿主里插件登记的）。
pub(crate) fn events(host: &PluginHost, settings: &Settings) -> EventCatalog {
    let mut catalog = EventCatalog::generic();
    for entry in crate::plugins::host::catalog_entries_in(host, settings) {
        catalog.add(entry).unwrap();
    }
    catalog
}

/// 照启动时那样装上所有走插件桥的内置插件（清单 + 进程内，不启动）和它们自带的自动化：一个测试进程一份（第 4 步 8d-2b 英雄
/// 联盟搬上插件桥，它的自动化测试以前从旧插件表读，现在都从这里拿）。插件一个都不起，不碰真的客户端。
pub(crate) fn builtin_host() -> &'static PluginHost {
    static HOST: std::sync::OnceLock<(tempfile::TempDir, PluginHost)> = std::sync::OnceLock::new();
    &HOST
        .get_or_init(|| {
            let home = tempfile::tempdir().unwrap();
            let host = PluginHost::with_runtime(
                HostConfig::new(home.path(), "0.2.0-test"),
                Arc::new(NoServices),
                Arc::new(Bus::default()),
                tauri::async_runtime::handle().inner().clone(),
            );
            for (manifest, launch) in crate::plugins::host::builtin::launches() {
                host.add(manifest, launch).unwrap();
            }
            for (id, files) in crate::plugins::host::builtin::automations() {
                host.embed_automations(&id, files).unwrap();
            }
            (home, host)
        })
        .1
}

/// [`builtin_host`] 里内置插件带的自动化（照启动时那样读，能不能跑照给的权限表），事件目录是本体的加上宿主里插件登记的。
pub(crate) fn builtin_bundles_for(
    settings: &Settings,
    table: &kotone_core::permissions::Table,
) -> Vec<super::PluginBundle> {
    let host = builtin_host();
    super::bundles_with(host, settings, &events(host, settings), table)
}

pub(crate) fn sync(library: &AutomationLibrary, host: &PluginHost, settings: &Settings) {
    let bundles = bundles_in(host, settings, &events(host, settings));
    library.set_bundles(bundles).unwrap();
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

/// 验收第 1 条：hello 带的那条自动化装上以后，「自动化」页和插件页（两处读的是同一份列表，`automation_saved_list`）都看得到，
/// 能开关、能调参数；进程内的照现在的触发跑。
#[test]
fn hellos_automation_shows_up_toggles_and_takes_params() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), true);
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    sync(&library, &host, &settings);

    let list = library.list();
    let item = list
        .iter()
        .find(|a| a.id == ID)
        .expect("列表里有 hello 带的那条");
    // 列表的形状（「自动化」页按插件分组、插件页“这个插件带的自动化”都读它）：带 instance，不带整个文件
    let listed = crate::automation::automation_json(item, false);
    assert_eq!(listed["instance"]["plugin"], "hello");
    assert_eq!(listed["instance"]["pluginVersion"], "0.1.0");
    assert_eq!(listed["instance"]["enabled"], true);
    assert_eq!(listed["instance"]["values"]["how"], "say");
    assert_eq!(listed["instance"]["fields"][0]["kind"], "enum");
    assert_eq!(
        listed["instance"]["fields"][0]["key"],
        "automation.hello.greet-aloud.how"
    );
    assert!(listed["instance"].get("file").is_none());
    assert!(listed["instance"].get("blocked").is_none(), "进程内的照跑");
    // 点开看源码：整个文件（说明 + 程序），程序是说明后面那段
    let full = crate::automation::automation_json(item, true);
    let file = full["instance"]["file"].as_str().unwrap();
    assert!(file.starts_with("--[[kotone") && file.contains("[[params]]"));
    // （程序前面补了和说明一样多的空行：报错的行号对得上文件）
    let source = full["action"]["source"].as_str().unwrap();
    assert!(source.trim_start().starts_with("if args.how"));
    assert_eq!(
        source.lines().position(|l| l.starts_with("if args.how")),
        file.lines().position(|l| l.starts_with("if args.how")),
        "程序的行号和文件里的一样"
    );
    // 实例谁带来的看 instance，不给 createdBy（审查）
    assert!(listed.get("createdBy").is_none() && full.get("createdBy").is_none());
    assert_eq!(full["instance"]["plugin"], "hello");

    // 照现在的触发跑：hello.greeted 来了就触发它
    let fire = |automation: &kotone_script::library::Automation| {
        let armed: Vec<Armed> = automation
            .on
            .iter()
            .filter_map(|trigger| trigger.as_event())
            .map(|trigger| Armed {
                id: &automation.id,
                trigger,
            })
            .collect();
        let event = Event::new("hello.greeted", Caller::plugin("hello"))
            .with_data(object(json!({"name": "小明", "count": 1})));
        Triggers::default().on_event(&armed, &event, 1)
    };
    assert_eq!(fire(item).len(), 1);
    assert!(super::super::instance_runs(item).is_ok());

    // 关掉：不触发，▶ / 她 / 热键也不跑
    let off = library.set_instance(ID, Some(false), None).unwrap();
    assert!(fire(&off).is_empty());
    assert!(super::super::instance_runs(&off)
        .unwrap_err()
        .contains("关着"));
    // 打开、调参数：程序拿到调过的值
    library.set_instance(ID, Some(true), None).unwrap();
    let line = library
        .set_instance(ID, None, Some(&object(json!({"how": "line"}))))
        .unwrap();
    let args = kotone_script::library::validate_args(&line.params, &Map::new()).unwrap();
    assert_eq!(args["how"], "line");
    assert_eq!(fire(&line).len(), 1);
    // 放不进的值不收
    assert!(library
        .set_instance(ID, None, Some(&object(json!({"how": "shout"}))))
        .is_err());
    // 删就是关（外壳的 delete 走 set_instance(false)；库里删普通自动化那条路对它没作用）
    assert!(!library.delete(ID).unwrap());
    assert!(library.is_instance(ID));
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收第 1 条后半：插件升级一个版本（改了源码、加了一个参数）以后，玩家调过的参数还在，新参数是默认值；再升一版、参数类型变了，
/// 重置并在那一条上写一行字。
#[test]
fn upgrading_hello_keeps_what_the_player_set() {
    let home = tempfile::tempdir().unwrap();
    let folder = hello_copy();
    let settings = Settings::default();
    let path = home.path().join("automations.json");
    {
        let host = host_with_hello(home.path(), folder.path(), true);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        sync(&library, &host, &settings);
        library
            .set_instance(ID, None, Some(&object(json!({"how": "line"}))))
            .unwrap();
        tauri::async_runtime::block_on(host.shutdown());
    }
    // 升到 0.2.0：清单版本、程序改了，加了参数 times
    let manifest = folder.path().join("plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        text.replace("version = \"0.1.0\"", "version = \"0.2.0\""),
    )
    .unwrap();
    let file = folder.path().join("automations/greet-aloud.luau");
    let v1 = std::fs::read_to_string(&file).unwrap();
    let v2 = v1
        .replace(
            "default = \"say\"\n]]",
            "default = \"say\"\n\n[[params]]\nid = \"times\"\ntype = \"number\"\nlabel = \"说几遍\"\ndescription = \"同一句说几遍，1 到 3\"\nmin = 1\nmax = 3\ndefault = 1\n]]",
        )
        .replace("if args.how == \"line\"", "for _ = 1, args.times do end\nif args.how == \"line\"");
    assert_ne!(v1, v2);
    std::fs::write(&file, &v2).unwrap();
    let host = host_with_hello(home.path(), folder.path(), true);
    let library = AutomationLibrary::open(path).unwrap();
    sync(&library, &host, &settings);
    let item = library.get(ID).unwrap();
    let view = item.instance.as_ref().unwrap();
    assert_eq!(view.plugin_version, "0.2.0");
    assert_eq!(view.values["how"], "line", "调过的还在");
    assert_eq!(view.values["times"], 1, "新参数是默认值");
    assert_eq!(view.notice, None);
    assert!(item
        .action
        .source()
        .trim_start()
        .starts_with("for _ = 1, args.times"));

    // 0.3.0：how 从选项变成文字——类型变了，重置，那一条上写一行字
    std::fs::write(
        &manifest,
        text.replace("version = \"0.1.0\"", "version = \"0.3.0\""),
    )
    .unwrap();
    std::fs::write(
        &file,
        v2.replace("type = \"enum\"", "type = \"string\"")
            .replace("options = [\"say\", \"line\"]\n", ""),
    )
    .unwrap();
    tauri::async_runtime::block_on(host.shutdown());
    let host = host_with_hello(home.path(), folder.path(), true);
    sync(&library, &host, &settings);
    let listed = crate::automation::automation_json(&library.get(ID).unwrap(), false);
    assert_eq!(listed["instance"]["values"]["how"], "say");
    assert_eq!(
        listed["instance"]["notice"],
        json!({"version": "0.3.0", "params": ["怎么告诉你"]}),
        "那一条上写一行字（界面照它写）"
    );
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收第 2 条：在「自动化」页改它的源码——变成一条普通自动化（作者是改的人，记着从哪条来：界面照它写“不再跟着插件更新”），
/// 原实例关掉；只改别的、不改源码的不算（说怎么调参数）。
#[test]
fn editing_hellos_source_copies_it_and_turns_the_instance_off() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), true);
    let settings = Settings::default();
    let events = events(&host, &settings);
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    sync(&library, &host, &settings);
    let instance = library.get(ID).unwrap();
    // 编辑器交上来的草稿（照 AutomationEditor 的样子：名字、说明、参数、程序、触发）
    let draft = |source: &str| AutomationDraft {
        id: Some(ID.into()),
        name: instance.name.clone(),
        description: instance.description.clone(),
        params: instance.params.clone(),
        action: AutomationBody::Program(ProgramBody {
            source: source.into(),
        }),
        schedule: None,
        on: instance.on.clone(),
    };
    let unchanged = library
        .save(draft(instance.action.source()), CreatedBy::User, &events)
        .unwrap_err();
    assert!(unchanged.contains("automation.set_params"), "{unchanged}");
    let copy = library
        .save(draft("say(\"我自己改的\")"), CreatedBy::User, &events)
        .unwrap();
    let saved = crate::automation::automation_json(&copy, true);
    assert_eq!(saved["forkedFrom"]["plugin"], "hello");
    assert_eq!(saved["forkedFrom"]["automation"], "greet-aloud");
    assert_eq!(saved["createdBy"], "user");
    assert!(saved.get("instance").is_none());
    assert_eq!(saved["action"]["source"], "say(\"我自己改的\")");
    let original = library.get(ID).unwrap();
    assert!(!original.instance.as_ref().unwrap().enabled, "原实例关掉");
    assert!(!original.on.unwrap().enabled());
    // 复制出来的照普通自动化的规矩：它的触发开着
    assert!(copy.on.unwrap().enabled());
    // 卸载 hello：实例没了，复制出来的默认留下
    assert!(library.remove_plugin("hello", false).unwrap().is_empty());
    assert!(library.get(&copy.id).is_some());
    assert!(library.get(ID).is_none());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 第三方插件（开发配置那样独立进程装的 hello）带的自动化：玩家没在弹窗里点过“好”不跑（ADR 067 第 3 期），界面上写为什么；
/// 插件关着的也不跑。
#[test]
fn third_party_and_switched_off_plugins_do_not_run_their_automations() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), false);
    let settings = Settings::default();
    assert_eq!(
        blocked(&host, "hello", &settings),
        Some(Blocked::NeedsPermission)
    );
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    sync(&library, &host, &settings);
    let item = library.get(ID).unwrap();
    assert_eq!(
        item.instance.as_ref().unwrap().blocked.as_deref(),
        Some("needsPermission")
    );
    assert!(!item.on.as_ref().unwrap().enabled());
    let why = super::super::instance_runs(&item).unwrap_err();
    assert!(why.contains("点“好”"), "{why}");

    let in_process = tempfile::tempdir().unwrap();
    let builtin = host_with_hello(in_process.path(), &hello_dir(), true);
    let mut off = Settings::default();
    off.plugins.entry("hello".into()).or_default().enabled = Some(false);
    assert_eq!(blocked(&builtin, "hello", &off), Some(Blocked::PluginOff));
    off.plugins.clear();
    assert_eq!(blocked(&builtin, "hello", &off), None);
    tauri::async_runtime::block_on(host.shutdown());
    tauri::async_runtime::block_on(builtin.shutdown());
}

/// 验收：`automation.set_params` 是“动本机”，照 ADR 059 的权限表走——她那一行的每种设置下和 `automation.save` 的结论一样（默认
/// 直接做、只读模式拒、设成先问就问、禁止就拒）；外部 Agent 的列表里有它（影响 local）；程序里调不了（自动化自己的工具）。
#[test]
fn set_params_goes_through_the_permission_table() {
    use kotone_agent::permissions::{Decide, Decision, Mode, Policy, Rule};
    use kotone_core::catalog::host::{TOOL_AUTOMATION_SAVE, TOOL_AUTOMATION_SET_PARAMS};
    use kotone_core::catalog::Effect;
    let settings = Settings::default();
    let catalog = crate::foundation::catalog::catalog();
    let cap = catalog.get(TOOL_AUTOMATION_SET_PARAMS).unwrap();
    assert_eq!(cap.effect, Effect::Local);
    assert!(cap.exits.companion && cap.exits.external);
    let her = crate::companion::agent::her_catalog(
        &settings,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let set = her.get(TOOL_AUTOMATION_SET_PARAMS).expect("她的清单里有");
    let save = her.get(TOOL_AUTOMATION_SAVE).unwrap();
    let word = |d: Decision| match d {
        Decision::Allow => "allow",
        Decision::Ask { .. } => "ask",
        Decision::Deny { .. } => "deny",
    };
    let policies = |name: &str| {
        [
            Policy::default(),
            Policy {
                mode: Mode::ReadOnly,
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Ask)]),
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Deny)]),
                ..Policy::default()
            },
        ]
    };
    let set_words: Vec<&str> = policies(TOOL_AUTOMATION_SET_PARAMS)
        .iter()
        .map(|p| word(p.decide(set, &json!({"id": ID, "params": {}}))))
        .collect();
    let save_words: Vec<&str> = policies(TOOL_AUTOMATION_SAVE)
        .iter()
        .map(|p| word(p.decide(save, &json!({}))))
        .collect();
    assert_eq!(set_words, ["allow", "deny", "ask", "deny"]);
    assert_eq!(set_words, save_words);
    // 外部 Agent：列表里有，影响 local
    let external = kotone_tools::catalog::tool_specs(
        catalog,
        &kotone_tools::catalog::Readiness {
            windows_ready: true,
            capture_ready: true,
            reason: None,
            ocr_ready: true,
            ocr_reason: None,
            host_tools_ready: true,
        },
    );
    let spec = external
        .iter()
        .find(|s| s["name"] == TOOL_AUTOMATION_SET_PARAMS)
        .unwrap();
    assert_eq!(spec["effect"], "local");
    // 程序里调不了
    let state = format!(
        "{:?}",
        crate::automation::ToolRules::with_catalog(settings, catalog)
            .state(TOOL_AUTOMATION_SET_PARAMS, Some(&BTreeMap::new()))
    );
    assert!(state.starts_with("Blocked"), "{state}");
}

/// 插件标准的检查（`kotone-plugin` 的 `plugin validate`）和 Kotone 读文件（`kotone_script::bundled::parse`）对得上：hello 带的
/// 文件两边都过；标准写明的毛病（`on.when` 写错——ADR 075 第 3 期起写对的两边都收，这一条以前是“要等 075”、不认识的键、参数 id 带 `-`、`secret` 参数、触发写错、id 和文件名不同名、
/// 没有 description 的参数）两边都不收。Kotone 这边多查的（cron 算不算得出来、程序是不是空的、程序里调自动化自己的工具）不在这里比。
#[test]
fn the_standard_check_and_kotone_agree_on_automation_files() {
    let hello = std::fs::read_to_string(hello_dir().join("automations/greet-aloud.luau")).unwrap();
    let header = |extra: &str| {
        format!("--[[kotone\nid = \"x\"\nname = \"试试\"\ndescription = \"试试\"\n{extra}\n]]\nsay(\"x\")\n")
    };
    let with_body = |extra: &str, body: &str| {
        format!("--[[kotone\nid = \"x\"\nname = \"试试\"\ndescription = \"试试\"\n{extra}\n]]\n{body}\n")
    };
    // （文件名，文字，清单里声明了热键资源，两边都该收）
    let cases: Vec<(&str, String, bool, bool)> = vec![
        ("greet-aloud", hello, false, true),
        ("x", header("on = { event = [\"hello.greeted\"], once_per_match = true }"), false, true),
        ("x", header("on = { event = \"hello.greeted\" }\ndefault_enabled = true"), false, true),
        ("x", header("schedule = \"0 8 * * *\""), false, true),
        ("x", header("[[params]]\nid = \"n\"\ntype = \"number\"\nlabel = \"几\"\ndescription = \"几次\"\nmin = 1\nmax = 3\ndefault = 2"), false, true),
        // 事件 data 的字段也在 args 里（hello.greeted 带 name、count）
        ("x", with_body("on = { event = [\"hello.greeted\"] }", "say(args.name .. tostring(args.count))"), false, true),
        // 热键：清单里声明了才收
        ("x", header("hotkey = { press = \"hold\" }"), true, true),
        ("x", header("hotkey = { press = \"hold\" }"), false, false),
        ("x", header("on = { state = \"hello\", when = \"greetings >= 3\" }"), false, true),
        ("x", header("on = { state = \"hello\", when = \"greetings >= 3\", for_secs = 3, reset_when = \"greetings < 1\" }"), false, true),
        ("x", header("on = { state = \"hello\" }"), false, false),
        ("x", header("on = { state = \"Hello There\", when = \"greetings >= 3\" }"), false, false),
        ("x", header("on = { state = \"hello\", when = \"greetings >= 3\", event = [\"hello.greeted\"] }"), false, false),
        ("x", header("on = { state = \"hello\", when = \"greetings >= 3\", for_secs = 99999 }"), false, false),
        // 命名空间的写法两边同一套（插件 id 的规矩，第 3 期审查）：数字开头、kotone 收；下划线、- 结尾、- 开头、超过 32 个字不收
        ("x", header("on = { state = \"9lives\", when = \"greetings >= 3\" }"), false, true),
        ("x", header("on = { state = \"kotone\", when = \"playing ~= nil\" }"), false, true),
        ("x", header("on = { state = \"my-plugin\", when = \"greetings >= 3\" }"), false, true),
        ("x", header("on = { state = \"my_plugin\", when = \"greetings >= 3\" }"), false, false),
        ("x", header("on = { state = \"plugin-\", when = \"greetings >= 3\" }"), false, false),
        ("x", header("on = { state = \"-plugin\", when = \"greetings >= 3\" }"), false, false),
        ("x", header(&format!("on = {{ state = \"{}\", when = \"greetings >= 3\" }}", "a".repeat(33))), false, false),
        ("x", header(&format!("on = {{ state = \"{}\", when = \"greetings >= 3\" }}", "a".repeat(32))), false, true),
        ("x", header("colour = \"red\""), false, false),
        ("x", header("on = { evnt = [\"hello.greeted\"] }"), false, false),
        ("x", header("on = { event = [] }"), false, false),
        ("x", header("on = { event = [\"hello.greeted\"], mode = \"twice\" }"), false, false),
        ("x", header("hotkey = { press = \"double\" }"), true, false),
        ("x", header("[[params]]\nid = \"how-to\"\ntype = \"string\"\nlabel = \"怎么\"\ndescription = \"说明\"\ndefault = \"a\""), false, false),
        ("x", header("[[params]]\nid = \"token\"\ntype = \"secret\"\nlabel = \"口令\"\ndescription = \"说明\""), false, false),
        ("x", header("[[params]]\nid = \"how\"\ntype = \"enum\"\nlabel = \"怎么\"\noptions = [\"a\"]\ndefault = \"a\""), false, false),
        // 缺 default
        ("x", header("[[params]]\nid = \"n\"\ntype = \"number\"\nlabel = \"几\"\ndescription = \"几次\""), false, false),
        ("y", header(""), false, false),
    ];
    for (stem, text, hotkey, ok) in cases {
        let kotone = kotone_script::bundled::parse("hello", stem, &text, hotkey);
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = std::fs::read_to_string(hello_dir().join("plugin.toml")).unwrap();
        if hotkey {
            manifest.push_str("\n[[resources]]\nkind = \"hotkey\"\nid = \"greet\"\nlabel = \"打招呼\"\ndescription = \"按一下打个招呼\"\n");
        }
        std::fs::write(dir.path().join("plugin.toml"), manifest).unwrap();
        std::fs::create_dir_all(dir.path().join("automations")).unwrap();
        std::fs::write(dir.path().join(format!("automations/{stem}.luau")), &text).unwrap();
        let report =
            kotone_plugin::bundle::validate_path(dir.path(), &kotone_plugin::Rules::default())
                .unwrap();
        let standard_fails = report
            .sections
            .iter()
            .filter(|s| s.title == "自动化")
            .flat_map(|s| s.lines.iter())
            .any(|l| l.level == kotone_plugin::bundle::Level::Fail);
        assert_eq!(kotone.is_ok(), ok, "Kotone：{text}\n{kotone:?}");
        assert_eq!(!standard_fails, ok, "标准：{text}\n{:#?}", report.sections);
        // 读事件字段的那条：标准这边也不提醒
        if text.contains("args.name") {
            assert!(
                !report
                    .sections
                    .iter()
                    .flat_map(|s| s.lines.iter())
                    .any(|l| l.text.contains("args.")),
                "{:#?}",
                report.sections
            );
        }
    }
}

/// 审查：几次刷新一起来时不能互相覆盖。先开始的那一次读到“插件开着”，读完、存之前停一下；这时玩家关了插件，又来一次刷新。
/// 后一次要等前一次存完才读（同一把锁），最后存着的是“插件关着”。没有这把锁时，后一次先存“关着”，前一次再把旧的“开着”存回去。
#[test]
fn refreshes_do_not_overwrite_each_other() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), true);
    let library =
        std::sync::Arc::new(AutomationLibrary::open(home.path().join("automations.json")).unwrap());
    let settings = std::sync::Arc::new(std::sync::RwLock::new(Settings::default()));
    let (read_tx, read_rx) = std::sync::mpsc::channel::<()>();
    let first = {
        let (host, library, settings) = (host.clone(), library.clone(), settings.clone());
        std::thread::spawn(move || {
            let events = |s: &Settings| events(&host, s);
            super::refresh_in(
                Some(&host),
                &[],
                &library,
                &|| settings.read().unwrap().clone(),
                &events,
                &|| {
                    let _ = read_tx.send(());
                    std::thread::sleep(std::time::Duration::from_millis(300));
                },
            )
            .unwrap();
        })
    };
    // 前一次已经读完（插件开着），正停在存之前
    read_rx.recv().unwrap();
    settings
        .write()
        .unwrap()
        .plugins
        .entry("hello".into())
        .or_default()
        .enabled = Some(false);
    let events_now = |s: &Settings| events(&host, s);
    super::refresh_in(
        Some(&host),
        &[],
        &library,
        &|| settings.read().unwrap().clone(),
        &events_now,
        &|| {},
    )
    .unwrap();
    first.join().unwrap();
    let view = library.get(ID).unwrap().instance.unwrap();
    assert_eq!(
        view.blocked.as_deref(),
        Some("pluginOff"),
        "最后存着的是新的"
    );
    tauri::async_runtime::block_on(host.shutdown());
}

/// 审查第 8 条：宿主不在时（还没起来、已经关了）的那次刷新只换旧插件表里内置插件那部分，宿主里的插件（这里是 hello）照上一次交的
/// 留着：它的实例不从列表里消失。宿主回来以后照常整份换。
///
/// 第 4 步 8d-2b：英雄联盟搬上插件桥，旧插件表空了（068 收尾连这条路一起删）。这条路还在，这里换成一个旧插件表样子的替身
/// （`builtin_tests::sample`，id 也叫 lol、带一条“这局完了”触发的自动化；以前用真的英雄联盟带的“打完一局夸一句”，现在叫
/// “英雄联盟这局打得特别好或特别差时她说几句”，它已经在插件桥的宿主里）。
#[test]
fn a_refresh_without_the_host_keeps_the_hosts_plugins() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), true);
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let settings = Settings::default();
    let cheer = "--[[kotone
id = \"game-end-cheer\"
name = \"示例\"
default_enabled = true
                 on = { event = [\"lol.done\"], game = \"lol\" }
]]
ask(\"x\")
";
    let sample = crate::automation::builtin_tests::sample(vec![(
        "game-end-cheer".into(),
        cheer.to_string(),
    )]);
    let registry = std::slice::from_ref(&sample);
    let sample_events =
        crate::automation::builtin_tests::events(kotone_plugin_api::Plugin::manifest(&*sample));
    let events = |s: &Settings| {
        let mut catalog = events(&host, s);
        for entry in sample_events.entries() {
            let _ = catalog.add(entry.clone());
        }
        catalog
    };
    super::refresh_in(
        Some(&host),
        registry,
        &library,
        &|| settings.clone(),
        &events,
        &|| {},
    )
    .unwrap();
    assert!(library.get(ID).is_some());
    assert!(library.get("lol.game-end-cheer").is_some());
    // 宿主不在：hello 照留，英雄联盟那部分照换（关了插件：标着插件关着）
    let mut off = Settings::default();
    off.plugins.entry("lol".into()).or_default().enabled = Some(false);
    super::refresh_in(None, registry, &library, &|| off.clone(), &events, &|| {}).unwrap();
    assert!(library.get(ID).is_some(), "宿主里的插件的实例不消失");
    assert_eq!(
        library
            .get("lol.game-end-cheer")
            .unwrap()
            .instance
            .unwrap()
            .blocked
            .as_deref(),
        Some("pluginOff")
    );
    let plugins: Vec<String> = library.bundles().into_iter().map(|b| b.plugin).collect();
    assert_eq!(
        plugins.iter().filter(|p| *p == "lol").count(),
        1,
        "内置的不重复：{plugins:?}"
    );
    tauri::async_runtime::block_on(host.shutdown());
}

/// 界面测试（`e2e/plugin-automations.spec.ts`）用的样本 `examples/hello/automation-instance.json` 就是后端给的样子：hello 带的那条，
/// 进程内装上、什么都没改时 `automation_get` 的结果（程序里不调工具：`tools` 空、`needsConfirm` false）。不手抄：过时了照提示更新。
#[test]
fn hellos_instance_matches_the_ui_sample() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), true);
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    sync(&library, &host, &settings);
    let item = library.get(ID).unwrap();
    let mut got = crate::automation::automation_json(&item, true);
    let lines = crate::automation::ToolRules::of(settings).lines(&item);
    assert!(lines.is_empty(), "hello 的程序不调工具");
    got["tools"] = json!([]);
    got["needsConfirm"] = json!(false);
    let path = hello_dir().join("automation-instance.json");
    let sample: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(
        got,
        sample,
        "样本过时了：照下面这份更新 {}\n{}",
        path.display(),
        serde_json::to_string_pretty(&got).unwrap()
    );
    tauri::async_runtime::block_on(host.shutdown());
}

/// 用到游戏窗口的内置插件自带自动化：（插件，自动化，为什么）。不在这里的都不用游戏窗口——只放卡片、说话、调工具，游戏不在前台、
/// 玩家切出去时照样跑（[`kotone_script::library::ProgramUses`]：用到窗口的安排时要前台是允许自动化输入的游戏）。
const USES_THE_GAME_WINDOW: &[(&str, &str, &str)] = &[
    (
        "lol",
        "shout-ally-records",
        "喊我方战绩：chat() 发到游戏的队伍聊天",
    ),
    (
        "lol",
        "shout-enemy-flash",
        "喊对面闪现：chat() 发到游戏的队伍聊天",
    ),
    (
        "lol",
        "shout-enemy-records",
        "喊对面战绩：chat() 发到游戏的队伍聊天",
    ),
    (
        "lol",
        "shout-premade",
        "喊开黑情况：chat() 发到游戏的队伍聊天",
    ),
    (
        "voice-input",
        "talk",
        "语音输入：听一句、处理完 chat() 发到游戏聊天",
    ),
    (
        "voice-input",
        "resend-last",
        "重发最近一条：chat() 把上一句再发到游戏聊天",
    ),
];

/// 自己往游戏里按键、打字、点鼠标的内置插件自带自动化（[`kotone_script::library::presses_keys`]，插件带的要玩家确认这一条）：
/// （插件，自动化，为什么）。现在一条都没有——发到游戏聊天走 `chat()`，不算自己按键。
const PRESSES_KEYS: &[(&str, &str, &str)] = &[];

/// 每个内置插件自带的自动化（各插件的 `AUTOMATIONS`，照启动时交给宿主的那份，读法照插件标准）用不用游戏窗口、自己按不按键，
/// 和上面两张写死的名单一样。程序里单写一个 `key`（例如局部变量 `local key = …`、`{ key = key }`）会被当成按键函数，自动化就
/// 绑了游戏窗口、权限说明里写成“自己按键”：网易云的登录卡片两条（7a 发现）、语音输入的“开关文字处理”（9a 审查发现）都踩过，
/// 变量改了名（`card_key`、`param_key`）。插件文件夹里的 `automations/*.luau` 也都在这份里（新加的一条漏编进来也会挂）。
#[test]
fn every_bundled_automation_uses_the_window_and_presses_keys_only_as_listed() {
    use kotone_script::library::{presses_keys, ProgramUses};
    let embedded = crate::plugins::host::builtin::automations();
    let mut seen: Vec<(String, String)> = Vec::new();
    for (plugin, files) in &embedded {
        for (file, text) in files.iter() {
            let stem = file.strip_suffix(".luau").unwrap();
            let bundled = kotone_script::bundled::parse(plugin, stem, text, true)
                .unwrap_or_else(|e| panic!("{plugin}/{file}：{e}"));
            let uses = ProgramUses::of(&bundled.body);
            let listed = |list: &[(&str, &str, &str)]| {
                list.iter()
                    .any(|(p, a, why)| *p == plugin && *a == stem && !why.is_empty())
            };
            assert_eq!(
                uses.window,
                listed(USES_THE_GAME_WINDOW),
                "{plugin}/{stem} 用不用游戏窗口和名单不一样"
            );
            if uses.window {
                assert!(
                    ProgramUses::window_only_for_chat(&bundled.body),
                    "{plugin}/{stem} 用到窗口的只有 chat()"
                );
            }
            assert_eq!(
                presses_keys(&bundled.body),
                listed(PRESSES_KEYS),
                "{plugin}/{stem} 自己按不按键和名单不一样"
            );
            seen.push((plugin.clone(), stem.to_string()));
        }
    }
    // 名单里的每一项都真有这条自动化
    for (plugin, stem, _) in USES_THE_GAME_WINDOW.iter().chain(PRESSES_KEYS) {
        assert!(
            seen.iter().any(|(p, s)| p == plugin && s == stem),
            "名单里的 {plugin}/{stem} 没有"
        );
    }
    // 插件文件夹里的 automations/*.luau 都编进来了（插件 id 就是文件夹名）
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../plugins");
    let mut on_disk = Vec::new();
    for entry in std::fs::read_dir(&plugins).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(files) = std::fs::read_dir(dir.join("automations")) else {
            continue;
        };
        let plugin = dir.file_name().unwrap().to_string_lossy().into_owned();
        for file in files {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|e| e == "luau") {
                let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
                on_disk.push((plugin.clone(), stem));
            }
        }
    }
    on_disk.sort();
    seen.sort();
    assert!(on_disk.len() >= 30, "{on_disk:?}");
    assert_eq!(seen, on_disk, "编进来的和插件文件夹里的不一样");
}
