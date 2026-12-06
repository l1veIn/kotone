use std::collections::BTreeMap;

use serde_json::{Map, Value};

use kotone_core::bus::Event;
use kotone_core::catalog::EventCatalog;

use super::*;
use crate::schedule::MAX_SOURCE_CHARS;
use crate::triggers::{EventTrigger, Trigger};
use serde_json::json;

fn spec(value: Value) -> ParamSpec {
    serde_json::from_value(value).unwrap()
}

fn args(value: Value) -> Map<String, Value> {
    serde_json::from_value(value).unwrap()
}

fn draft(value: Value) -> AutomationDraft {
    serde_json::from_value(value).unwrap()
}

fn source(draft: &AutomationDraft) -> &str {
    draft.action.source()
}

/// 0.2.0 以前本体装的“X 秒之后提醒我”、英雄联盟进加载界面播报突破口的 id，和突破口交给她的那句话（以前写在本体里，ADR 067
/// 第 5 期起是英雄联盟插件带的 `automations/scout-on-loading.luau`）。
const OLD_REMIND: &str = crate::upgrade::OLD_REMIND_ID;
const OLD_SCOUT: &str = "builtin-lol-scout-on-loading";
const OLD_SCOUT_ASK: &str =
    "这局进加载界面了。用 lol.scout 看看对面谁是突破口，用一句话告诉我原因（说成信息，不贴标签）。";

fn param(name: &str, label: &str, description: &str, kind: ParamKind, default: Value) -> ParamSpec {
    ParamSpec {
        name: name.into(),
        label: label.into(),
        description: description.into(),
        kind,
        default: Some(default),
    }
}

fn number(min: f64, max: f64) -> ParamKind {
    ParamKind::Number {
        min: Some(min),
        max: Some(max),
        integer: true,
    }
}

/// 以前本体装进玩家库里的样子（`builtin-…`，玩家写的，源码 `trim() + "\n"`）。
fn installed(
    id: &str,
    name: &str,
    description: &str,
    params: Vec<ParamSpec>,
    source: &str,
) -> Automation {
    Automation {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        params,
        action: AutomationBody::Program(ProgramBody {
            source: source.trim().to_string() + "\n",
        }),
        created_by: CreatedBy::User,
        created_at_ms: 1,
        updated_at_ms: 1,
        schedule: None,
        on: None,
        confirmed: BTreeMap::new(),
        renamed_in: None,
        forked_from: None,
        instance: None,
    }
}

/// 照现在的一个样子（`templates/<id>.luau`）存下来的自动化（只用来查样子本身能存、能跑）。
fn saved_from_template(id: &str) -> Automation {
    let t = templates().into_iter().find(|t| t.id == id).unwrap();
    installed(
        &format!("auto-{id}"),
        &t.name,
        &t.description,
        t.params,
        &t.source,
    )
}

/// 0.2.0 以前本体装进玩家库里的那 9 条，原样冻结（从 1872e99a 的父提交里本体装内置自动化用的那份定义（时间记成 0）序列化出来的
/// `tests/fixtures/builtin-automations-0.1.json`）：老用户没碰过的就是这样。
fn shipped_builtins() -> Vec<Automation> {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/builtin-automations-0.1.json"
    ))
    .unwrap()
}

/// 写一份老用户的 `automations.json`：这些自动化，`builtin` 记着这些 id。
fn write_old_library(path: &std::path::Path, automations: Vec<Automation>, builtin: &[&str]) {
    let stored = StoredAutomations {
        version: 1,
        next_id: 1,
        automations,
        builtin: builtin.iter().map(|s| s.to_string()).collect(),
        instances: vec![],
        events_renamed_in: None,
        migrations: vec![],
    };
    std::fs::write(path, serde_json::to_vec(&stored).unwrap()).unwrap();
}

/// 升级时的规矩（[`crate::upgrade::retire_builtin`]），没有内置插件带的自动化、没有热键时。
fn retire_plain(library: &AutomationLibrary) -> Option<Vec<Retired>> {
    let context = crate::upgrade::RetireContext {
        bundles: &[],
        plugins: &[],
        on_a_hotkey: &|_| false,
    };
    library
        .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
        .unwrap()
}

/// 按键连点类的七个样子（以前本体装的那七条）。
const KEY_TEMPLATES: &[&str] = &[
    "key-repeat",
    "auto-click",
    "hold-key",
    "key-sequence",
    "chat-repeat",
    "text-then-key",
    "color-then-key",
];

fn press_every() -> AutomationDraft {
    draft(json!({
        "name": "  连按某键 ",
        "description": "每隔一段时间按一次",
        "params": [
            {"name": "key", "label": "按键", "type": "key", "default": "Q"},
            {"name": "interval", "type": "number", "min": 50, "max": 10000, "integer": true, "default": 1000},
            {"name": "area", "type": "region"},
        ],
        "action": {"kind": "program", "source": "every(args.interval, function() key(args.key) end)"},
    }))
}

/// ADR 045 D1：旧播报转成拼接的 `say` / `danmaku`（ADR 061 以前叫 `toast`），显示和以前的 `{参数}` 替换一样。
#[test]
fn old_speak_drafts_become_programs_that_say_the_same_words() {
    let speak = |text: &str, delivery: Value, params: Value| {
        draft(json!({"name": "提醒", "params": params,
            "action": {"kind": "speak", "text": text, "delivery": delivery}}))
    };
    let text_and_delay = json!([
        {"name": "delay_seconds", "type": "number", "min": 1, "integer": true, "default": 5},
        {"name": "text", "type": "text"}]);
    let cases = [
        (
            speak("该{text}了", json!(["voice"]), text_and_delay.clone()),
            r#"say("该" .. args.text .. "了")"#,
        ),
        (
            speak(
                "{text}",
                json!(["voice", "danmaku"]),
                text_and_delay.clone(),
            ),
            "say(args.text, { danmaku = true })",
        ),
        (
            speak(" 喝水 ", json!(["danmaku"]), json!([])),
            r#"danmaku("喝水")"#,
        ),
        (
            speak(
                "{delay_seconds} 秒到了，{loud}{who}",
                json!(["danmaku", "voice"]),
                json!([
                    {"name": "delay_seconds", "type": "number", "default": 5},
                    {"name": "loud", "type": "boolean", "default": true},
                    {"name": "who", "type": "choice", "options": ["我", "你"], "default": "我"}]),
            ),
            r#"say(tostring(args.delay_seconds) .. " 秒到了，" .. (args.loud and "是" or "否") .. args.who, { danmaku = true })"#,
        ),
        (
            speak("说 \"{x\\n", json!(["voice"]), json!([])),
            r#"say("说 \"{x\\n")"#,
        ),
    ];
    for (draft, want) in cases {
        assert_eq!(source(&draft), want);
        // 转出来的定义照样能保存；延迟参数留着（对所有自动化都有效，D7）
        let ok = draft.normalized(&EventCatalog::generic()).unwrap();
        assert!(!ok.action.uses().window, "{want}");
    }
    let filled = validate_args(
        &speak("{text}", json!(["voice"]), text_and_delay.clone()).params,
        &args(json!({"text": "打小龙"})),
    )
    .unwrap();
    assert_eq!(
        delay_ms(
            &speak("{text}", json!(["voice"]), text_and_delay).params,
            &filled
        ),
        5_000
    );
    // 旧写法照旧规矩查：不认识的 {参数}、空话、重复的回答方式
    for (bad, want) in [
        (
            json!({"name": "x", "action": {"kind": "speak", "text": "{who}", "delivery": ["voice"]}}),
            "{who}",
        ),
        (
            json!({"name": "x", "action": {"kind": "speak", "text": " ", "delivery": ["voice"]}}),
            "1 到 300",
        ),
        (
            json!({"name": "x", "action": {"kind": "speak", "text": "x", "delivery": ["voice", "voice"]}}),
            "不能重复",
        ),
    ] {
        let error = serde_json::from_value::<AutomationDraft>(bad.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains(want), "{bad} → {error}");
    }
    // 不再限制参数类型（ADR 045“删掉的规矩”）
    let region = speak(
        "看这里",
        json!(["voice"]),
        json!([{"name": "area", "type": "region", "default": {"x": 0, "y": 0, "w": 1, "h": 1}}]),
    );
    assert!(region.normalized(&EventCatalog::generic()).is_ok());
}

