//! 清单 0.2 的正反例（ADR 065 第 1 期）：完整的样例清单每一段都过；每一段至少有一个被拒绝的写法。

use std::path::{Path, PathBuf};

use kotone_plugin::{Manifest, Problem, ReadError, Rules, Severity, Start};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/farm/plugin.toml")
}

fn full_text() -> String {
    std::fs::read_to_string(fixture()).unwrap()
}

const BASE: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "farm"
name = "农场"
version = "0.2.0"
"#;

const TOOL: &str = r#"
[[tools]]
name = "farm.status"
description = "看收成"
effect = "read"
visible_to = ["companion"]
"#;

const EVENT: &str = r#"
[[events]]
name = "farm.ripe"
label = "地熟了"
schema = { type = "object", properties = { from = { type = "string", description = "之前的状态" }, to = { type = "string", description = "现在的状态" } } }
"#;

fn parse(text: &str) -> Manifest {
    Manifest::from_toml(text).unwrap_or_else(|e| panic!("{e}\n---\n{text}"))
}

/// 读得进来，检查出错误；错误的位置以 `at` 开头。
fn rejects(text: &str, at: &str) {
    rejects_with(text, at, Rules::default());
}

/// 同 [`rejects`]，按给的规矩查（内置插件才能用的写法，按内置插件查）。
fn rejects_with(text: &str, at: &str, rules: Rules) {
    let manifest = parse(text);
    let problems = manifest.validate(&rules);
    assert!(
        problems
            .iter()
            .any(|p| p.severity == Severity::Error && p.at.starts_with(at)),
        "应该在 {at} 报错，实际：{problems:#?}\n---\n{text}"
    );
}

/// 读不进来（格式错），错误里提到 `hint`。
fn unreadable(text: &str, hint: &str) {
    match Manifest::from_toml(text) {
        Err(ReadError::Format(e)) => assert!(e.contains(hint), "{e}\n---\n{text}"),
        other => panic!("应该读不进来（提到 {hint}），实际：{other:?}\n---\n{text}"),
    }
}

fn with(extra: &str) -> String {
    format!("{BASE}{extra}")
}

fn replace(from: &str, to: &str) -> String {
    assert!(BASE.contains(from));
    BASE.replace(from, to)
}

#[test]
fn the_full_sample_has_no_problems() {
    let manifest = parse(&full_text());
    let problems = manifest.validate(&Rules::default());
    assert!(problems.is_empty(), "{problems:#?}");
    assert_eq!(manifest.id, "farm");
    assert_eq!(manifest.tools.len(), 3);
    assert_eq!(
        manifest.start(),
        Some(Start::OnGame(vec!["farmsim".into()]))
    );
    assert_eq!(manifest.settings.as_ref().unwrap().fields.len(), 3);
}

#[test]
fn the_minimal_manifest_has_only_the_six_required_fields() {
    let manifest = parse(BASE);
    assert!(manifest.validate(&Rules::default()).is_empty());
    assert_eq!(
        manifest.start(),
        Some(Start::OnDemand),
        "不写 [activation] = 用到才启动"
    );
    for field in [
        "manifest_version",
        "kotone",
        "bridge_api",
        "id",
        "name",
        "version",
    ] {
        let text: String = BASE
            .lines()
            .filter(|l| !l.starts_with(&format!("{field} =")))
            .collect::<Vec<_>>()
            .join("\n");
        match Manifest::from_toml(&text) {
            Err(ReadError::Legacy) => assert_eq!(field, "manifest_version"),
            Err(ReadError::Format(e)) => assert!(e.contains(field), "{e}"),
            other => panic!("少了 {field} 应该读不进来：{other:?}"),
        }
    }
}

#[test]
fn toml_and_json_read_into_the_same_type() {
    let from_toml = parse(&full_text());
    let json = from_toml.to_json();
    let from_json = Manifest::from_json(&json).unwrap();
    assert_eq!(from_toml, from_json);
    assert!(Manifest::from_json("[1]").is_err());
    // 顶层的 $schema 给编辑器用，读得进来
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
    value["$schema"] = serde_json::json!(kotone_plugin::SCHEMA_ID);
    let with_schema = Manifest::from_json(&value.to_string()).unwrap();
    assert_eq!(
        with_schema.schema.as_deref(),
        Some(kotone_plugin::SCHEMA_ID)
    );
    assert!(with_schema.validate(&Rules::default()).is_empty());
    assert!(matches!(
        Manifest::from_json(r#"{"standard": "0.1", "events": []}"#),
        Err(ReadError::Legacy)
    ));
}

/// 第 4 步 9e-2：Windows 上 `core.autocrlf=true` 签出来的 `plugin.toml` 是 `\r\n`（仓库没有 `.gitattributes`）。读之前换行统一成
/// `\n`（老契约也这样）：多行字符串里的换行和 `\n` 的那份读出来一样，整份清单也一样。
#[test]
fn crlf_manifests_read_the_same_as_lf() {
    let lf = format!(
        "{BASE}description = \"\"\"\n第一行\n第二行\n\"\"\"\n{TOOL}\n[[tools]]\nname = \"farm.note\"\ndescription = '''\n照原样\n两行'''\neffect = \"read\"\nvisible_to = [\"companion\"]\n"
    );
    let crlf = lf.replace('\n', "\r\n");
    assert!(crlf.contains("\r\n") && !lf.contains('\r'));
    let from_lf = parse(&lf);
    let from_crlf = parse(&crlf);
    assert_eq!(from_crlf.description, "第一行\n第二行\n");
    assert_eq!(from_crlf.tools[1].description, "照原样\n两行");
    assert_eq!(from_crlf, from_lf);
    // 整份样例清单也一样
    let full = full_text().replace("\r\n", "\n");
    assert_eq!(parse(&full.replace('\n', "\r\n")), parse(&full));
}

#[test]
fn old_manifests_are_told_to_upgrade() {
    // Kotone 0.1 内置插件的 plugin.toml（没有 manifest_version）
    let old = "id = \"farm\"\nname = \"农场\"\ndescription = \"x\"\n[[pushes]]\nid = \"a\"\n";
    let err = Manifest::from_toml(old).unwrap_err();
    assert_eq!(err, ReadError::Legacy);
    assert!(err.to_string().contains("0.2"));
    assert!(matches!(
        Manifest::from_toml(&replace("manifest_version = 2", "manifest_version = 1")),
        Err(ReadError::Version(v)) if v == "1"
    ));
    assert!(matches!(
        Manifest::from_toml(&replace("manifest_version = 2", "manifest_version = \"2\"")),
        Err(ReadError::Version(_))
    ));
}

#[test]
fn top_level_rejections() {
    unreadable(&with("colour = \"red\"\n"), "colour");
    rejects(&replace("id = \"farm\"", "id = \"Farm\""), "id");
    rejects(&replace("id = \"farm\"", "id = \"kotone\""), "id");
    rejects(&replace("id = \"farm\"", "id = \"game\""), "id");
    rejects(&replace("bridge_api = 1", "bridge_api = 2"), "bridge_api");
    rejects(&replace("bridge_api = 1", "bridge_api = 0"), "bridge_api");
    rejects(
        &replace("version = \"0.2.0\"", "version = \"1\""),
        "version",
    );
    rejects(
        &replace("kotone = \">=0.2\"", "kotone = \"latest\""),
        "kotone",
    );
    rejects(&replace("name = \"农场\"", "name = \"  \""), "name");
}

#[test]
fn built_in_ids_are_only_for_built_in_plugins() {
    let text = replace("id = \"farm\"", "id = \"lol\"");
    let manifest = parse(&text);
    assert!(manifest
        .validate(&Rules::default())
        .iter()
        .any(|p| p.at == "id" && p.is_error()));
    assert!(manifest.validate(&Rules { builtin: true }).is_empty());
}

#[test]
fn tools_rejections() {
    rejects(
        &with(&TOOL.replace("farm.status", "status")),
        "tools[0].name",
    );
    rejects(
        &with(&TOOL.replace("farm.status", "kotone.status")),
        "tools[0].name",
    );
    rejects(
        &with(&TOOL.replace("farm.status", "farm.Status")),
        "tools[0].name",
    );
    rejects(&with(&format!("{TOOL}{TOOL}")), "tools[1].name");
    rejects(
        &with(&TOOL.replace("description = \"看收成\"", "description = \"\"")),
        "tools[0].description",
    );
    rejects(
        &with(&format!("{TOOL}input_schema = {{ type = \"array\" }}\n")),
        "tools[0].input_schema",
    );
    rejects(
        &with(&format!("{TOOL}input_schema = {{ type = \"object\", properties = {{ a = {{ type = \"text\" }} }} }}\n")),
        "tools[0].input_schema",
    );
    unreadable(
        &with(&TOOL.replace("\"read\"", "\"dangerous\"")),
        "dangerous",
    );
    unreadable(&with(&TOOL.replace("[\"companion\"]", "[\"she\"]")), "she");
    unreadable(
        &with(&TOOL.replace("visible_to = [\"companion\"]\n", "")),
        "visible_to",
    );
    unreadable(&with(&format!("{TOOL}side_effects = []\n")), "side_effects");
}

#[test]
fn effect_and_audience_use_the_catalog_words() {
    let text = with(&TOOL.replace(
        "visible_to = [\"companion\"]",
        "visible_to = [\"companion\", \"automation\", \"page\", \"external\"]",
    ));
    for effect in ["read", "local", "game", "external"] {
        let manifest = parse(&text.replace("effect = \"read\"", &format!("effect = \"{effect}\"")));
        assert_eq!(manifest.tools[0].effect.as_str(), effect);
    }
    let manifest = parse(&text);
    let words: Vec<&str> = manifest.tools[0]
        .visible_to
        .iter()
        .map(|a| a.as_str())
        .collect();
    assert_eq!(words, ["companion", "automation", "page", "external"]);
}

#[test]
fn events_rejections() {
    rejects(
        &with(&EVENT.replace("farm.ripe", "farm.a.ripe")),
        "events[0].name",
    );
    rejects(&with(&EVENT.replace("farm.ripe", "ripe")), "events[0].name");
    rejects(
        &with(&EVENT.replace("label = \"地熟了\"", "label = \"\"")),
        "events[0].label",
    );
    rejects(&with(&format!("{EVENT}version = 0\n")), "events[0].version");
    rejects(
        &with(&format!("{EVENT}needs = [\"cloud\"]\n")),
        "events[0].needs",
    );
    rejects(
        &with(&EVENT.replace(
            "type = \"object\", properties",
            "type = \"array\", properties",
        )),
        "events[0].schema",
    );
    rejects(
        &with(&EVENT.replace("type = \"string\"", "type = \"str\"")),
        "events[0].schema",
    );
    rejects(&with(&format!("{EVENT}{EVENT}")), "events[1].name");
    unreadable(&with(&EVENT.replace("schema = ", "data = ")), "data");
}

/// 事件的 `starts_match`（第 4 步 7a 审查：CS2 的“新的一张图”）：读得进来、默认 false；内置插件写了没问题，第三方插件写了只提醒
/// （宿主也只认 Kotone 自己带的插件的，[`kotone_plugin::host::PluginHost::catalog_entries`]）。
#[test]
fn starts_match_only_counts_for_built_in_plugins() {
    const STARTED: &str = r#"
[[events]]
name = "farm.new_day"
label = "新的一天"
starts_match = true
schema = { type = "object", properties = { day = { type = "integer", description = "第几天" } } }
"#;
    let ok = parse(&with(&format!(
        "[activation]
always = true
{STARTED}"
    )));
    assert!(ok.events[0].starts_match);
    assert!(!parse(&with(EVENT)).events[0].starts_match, "默认 false");
    let builtin = ok.validate(&Rules { builtin: true });
    assert!(builtin.is_empty(), "{builtin:#?}");
    let third_party = ok.validate(&Rules::default());
    assert!(
        third_party
            .iter()
            .any(|p| p.severity == Severity::Warning && p.at == "events[0].starts_match"),
        "{third_party:#?}"
    );
    assert!(third_party.iter().all(|p| p.severity != Severity::Error));
}

/// 事件的 `signal`（第 4 步 ADR 069 第 1 期）：报“游戏开了 / 关了”的事件 `schema` 里要有必填的字符串 `game`；一种信号只能一件事
/// 报；第三方插件写了只提醒（地基只认 Kotone 自己带的插件的）。
#[test]
fn signals_need_a_game_field_and_only_count_for_built_in_plugins() {
    const STARTED: &str = r#"
[[events]]
name = "farm.opened"
label = "开了"
signal = "game_started"
schema = { type = "object", properties = { game = { type = "string", description = "哪个游戏" } }, required = ["game"] }
"#;
    // 报信号的插件一直开着（不然会多一条“发事件却按需启动”的提醒）
    let ok = parse(&with(&format!(
        "[activation]
always = true
{STARTED}"
    )));
    assert_eq!(
        ok.events[0].signal,
        Some(kotone_plugin::Signal::GameStarted)
    );
    let builtin = ok.validate(&Rules { builtin: true });
    assert!(builtin.is_empty(), "{builtin:#?}");
    let third_party = ok.validate(&Rules::default());
    assert!(
        third_party
            .iter()
            .any(|p| p.severity == Severity::Warning && p.at == "events[0].signal"),
        "{third_party:#?}"
    );
    assert!(third_party.iter().all(|p| p.severity != Severity::Error));
    // 没有必填的 game
    rejects(
        &with(&STARTED.replace(", required = [\"game\"]", "")),
        "events[0].signal",
    );
    rejects(
        &with(&STARTED.replace("game = { type = \"string\"", "game = { type = \"integer\"")),
        "events[0].signal",
    );
    // 同一种信号两件事报
    rejects(
        &with(&format!(
            "{STARTED}{}",
            STARTED.replace("farm.opened", "farm.opened_again")
        )),
        "events[1].signal",
    );
    unreadable(
        &with(&STARTED.replace("game_started", "game_paused")),
        "game_paused",
    );
}

#[test]
fn state_rejections() {
    rejects(
        &with("[state]\nschema = { type = \"array\" }\n"),
        "state.schema",
    );
    rejects(
        &with("[state]\nschema = { type = \"object\", required = \"gold\" }\n"),
        "state.schema",
    );
    unreadable(&with("[state]\ntype = \"object\"\n"), "type");
    // 合法的状态 Schema 没有错
    let ok = parse(&with(
        "[activation]\nalways = true\n[state]\nschema = { type = \"object\", properties = { gold = { type = \"integer\", description = \"金币\" } } }\n",
    ));
    assert!(ok.validate(&Rules::default()).is_empty());
}

const SEND_TOOL: &str = r#"
[[tools]]
name = "farm.send"
description = "发聊天"
effect = "external"
visible_to = []
"#;

#[test]
fn methods_rejections() {
    let keys = "keys = { open = \"Enter\", send = \"Enter\" }";
    let method = |entry: &str, body: &str| {
        // 只有用到工具的方法才带上那个工具（没人用、谁都看不到的工具会被提醒）
        let tool = if body.contains("tool =") {
            SEND_TOOL
        } else {
            ""
        };
        // 发聊天、读聊天的方法要写 games（065 第 3 期审查）：没写的这里补上，下面单独测没写的
        let games = if entry.starts_with("game_chat") && !body.contains("games") {
            "games = [\"farmsim\"]"
        } else {
            ""
        };
        format!("{tool}\n[[methods]]\nname = \"farm.chat\"\nentry = \"{entry}\"\n{games}\n{body}\n")
    };
    // 正例：按键给 game_chat.send，工具给三个入口都行
    for text in [
        with(&method("game_chat.send", keys)),
        with(&method("game_chat.send", "tool = \"farm.send\"")),
        with(&method("game_chat.read", "tool = \"farm.send\"")),
        with(&method("game_voice.say", "tool = \"farm.send\"")),
    ] {
        assert!(
            parse(&text).validate(&Rules::default()).is_empty(),
            "{text}"
        );
    }
    rejects(
        &with(&method(
            "game_chat.send",
            &format!("{keys}\ntool = \"farm.send\""),
        )),
        "methods[0]",
    );
    rejects(&with(&method("game_chat.send", "")), "methods[0]");
    rejects(&with(&method("game_voice.say", keys)), "methods[0].keys");
    rejects(&with(&method("game_chat.read", keys)), "methods[0].keys");
    rejects(
        &with(&method("game_chat.send", "tool = \"farm.nope\"")),
        "methods[0].tool",
    );
    rejects(
        &with(&method(
            "game_chat.send",
            "keys = { open = \"Enter\", send = \"Enter\", pre_open_ms = 1500, pre_send_ms = 1500 }",
        )),
        "methods[0].keys",
    );
    rejects(
        &with(&method(
            "game_chat.send",
            "keys = { open = \"\", send = \"\" }",
        )),
        "methods[0].keys",
    );
    rejects(
        &with(&method(
            "game_chat.send",
            "keys = { open = \"Enter\", send = \"Enter\", channels = [{ id = \"a\", label = \"A\", default = true }, { id = \"b\", label = \"B\", default = true }] }",
        )),
        "methods[0].keys.channels",
    );
    rejects(
        &with(&method(
            "game_chat.send",
            &format!("{keys}\ngames = [\"Farm Sim\"]"),
        )),
        "methods[0].games",
    );
    rejects(
        &with(&method("game_chat.send", keys).replace("farm.chat", "chat")),
        "methods[0].name",
    );
    // 发聊天、读聊天的方法没写 games：报错；游戏语音（跨游戏）不用写
    for entry in ["game_chat.send", "game_chat.read"] {
        let body = if entry == "game_chat.send" {
            format!("{keys}\ngames = []")
        } else {
            "tool = \"farm.send\"\ngames = []".to_string()
        };
        rejects(&with(&method(entry, &body)), "methods[0].games");
    }
    assert!(
        parse(&with(&method("game_voice.say", "tool = \"farm.send\"")))
            .validate(&Rules::default())
            .is_empty()
    );
    unreadable(&with(&method("game_chat.write", keys)), "game_chat.write");
    unreadable(
        &with(&method(
            "game_chat.send",
            &format!("{keys}\nscene = \"lobby\""),
        )),
        "lobby",
    );
}

/// ADR 070 第 2 期：发聊天的方法可以写玩家选的频道在状态表的哪一项（`channel_in_state`）、切频道的工具（`channel_next`）；
/// 状态表里没有那一项、工具没声明、写在别的入口上都报错。
#[test]
fn chosen_channel_and_channel_next_on_a_chat_method() {
    let state = "
[activation]
always = true

[state]
schema = { type = \"object\", properties = { channel = { type = \"object\", description = \"选的频道\" } } }
";
    let text = |entry: &str, body: &str| {
        with(&format!(
            "{SEND_TOOL}
[[methods]]
name = \"farm.chat\"
entry = \"{entry}\"
games = [\"farmsim\"]
{body}
{state}"
        ))
    };
    let keys = "keys = { open = \"Enter\", send = \"Enter\" }";
    let ok = text(
        "game_chat.send",
        &format!(
            "{keys}
channel_in_state = \"channel\"
channel_next = \"farm.send\""
        ),
    );
    let manifest = parse(&ok);
    assert!(manifest.validate(&Rules::default()).is_empty(), "{ok}");
    assert_eq!(
        manifest.methods[0].channel_in_state.as_deref(),
        Some("channel")
    );
    assert_eq!(
        manifest.methods[0].channel_next.as_deref(),
        Some("farm.send")
    );
    rejects(
        &text(
            "game_chat.send",
            &format!(
                "{keys}
channel_in_state = \"chosen\""
            ),
        ),
        "methods[0].channel_in_state",
    );
    rejects(
        &text(
            "game_chat.send",
            &format!(
                "{keys}
channel_next = \"farm.nope\""
            ),
        ),
        "methods[0].channel_next",
    );
    rejects(
        &text(
            "game_chat.read",
            "tool = \"farm.send\"
channel_next = \"farm.send\"",
        ),
        "methods[0]",
    );
}

/// ADR 069 第 2 期下半：按键数据可以写在状态表里（`keys_in_state`，按游戏给）、带 Source 2 控制台通道；`[hotwords]` 给识别
/// 时的热词。
#[test]
fn key_data_in_state_console_and_hotwords() {
    let state = "\n[activation]\nalways = true\n\n[state]\nschema = { type = \"object\", properties = { chat = { type = \"object\", description = \"按键\" } } }\n";
    let in_state = |body: &str| {
        with(&format!(
            "
[[methods]]
name = \"farm.chat\"
entry = \"game_chat.send\"
{body}
{state}"
        ))
    };
    // keys_in_state、控制台通道只给 Kotone 自己带的插件（ADR 069 第 2 期下半审查）：下面按内置插件查，第三方插件写了报错
    let builtin = Rules { builtin: true };
    let rejects = |text: &str, at: &str| rejects_with(text, at, builtin);
    // 正例：不写 games（给哪些游戏由状态表里那一项的键决定）
    let ok = in_state("keys_in_state = \"chat\"");
    rejects_with(&ok, "methods[0].keys_in_state", Rules::default());
    let problems = parse(&ok).validate(&builtin);
    assert!(
        problems.is_empty(),
        "{problems:#?}
{ok}"
    );
    // 状态表里没声明那一项、又写 games、又给 keys、给了别的入口：都不行
    rejects(
        &in_state("keys_in_state = \"nope\""),
        "methods[0].keys_in_state",
    );
    rejects(
        &in_state(
            "keys_in_state = \"chat\"
games = [\"farmsim\"]",
        ),
        "methods[0].games",
    );
    rejects(
        &in_state(
            "keys_in_state = \"chat\"
keys = { open = \"Enter\", send = \"Enter\" }",
        ),
        "methods[0]",
    );
    rejects(
        &with(&format!(
            "
[[methods]]
name = \"farm.chat\"
entry = \"game_voice.say\"
keys_in_state = \"chat\"
{state}"
        )),
        "methods[0].keys",
    );
    // 控制台通道：cfg 目录相对、以 cfg 结尾；触发键 F13–F23；频道的命令只有 say / say_team
    let console = |console: &str, channel: &str| {
        with(&format!(
            "
[[methods]]
name = \"farm.chat\"
entry = \"game_chat.send\"
games = [\"farmsim\"]
keys = {{ open = \"Enter\", send = \"Enter\", console = {{ {console} }}, channels = [{{ id = \"team\", label = \"队伍\", default = true{channel} }}] }}
"
        ))
    };
    let ok = console("cfg_dir = \"game/farm/cfg\"", ", console = \"say_team\"");
    assert!(parse(&ok).validate(&builtin).is_empty(), "{ok}");
    rejects_with(&ok, "methods[0].keys.console", Rules::default());
    // 只在频道上写了控制台命令也一样
    let channel_only = with(
        "
[[methods]]
name = \"farm.chat\"
entry = \"game_chat.send\"
games = [\"farmsim\"]
keys = { open = \"Enter\", send = \"Enter\", channels = [{ id = \"team\", label = \"队伍\", default = true, console = \"say_team\" }] }
",
    );
    assert!(parse(&channel_only).validate(&builtin).is_empty());
    rejects_with(&channel_only, "methods[0].keys.console", Rules::default());
    for (bad, at) in [
        (
            console("cfg_dir = \"C:/farm/cfg\"", ""),
            "methods[0].keys.console.cfg_dir",
        ),
        (
            console("cfg_dir = \"game/../cfg\"", ""),
            "methods[0].keys.console.cfg_dir",
        ),
        (
            console("cfg_dir = \"game/farm\"", ""),
            "methods[0].keys.console.cfg_dir",
        ),
        (
            console("cfg_dir = \"game/cfg\", trigger_key = \"F24\"", ""),
            "methods[0].keys.console.trigger_key",
        ),
        (
            console("cfg_dir = \"game/cfg\"", ", console = \"exec x\""),
            "methods[0].keys.channels[0].console",
        ),
    ] {
        rejects(&bad, at);
    }
    // 热词：工具要在 [[tools]] 里、只读；用到了就不算“没人用的工具”
    let hotwords = |effect: &str, tool: &str| {
        with(&format!(
            "
[[tools]]
name = \"farm.words\"
description = \"热词\"
effect = \"{effect}\"
visible_to = []

[hotwords]
tool = \"{tool}\"
"
        ))
    };
    let ok = hotwords("read", "farm.words");
    assert!(parse(&ok).validate(&Rules::default()).is_empty(), "{ok}");
    rejects(&hotwords("read", "farm.nope"), "hotwords.tool");
    rejects(&hotwords("local", "farm.words"), "hotwords.tool");
}

#[test]
fn resources_rejections() {
    let region = "[[resources]]\nkind = \"screen_region\"\nid = \"minimap\"\nlabel = \"小地图\"\ndescription = \"让开小地图\"\nspace = \"game\"\n";
    assert!(
        parse(&with(&format!("{region}rect = [0.8, 0.7, 1.0, 1.0]\n")))
            .validate(&Rules::default())
            .is_empty()
    );
    rejects(&with(region), "resources[0].rect");
    rejects(
        &with(&format!("{region}rect = [0.8, 0.7, 1.2, 1.0]\n")),
        "resources[0].rect",
    );
    rejects(
        &with(&format!("{region}rect = [0.9, 0.7, 0.8, 1.0]\n")),
        "resources[0].rect",
    );
    rejects(
        &with("[[resources]]\nkind = \"microphone\"\nid = \"mic\"\ndescription = \"听\"\nrect = [0, 0, 1, 1]\n"),
        "resources[0]",
    );
    rejects(
        &with("[[resources]]\nkind = \"microphone\"\nid = \"Mic\"\ndescription = \"听\"\n"),
        "resources[0].id",
    );
    rejects(
        &with("[[resources]]\nkind = \"speaker\"\nid = \"out\"\ndescription = \"\"\n"),
        "resources[0].description",
    );
    unreadable(
        &with("[[resources]]\nkind = \"camera\"\nid = \"cam\"\ndescription = \"看\"\n"),
        "camera",
    );
    unreadable(&with(&format!("{region}rect = [0.8, 0.7, 1.0]\n")), "rect");
}

/// 第 4 步 9e-1：可选的 `games`（关联的游戏，和启动时机分开写；只加不减）。游戏 id 的规矩和 `on_game` 一样；关联的游戏是
/// `on_game` 加上 `games`（去掉重复、照写的顺序）；不写的插件照旧（一直开着、按需启动的不挂在哪个游戏上）。
#[test]
fn games_are_optional_and_add_to_on_game() {
    let manifest = parse(&with("games = [\"farmsim\"]\nactivation = \"always\"\n"));
    assert!(manifest.validate(&Rules::default()).is_empty());
    assert_eq!(manifest.games, ["farmsim"]);
    assert_eq!(manifest.all_games(), ["farmsim"]);
    let both = parse(&with(
        "games = [\"farmsim\", \"fishing\"]\nactivation = { on_game = [\"fishing\", \"mining\"] }\n",
    ));
    assert!(both.validate(&Rules::default()).is_empty());
    assert_eq!(both.all_games(), ["fishing", "mining", "farmsim"]);
    let none = parse(&with("activation = \"always\"\n"));
    assert!(none.games.is_empty() && none.all_games().is_empty());
    assert!(!none.to_json().contains("games"), "不写就不写出去");
    rejects(&with("games = [\"Farm Sim\"]\n"), "games");
    let twice = parse(&with("games = [\"farmsim\", \"farmsim\"]\n"));
    assert!(twice
        .validate(&Rules::default())
        .iter()
        .any(|p| p.severity == Severity::Warning && p.at == "games"));
}

#[test]
fn activation_rejections() {
    for ok in [
        "always = true",
        "on_demand = true",
        "on_game = [\"farmsim\"]",
    ] {
        let manifest = parse(&with(&format!("[activation]\n{ok}\n")));
        assert!(manifest.validate(&Rules::default()).is_empty(), "{ok}");
    }
    rejects(
        &with("[activation]\nalways = true\non_demand = true\n"),
        "activation",
    );
    rejects(
        &with("[activation]\nalways = true\non_game = [\"farmsim\"]\n"),
        "activation",
    );
    rejects(&with("[activation]\n"), "activation");
    rejects(&with("[activation]\non_game = []\n"), "activation.on_game");
    rejects(
        &with("[activation]\non_game = [\"Farm\"]\n"),
        "activation.on_game",
    );
    unreadable(&with("[activation]\nsometimes = true\n"), "sometimes");
    // 字符串和行内表的写法（ADR 069：activation = "always"）
    for (text, start) in [
        ("activation = \"always\"", Start::Always),
        ("activation = \"on_demand\"", Start::OnDemand),
        (
            "activation = { on_game = [\"farmsim\"] }",
            Start::OnGame(vec!["farmsim".into()]),
        ),
        ("activation = { always = true }", Start::Always),
    ] {
        let manifest = parse(&with(&format!("{text}\n")));
        assert!(manifest.validate(&Rules::default()).is_empty(), "{text}");
        assert_eq!(manifest.start(), Some(start), "{text}");
        // JSON 来源同一个写法
        let back = Manifest::from_json(&manifest.to_json()).unwrap();
        assert_eq!(back, manifest, "{text}");
    }
    unreadable(&with("activation = \"on_game\"\n"), "on_game");
    unreadable(&with("activation = \"sometimes\"\n"), "sometimes");
    unreadable(&with("activation = true\n"), "activation");
    rejects(
        &with("activation = { on_game = [] }\n"),
        "activation.on_game",
    );
    // 发事件的插件没写启动时机：提醒
    let manifest = parse(&with(EVENT));
    let problems = manifest.validate(&Rules::default());
    assert!(problems
        .iter()
        .any(|p| p.at == "activation" && p.severity == Severity::Warning));
}

#[test]
fn requires_and_uses_rejections() {
    let top = |line: &str| {
        BASE.replacen(
            "manifest_version = 2",
            &format!("manifest_version = 2\n{line}"),
            1,
        )
    };
    rejects(&top("requires = [\"farm\"]"), "requires[0]");
    rejects(&top("requires = [\"Bad Id\"]"), "requires[0]");
    rejects(&top("requires = [\"kotone\"]"), "requires[0]");
    rejects(
        &top("requires = [\"music\"]\nuses = [\"music\"]"),
        "uses[0]",
    );
    assert!(
        parse(&top("requires = [\"game-library\"]\nuses = [\"music\"]"))
            .validate(&Rules::default())
            .is_empty()
    );
}

#[test]
fn ui_rejections() {
    rejects(
        &with("[[pages]]\nuri = \"ui://other/main\"\ntitle = \"x\"\n"),
        "pages[0].uri",
    );
    rejects(
        &with("[[pages]]\nuri = \"ui://kotone/farm/main\"\ntitle = \"x\"\n"),
        "pages[0].uri",
    );
    rejects(
        &with("[[pages]]\nuri = \"ui://farm/main\"\ntitle = \"\"\n"),
        "pages[0].title",
    );
    rejects(
        &with("[[pages]]\nuri = \"ui://farm/main\"\ntitle = \"x\"\nneeds = [\"cloud\"]\n"),
        "pages[0].needs",
    );
    rejects(
        &with("[[pages]]\nuri = \"ui://farm/main\"\ntitle = \"x\"\n[[pages]]\nuri = \"ui://farm/main\"\ntitle = \"y\"\n"),
        "pages[1].uri",
    );
    rejects(
        &with("[[cards]]\nuri = \"https://farm/card\"\ntitle = \"x\"\n"),
        "cards[0].uri",
    );
    rejects(&with("[sidebar]\nuri = \"ui://farm/\"\n"), "sidebar.uri");
    unreadable(
        &with("[[cards]]\nuri = \"ui://farm/c\"\ntitle = \"x\"\nsize = \"big\"\n"),
        "size",
    );
}

/// 工具的结果卡片（`result_card`，第 4 步 7b 审查加的）：要指向本插件 `[[cards]]` 里声明的卡片——页面（`[[pages]]`）、
/// 别的插件的、没声明的都报错；不写照旧没问题。
#[test]
fn a_result_card_must_be_one_of_the_plugins_cards() {
    let card = "[[cards]]\nuri = \"ui://farm/cards/harvest\"\ntitle = \"这次收成\"\n";
    let page = "[[pages]]\nuri = \"ui://farm/main\"\ntitle = \"农场\"\n";
    let tool = |uri: &str| {
        TOOL.replace(
            "visible_to = [\"companion\"]",
            &format!("visible_to = [\"companion\"]\nresult_card = \"{uri}\""),
        )
    };
    let ok = parse(&with(&format!("{}{card}", tool("ui://farm/cards/harvest"))));
    assert_eq!(
        ok.tools[0].result_card.as_deref(),
        Some("ui://farm/cards/harvest")
    );
    assert!(ok.validate(&Rules::default()).is_empty());
    assert!(parse(&with(TOOL)).tools[0].result_card.is_none());
    assert!(parse(&with(TOOL)).validate(&Rules::default()).is_empty());
    for wrong in [
        "ui://farm/cards/other",
        "ui://farm/main",
        "ui://other/cards/harvest",
    ] {
        rejects(
            &with(&format!("{}{card}{page}", tool(wrong))),
            "tools[0].result_card",
        );
    }
}

const FIELD: &str = r#"
[[settings.fields]]
id = "region"
type = "enum"
label = "服务器"
description = "农场所在的服务器"
options = ["east", "west"]
"#;

#[test]
fn settings_rejections() {
    assert!(parse(&with(FIELD)).validate(&Rules::default()).is_empty());
    rejects(
        &with(&FIELD.replace("id = \"region\"", "id = \"farm.region\"")),
        "settings.fields[0].id",
    );
    rejects(
        &with(&FIELD.replace("description = \"农场所在的服务器\"", "description = \" \"")),
        "settings.fields[0].description",
    );
    rejects(
        &with(&FIELD.replace("options = [\"east\", \"west\"]", "")),
        "settings.fields[0].options",
    );
    rejects(
        &with(&format!("{FIELD}default = \"north\"\n")),
        "settings.fields[0].default",
    );
    rejects(&with(&format!("{FIELD}min = 1\n")), "settings.fields[0]");
    rejects(
        &with(&format!(
            "{FIELD}show_if = {{ field = \"nope\", equals = 1 }}\n"
        )),
        "settings.fields[0].show_if",
    );
    rejects(
        &with(&format!(
            "{FIELD}show_if = {{ field = \"region\", equals = \"east\" }}\n"
        )),
        "settings.fields[0].show_if",
    );
    rejects(
        &with(&format!("{FIELD}group = \"account\"\n")),
        "settings.fields[0].group",
    );
    rejects(&with(&format!("{FIELD}{FIELD}")), "settings.fields[1].id");
    let secret = "[[settings.fields]]\nid = \"token\"\ntype = \"secret\"\nlabel = \"令牌\"\ndescription = \"登录令牌\"\ndefault = \"abc\"\n";
    rejects(&with(secret), "settings.fields[0].default");
    let number = "[[settings.fields]]\nid = \"minutes\"\ntype = \"number\"\nlabel = \"分钟\"\ndescription = \"提前几分钟\"\nmin = 0\nmax = 10\ndefault = 20\n";
    rejects(&with(number), "settings.fields[0].default");
    rejects(
        &with(
            &number
                .replace("max = 10", "max = -1")
                .replace("default = 20", ""),
        ),
        "settings.fields[0]",
    );
    rejects(&with("[settings]\nversion = 0\n"), "settings.version");
    // Kotone 自己记在 plugins.<id>.settings 里的名字（第三方插件的信任）不能当字段名（ADR 066 第 2 期）
    rejects(
        &with(&FIELD.replace("id = \"region\"", "id = \"trusted\"")),
        "settings.fields[0].id",
    );
    // show_if 不能看 secret 字段（secret 的值 Kotone 不读出来，没法按它显示）
    let token = "[[settings.fields]]\nid = \"token\"\ntype = \"secret\"\nlabel = \"令牌\"\ndescription = \"登录令牌\"\n";
    rejects(
        &with(&format!(
            "{token}{FIELD}show_if = {{ field = \"token\", equals = \"x\" }}\n"
        )),
        "settings.fields[1].show_if.field",
    );
    rejects(
        &with(&format!("{FIELD}[settings.test]\ntool = \"farm.nope\"\n")),
        "settings.test.tool",
    );
    unreadable(&with(&FIELD.replace("\"enum\"", "\"color\"")), "color");
    unreadable(
        &with(&FIELD.replace("description = \"农场所在的服务器\"\n", "")),
        "description",
    );
}

/// `[settings.login]`（第 4 步 4a 加、4b 加了 `state`）：工具要在、给页面；登录页要在 `[[pages]]`；`state` 要是 `[state]` 里一个
/// boolean（登录了是 true）。
#[test]
fn settings_login_rejections() {
    let login = r#"activation = "always"

[[tools]]
name = "farm.login"
description = "登录农场"
effect = "local"
visible_to = ["page"]

[[pages]]
uri = "ui://farm/home"
title = "农场"

[state]
schema = { type = "object", properties = { loggedIn = { type = "boolean", description = "登录了" }, name = { type = "string", description = "账号名" } } }
"#;
    let settings = |extra: &str| {
        with(&format!(
            "{login}{FIELD}[settings.login]
tool = \"farm.login\"
page = \"ui://farm/home\"
{extra}"
        ))
    };
    assert!(
        parse(&settings(
            "state = \"loggedIn\"
"
        ))
        .validate(&Rules::default())
        .is_empty(),
        "{:#?}",
        parse(&settings(
            "state = \"loggedIn\"
"
        ))
        .validate(&Rules::default())
    );
    assert!(parse(&settings("")).validate(&Rules::default()).is_empty());
    rejects(
        &settings(
            "state = \"nope\"
",
        ),
        "settings.login.state",
    );
    rejects(
        &settings(
            "state = \"name\"
",
        ),
        "settings.login.state",
    );
    rejects(
        &settings("").replace("tool = \"farm.login\"", "tool = \"farm.nope\""),
        "settings.login.tool",
    );
    rejects(
        &settings("").replace("page = \"ui://farm/home\"", "page = \"ui://farm/other\""),
        "settings.login.page",
    );
}

#[test]
fn sources_and_notices_rejections() {
    rejects(
        &with("[[sources]]\nid = \"Cloud\"\nname = \"云\"\n"),
        "sources[0].id",
    );
    rejects(
        &with("[[sources]]\nid = \"cloud\"\nname = \"\"\n"),
        "sources[0].name",
    );
    rejects(
        &with("[[sources]]\nid = \"cloud\"\nname = \"云\"\n[[sources]]\nid = \"cloud\"\nname = \"云\"\n"),
        "sources[1].id",
    );
    rejects(
        &with("[[notices]]\nid = \"icons\"\ntitle = \"图标\"\nbody = \"CC BY\"\nlinks = [\"http://example.com\"]\n"),
        "notices[0].links[0]",
    );
    rejects(
        &with("[[notices]]\nid = \"icons\"\ntitle = \"\"\nbody = \"x\"\n"),
        "notices[0]",
    );
    unreadable(
        &with("[[sources]]\nid = \"cloud\"\nname = \"云\"\nprivate = true\n"),
        "private",
    );
    // 许可说明（第 9d 期审查补的，以前老插件契约的 `notices_are_parsed_and_checked` 查过）：id 的写法、id 重名、没有正文、
    // 只写了 `https://`、链接里有空白、不认得的字段
    rejects(
        &with("[[notices]]\nid = \"Icons\"\ntitle = \"图标\"\nbody = \"CC BY\"\n"),
        "notices[0].id",
    );
    rejects(
        &with("[[notices]]\nid = \"icons\"\ntitle = \"图标\"\nbody = \"CC BY\"\n[[notices]]\nid = \"icons\"\ntitle = \"图标\"\nbody = \"CC BY\"\n"),
        "notices[1].id",
    );
    rejects(
        &with("[[notices]]\nid = \"icons\"\ntitle = \"图标\"\nbody = \"  \"\n"),
        "notices[0]",
    );
    rejects(
        &with("[[notices]]\nid = \"icons\"\ntitle = \"图标\"\nbody = \"CC BY\"\nlinks = [\"https://\"]\n"),
        "notices[0].links[0]",
    );
    rejects(
        &with("[[notices]]\nid = \"icons\"\ntitle = \"图标\"\nbody = \"CC BY\"\nlinks = [\"https://example.com/a b\"]\n"),
        "notices[0].links[0]",
    );
    unreadable(
        &with(
            "[[notices]]\nid = \"icons\"\ntitle = \"图标\"\nbody = \"CC BY\"\nlicense = \"MIT\"\n",
        ),
        "license",
    );
}

#[test]
fn declares_rejections() {
    rejects(
        &with("[declares]\nnetwork = [\"https://op.gg\"]\n"),
        "declares.network[0]",
    );
    rejects(
        &with("[declares]\nnetwork = [\"op.gg/api\"]\n"),
        "declares.network[0]",
    );
    rejects(
        &with("[declares]\nexternal_writes = [\"写 cfg\"]\n"),
        "declares.cleanup",
    );
    rejects(
        &with("[declares]\nexternal_writes = [\"写 cfg\"]\ncleanup = \"farm.nope\"\n"),
        "declares.cleanup",
    );
    assert!(parse(&with(
        "[declares]\nnetwork = [\"op.gg\", \"localhost:8080\", \"*.example.com\"]\n"
    ))
    .validate(&Rules::default())
    .is_empty());
    unreadable(&with("[declares]\nregistry = [\"HKCU\"]\n"), "registry");
}

#[test]
fn i18n_rejections() {
    rejects(&with("[i18n]\ndefault = \"zh_CN\"\n"), "i18n.default");
    unreadable(&with("[i18n]\nfallback = \"en\"\n"), "default");
}

#[test]
fn watches_rejections() {
    let watch = |body: &str| {
        with(&format!(
            "{TOOL}{EVENT}[activation]\nalways = true\n[[watches]]\nevent = \"farm.ripe\"\ntool = \"farm.status\"\n{body}\n"
        ))
    };
    assert!(parse(&watch("compare = \"changed\"\nfield = \"status\""))
        .validate(&Rules::default())
        .is_empty());
    assert!(
        parse(&watch("compare = \"new\"\nlist = \"items\"\nid = \"id\""))
            .validate(&Rules::default())
            .is_empty()
    );
    rejects(&watch("compare = \"changed\""), "watches[0].field");
    rejects(&watch("compare = \"new\""), "watches[0].id");
    rejects(
        &watch("compare = \"new\"\nid = \"id\"\nfield = \"x\""),
        "watches[0]",
    );
    rejects(
        &watch("compare = \"changed\"\nfield = \"x\"\nevery_seconds = 0"),
        "watches[0].every_seconds",
    );
    rejects(
        &watch("compare = \"changed\"\nfield = \"x\"")
            .replace("event = \"farm.ripe\"\ntool", "event = \"farm.nope\"\ntool"),
        "watches[0].event",
    );
    rejects(
        &watch("compare = \"changed\"\nfield = \"x\"")
            .replace("effect = \"read\"", "effect = \"local\""),
        "watches[0].tool",
    );
    unreadable(&watch("compare = \"diff\""), "diff");
}

#[test]
fn kotone_requirement_rules() {
    // 预发布号：Kotone 比较时去掉自己的预发布部分，所以要求里写预发布号只提醒
    let manifest = parse(&replace("kotone = \">=0.2\"", "kotone = \">=0.2.0-rc.1\""));
    let problems = manifest.validate(&Rules::default());
    assert!(
        problems
            .iter()
            .any(|p| p.at == "kotone" && p.severity == Severity::Warning),
        "{problems:#?}"
    );
    let manifest = parse(&replace("kotone = \">=0.2\"", "kotone = \">=0.1\""));
    assert!(manifest
        .validate(&Rules::default())
        .iter()
        .any(|p| p.at == "kotone" && p.severity == Severity::Warning));
    assert_eq!(
        kotone_plugin::kotone_satisfies(&parse(BASE).kotone, "0.2.0-rc.17"),
        Ok(true)
    );
}

#[test]
fn redact_rejections() {
    let top = |line: &str| {
        BASE.replacen(
            "manifest_version = 2",
            &format!("manifest_version = 2\n{line}"),
            1,
        )
    };
    assert!(parse(&top("redact = [\"token\", \"cookie\"]"))
        .validate(&Rules::default())
        .is_empty());
    rejects(&top("redact = [\"\"]"), "redact[0]");
    rejects(&top("redact = [\" token\"]"), "redact[0]");
    unreadable(&top("redact = \"token\""), "redact");
}

#[test]
fn field_tags_and_common() {
    let text = with(&format!(
        "{FIELD}common = false\ntags = [\"服务器\", \"大区\"]\n"
    ));
    let manifest = parse(&text);
    let field = &manifest.settings.as_ref().unwrap().fields[0];
    assert!(!field.common);
    assert_eq!(field.tags, ["服务器", "大区"]);
    assert!(manifest.validate(&Rules::default()).is_empty());
    assert!(
        parse(&with(FIELD)).settings.unwrap().fields[0].common,
        "不写 common 就是常用"
    );
    rejects(
        &with(&format!("{FIELD}tags = [\"\"]\n")),
        "settings.fields[0].tags",
    );
    rejects(
        &with(&format!(
            "{FIELD}tags = [\"一个特别特别特别特别长的关键词啊啊\"]\n"
        )),
        "settings.fields[0].tags",
    );
    unreadable(&with(&format!("{FIELD}common = \"yes\"\n")), "common");
}

#[test]
fn changed_watches_want_from_and_to_in_the_event() {
    let text = with(&format!(
        "{TOOL}[[events]]\nname = \"farm.ripe\"\nlabel = \"地熟了\"\nschema = {{ type = \"object\", properties = {{ to = {{ type = \"string\", description = \"现在\" }} }} }}\n[activation]\nalways = true\n[[watches]]\nevent = \"farm.ripe\"\ntool = \"farm.status\"\ncompare = \"changed\"\nfield = \"status\"\n"
    ));
    let problems = parse(&text).validate(&Rules::default());
    assert!(
        problems.iter().any(|p| p.at == "watches[0].event"
            && p.severity == Severity::Warning
            && p.text.ends_with("from")),
        "只缺 from：{problems:#?}"
    );
    assert!(!problems.iter().any(Problem::is_error), "{problems:#?}");
}

/// 选人阶段经客户端发的方法（第 4 步 8c）：`windows` 只能写在 `game_chat.send` 的 `scene = "champSelect"` + `tool` 方法上、
/// 只给 Kotone 自己带的插件；`needs` 只和 `windows` 一起写、要是声明了的数据开关；窗口要写进程名。
#[test]
fn client_windows_only_on_built_in_champ_select_tool_methods() {
    const SEND: &str = r#"
[[tools]]
name = "farm.send_chat"
description = "经客户端发"
effect = "game"
visible_to = []

[[sources]]
id = "client"
name = "读客户端"
description = "连本机客户端"
"#;
    let method = |extra: &str| {
        with(&format!(
            "{SEND}
[[methods]]
name = \"farm.chat_client\"
entry = \"game_chat.send\"
games = [\"farmsim\"]
{extra}"
        ))
    };
    let ok = method(
        "scene = \"champSelect\"\ntool = \"farm.send_chat\"\nwindows = [\"FarmClient.exe\"]\nneeds = [\"client\"]\n",
    );
    let parsed = parse(&ok);
    assert_eq!(parsed.methods[0].windows, ["FarmClient.exe"]);
    assert_eq!(parsed.methods[0].needs, ["client"]);
    let builtin = Rules { builtin: true };
    let problems = parsed.validate(&builtin);
    assert!(problems.is_empty(), "{problems:#?}");
    // 不写就没有（老清单不变）
    let plain = parse(&method(
        "scene = \"champSelect\"\ntool = \"farm.send_chat\"\n",
    ));
    assert!(plain.methods[0].windows.is_empty() && plain.methods[0].needs.is_empty());
    assert!(plain.validate(&builtin).is_empty());
    // 第三方插件写了不让装
    rejects(&ok, "methods[0].windows");
    // 不是选人阶段、没写场景、不是工具、不是发聊天
    for wrong in [
        "scene = \"inGame\"\ntool = \"farm.send_chat\"\nwindows = [\"FarmClient.exe\"]\n",
        "tool = \"farm.send_chat\"\nwindows = [\"FarmClient.exe\"]\n",
        "scene = \"champSelect\"\nkeys = { open = \"Enter\", send = \"Enter\" }\nwindows = [\"FarmClient.exe\"]\n",
    ] {
        rejects_with(&method(wrong), "methods[0].windows", builtin);
    }
    rejects_with(
        &with(&format!(
            "{SEND}
[[methods]]
name = \"farm.voice\"
entry = \"game_voice.say\"
scene = \"champSelect\"
tool = \"farm.send_chat\"
windows = [\"FarmClient.exe\"]
"
        )),
        "methods[0].windows",
        builtin,
    );
    // 窗口要写进程名
    for bad in [
        "FarmClient",
        "C:/Games/FarmClient.exe",
        "..\\FarmClient.exe",
        " FarmClient.exe",
        ".exe",
        "a*.exe",
    ] {
        rejects_with(
            &method(&format!(
                "scene = \"champSelect\"\ntool = \"farm.send_chat\"\nwindows = [{}]\n",
                toml_string(bad)
            )),
            "methods[0].windows[0]",
            builtin,
        );
    }
    let long = format!("{}.exe", "a".repeat(61));
    rejects_with(
        &method(&format!(
            "scene = \"champSelect\"\ntool = \"farm.send_chat\"\nwindows = [\"{long}\"]\n"
        )),
        "methods[0].windows[0]",
        builtin,
    );
    rejects_with(
        &method("scene = \"champSelect\"\ntool = \"farm.send_chat\"\nwindows = [\"A.exe\", \"a.EXE\"]\n"),
        "methods[0].windows[1]",
        builtin,
    );
    // needs：只和 windows 一起写、要是声明了的数据开关
    rejects_with(
        &method("scene = \"champSelect\"\ntool = \"farm.send_chat\"\nneeds = [\"client\"]\n"),
        "methods[0].needs",
        builtin,
    );
    rejects_with(
        &method("scene = \"champSelect\"\ntool = \"farm.send_chat\"\nwindows = [\"FarmClient.exe\"]\nneeds = [\"cloud\"]\n"),
        "methods[0].needs",
        builtin,
    );
}

/// TOML 里的一个基本字符串（测试用：反斜杠、引号转义）。
fn toml_string(text: &str) -> String {
    format!("{:?}", text)
}

/// 页面素材经桥读（第 4 步 8c，`[ui] assets = true`）：只认 Kotone 自己带的插件（第三方写了不让装）；页面不能放在素材的地方；
/// 不写照旧。
#[test]
fn ui_assets_only_for_built_in_plugins() {
    const PAGE: &str = "[[pages]]\nuri = \"ui://farm/main\"\ntitle = \"农场\"\n";
    let ok = with(&format!("{PAGE}\n[ui]\nassets = true\n"));
    let parsed = parse(&ok);
    assert!(parsed.ui.as_ref().is_some_and(|ui| ui.assets));
    let builtin = Rules { builtin: true };
    assert!(parsed.validate(&builtin).is_empty());
    rejects(&ok, "ui.assets");
    // 写了 false、不写：没有素材，第三方也没问题
    assert!(parse(&with(&format!("{PAGE}\n[ui]\nassets = false\n")))
        .validate(&Rules::default())
        .is_empty());
    assert!(parse(&with(PAGE)).ui.is_none());
    // 页面落在 ui://farm/assets/ 下面
    rejects_with(
        &with("[[pages]]\nuri = \"ui://farm/assets/main\"\ntitle = \"x\"\n\n[ui]\nassets = true\n"),
        "ui.assets",
        builtin,
    );
    unreadable(&with("[ui]\nassets = true\nfonts = true\n"), "fonts");
}

/// 第 4 步 8e 只加不减的三格：`[ui] app_nav`（页面自己带导航）、`[[cards]] page`（悬浮窗里点开去哪一页）、
/// `[[settings.pages]]`（设置里去插件某一页的入口）。不写照旧；`page` 和入口的页面要在 `[[pages]]`，入口要有标题、不重复。
/// 8e 审查：`[[cards]] floating`（悬浮窗里放页面）删了——ADR 066 悬浮窗里一律只有摘要，清单里写了读不进来；`page`、入口 0.2.0
/// 宿主只接了 Kotone 自己带的插件，第三方写了提醒（不报错）。
#[test]
fn app_nav_floating_cards_and_settings_pages() {
    const PAGES: &str = "[[pages]]\nuri = \"ui://farm/main\"\ntitle = \"农场\"\n[[pages]]\nuri = \"ui://farm/shop\"\ntitle = \"商店\"\n";
    const CARD: &str = "[[cards]]\nuri = \"ui://farm/cards/harvest\"\ntitle = \"这次收成\"\n";
    let builtin = Rules { builtin: true };

    // 不写：都是默认（照旧）
    let plain = parse(&with(&format!("{PAGES}{CARD}")));
    assert!(plain.ui.is_none());
    assert!(plain.cards[0].page.is_none());
    assert!(plain.validate(&Rules::default()).is_empty());

    // 页面自己带导航：第三方也能写
    let nav = parse(&with(&format!("{PAGES}\n[ui]\napp_nav = true\n")));
    assert!(nav.ui.as_ref().is_some_and(|ui| ui.app_nav && !ui.assets));
    assert!(nav.validate(&Rules::default()).is_empty());
    unreadable(&with("[ui]\napp_nav = \"yes\"\n"), "app_nav");

    // 悬浮窗里放页面（floating）删了（ADR 066：悬浮窗里只有摘要）：写了读不进来
    unreadable(
        &with(&format!("{PAGES}{CARD}floating = true\n")),
        "floating",
    );
    // 点开去的页面：内置插件照写
    let parsed = parse(&with(&format!("{PAGES}{CARD}page = \"ui://farm/main\"\n")));
    assert_eq!(parsed.cards[0].page.as_deref(), Some("ui://farm/main"));
    assert!(parsed.validate(&builtin).is_empty());
    // 第三方写了有提醒（不是错误）：0.2.0 宿主还没给第三方接这一格，点开照旧定位到聊天里
    let problems = parsed.validate(&Rules::default());
    assert_eq!(problems.len(), 1, "{problems:#?}");
    assert!(
        problems[0].severity == Severity::Warning && problems[0].at == "cards[0].page",
        "{problems:#?}"
    );
    for wrong in [
        "ui://farm/cards/harvest",
        "ui://farm/nope",
        "ui://other/main",
    ] {
        rejects_with(
            &with(&format!("{PAGES}{CARD}page = \"{wrong}\"\n")),
            "cards[0].page",
            builtin,
        );
    }

    // 设置里的入口
    let entry = |uri: &str, label: &str| {
        format!("[[settings.pages]]\nuri = \"{uri}\"\nlabel = \"{label}\"\ndescription = \"在那一页上改\"\n")
    };
    let ok = parse(&with(&format!(
        "{PAGES}[settings]\n{}",
        entry("ui://farm/shop", "商店的偏好")
    )));
    let pages = &ok.settings.as_ref().unwrap().pages;
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].uri, "ui://farm/shop");
    assert_eq!(pages[0].label, "商店的偏好");
    assert_eq!(pages[0].description, "在那一页上改");
    assert!(ok.validate(&builtin).is_empty());
    // 第三方写了有一条提醒（不是错误，几个入口也只提醒一次）：0.2.0 宿主还没给第三方接，设置里不显示
    for text in [
        with(&format!(
            "{PAGES}[settings]\n{}",
            entry("ui://farm/shop", "商店的偏好")
        )),
        with(&format!(
            "{PAGES}[settings]\n{}{}",
            entry("ui://farm/shop", "a"),
            entry("ui://farm/main", "b")
        )),
    ] {
        let problems = parse(&text).validate(&Rules::default());
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].severity == Severity::Warning && problems[0].at == "settings.pages",
            "{problems:#?}"
        );
    }
    rejects(
        &with(&format!(
            "{PAGES}[settings]\n{}",
            entry("ui://farm/nope", "x")
        )),
        "settings.pages[0].uri",
    );
    rejects(
        &with(&format!(
            "{PAGES}{CARD}[settings]\n{}",
            entry("ui://farm/cards/harvest", "x")
        )),
        "settings.pages[0].uri",
    );
    rejects(
        &with(&format!(
            "{PAGES}[settings]\n{}",
            entry("ui://farm/shop", "")
        )),
        "settings.pages[0].label",
    );
    rejects(
        &with(&format!(
            "{PAGES}[settings]\n{}{}",
            entry("ui://farm/shop", "a"),
            entry("ui://farm/shop", "b")
        )),
        "settings.pages[1].uri",
    );
    unreadable(
        &with(&format!(
            "{PAGES}[settings]\n{}title = \"x\"\n",
            entry("ui://farm/shop", "a")
        )),
        "title",
    );
}