/// “让她做”转 `ask("…")`：引号、反斜杠、换行转义正确；不再限制参数。
#[test]
fn old_prompt_drafts_become_ask_with_escaped_text() {
    let ok = draft(json!({
        "name": "进加载界面说突破口",
        "action": {"kind": "prompt", "text": "  看看\"对面\"谁是突破口\\\n说一句  "},
        "params": [{"name": "n", "type": "number", "default": 1}],
        "on": {"event": ["game.phase_changed"], "game": "lol", "match": {"to": "loading"}, "oncePerMatch": true}
    }))
    .normalized(&EventCatalog::generic())
    .unwrap();
    assert_eq!(source(&ok), r#"ask("看看\"对面\"谁是突破口\\\n说一句")"#);
    assert_eq!(
        ok.action.uses(),
        ProgramUses {
            window: false,
            asks: true,
            speaks: false
        }
    );
    assert!(ok.on.as_ref().unwrap().as_event().unwrap().once_per_match);
    for (bad, want) in [
        (
            json!({"name": "x", "action": {"kind": "prompt", "text": " "}}),
            "不能为空",
        ),
        (
            json!({"name": "x", "action": {"kind": "prompt", "text": "a".repeat(501)}}),
            "500",
        ),
        (
            json!({"name": "x", "action": {"kind": "prompt", "text": "说一句"}, "when": 1}),
            "when",
        ),
    ] {
        let error = serde_json::from_value::<AutomationDraft>(bad.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains(want), "{bad} → {error}");
    }
    let unknown_event = draft(json!({"name": "x",
        "action": {"kind": "speak", "text": "龙", "delivery": ["voice"]},
        "on": {"event": ["lol.dragon"]}}));
    let error = unknown_event
        .normalized(&EventCatalog::generic())
        .unwrap_err();
    assert!(error.contains("没有"), "{error}");
    assert_eq!(
        lua_string("a\tb\u{1}c"),
        r#""a\tb\u{1}c""#,
        "控制字符用 \\u{{…}}"
    );
}

/// 老用户的 `automations.json`：播报、让她做转成程序并存盘，版本还是 1，编号和内置记录不动。
/// 第 4 步 10c：只看不改的那一次检查只做一次、程序一个字不改，只列说了话的那几条；做过的记在存盘文件里。
#[test]
fn scan_once_lists_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({"version": 1, "nextId": 3, "automations": [
        {"id": "auto-1", "name": "调字号", "params": [],
         "action": {"kind": "program", "source": "tool('settings.update', {patch = {assistant = {danmakuFontSize = 24}}})"},
         "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1},
        {"id": "auto-2", "name": "说一句", "params": [],
         "action": {"kind": "program", "source": "say('x')"},
         "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1}
    ]});
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let scan = |source: &str| kotone_core::upgrade::stale_settings_in_source(source);
    let id = kotone_core::upgrade::MIGRATION_072_STALE_SETTINGS;
    let found = library.scan_once(id, &scan).unwrap().unwrap();
    assert_eq!(
        found,
        [(
            "调字号".to_string(),
            vec!["assistant.danmakuFontSize 改成 output.danmaku.fontSize".to_string()]
        )]
    );
    assert!(library.scan_once(id, &scan).unwrap().is_none(), "只做一次");
    drop(library);
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(file["migrations"], json!([id]));
    for i in 0..2 {
        assert_eq!(
            file["automations"][i]["action"]["source"], old["automations"][i]["action"]["source"],
            "程序一个字不改"
        );
        assert!(file["automations"][i].get("renamedIn").is_none());
    }
    let again = AutomationLibrary::open(path).unwrap();
    assert!(again.scan_once(id, &scan).unwrap().is_none());
}

/// ADR 061 第 2 期 + ADR 072：玩家存下的程序里的旧函数名打开时按对照表改写、存回去，记下 `renamedIn`（072 那一页标“已按
/// 新名字改写”）；只改名、调的工具不变，玩家的确认照留。没有旧名字的不动、不记。
#[test]
fn saved_programs_with_old_names_are_rewritten_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({
        "version": 1, "nextId": 3, "builtin": [OLD_REMIND, OLD_SCOUT],
        "automations": [
            {"id": "auto-1", "name": "买眼", "params": [],
             "action": {"kind": "program", "source": "push('买眼') tool('game-library.launch', { game = 'lol' }) say('好', { toast = true })"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "confirmed": {"game-library.launch": ["launches-program"]}},
            {"id": "auto-2", "name": "按 Q", "params": [],
             "action": {"kind": "program", "source": "key('Q')"},
             "createdBy": "agent", "createdAtMs": 1, "updatedAtMs": 1}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let renamed = library.get("auto-1").unwrap();
    assert_eq!(
        renamed.action.source(),
        "line('买眼') tool('game-library.launch', { game = 'lol' }) say('好', { danmaku = true })"
    );
    assert_eq!(renamed.renamed_in.as_deref(), Some("0.2.0"));
    assert_eq!(
        renamed.confirmed["game-library.launch"],
        ["launches-program"],
        "确认照留"
    );
    assert_eq!(library.get("auto-2").unwrap().renamed_in, None);
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let first = &saved["automations"][0];
    assert_eq!(first["renamedIn"], "0.2.0");
    assert!(first["action"]["source"]
        .as_str()
        .unwrap()
        .starts_with("line("));
    assert!(saved["automations"][1].get("renamedIn").is_none());
    // 再打开：已经是新名字，不再改写，标记还在
    drop(library);
    let again = AutomationLibrary::open(path).unwrap();
    assert_eq!(
        again.get("auto-1").unwrap().renamed_in.as_deref(),
        Some("0.2.0")
    );
}

/// 第 4 步 3b（ADR 068，审查 1）：玩家存下的程序里调的游戏语音旧工具名（`voice_chat.*`）打开时改成新名字、存回去，标
/// `renamedIn`（072 那一页写“已按新名字改写”）；玩家给旧名字的确认跟到新名字上；升级时不再记“这个工具没了”。
#[test]
fn saved_programs_calling_voice_chat_tools_are_rewritten_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({
        "version": 1, "nextId": 3, "builtin": [],
        "automations": [
            {"id": "auto-1", "name": "喊集合", "params": [],
             "action": {"kind": "program", "source": "tool('voice_chat.say', { text = '集合' }) tool('game-library.launch')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "confirmed": {"voice_chat.say": ["speaks-to-teammates"], "game-library.launch": ["launches-program"]}}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let renamed = library.get("auto-1").unwrap();
    assert_eq!(
        renamed.action.source(),
        "tool('game_voice.say', { text = '集合' }) tool('game-library.launch')"
    );
    assert_eq!(renamed.renamed_in.as_deref(), Some("0.2.0"));
    assert_eq!(
        renamed.confirmed,
        effects(&[
            ("game_voice.say", &["speaks-to-teammates"]),
            ("game-library.launch", &["launches-program"])
        ]),
        "确认跟到新名字上"
    );
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["automations"][0]["renamedIn"], "0.2.0");
    assert!(saved["automations"][0]["action"]["source"]
        .as_str()
        .unwrap()
        .starts_with("tool('game_voice.say'"));
    let notes = library.rename_events(&[], &|_| false).unwrap().unwrap();
    assert!(notes.tools_gone.is_empty(), "{:?}", notes.tools_gone);
}

/// ADR 069 第 4 期 + ADR 072：升级时触发里改了名的事件照对照表改写（一一对应的才改，标 `renamedIn`），不会再发生的不改、
/// 列出来；别的事件、定时的、状态条件的不动；只做一次。事件名是测试用的（对照表由宿主给）。
#[test]
fn trigger_events_are_renamed_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({
        "version": 1, "nextId": 4,
        "automations": [
            {"id": "auto-1", "name": "开了", "params": [],
             "action": {"kind": "program", "source": "say('开了')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["old.started", "old.match"], "game": "farm"}},
            {"id": "auto-2", "name": "一局", "params": [],
             "action": {"kind": "program", "source": "say('一局')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["old.match"]}},
            {"id": "auto-3", "name": "别的", "params": [],
             "action": {"kind": "program", "source": "say('别的')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["farm.harvest"]}}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let gone = |kind: &str| kind == "old.match";
    let done = library
        .rename_events(&[("old.started", "new.started")], &gone)
        .unwrap()
        .unwrap();
    assert_eq!(
        done.renamed,
        [(
            "开了".to_string(),
            vec![("old.started".to_string(), "new.started".to_string())]
        )]
    );
    assert_eq!(
        done.gone,
        [
            ("开了".to_string(), vec!["old.match".to_string()]),
            ("一局".to_string(), vec!["old.match".to_string()])
        ]
    );
    let first = library.get("auto-1").unwrap();
    let Some(crate::triggers::Trigger::Event(on)) = first.on else {
        panic!("还是事件触发");
    };
    assert_eq!(on.event, ["new.started", "old.match"]);
    assert_eq!(on.game.as_deref(), Some("farm"));
    assert_eq!(first.renamed_in.as_deref(), Some("0.2.0"));
    assert_eq!(library.get("auto-2").unwrap().renamed_in, None);
    assert_eq!(library.get("auto-3").unwrap().renamed_in, None);
    // 只做一次：再打开、再调什么都不做
    drop(library);
    let again = AutomationLibrary::open(path).unwrap();
    assert!(again
        .rename_events(&[("old.started", "new.started")], &gone)
        .unwrap()
        .is_none());
}

/// 第 4 步 6c（ADR 071 第 3 期）：每一次搬迁各做一次。跑过 069 那一次的库（文件里只有以前的 `eventsRenamedIn`）不再做 069，
/// 照样补 071 这一次：不会再发生的事件、写着通配会多匹配到新事件的触发、程序里调了这一次删掉的工具的都列出来（069 删的
/// `game.*` 不再列）；再跑一次两次都不做。新库两次接着做，各列各的、不重复。
#[test]
fn each_migration_runs_once_and_a_library_that_ran_069_still_gets_071() {
    use kotone_core::upgrade::{MIGRATION_069_4, MIGRATION_071_3};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let automations = json!([
        {"id": "auto-1", "name": "翻好就念", "params": [],
         "action": {"kind": "program", "source": "tool('interpreter.show', {text = 'x'}) tool('game.focus', {id = 'x'})"},
         "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
         "on": {"event": ["old.line", "farm.harvest"]}},
        {"id": "auto-2", "name": "同传的事", "params": [],
         "action": {"kind": "program", "source": "say('x')"},
         "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
         "on": {"event": ["old.*"]}}
    ]);
    let gone = |kind: &str| kind == "old.line";
    let widened = |kind: &str| kind == "old.*";
    let run_071 = |library: &AutomationLibrary| {
        library.migrate(&Migration {
            id: MIGRATION_071_3,
            renames: &[],
            gone: &gone,
            widened: &widened,
        })
    };
    // 跑过 069 的库
    let old =
        json!({"version": 1, "nextId": 3, "automations": automations, "eventsRenamedIn": "0.2.0"});
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    assert!(
        library.rename_events(&[], &|_| true).unwrap().is_none(),
        "069 做过了"
    );
    let done = run_071(&library).unwrap().unwrap();
    assert_eq!(
        done.gone,
        [("翻好就念".to_string(), vec!["old.line".to_string()])]
    );
    assert_eq!(
        done.widened,
        [("同传的事".to_string(), vec!["old.*".to_string()])]
    );
    assert_eq!(
        done.tools_gone,
        [("翻好就念".to_string(), vec!["interpreter.show".to_string()])],
        "只列这一次删的"
    );
    assert!(done.reads_elapsed.is_empty());
    drop(library);
    let again = AutomationLibrary::open(path.clone()).unwrap();
    assert!(run_071(&again).unwrap().is_none(), "071 只做一次");
    assert!(again.rename_events(&[], &|_| true).unwrap().is_none());
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        file["migrations"],
        json!([MIGRATION_069_4, MIGRATION_071_3])
    );
    drop(again);
    // 新库：两次接着做，各列各的
    let fresh = json!({"version": 1, "nextId": 3, "automations": automations});
    std::fs::write(&path, serde_json::to_vec(&fresh).unwrap()).unwrap();
    let library = AutomationLibrary::open(path).unwrap();
    let first = library.rename_events(&[], &|_| false).unwrap().unwrap();
    assert_eq!(
        first.tools_gone,
        [("翻好就念".to_string(), vec!["game.focus".to_string()])]
    );
    assert!(first.widened.is_empty());
    let second = run_071(&library).unwrap().unwrap();
    assert_eq!(
        second.tools_gone,
        [("翻好就念".to_string(), vec!["interpreter.show".to_string()])]
    );
    assert!(run_071(&library).unwrap().is_none());
}

/// ADR 069 第 4 期审查 5：升级时（同一次）还列出程序里调了删掉的工具（`game.*` / `profiles.*`）的、读了 `elapsedSeconds`
/// 的自动化（程序不改，宿主记一笔）；还在的 `game.look`、别的工具不算。
#[test]
fn programs_using_removed_tools_or_elapsed_seconds_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({
        "version": 1, "nextId": 4,
        "automations": [
            {"id": "auto-1", "name": "切过去", "params": [],
             "action": {"kind": "program", "source": "tool('game.focus', {id = 'x'}) tool('game.look') tool(\"profiles.list\")"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1},
            {"id": "auto-2", "name": "玩了多久", "params": [],
             "action": {"kind": "program", "source": "say(tostring(args.elapsed_seconds))"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["old.stopped"]}},
            {"id": "auto-3", "name": "别的", "params": [],
             "action": {"kind": "program", "source": "tool('game.look') say('x')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path).unwrap();
    let done = library.rename_events(&[], &|_| false).unwrap().unwrap();
    assert_eq!(
        done.tools_gone,
        [(
            "切过去".to_string(),
            vec!["game.focus".to_string(), "profiles.list".to_string()]
        )]
    );
    assert_eq!(done.reads_elapsed, ["玩了多久"]);
    assert_eq!(
        library.get("auto-1").unwrap().action.source(),
        "tool('game.focus', {id = 'x'}) tool('game.look') tool(\"profiles.list\")",
        "程序不改"
    );
}

#[test]
fn an_old_library_file_is_upgraded_and_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = json!({
        "version": 1, "nextId": 3, "builtin": [OLD_REMIND, OLD_SCOUT],
        "automations": [
            {"id": OLD_REMIND, "name": "X 秒之后提醒我", "params": [
                {"name": "delay_seconds", "type": "number", "min": 1, "max": 86400, "integer": true, "default": 60},
                {"name": "text", "type": "text", "maxLength": 100}],
             "action": {"kind": "speak", "text": "{text}", "delivery": ["voice", "danmaku"]},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1},
            {"id": OLD_SCOUT, "name": "突破口", "params": [],
             "action": {"kind": "prompt", "text": OLD_SCOUT_ASK},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["game.phase_changed"], "enabled": false}},
            {"id": "auto-2", "name": "按 Q", "params": [],
             "action": {"kind": "program", "source": "key('Q')"},
             "createdBy": "agent", "createdAtMs": 1, "updatedAtMs": 1}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    // 老用户装过的内置项转成的程序和以前新装的一字不差（ADR 067 第 5 期起：提醒是样子 remind-later 的程序，突破口是英雄联盟
    // 插件带的 scout-on-loading 的程序，外壳的 tests/lol_automations.rs 对过那个文件）
    let remind = templates()
        .into_iter()
        .find(|t| t.id == "remind-later")
        .unwrap();
    assert_eq!(
        library.get(OLD_REMIND).unwrap().action.source(),
        remind.source.trim()
    );
    assert_eq!(
        library.get(OLD_SCOUT).unwrap().action.source(),
        format!("ask({})", lua_string(OLD_SCOUT_ASK))
    );
    assert_eq!(library.get("auto-2").unwrap().action.source(), "key('Q')");
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["nextId"], 3);
    assert!(saved["automations"]
        .as_array()
        .unwrap()
        .iter()
        .all(|a| a["action"]["kind"] == "program" && a["action"].get("text").is_none()));
    // 已经是新写法：打开不再写盘
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    drop(library);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let reopened = AutomationLibrary::open(path.clone()).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );
    assert_eq!(reopened.list().len(), 3);
    // `Automation` 本身也认得旧写法（别处存过的定义）
    let one: Automation = serde_json::from_value(old["automations"][0].clone()).unwrap();
    assert_eq!(one.action.source(), "say(args.text, { danmaku = true })");
}

#[test]
fn schedules_are_validated_and_saved() {
    let mut draft = press_every();
    draft.params.retain(|p| p.name != "area");
    draft.schedule = Some(Schedule {
        cron: " 0 8 * * * ".into(),
        enabled: true,
        args: args(json!({"key": "E"})),
    });
    let ok = draft.clone().normalized(&EventCatalog::generic()).unwrap();
    assert_eq!(ok.schedule.as_ref().unwrap().cron, "0 8 * * *");
    draft.schedule = Some(Schedule {
        cron: "8 点".into(),
        enabled: true,
        args: Map::new(),
    });
    assert!(draft.clone().normalized(&EventCatalog::generic()).is_err());
    draft.schedule = Some(Schedule {
        cron: "@daily".into(),
        enabled: true,
        args: args(json!({"nope": 1})),
    });
    assert!(draft.normalized(&EventCatalog::generic()).is_err());
}

fn as_draft(a: &Automation) -> AutomationDraft {
    AutomationDraft {
        id: None,
        name: a.name.clone(),
        description: a.description.clone(),
        params: a.params.clone(),
        action: a.action.clone(),
        schedule: a.schedule.clone(),
        on: a.on.clone(),
    }
}

/// 以前本体装的“X 秒之后提醒我”现在是样子 `remind-later`（ADR 067 第 5 期）：还是提醒的程序（ADR 045 D1、D3），不用游戏窗口，
/// 缺省 60 秒后，定义本身能通过校验；新打开的库里什么都不装（本体不内置任何自动化）。
#[test]
fn the_old_builtin_reminder_is_a_template_and_nothing_is_installed() {
    let dir = tempfile::tempdir().unwrap();
    let library = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
    assert!(library.list().is_empty(), "本体不内置任何自动化");
    assert!(retire_plain(&library).is_none(), "新用户没有要升级的");
    let remind = templates()
        .into_iter()
        .find(|t| t.id == "remind-later")
        .unwrap();
    assert_eq!(remind.name, "X 秒之后提醒我");
    assert_eq!(remind.source, "say(args.text, { danmaku = true })\n");
    assert!(!ProgramUses::of(&remind.source).window);
    let filled = validate_args(&remind.params, &args(json!({"text": "打小龙"}))).unwrap();
    assert_eq!(delay_ms(&remind.params, &filled), 60_000);
    let draft = AutomationDraft {
        id: None,
        name: remind.name.clone(),
        description: remind.description.clone(),
        params: remind.params.clone(),
        action: AutomationBody::Program(ProgramBody {
            source: remind.source.clone(),
        }),
        schedule: None,
        on: None,
    };
    // 样子的定义自己也要能通过校验；选了它存下来就是玩家写的，库里只有这一条
    let saved = library
        .save(draft, CreatedBy::User, &EventCatalog::generic())
        .unwrap();
    assert_eq!(saved.created_by, CreatedBy::User);
    assert_eq!(library.list().len(), 1);
}

/// ADR 041：老用户手里那份“定时喊话”（自己按回车）没改过程序的换成经入口的 `chat()`，玩家改过的缺省值照留；改过程序的不动。
/// ADR 067 第 5 期起这一步在升级时做一次（[`crate::upgrade::retire_builtin`]）：换完以后玩家改过缺省值的留下（它是玩家的了），
/// 一个字都没碰过的去掉（要用的选样子）。
#[test]
fn an_unedited_old_chat_repeat_is_refreshed_and_an_edited_one_is_kept() {
    let old_params = |text: &str| {
        vec![
            param(
                "text",
                "发什么",
                "",
                ParamKind::Text { max_length: 100 },
                json!(text),
            ),
            param(
                "open_key",
                "打开聊天框的键",
                "",
                ParamKind::Key,
                json!("Enter"),
            ),
            param(
                "interval_seconds",
                "每隔几秒",
                "",
                number(5.0, 1_800.0),
                json!(60),
            ),
            param("times", "发几次", "", number(1.0, 20.0), json!(3)),
        ]
    };
    const ID: &str = "builtin-chat-repeat";
    let old = |source: &str, text: &str| {
        installed(
            ID,
            "每隔几秒在聊天里发一句",
            "旧说明",
            old_params(text),
            source,
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let before_adr041 = crate::upgrade::CHAT_REPEAT_SOURCE_BEFORE_ADR041;

    // 玩家改过缺省的话（来个辅助）
    write_old_library(&path, vec![old(before_adr041, "来个辅助")], &[ID]);
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let done = retire_plain(&library).expect("换了要写盘");
    assert!(matches!(done[0].what, Retire::KeepAs(_)), "{done:?}");
    let a = library.get(ID).unwrap();
    let source = a.action.source();
    assert!(source.contains("chat(args.text)") && !source.contains("key("));
    let names: Vec<&str> = a.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        ["text", "interval_seconds", "times"],
        "开聊天框的键归游戏配置"
    );
    assert_eq!(
        a.params[0].default,
        Some(json!("来个辅助")),
        "玩家改过的缺省值保留"
    );
    assert_eq!(a.created_by, CreatedBy::User, "它是玩家的了");
    assert!(retire_plain(&library).is_none(), "只换一次");
    let reopened = AutomationLibrary::open(path.clone()).unwrap();
    assert!(retire_plain(&reopened).is_none());
    assert_eq!(reopened.get(ID).unwrap().action.source(), source);

    // 程序改过：不动
    let edited = before_adr041.replace("wait(200)", "wait(300)");
    write_old_library(&path, vec![old(&edited, "组队来人")], &[ID]);
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let done = retire_plain(&library).unwrap();
    assert_eq!(done[0].what, Retire::Keep);
    let a = library.get(ID).unwrap();
    assert!(
        a.action.source().contains("wait(300)"),
        "玩家改过的程序不动"
    );

    // 一个字都没碰过（换成现在的写法以后和样子一字不差）：去掉
    write_old_library(&path, vec![old(before_adr041, "组队来人")], &[ID]);
    let library = AutomationLibrary::open(path).unwrap();
    let done = retire_plain(&library).unwrap();
    assert_eq!(done[0].what, Retire::Drop);
    assert!(library.get(ID).is_none());
}

/// ADR 067 第 5 期：以前本体装的七条按键连点类程序现在是样子——每个都能存成玩家写的自动化、只填缺省值就能跑、都用到游戏窗口。
/// 老用户库里的这九条（冻结的 0.2.0 以前的样子，[`shipped_builtins`]；ADR 072 搬迁表那一行，玩家 2026-11-29 定的）：本体自己的
/// 八条一个字都没碰过的去掉；改过参数的、开着的（加了定时）、绑了热键的、点过“允许”的原样留着（它已经是玩家写的自动化）；
/// 玩家删过的不管；突破口现在该由英雄联盟插件带，这里没说有哪些内置插件，认不出来就留着（备注写“原样留着”，不说玩家改过）。
/// 只做一次：再来、重开都不再动，存盘里不再有 `builtin`。
#[test]
fn untouched_builtins_are_dropped_and_touched_ones_become_the_players() {
    for id in KEY_TEMPLATES {
        let a = saved_from_template(id);
        let draft = as_draft(&a)
            .normalized(&EventCatalog::generic())
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        // 缺省值本身能通过入参校验（什么都不填也能跑）
        validate_args(&draft.params, &Map::new()).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(a.action.uses().window, "按键程序都用到游戏窗口：{id}");
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = shipped_builtins();
    let own: Vec<String> = old
        .iter()
        .map(|a| a.id.clone())
        .filter(|id| id != OLD_SCOUT)
        .collect();
    assert_eq!(own.len(), 8, "本体自己的八条：提醒和七条按键连点类");
    assert!(own.iter().any(|id| id == OLD_REMIND));
    for id in KEY_TEMPLATES {
        assert!(own.contains(&format!("builtin-{id}")), "{id}");
    }
    let mut ids: Vec<String> = old.iter().map(|a| a.id.clone()).collect();
    ids.push("builtin-gone".into());
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();

    // 都没碰过：本体的八条去掉，认不出来的留着
    write_old_library(&path, old.clone(), &ids);
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let done = retire_plain(&library).unwrap();
    assert_eq!(done.len(), ids.len());
    for id in &own {
        let d = done.iter().find(|d| &d.id == id).unwrap();
        assert_eq!(d.what, Retire::Drop, "{id}");
    }
    let kept: Vec<String> = library.list().into_iter().map(|a| a.id).collect();
    assert_eq!(kept, [OLD_SCOUT]);
    assert!(done
        .iter()
        .any(|d| d.id == "builtin-gone" && d.before.is_none() && d.what == Retire::Keep));
    assert!(retire_plain(&library).is_none(), "只做一次");
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(saved.get("builtin").is_none(), "{saved}");
    assert!(retire_plain(&AutomationLibrary::open(path.clone()).unwrap()).is_none());
    let notes = crate::upgrade::retire_notes(&done, &[]);
    assert!(
        notes.iter().any(|n| n.contains("「连点鼠标」你没改过")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("「英雄联盟进加载界面播报突破口」原样留着")),
        "{notes:?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains("突破口」你改过")),
        "认不出来的不说玩家改过：{notes:?}"
    );

    // 碰过的：改了参数的缺省值、加了定时、点过“允许”、绑了热键、改了程序
    let mut touched = old.clone();
    let find = |list: &[Automation], id: &str| list.iter().position(|a| a.id == id).unwrap();
    let at = find(&touched, "builtin-key-repeat");
    touched[at].params[0].default = Some(json!("G"));
    let at = find(&touched, OLD_REMIND);
    touched[at].schedule = Some(Schedule {
        cron: "0 8 * * *".into(),
        enabled: false,
        args: args(json!({"text": "签到"})),
    });
    let at = find(&touched, "builtin-text-then-key");
    touched[at].confirmed.insert("game.act".into(), vec![]);
    let at = find(&touched, "builtin-hold-key");
    touched[at].action = AutomationBody::Program(ProgramBody {
        source: "key_down(args.key)\nwait(args.seconds * 500)\nkey_up(args.key)\n".into(),
    });
    write_old_library(&path, touched, &ids);
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let context = crate::upgrade::RetireContext {
        bundles: &[],
        plugins: &[],
        on_a_hotkey: &|id| id == "builtin-auto-click",
    };
    library
        .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
        .unwrap()
        .unwrap();
    let mut kept: Vec<String> = library.list().into_iter().map(|a| a.id).collect();
    kept.sort();
    assert_eq!(
        kept,
        [
            "builtin-auto-click",
            "builtin-hold-key",
            "builtin-key-repeat",
            OLD_SCOUT,
            OLD_REMIND,
            "builtin-text-then-key",
        ]
    );
    let a = library.get("builtin-key-repeat").unwrap();
    assert_eq!(a.created_by, CreatedBy::User, "已经是玩家写的自动化");
    assert_eq!(a.params[0].default, Some(json!("G")), "原样留着");
    assert!(library.get(OLD_REMIND).unwrap().schedule.is_some());
}

/// 审查第 3 条：以前那一条现在该由某个内置插件带（`builtin-<内置插件 id>-…`），但这次没读到那个插件的这一条（读不进来、插件
/// 没交来）：这次不动——原条目照留、`builtin` 里还记着，什么都不写；下次读到了再搬（不会一边当玩家的留着、一边又多出一个开着的
/// 实例，同一件事叫她两次）。
#[test]
fn a_builtin_whose_plugin_did_not_load_waits_for_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let old = shipped_builtins();
    let scout = old.iter().find(|a| a.id == OLD_SCOUT).unwrap().clone();
    let remind = old.iter().find(|a| a.id == OLD_REMIND).unwrap().clone();
    write_old_library(&path, vec![scout, remind], &[OLD_SCOUT, OLD_REMIND]);
    let library = AutomationLibrary::open(path.clone()).unwrap();
    // 英雄联盟是内置插件，但这次它带的自动化一条都没读到
    let empty = PluginBundle {
        plugin: "lol".into(),
        name: "英雄联盟".into(),
        version: "1".into(),
        blocked: None,
        automations: vec![],
    };
    for bundles in [vec![], vec![empty]] {
        let context = crate::upgrade::RetireContext {
            bundles: &bundles,
            plugins: &["lol"],
            on_a_hotkey: &|_| false,
        };
        let retire = |library: &AutomationLibrary| {
            library
                .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
                .unwrap()
        };
        let done = retire(&library);
        if let Some(done) = done {
            // 第一次：提醒照常去掉，突破口等下次
            assert!(done.iter().all(|d| d.id == OLD_REMIND), "{done:?}");
            assert!(crate::upgrade::retire_notes(&done, &bundles)
                .iter()
                .all(|n| !n.contains("突破口")));
        }
        assert!(library.get(OLD_SCOUT).is_some(), "原条目照留");
        assert!(library.get(OLD_REMIND).is_none());
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["builtin"], json!([OLD_SCOUT]), "下次启动再来");
        assert!(saved["instances"].as_array().map_or(true, Vec::is_empty));
        // 再来一次：还是没读到，什么都不做
        assert!(retire(&library).is_none());
    }
}

/// 老的自动化文件里没有 on：照兼容规则读成 None（以前在突破口那条测试里，ADR 067 第 5 期突破口搬进英雄联盟插件后拆出来）。
#[test]
fn an_automation_without_on_reads_as_none() {
    let old: Automation = serde_json::from_value(json!({
        "id": "auto-1", "name": "x", "action": {"kind": "program", "source": "key('Q')"},
        "createdBy": "user", "createdAtMs": 0, "updatedAtMs": 0
    }))
    .unwrap();
    assert!(old.on.is_none());
    assert!(!serde_json::to_string(&old).unwrap().contains("\"on\""));
}

#[test]
fn args_are_checked_against_the_declaration_and_defaults_filled() {
    let params = press_every()
        .normalized(&EventCatalog::generic())
        .unwrap()
        .params;
    let area = json!({"x": 0.1, "y": 0.2, "w": 0.3, "h": 0.4});
    let ok = validate_args(&params, &args(json!({"area": area, "key": " E "}))).unwrap();
    assert_eq!(ok["key"], "E");
    assert_eq!(ok["interval"], 1000);
    assert_eq!(ok["area"]["w"], 0.3);
    for (bad, why) in [
        (json!({}), "缺少参数 area"),
        (json!({"area": area, "nope": 1}), "没有名为 nope"),
        (json!({"area": area, "interval": 10}), "超出范围"),
        (json!({"area": area, "interval": 100.5}), "整数"),
        (json!({"area": area, "key": "Q; rm"}), "按键名"),
        (
            json!({"area": {"x": 0.9, "y": 0, "w": 0.5, "h": 0.1}}),
            "超出窗口",
        ),
        (
            json!({"area": {"x": 0, "y": 0, "w": 0.5, "h": 0.1, "z": 1}}),
            "只能有",
        ),
        (json!({"area": [0, 0, 1, 1]}), "区域"),
    ] {
        let err = validate_args(&params, &args(bad.clone())).unwrap_err();
        assert!(err.contains(why), "{bad}: {err}");
    }
    let color = [spec(json!({"name": "c", "type": "color"}))];
    assert!(validate_args(&color, &args(json!({"c": {"r": 1, "g": 2, "b": 3}}))).is_ok());
    assert!(validate_args(&color, &args(json!({"c": {"r": 256, "g": 2, "b": 3}}))).is_err());
    let choice = [spec(
        json!({"name": "mode", "type": "choice", "options": ["快", "慢"]}),
    )];
    assert!(validate_args(&choice, &args(json!({"mode": "快"}))).is_ok());
    assert!(validate_args(&choice, &args(json!({"mode": "中"}))).is_err());
    let text = [spec(json!({"name": "msg", "type": "text", "maxLength": 4}))];
    assert!(validate_args(&text, &args(json!({"msg": "你好"}))).is_ok());
    assert!(validate_args(&text, &args(json!({"msg": "你好啊朋友"}))).is_err());
    assert!(validate_args(&text, &args(json!({"msg": "a\nb"}))).is_err());
    let image = [spec(json!({"name": "icon", "type": "image"}))];
    let id = "ab".repeat(32);
    assert!(validate_args(&image, &args(json!({"icon": {"image": id}}))).is_ok());
    assert!(validate_args(&image, &args(json!({"icon": {"image": "../x"}}))).is_err());
    assert!(validate_args(&image, &args(json!({"icon": {"png": "AAAA"}}))).is_err());
    let flag = [spec(
        json!({"name": "on", "type": "boolean", "default": false}),
    )];
    assert_eq!(validate_args(&flag, &Map::new()).unwrap()["on"], false);
}

#[test]
fn bad_declarations_are_rejected_when_saving() {
    let mut bad_name = press_every();
    bad_name.params[0].name = "Key".into();
    let mut dup = press_every();
    dup.params[1].name = "key".into();
    let mut bad_default = press_every();
    bad_default.params[1].default = Some(json!(5));
    let mut empty = press_every();
    empty.action = AutomationBody::Program(ProgramBody {
        source: "  ".into(),
    });
    let mut too_long = press_every();
    too_long.action = AutomationBody::Program(ProgramBody {
        source: "x".repeat(MAX_SOURCE_CHARS + 1),
    });
    let mut no_name = press_every();
    no_name.name = " ".into();
    for (draft, why) in [
        (bad_name, "参数名"),
        (dup, "重复"),
        (bad_default, "缺省值"),
        (empty, "为空"),
        (too_long, "8000"),
        (no_name, "名字"),
    ] {
        let err = draft.normalized(&EventCatalog::generic()).unwrap_err();
        assert!(err.contains(why), "{err}");
    }
    assert!(serde_json::from_value::<ParamSpec>(json!({"name": "x", "type": "file"})).is_err());
}

#[test]
fn library_creates_updates_deletes_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let saved = library
        .save(press_every(), CreatedBy::Agent, &EventCatalog::generic())
        .unwrap();
    assert_eq!(saved.id, "auto-1");
    assert_eq!(saved.name, "连按某键");
    assert_eq!(saved.params[1].label, "interval");
    let mut edit = press_every();
    edit.id = Some(saved.id.clone());
    edit.name = "连按".into();
    let updated = library
        .save(edit, CreatedBy::User, &EventCatalog::generic())
        .unwrap();
    assert_eq!(updated.created_by, CreatedBy::Agent, "覆盖保留创建者");
    assert_eq!(updated.created_at_ms, saved.created_at_ms);
    let mut missing = press_every();
    missing.id = Some("auto-99".into());
    assert!(library
        .save(missing, CreatedBy::User, &EventCatalog::generic())
        .is_err());
    drop(library);
    let library = AutomationLibrary::open(path.clone()).unwrap();
    assert_eq!(library.list().len(), 1);
    assert_eq!(library.get("auto-1").unwrap().name, "连按");
    let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["automations"][0]["params"][1]["type"], "number");
    assert_eq!(json["automations"][0]["action"]["kind"], "program");
    assert!(library.delete("auto-1").unwrap());
    assert!(!library.delete("auto-1").unwrap());
    assert!(library.list().is_empty());
    // 编号不复用
    assert_eq!(
        library
            .save(press_every(), CreatedBy::User, &EventCatalog::generic())
            .unwrap()
            .id,
        "auto-2"
    );
}

/// 内置插件带的自动化（ADR 050 第 6 条；ADR 067 第 5 期起不再是清单 `[[automations]]` 装进玩家库，而是插件的
/// `automations/<名字>.luau`、玩家库里记成实例）：触发按合并后的事件目录校验（目录里没有这件事就不认）；默认开不开照说明的
/// `default_enabled`。老用户库里以前装的那一条（`builtin-<插件>-<名字>`）升级时：除了开关和参数的缺省值都和最后发行的那份一样
/// 的搬到实例上（玩家关了的照关、改过的参数带过去，原条目去掉）；玩家删过的实例记成关着；改过程序的留成玩家的、实例关着。
/// 只做一次。事件用假的 `demo.finished`（本体不写插件的事件名）。
#[test]
fn plugin_builtin_automations_are_checked_installed_once_and_stay_deleted() {
    const CHEER: &str = "--[[kotone
id = \"cheer\"
name = \"示例跑完了她说一句\"
description = \"示例插件带的自动化\"
on = { event = [\"demo.finished\"], game = \"demo\" }
default_enabled = true

[[params]]
id = \"rank\"
type = \"number\"
label = \"第几\"
description = \"第几名才说\"
min = 0
max = 10
default = 0
]]
if args.rank == 1 then
  ask(\"跑完了\")
end
";
    let bundled = crate::bundled::parse("demo", "cheer", CHEER, false).unwrap();
    let gone = crate::bundled::parse(
        "demo",
        "gone",
        &CHEER.replace("\"cheer\"", "\"gone\""),
        false,
    )
    .unwrap();
    let mut catalog = EventCatalog::generic();
    // 事件目录里没有这件事：触发不认
    assert!(crate::triggers::validate_trigger(
        bundled.on.as_ref().unwrap().as_event().unwrap(),
        &catalog
    )
    .is_err());
    catalog
        .add(kotone_core::catalog::CatalogEntry {
            spec: kotone_core::catalog::EventSpec {
                kind: "demo.finished".into(),
                label: "跑完了".into(),
                data: [("rank".to_string(), String::new())].into_iter().collect(),
                needs: Vec::new(),
                untrusted: false,
                external: true,
                starts_match: false,
            },
            adapter: "demo".into(),
            plugin: Some(("demo".into(), "示例".into())),
            games: vec!["demo".into()],
            // 插件关着：照样认（事不来就不触发）
            off: Some("示例插件关着".into()),
            version: kotone_core::catalog::FIRST_VERSION,
            external: true,
            triggers: true,
        })
        .unwrap();
    crate::triggers::validate_trigger(bundled.on.as_ref().unwrap().as_event().unwrap(), &catalog)
        .unwrap();
    let bundle = PluginBundle {
        plugin: "demo".into(),
        name: "示例".into(),
        version: "1.0.0".into(),
        blocked: None,
        automations: vec![bundled.clone(), gone],
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");

    // 新用户：装上就是实例，默认开，程序是说明后面那段
    let library = AutomationLibrary::open(path.clone()).unwrap();
    library.set_bundles(vec![bundle.clone()]).unwrap();
    let a = library.get("demo.cheer").unwrap();
    assert_eq!(a.name, "示例跑完了她说一句");
    assert!(a.on.as_ref().unwrap().enabled(), "default_enabled = true");
    assert_eq!(
        a.action.source().trim(),
        "if args.rank == 1 then\n  ask(\"跑完了\")\nend"
    );
    assert!(a.action.uses().asks && !a.action.uses().window);
    validate_args(&a.params, &Map::new()).unwrap();
    // 删就是关：实例删不掉
    assert!(!library.delete("demo.cheer").unwrap());

    // 老用户：以前装的 builtin-demo-cheer 玩家关了、缺省的名次改成 2；builtin-demo-gone 玩家删了
    let mut old = installed(
        "builtin-demo-cheer",
        "示例跑完了她说一句",
        "示例插件的内置自动化",
        vec![param("rank", "第几", "", number(0.0, 10.0), json!(2))],
        "if args.rank == 1 then\n  ask(\"跑完了\")\nend",
    );
    old.on = Some(
        serde_json::from_value(
            json!({"event": ["demo.finished"], "game": "demo", "enabled": false}),
        )
        .unwrap(),
    );
    write_old_library(
        &path,
        vec![old],
        &["builtin-demo-cheer", "builtin-demo-gone"],
    );
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let bundles = [bundle.clone()];
    let context = crate::upgrade::RetireContext {
        bundles: &bundles,
        plugins: &["demo"],
        on_a_hotkey: &|_| false,
    };
    let done = library
        .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
        .unwrap()
        .unwrap();
    assert!(
        done.iter().all(|d| matches!(d.what, Retire::Move(_))),
        "{done:?}"
    );
    assert!(library.get("builtin-demo-cheer").is_none(), "原条目去掉");
    library.set_bundles(vec![bundle.clone()]).unwrap();
    let a = library.get("demo.cheer").unwrap();
    let instance = a.instance.as_ref().unwrap();
    assert!(!instance.enabled, "玩家关了的照关");
    assert_eq!(instance.values["rank"], json!(2), "改过的参数带过去");
    assert_eq!(instance.changed, ["rank"]);
    assert!(
        !library.get("demo.gone").unwrap().instance.unwrap().enabled,
        "删过的记成关着"
    );
    let notes = crate::upgrade::retire_notes(&done, &bundles);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("「示例」插件带的自动化（关着）")),
        "{notes:?}"
    );
    assert!(notes.iter().any(|n| n.contains("你删过的")), "{notes:?}");
    // 只做一次：再来、重开都不动（玩家后来打开的不会被关回去）
    library
        .set_instance("demo.cheer", Some(true), None)
        .unwrap();
    assert!(library
        .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
        .unwrap()
        .is_none());
    let reopened = AutomationLibrary::open(path).unwrap();
    assert!(reopened
        .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
        .unwrap()
        .is_none());
    reopened.set_bundles(vec![bundle.clone()]).unwrap();
    assert!(
        reopened
            .get("demo.cheer")
            .unwrap()
            .instance
            .unwrap()
            .enabled
    );

    // 改过的（程序动过：最后发行的那份里没有这一段）：原样留着当玩家的，插件带的那条记成关着（免得叫她两次），并记一笔
    let mut edited = installed(
        "builtin-demo-cheer",
        "示例跑完了她说一句",
        "示例插件的内置自动化",
        vec![param("rank", "第几", "", number(0.0, 10.0), json!(0))],
        "if args.rank <= 2 then
  ask(\"跑完了\")
end",
    );
    edited.on = Some(
        serde_json::from_value(
            json!({"event": ["demo.finished"], "game": "demo", "enabled": true}),
        )
        .unwrap(),
    );
    let path = dir.path().join("edited.json");
    write_old_library(&path, vec![edited], &["builtin-demo-cheer"]);
    let library = AutomationLibrary::open(path).unwrap();
    let done = library
        .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
        .unwrap()
        .unwrap();
    assert!(matches!(done[0].what, Retire::KeepBeside(..)), "{done:?}");
    library.set_bundles(vec![bundle.clone()]).unwrap();
    let mine = library.get("builtin-demo-cheer").unwrap();
    assert_eq!(mine.created_by, CreatedBy::User);
    assert!(
        mine.action.source().contains("args.rank <= 2"),
        "改过的程序照留"
    );
    assert!(mine.on.as_ref().unwrap().enabled(), "玩家的那条照开");
    assert!(
        !library.get("demo.cheer").unwrap().instance.unwrap().enabled,
        "插件带的那条先关着"
    );
    let notes = crate::upgrade::retire_notes(&done, &bundles);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("你改过，留成你自己的；「示例」插件带的那条先关着")),
        "{notes:?}"
    );
}

/// ADR 045 D4：按源码保守判断用不用游戏窗口、会不会叫她。
#[test]
fn the_scanner_finds_window_functions_conservatively() {
    let uses = |source: &str| ProgramUses::of(source);
    for (source, window) in [
        // ADR 060 第 3 期：只用 tool("game.act") 的也算用到游戏窗口；别的工具不算
        (
            "tool('game.act', { observationId = 'x', actions = {} })",
            true,
        ),
        ("tool(\"game.act\", {})", true),
        ("tool('game.state')", false),
        ("say('game.act')", false),
        ("key('Q')", true),
        ("  every(100, function() key_up(args.key) end)", true),
        ("local k = key", true),
        ("local f = _G.key f('Q')", true),
        ("if game_focused() then log('x') end", true),
        ("x = 1 .. key", true),
        ("x = `按 {key}`", true),
        ("x = `{ args.text }` say(x)", false),
        ("say(args.key)", false),
        ("say(t:find('key'))", false),
        (
            "local t = { key = 1, chat = 2 } say(tostring(t.key))",
            false,
        ),
        ("-- key('Q')\nsay('好')", false),
        ("--[[ key('Q')\nclick(0, 0) ]] say('好')", false),
        ("--[==[ key() ]] still comment ]==] danmaku('好')", false),
        ("say(\"key('Q')\") danmaku('chat(\\'x\\')')", false),
        ("local s = [[ key() ]] say(s)", false),
        ("local s = [=[ ]] key() ]=] say(s)", false),
        ("line('买眼') ask('看看')", false),
        ("wait(1.5e3) say('a') wait(0x10)", false),
        ("local keys = 1 local mykey = keys", false),
    ] {
        assert_eq!(uses(source).window, window, "{source}");
    }
    assert!(uses("ask('看看')").asks);
    assert!(uses("local f = ask f('x')").asks);
    assert!(!uses("say('ask')").asks);
    assert!(!uses("args.ask = 1").asks);
    // 说出或显示文字（ADR 046 D5：她运行它的副作用）
    for source in [
        "say('x')",
        "danmaku('x')",
        "line('x')",
        "card{ summary = 'x' }",
        "ask_player('x')",
        "local f = say f('x')",
    ] {
        assert!(uses(source).speaks, "{source}");
    }
    for source in [
        "log('say')",
        "tool('music')",
        "local t = { say = 1 }",
        "key('Q')",
    ] {
        assert!(!uses(source).speaks, "{source}");
    }
    // 调工具不算用到游戏窗口
    assert!(!uses("tool('music', { action = 'play' })").window);
    // 两张表没有重名
    for name in WINDOW_FUNCTIONS {
        assert!(!PLAIN_FUNCTIONS.contains(name), "{name}");
    }
}

/// D7：延迟只认声明成数字的 `delay_seconds`。
#[test]
fn delay_seconds_delays_any_automation_that_declares_it() {
    let declared = [spec(
        json!({"name": "delay_seconds", "type": "number", "default": 1.5}),
    )];
    assert_eq!(
        delay_ms(&declared, &args(json!({"delay_seconds": 1.5}))),
        1_500
    );
    assert_eq!(delay_ms(&declared, &args(json!({"delay_seconds": 0}))), 0);
    assert_eq!(delay_ms(&[], &args(json!({"delay_seconds": 5}))), 0);
    let text = [spec(json!({"name": "delay_seconds", "type": "text"}))];
    assert_eq!(delay_ms(&text, &args(json!({"delay_seconds": "5"}))), 0);
}

/// D9：模板能保存、只填缺省值就能通过入参校验（脚本引擎的测试另外真跑一遍）。
#[test]
fn templates_are_valid_drafts() {
    let all = templates();
    let ids: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "say",
            "push",
            "ask",
            "blank",
            "remind-later",
            "key-repeat",
            "auto-click",
            "hold-key",
            "key-sequence",
            "chat-repeat",
            "text-then-key",
            "color-then-key",
            "onedragon-push"
        ]
    );
    // 一条龙的事件由第三方插件登记（宿主按它的清单并进目录）：这里照预设的写法登记一份
    let mut events = EventCatalog::generic();
    for (name, label) in [
        ("run_finished", "一条龙跑完了"),
        ("run_failed", "一条龙出错了"),
    ] {
        events
            .add(kotone_core::catalog::CatalogEntry {
                spec: kotone_core::catalog::EventSpec {
                    kind: format!("{ONEDRAGON_PRESET}.{name}"),
                    label: label.into(),
                    data: [("to".to_string(), "现在的状态".to_string())].into(),
                    needs: Vec::new(),
                    untrusted: false,
                    external: true,
                    starts_match: false,
                },
                adapter: ONEDRAGON_PRESET.into(),
                plugin: Some((ONEDRAGON_PRESET.into(), ONEDRAGON_PRESET.into())),
                games: vec!["zzz".into()],
                off: None,
                version: kotone_core::catalog::FIRST_VERSION,
                external: true,
                triggers: true,
            })
            .unwrap();
    }
    for t in &all {
        let draft = AutomationDraft {
            id: None,
            name: t.name.clone(),
            description: t.description.clone(),
            params: t.params.clone(),
            action: AutomationBody::Program(ProgramBody {
                source: t.source.clone(),
            }),
            schedule: None,
            on: t.on.clone().map(Trigger::Event),
        }
        .normalized(&events)
        .unwrap_or_else(|e| panic!("{}: {e}", t.id));
        assert_eq!(t.on.is_some(), t.preset.is_some(), "{}", t.id);
        if let Some(on) = draft.on.as_ref().and_then(Trigger::as_event) {
            assert!(on.enabled, "选了模板就是要它：触发开着");
            let event = Event::new(
                on.event[1].clone(),
                kotone_core::catalog::Caller::plugin(ONEDRAGON_PRESET),
            )
            .in_game("zzz")
            .with_data(
                [
                    ("from".to_string(), json!("running")),
                    ("to".to_string(), json!("failed")),
                ]
                .into_iter()
                .collect(),
            );
            assert!(crate::triggers::trigger_matches(on, &event));
            let args = event_args(&draft.params, &event);
            assert_eq!(args["to"], "failed", "事件的 to 填进参数");
            validate_args(&draft.params, &args).unwrap();
        }
        validate_args(&draft.params, &Map::new()).unwrap_or_else(|e| panic!("{}: {e}", t.id));
        let uses = ProgramUses::of(&t.source);
        // 按键连点类（以前本体装的那七条，ADR 067 第 5 期）用到游戏窗口；别的都不用
        assert_eq!(
            uses.window,
            KEY_TEMPLATES.contains(&t.id.as_str()),
            "{}",
            t.id
        );
        assert_eq!(uses.asks, t.id == "ask", "{}", t.id);
    }
    assert!(!all[0].source.contains('{'), "“说一句”不用 {{参数}} 写法");
}

#[test]
fn event_fields_fill_params_of_the_same_name() {
    let params = [
        spec(json!({"name": "killer_name", "type": "text"})),
        spec(json!({"name": "team", "type": "text"})),
        spec(json!({"name": "other", "type": "text", "default": "x"})),
    ];
    let event: Event = serde_json::from_value(json!({
        "id": "e", "type": "demo.ace", "game": "demo", "time": 1, "source": "x",
        "data": {"killerName": "某人", "team": "enemy", "extra": 1}
    }))
    .unwrap();
    assert_eq!(
        Value::Object(event_args(&params, &event)),
        json!({"killer_name": "某人", "team": "enemy"})
    );
}

// ---------- ADR 046：程序里调工具 ----------

/// D1：会调哪些工具按源码列（名字直接写成字符串）；名字不是直接写的一律报错。
#[test]
fn tools_called_lists_the_names_written_out_and_rejects_the_rest() {
    let called = |source: &str| tools_called(source);
    for (source, want) in [
        ("say('好')", vec![]),
        ("tool('music')", vec!["music"]),
        (
            "local r = tool(\"music\", { action = \"play\" }) tool('lol.match') tool('music')",
            vec!["music", "lol.match"],
        ),
        ("tool 'lol.match'", vec!["lol.match"]),
        (
            "local r = _G.tool('My-Plugin.Get_Thing')",
            vec!["My-Plugin.Get_Thing"],
        ),
        ("-- tool(x)\nsay('tool(x)')", vec![]),
        ("--[[ tool(args.name) ]] log(\"tool\")", vec![]),
        (
            "local t = { tool = 1 } say(tostring(t.tool)) x:tool(y)",
            vec![],
        ),
        ("local s = [[ tool(x) ]] say(s)", vec![]),
    ] {
        assert_eq!(called(source).unwrap(), want, "{source}");
    }
    for source in [
        "tool(args.name)",
        "local name = 'music' tool(name)",
        "tool('lol.' .. 'match')",
        "tool(('music'))",
        "tool([[music]])",
        "tool(`music`)",
        "local f = tool f('music')",
        "pcall(tool, 'music')",
        "local x = `{tool(args.n)}`",
        "tool",
        "tool('mu\\115ic')",
        "tool('a b')",
        "tool('')",
    ] {
        assert!(called(source).is_err(), "{source}");
    }
    assert!(called("tool(args.name)")
        .unwrap_err()
        .contains("直接写工具名"));
}

/// D1、D2：保存时名字要直接写；自动化自己的工具（运行、改、停自动化）不能调。
#[test]
fn saving_rejects_tool_names_not_written_out_and_automation_tools() {
    let with = |source: &str| {
        draft(json!({"name": "x", "action": {"kind": "program", "source": source}}))
            .normalized(&EventCatalog::generic())
    };
    assert!(with("tool('music', { action = 'play' })").is_ok());
    assert!(with("tool(args.tool_name)")
        .unwrap_err()
        .contains("直接写工具名"));
    for tool in [
        "automation.run",
        "automation.save",
        "automation.stop",
        "saved.auto-1",
    ] {
        let err = with(&format!("tool('{tool}', {{ id = 'auto-1' }})")).unwrap_err();
        assert!(err.contains("自动化自己的工具"), "{tool}: {err}");
    }
}

fn calls_music() -> AutomationDraft {
    draft(json!({
        "name": "队友都倒了放首歌",
        "params": [{"name": "song", "type": "text", "maxLength": 100, "default": "Legends Never Die"}],
        "action": {"kind": "program", "source": "local r = tool(\"music.player\", { action = \"play\", query = args.song })\nif not r then log(\"没放成\") end\ntool('settings.get')"},
        "on": {"event": ["game.phase_changed"], "game": "demo", "match": {"to": "in_game"}, "cooldownSeconds": 60}
    }))
}

fn effects(map: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
    map.iter()
        .map(|(tool, effects)| {
            (
                tool.to_string(),
                effects.iter().map(|e| e.to_string()).collect(),
            )
        })
        .collect()
}

/// D3：确认写不进来（草稿带 `confirmed` 直接拒，只有 `confirm` 能写，还要核对玩家看到的那份程序）；程序一改
/// 就清掉；只改名字、参数、触发不动它；第三方插件的配置变了按前缀清掉；存盘读回一样。
#[test]
fn confirmations_come_only_from_confirm_and_go_when_the_program_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let catalog = EventCatalog::generic();
    // 草稿带 confirmed：说清楚再拒（她、外部 Agent 伪造不进来）
    let mut forged = serde_json::to_value(calls_music()).unwrap();
    forged["confirmed"] = json!({"music.player": ["plays-media"]});
    let err = serde_json::from_value::<AutomationDraft>(forged).unwrap_err();
    assert!(err.to_string().contains("「自动化」页"), "{err}");
    let saved = library
        .save(calls_music(), CreatedBy::Companion, &catalog)
        .unwrap();
    assert!(saved.confirmed.is_empty());
    let source = saved.action.source().to_string();
    // 玩家看到的不是现在这份 → 不认；程序里没有的工具 → 不认
    assert!(library
        .confirm(
            &saved.id,
            "tool('music.player')",
            effects(&[("music.player", &["plays-media"])])
        )
        .unwrap_err()
        .contains("刚被改过"));
    assert!(library
        .confirm(
            &saved.id,
            &source,
            effects(&[("game.act", &["sends-game-input"])])
        )
        .is_err());
    assert!(library
        .confirm(
            "auto-99",
            &source,
            effects(&[("music.player", &["plays-media"])])
        )
        .is_err());
    let confirmed = library
        .confirm(
            &saved.id,
            &format!("  {source}\n"),
            effects(&[("music.player", &["plays-media", "plays-media"])]),
        )
        .unwrap();
    assert_eq!(
        confirmed.confirmed,
        effects(&[("music.player", &["plays-media"])])
    );
    assert_eq!(confirmed.updated_at_ms, saved.updated_at_ms, "确认不是修改");
    // 和以前的合在一起
    let both = library
        .confirm(&saved.id, &source, effects(&[("settings.get", &[])]))
        .unwrap()
        .confirmed;
    assert_eq!(
        both,
        effects(&[("music.player", &["plays-media"]), ("settings.get", &[])])
    );
    // 只改名字、参数缺省值、触发：确认还在
    let mut renamed = calls_music();
    renamed.id = Some(saved.id.clone());
    renamed.name = "最后一个队友倒下放歌".into();
    renamed.params[0].default = Some(json!("晴天"));
    renamed
        .on
        .as_mut()
        .unwrap()
        .as_event_mut()
        .unwrap()
        .cooldown_seconds = 120;
    let kept = library.save(renamed, CreatedBy::User, &catalog).unwrap();
    assert_eq!(kept.confirmed, both);
    // 存盘读回一样；文件里有 confirmed
    drop(library);
    let library = AutomationLibrary::open(path.clone()).unwrap();
    assert_eq!(library.get(&saved.id).unwrap().confirmed, both);
    let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        file["automations"][0]["confirmed"]["music.player"],
        json!(["plays-media"])
    );
    // 第三方插件的配置变了：按前缀清掉
    assert!(!library.forget_confirmations("demo.").unwrap());
    assert!(library.forget_confirmations("settings.").unwrap());
    assert_eq!(
        library.get(&saved.id).unwrap().confirmed,
        effects(&[("music.player", &["plays-media"])])
    );
    // 改了程序（谁改的都算，多一个空格不算）：确认没了
    let mut same = calls_music();
    same.id = Some(saved.id.clone());
    let AutomationBody::Program(program) = &mut same.action;
    program.source = format!("\n{}  ", program.source);
    let still = library.save(same, CreatedBy::Agent, &catalog).unwrap();
    assert!(!still.confirmed.is_empty(), "首尾空白不算改了程序");
    let mut edited = calls_music();
    edited.id = Some(saved.id.clone());
    let AutomationBody::Program(program) = &mut edited.action;
    program.source.push_str("\nsay('好')");
    let cleared = library.save(edited, CreatedBy::User, &catalog).unwrap();
    assert!(cleared.confirmed.is_empty());
    let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        file["automations"][0].get("confirmed").is_none(),
        "空的不写"
    );
}

/// 兼容：rc.13 的定义不认识 `confirmed`、也不拒（它的 `Automation` 没有 `deny_unknown_fields`），读新文件不出错；
/// 文件版本号还是 1。这里照 rc.13 的样子写一份读法对着查。
#[test]
fn rc13_reads_a_file_with_confirmations() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    struct Rc13Automation {
        id: String,
        name: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        params: Vec<ParamSpec>,
        action: AutomationBody,
        created_by: CreatedBy,
        created_at_ms: u64,
        updated_at_ms: u64,
        #[serde(default)]
        schedule: Option<Schedule>,
        #[serde(default)]
        on: Option<EventTrigger>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    struct Rc13File {
        version: u32,
        next_id: u64,
        automations: Vec<Rc13Automation>,
        #[serde(default)]
        builtin: Vec<String>,
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let saved = library
        .save(calls_music(), CreatedBy::User, &EventCatalog::generic())
        .unwrap();
    library
        .confirm(
            &saved.id,
            saved.action.source(),
            effects(&[("music.player", &["plays-media"])]),
        )
        .unwrap();
    let file: Rc13File = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(file.version, 1);
    assert_eq!(file.automations[0].action, saved.action);
}

/// 一个“示例”游戏的事件目录：`demo.death` 带 team、champion、alliesAlive、meAlive（本体的代码里不写插件登记的事件名，
/// kotone-core 的 tests/event_boundaries.rs）。
fn death_catalog() -> EventCatalog {
    let mut catalog = EventCatalog::generic();
    catalog
        .add(kotone_core::catalog::CatalogEntry {
            spec: kotone_core::catalog::EventSpec {
                kind: "demo.death".into(),
                label: "有英雄阵亡".into(),
                data: ["team", "champion", "alliesAlive", "meAlive"]
                    .iter()
                    .map(|f| (f.to_string(), format!("{f} 的说明")))
                    .collect(),
                needs: Vec::new(),
                untrusted: false,
                external: true,
                starts_match: false,
            },
            adapter: "demo".into(),
            plugin: Some(("demo".into(), "示例".into())),
            games: vec!["demo".into()],
            off: None,
            version: kotone_core::catalog::FIRST_VERSION,
            external: true,
            triggers: true,
        })
        .unwrap();
    catalog
}

/// ADR 046 的 2026-11-27 修订：按事件触发、开了一局一次或冷却，程序里又读了事件填的参数——保存时提醒一句（不拦）：
/// 条件写在程序里，不满足就 return 的那次也算触发。条件都在 `on.match` 里的、没开次数和冷却的、读的参数不是事件字段的、
/// 参数只在注释和字符串里出现的、字段已经写进 `on.match` 的、触发关着的都不提醒。
#[test]
fn a_trigger_that_spends_its_once_per_match_on_a_program_check_gets_a_hint() {
    let catalog = death_catalog();
    let dir = tempfile::tempdir().unwrap();
    let library = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
    let save = |name: &str, on: Value, params: Value, source: &str| {
        let d = draft(json!({
            "name": name, "params": params, "on": on,
            "action": {"kind": "program", "source": source},
        }));
        library.save(d, CreatedBy::Companion, &catalog).unwrap()
    };
    let allies_alive = json!([{"name": "allies_alive", "type": "number", "default": 0}]);
    let checks =
        "if type(args.allies_alive) == \"number\" and args.allies_alive > 1 then return end\n\
                  tool(\"music\", { action = \"play\", query = \"雨爱\" })";
    // 玩家机器上那一份（摘要）：触发只写了 team，一局一次 + 120 秒冷却，程序里按 args.allies_alive 判断
    let wrong = save(
        "队友都倒了放首歌",
        json!({"event": ["demo.death"], "game": "demo", "match": {"team": "ally"},
               "oncePerMatch": true, "cooldownSeconds": 120}),
        allies_alive.clone(),
        checks,
    );
    let hints = trigger_hints(&wrong, &catalog);
    assert_eq!(hints.len(), 1, "{hints:?}");
    for text in [
        "开了一局一次和冷却（120 秒）",
        "args.allies_alive（alliesAlive）",
        "那一次也算触发",
        "写进 on.match",
        "只是拿来说话的不用改",
    ] {
        assert!(hints[0].contains(text), "{text}：{}", hints[0]);
    }
    // 正确的写法：条件都在 on.match 里，程序只管放歌
    let right = save(
        "队友都倒了放首歌（改）",
        json!({"event": ["demo.death"], "game": "demo",
               "match": {"team": "ally", "alliesAlive": 1, "meAlive": true}, "oncePerMatch": true}),
        json!([]),
        "tool(\"music\", { action = \"play\", query = \"雨爱\" })",
    );
    assert!(trigger_hints(&right, &catalog).is_empty());
    // 没开一局一次也没冷却：每件都会再触发，不提醒；只开冷却的提醒
    let on = |extra: Value| {
        let mut on = json!({"event": ["demo.death"], "match": {"team": "ally"}});
        on.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        on
    };
    let plain = save("不限次数", on(json!({})), allies_alive.clone(), checks);
    assert!(trigger_hints(&plain, &catalog).is_empty());
    let cooled = save(
        "只有冷却",
        on(json!({"cooldownSeconds": 60})),
        allies_alive.clone(),
        checks,
    );
    let hints = trigger_hints(&cooled, &catalog);
    assert!(
        hints.len() == 1
            && hints[0].contains("开了冷却（60 秒）")
            && !hints[0].contains("一局一次"),
        "{hints:?}"
    );
    // 读的参数不是事件的字段（玩家自己填的歌名）：不提醒
    let song = save(
        "放我选的歌",
        on(json!({"oncePerMatch": true})),
        json!([{"name": "song", "type": "text", "default": "雨爱"}]),
        "tool(\"music\", { action = \"play\", query = args.song })",
    );
    assert!(trigger_hints(&song, &catalog).is_empty());
    // 声明了事件的参数，但只在注释、字符串、别的表的字段里出现：不提醒
    let unread = save(
        "没读",
        on(json!({"oncePerMatch": true})),
        allies_alive.clone(),
        "-- args.allies_alive\nlocal t = { args = {} }\nsay(\"args.allies_alive\" .. tostring(t.args.allies_alive))",
    );
    assert!(trigger_hints(&unread, &catalog).is_empty());
    // 字段已经写进 on.match 的不算；另一个没写的照样提醒（参数名和字段同名时不写括号）；前缀 demo.* 也认
    let partly = save(
        "一半写进 match",
        json!({"event": ["demo.*"], "match": {"alliesAlive": 1}, "oncePerMatch": true}),
        json!([{"name": "allies_alive", "type": "number", "default": 0},
               {"name": "team", "type": "text", "default": ""}]),
        "if args.team ~= \"ally\" or args.allies_alive ~= 1 then return end\nsay(\"只剩你了\")",
    );
    let hints = trigger_hints(&partly, &catalog);
    assert!(
        hints.len() == 1 && hints[0].contains("args.team：") && !hints[0].contains("allies_alive"),
        "{hints:?}"
    );
    // 触发关着：不提醒
    let off = save(
        "关着",
        on(json!({"oncePerMatch": true, "enabled": false})),
        allies_alive,
        checks,
    );
    assert!(trigger_hints(&off, &catalog).is_empty());
}

/// ADR 075 第 3 期：程序里的 `state(…)` 就是调 `state.get`（权限、确认照它算）；字段、方法、字符串里的不算。
/// 条件里调了什么全局函数（`on.when` 保存时查）：字段、方法、关键字、自己定义的不算。
#[test]
fn state_calls_count_as_state_get_and_called_globals_skip_fields() {
    assert_eq!(
        tools_called("if state(\"farm.me.alive\") then say(\"x\") end").unwrap(),
        vec!["state.get"]
    );
    assert_eq!(
        tools_called("local s = state; tool(\"music\", {}); s'farm'").unwrap(),
        vec!["state.get", "music"]
    );
    for source in [
        "local t = {}; t.state = 1",
        "args.state = nil",
        "x:state()",
        "say(\"state(farm)\")",
    ] {
        assert!(tools_called(source).unwrap().is_empty(), "{source}");
    }
    // 保守：自己定义了叫 state 的变量也算（和 tool 一样，宁可多算；state.get 只读）
    assert_eq!(
        tools_called("local state = 1; say(tostring(state))").unwrap(),
        vec!["state.get"]
    );
    assert!(ProgramUses::of("state(\"kotone.playing\")") == ProgramUses::default());
    assert_eq!(
        called_globals("say(x) or math.max(1, 2) or me:lower() or not (a) or f\"s\" or g{1}"),
        vec!["say", "f", "g"]
    );
    assert_eq!(
        called_globals("(function(p) local function h(q) return q end return h(p) end)(1)"),
        Vec::<&str>::new()
    );
}
