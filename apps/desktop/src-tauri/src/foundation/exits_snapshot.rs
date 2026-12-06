//! 四个出口列出的工具的快照（ADR 058 第 1 期的必须测试）：建能力目录、把现有工具登记进去之前，先把每个出口现在
//! 列出的东西存成快照（`snapshots/058-exits-before.json`，跟仓库一起提交），改完以后照同一份比——只包一层，不改行为。
//!
//! - 伙伴：她一轮拿到的整份清单（名字、分组、来源、参数、副作用、结果可不可信、主会话拿不拿、后台拿不拿、本来要等）；
//! - 自动化：程序里 `tool()` 调每个名字现在怎么样（保存的自动化、临时程序各一份；就是「自动化」页“会调用：…”那一行）；
//! - 外部 Agent：工具服务 `system.capabilities` 的 `tools`（全部就绪时），MCP 和 `kotone-cli tools list` 都照它列；
//!   MCP 那份名字对照在 kotone-cli 里另有快照（`crates/kotone-cli/src/snapshots/058-mcp-before.json`）。
//!
//! 说明文字和输出 Schema 只存指纹（太长）；参数 Schema 整份存。设置用默认设置（插件按默认开关）。
//!
//! 登记以后多出来的只有地基的 `kotone.state`（ADR 058 新加的，四个出口都有）：比之前先查它在、再把它拿掉。第 2 期的合并、
//! 改名（[`MERGED`]）照对照表还原回去再比，差异逐项写在 [`as_before_the_merge`] 里，断言只有这些差异。第 3 期外部 Agent 的
//! 每个工具多了 `effect`（MCP 照它给 annotations），比之前先查它对、再拿掉。ADR 061 第 2 期（七个输出一个名字、统一 `say`
//! 的参数、外部 Agent 多了 `danmaku` / `card`、程序里的输出函数改名）逐项写在 [`as_before_061_2`] 里，还原回去再比。
//! ADR 062 第 2 期 `agent.start` 多了可选的 `playerStarted`（[`as_before_062_2`]）；第 3 期 `event.read` 的说明里多了
//! `kotone.stopped`（[`as_before_062_3`]）。ADR 063 第 1 期 `automation.run` 的说明里多了一句热键的“这个键”
//! （[`HOLD_KEY_063_1`]，在 [`before_061`] 里去掉）；ADR 056 第 4 期跟着多了一句“听一句”（[`LISTEN_056_4`]，同样去掉）。
//! “听一句”在目录里的那一条（`hearing.listen`）出口都关着，哪个出口都不列。ADR 074 第 2 期：她的清单里多了屏幕标注
//! `overlay.draw` / `overlay.clear`（外部 Agent 也有），程序里 `tool()` 找不到它们（程序用 `draw{}` / `clear()`），
//! `automation.run` 的说明里多了一句 `draw` / `clear`（[`DRAW_074_2`]）——逐项写在 [`as_before_074_2`] 里。ADR 075 第 3 期
//! 自动化多了状态条件触发和程序里的 `state(path)`（[`as_before_075_3`]）。ADR 069 第 1 期：第一个走插件桥的内置插件（游戏库）
//! 的六个工具进了程序（和本体同类的 `game.*` 一样的询问规则；第 1d 期以前不进她的清单和外部 Agent，[`as_before_069_1`]）。
//! ADR 069 第 3 期：删了 `game.recap`，她多了 `memory.match_log`，多了 `companion.activity`（[`as_before_069_3`]）。
//! ADR 069 第 4 期：游戏库多了五个只给它自己页面的工具，哪个出口都没有（[`as_before_069_4`]）。
//! ADR 069 第 4 期下半：删了本体的 `game.*`、`profiles.*`，游戏库的工具给她和外部 Agent（[`as_before_069_4_removed`]、
//! [`restore_removed_069_4`]）。
//! 第 4 步 6a：同传搬上插件桥，她多了“听”的六个，页面的三个按钮改名、只给页面（[`as_before_068_6a`]）。
//! 第 4 步 6b：她的后台多了地基的 `card`，她的清单里没有 `interpreter.show` 了，页面的按钮换成首页的两个（[`as_before_068_6b`]）。
//! 第 4 步 6c：删了 `interpreter.show`，她的一对“耳朵”工具并成地基的 `hearing.listen_app`（[`as_before_068_6c`]）。
//! 第 4 步 7a：CS2 搬上插件桥，只给页面的两个不再列给外部 Agent 和程序，`cs2.state` 没有结果页面了；7b 补回，地址换成插件的
//! “这一局”卡片（[`as_before_068_7a`]）。
//! 第 4 步 8d-2b：英雄联盟搬上插件桥，只给页面的不再列给外部 Agent 和程序，结果页面换成插件的卡片、对外不带
//! （[`as_before_068_8d`]；`lol.shout` 程序里调不了的原因审查后改回以前的，不在还原层里）。
//! 快照只在登记前生成过一次，不重新生成：出口以后再变，就在这里写明变了什么。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use kotone_core::settings::Settings;

const SNAPSHOT: &str = "src/foundation/snapshots/058-exits-before.json";

/// 稳定的短指纹（FNV-1a 64）：快照里放长文字的位置。
fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 键按字母排好的一份（快照登记时 serde_json 的对象就是按键排的；ADR 061 第 2 期打开 `preserve_order` 以后照登记的先后，
/// 指纹和整份比较先排回去，内容一样就一样）。
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), canonical(&map[k])))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

fn fingerprint_json(value: &Value) -> String {
    fingerprint(&serde_json::to_string(&canonical(value)).unwrap())
}

fn all_ready() -> kotone_tools::catalog::Readiness {
    kotone_tools::catalog::Readiness {
        windows_ready: true,
        capture_ready: true,
        reason: None,
        ocr_ready: true,
        ocr_reason: None,
        host_tools_ready: true,
    }
}

/// 外部 Agent 看到的 `system.capabilities` 的 `tools`（全部就绪）。
fn external_specs(settings: &Settings) -> Vec<Value> {
    // 工具服务照能力目录列（ADR 058），再接上开着的插件的（`AppHost::plugin_tools`）
    let mut specs = kotone_tools::catalog::tool_specs(super::catalog::catalog(), &all_ready());
    specs.extend(crate::exits::tool_service::hosted_tool_specs(settings));
    specs
}

fn companion(settings: &Settings) -> Value {
    let catalog = crate::companion::agent::her_catalog(
        settings,
        super::catalog::catalog(),
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(settings),
    );
    Value::Array(
        catalog
            .entries()
            .iter()
            .map(|e| {
                json!({
                    "name": e.name,
                    "group": e.group,
                    "source": format!("{:?}", e.source),
                    "untrusted": e.untrusted,
                    "main": kotone_agent::catalog::main_offers(e),
                    "background": kotone_agent::catalog::subagent_offers(e),
                    "ownWait": e.own_wait,
                    "bindable": e.bindable(),
                    "sideEffects": e.side_effects,
                    "parameters": e.parameters,
                    "description": fingerprint(&e.description),
                })
            })
            .collect(),
    )
}

fn external(settings: &Settings) -> Value {
    Value::Array(
        external_specs(settings)
            .into_iter()
            .map(|mut spec| {
                let description = spec["description"].as_str().unwrap_or("").to_string();
                spec["description"] = json!(fingerprint(&description));
                let output = spec["outputSchema"].clone();
                spec["outputSchema"] = json!(fingerprint_json(&output));
                spec
            })
            .collect(),
    )
}

/// 程序里调这些名字现在怎么样：她清单里的、外部 Agent 清单里的，加几个没有的。
fn automation(settings: &Settings) -> Value {
    let rules = crate::automation::ToolRules::of(settings.clone());
    let mut names: BTreeSet<String> = crate::foundation::hotkey_bind::catalog(settings)
        .entries()
        .iter()
        .map(|e| e.name.clone())
        .collect();
    for spec in external_specs(settings) {
        names.insert(spec["name"].as_str().unwrap().to_string());
    }
    names.insert("nope.tool".into());
    let saved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = serde_json::Map::new();
    for name in names {
        out.insert(
            name.clone(),
            json!({
                "saved": format!("{:?}", rules.state(&name, Some(&saved))),
                "adhoc": format!("{:?}", rules.state(&name, None)),
            }),
        );
    }
    Value::Object(out)
}

fn now(settings: &Settings) -> Value {
    json!({
        "companion": companion(settings),
        "automation": automation(settings),
        "external": external(settings),
    })
}

/// 拿掉 ADR 058 新加的 `kotone.state`（先查四个出口都有它：她的清单里、外部 Agent 的列表里、程序里能调）。
fn without_new_state(mut current: Value) -> Value {
    let name = kotone_core::catalog::state::NAME;
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = list
            .iter()
            .position(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{exit} 里没有 {name}"));
        list.remove(at);
    }
    // ADR 058 第 3 期：外部 Agent 的每个工具多了影响分级 `effect`（MCP 照它给 annotations）：目录里的照目录，插件的照副作用
    // 标记算；先查对得上，再拿掉比
    for spec in current["external"].as_array_mut().unwrap() {
        let name = spec["name"].as_str().unwrap().to_string();
        let effect = super::catalog::catalog()
            .get(&name)
            .map(|c| c.effect)
            .unwrap_or_else(|| {
                let labels: Vec<&str> = spec["sideEffects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                // 插件工具照标记（外发给服务商、算对外的语音输入那几个 `as_before_070_1` 先查过拿掉了）
                kotone_core::catalog::effect_of(&labels)
            });
        assert_eq!(spec["effect"], json!(effect.as_str()), "{name}");
        spec.as_object_mut().unwrap().remove("effect");
    }
    // system.capabilities 的结果 Schema 里 tools 的每一项也多了 effect 这一栏：拿掉它，指纹和以前一样
    let mut schema = super::catalog::catalog()
        .get("system.capabilities")
        .unwrap()
        .output
        .clone()
        .unwrap();
    let item = &mut schema["properties"]["tools"]["items"]["properties"];
    assert!(item.get("effect").is_some());
    item.as_object_mut().unwrap().remove("effect");
    let list = current["external"].as_array_mut().unwrap();
    let at = list
        .iter()
        .position(|t| t["name"] == "system.capabilities")
        .unwrap();
    list[at]["outputSchema"] = json!(fingerprint_json(&schema));
    let programs = current["automation"].as_object_mut().unwrap();
    let state = programs.remove(name).expect("程序里能调 kotone.state");
    assert_eq!(state, json!({"saved": "Ready", "adhoc": "Ready"}));
    current
}

/// 第 2 期合并、改名（ADR 058）：（旧名，新名，并进来的是什么）。`kotone_core::upgrade::RENAMED_TOOLS` 是同一张表。
const MERGED: &[(&str, &str, &str)] = &[
    ("speak", "say", "伙伴的说一句（她的内置动作）"),
    ("agent.reply", "say", "外部 Agent 的说一句（工具服务）"),
];

fn position(list: &[Value], name: &str) -> usize {
    list.iter()
        .position(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("没有 {name}"))
}

/// ADR 061 第 2 期有意的变化（快照不重新生成，逐项还原回去再比）：
/// - 七个输出一个名字、一份说明和参数（删掉 058 按出口给的视图）。伙伴的 `say`：参数多了别的调用方用的 `urgency`、
///   `expires`、`fallback`（她的回答不看），说明是她以前那段（[`kotone_core::catalog::output::SAY_FOR_HER`]，一字不改）后面
///   接一段给别的调用方的（`SAY_FOR_OTHERS`）；外部 Agent 的 `say`：去掉 `requestId` / `outputs` / `wait`，换成和她同一份
///   参数、说明，结果只剩受理（`deliveryId`、`status`）；
/// - 外部 Agent 多了 `danmaku`（她以前的那条，说明和参数一字不改）、`card`；程序里 `tool("card")` 找不到（程序用 `card{}`）；
/// - 自动化几条说明里程序的输出函数改了名（`kotone_core::catalog::host::REWORDED_IN_061`）。
fn as_before_061_2(mut current: Value, before: &Value) -> Value {
    use kotone_core::catalog::output::{SAY_FOR_HER, SAY_FOR_OTHERS};
    let catalog = super::catalog::catalog();
    let say = catalog.get("say").unwrap();
    // 伙伴的 say：说明 = 她以前那段 + 给别的调用方的一段；参数 = 以前的 text、written + urgency、expires、fallback
    assert_eq!(say.description, format!("{SAY_FOR_HER}{SAY_FOR_OTHERS}"));
    let list = current["companion"].as_array_mut().unwrap();
    let at = position(list, "say");
    assert_eq!(
        list[at]["description"],
        json!(fingerprint(&say.description))
    );
    list[at]["description"] = json!(fingerprint(SAY_FOR_HER));
    let props = list[at]["parameters"]["properties"]
        .as_object_mut()
        .unwrap();
    for added in ["urgency", "expires", "fallback"] {
        assert!(props.remove(added).is_some(), "她的 say 有 {added}");
    }
    // 外部 Agent：新加的 danmaku、card 照目录列，拿掉；say 照目录（和她同一份），换回以前那条
    let old_list = before["external"].as_array().unwrap();
    let list = current["external"].as_array_mut().unwrap();
    for name in ["danmaku", "card"] {
        assert!(
            !old_list.iter().any(|t| t["name"] == name),
            "{name} 是新加的"
        );
        let at = position(list, name);
        let cap = catalog.get(name).unwrap();
        assert_eq!(list[at]["inputSchema"], cap.input, "{name}");
        assert_eq!(
            list[at]["description"],
            json!(fingerprint(&cap.description)),
            "{name}"
        );
        list.remove(at);
    }
    let at = position(list, "say");
    assert_eq!(
        list[at]["inputSchema"], say.input,
        "外部 Agent 的 say 和她的同一份参数"
    );
    assert_eq!(
        list[at]["description"],
        json!(fingerprint(&say.description))
    );
    let old = &old_list[position(old_list, "agent.reply")];
    assert!(old["inputSchema"]["properties"].get("requestId").is_some());
    for field in ["inputSchema", "description", "outputSchema"] {
        list[at][field] = old[field].clone();
    }
    // 自动化几条说明里改了名的那几段，还原回去
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        for tool in ["automation.run", "automation.save", "automation.stop"] {
            let at = position(list, tool);
            assert_eq!(
                list[at]["description"],
                json!(fingerprint(&catalog_description(tool))),
                "{exit} {tool}"
            );
            list[at]["description"] = json!(fingerprint(&before_061(tool)));
        }
    }
    // 程序里：外部 Agent 多了 card，程序里调不了（找不到：程序用 card{}）；danmaku 以前就在（她的），照旧
    let programs = current["automation"].as_object_mut().unwrap();
    assert!(before["automation"].get("card").is_none());
    let card = programs.remove("card").expect("程序里能查 card");
    assert!(
        card.as_object()
            .unwrap()
            .values()
            .all(|v| v.as_str().unwrap().contains("找不到工具 card")),
        "{card}"
    );
    current
}

/// ADR 063 第 1 期有意的变化：`automation.run` 的说明里多了一句热键的“这个键”（`wait_release()` / `held()` / `pressed()`），
/// 别的一字不变。写死在这里（不从目录推），目录改了这里要跟着改。
const HOLD_KEY_063_1: &str = "A run started by a hotkey carries that key: pressed() → the key was pressed again since this run started (a press while that run is still running starts nothing new; a delayed run still waiting to start does not count). Only a hold hotkey (a hotkey entry with press = \"hold\") reports the release: held() → still held, wait_release() waits until it is let go, wait_release{timeout_ms = n} → true when let go, false if still held after n ms. For a tap hotkey held() is false and wait_release() returns true at once; in runs not started by a hotkey (▶, schedules, game events, 琴音 or an Agent) held() and pressed() are false and wait_release() returns true at once. ";

/// ADR 056 第 4 期有意的变化：`automation.run` 的说明里，热键那一句后面多了一句“听一句”（`listen`），别的一字不变。写死在
/// 这里（不从目录推），目录改了这里要跟着改。
const LISTEN_056_4: &str = "listen(\"release\" | \"silence\" | \"again\" | \"auto\", {timeout = seconds, hotwords = {…}}) — or listen{[\"until\"] = …, timeout = …} (until is a Lua keyword, so write it as [\"until\"]) — hears the player say one sentence and returns {text, cancelled, durationMs, reason}; text is the player's own words. release listens while the hotkey is held (a hold hotkey only), silence stops when they finish speaking (the default), again stops at the next press of the same key, auto is silence for a tap and release for a hold longer than hotkeys.holdMs; with a key, pressing it again always ends the sentence. release / again / auto need a run started by a hotkey (an error otherwise). timeout 1-600 s (default 60) ends it with what was heard. It waits while her own voice session uses the microphone, and without a key it also waits until queued speech is done (counted in timeout); pressing the call key cancels it (calls come first). cancelled = true with a reason when the player is holding or presses the call key, the run is stopped, Esc is pressed or hearing is not ready (local model not loaded); with silence / auto and nothing said it ends early with empty text. The floating window shows which automation is listening. ";

/// ADR 074 第 2 期有意的变化：`automation.run` 的说明里，`ask_player` 那一句后面多了一句屏幕标注（`draw` / `clear`），别的一字
/// 不变。写死在这里（不从目录推），目录改了这里要跟着改。
const DRAW_074_2: &str = "draw{shapes = {{type = \"rect\" | \"circle\" | \"arrow\" | \"text\" | \"highlight\", …}}, space = \"game\" | \"screen\", key = k, ttl_ms = n, color = \"#RRGGBB\", allow_in_avoid_zone = true} draws marks on the player's screen like overlay.draw (0..1 coordinates of the game window like every other function — the foreground game, the same view game.look sees, so it needs a game in front; space = \"screen\" uses the whole screen instead; rect / highlight x, y, w, h, circle x, y, r, arrow x1, y1, x2, y2, text x, y, text; click-through, gone after ttl_ms (default 5000, at most 30000); at most 12 on screen per program (more are cut off), highlight fill at most a quarter of the screen, at most 20 draws a second; marks over an avoid zone such as the minimap are skipped unless allow_in_avoid_zone) → key, or nil, reason when nothing could be drawn; clear(key) / clear() removes this program's own marks → how many. ";

/// ADR 075 第 3 期 `automation.run` 的说明里多的一句：程序里的 `state(path)`。
const STATE_075_3: &str = "state(path) reads Kotone's shared world state table at once (the same data and rules as the tool state.get, no wait): path is a namespace (kotone or a plugin id) then fields, e.g. state(\"kotone.playing\"), state(\"<plugin id>.me.gold\"), brackets for keys with dots: state('<plugin id>.watches[\"<event>\"].status') → a read-only copy (table, number, boolean or text), nil when nothing is there, or nil, reason; in a third-party plugin's namespace text values are nil and only the fields its [state] schema declares are there (look them up with state.schema). ";

/// ADR 075 第 3 期 `automation.save` 的说明里多的一段：状态条件触发 `on {state, when, forSecs, resetWhen}`。
const WHEN_075_3: &str = " Or on {state: namespace (kotone or a plugin id; its fields from state.schema), when: a read-only Luau condition on that namespace's snapshot (top-level fields are globals, e.g. \"me.gold >= 3000 and me.alive\"; comparisons and the pure functions math, string, type, tonumber, tostring, pairs, ipairs, next, select, rawequal, rawlen, rawget only — calling anything else, or a condition that never ends, is refused when saving), forSecs?: seconds it must keep holding (0-3600), resetWhen?: a condition that must turn true before it can fire again (without it, it re-arms as soon as the condition turns false), enabled} runs it once at the moment the condition turns true (ADR 075): not again while it stays true; re-armed when the namespace is cleared (its plugin stopped or crashed) and when a match of a game its plugin covers starts or that game exits (the games in the plugin's manifest, even when the plugin id differs from the game id; not when a match ends); a condition that is already true when saved fires only after it turns false and true again; the run record carries the condition as when {state, when, forSecs}. Inside any program state(path) reads the table directly.";

/// ADR 075 第 3 期 `automation.runs` 的说明里多的一句：执行记录带着触发它的状态条件。
const RUNS_WHEN_075_3: &str = ", when {state, when, forSecs} when a state condition triggered it";

/// 这条说明在 ADR 061 第 2 期改名以前的样子（先去掉 ADR 063 第 1 期加的那一句 [`HOLD_KEY_063_1`] 和 ADR 056 第 4 期加的
/// [`LISTEN_056_4`]，再照 `REWORDED_IN_061` 还原）。
/// 目录里这个工具现在的说明，ADR 069 第 4 期审查 4 改的那几句（`kotone_core::catalog::host::REWORDED_IN_069_4`）还原回去：
/// 往前还原的每一步都从这里取（kotone-cli 的 MCP 快照测试同样还原）。
fn catalog_description(tool: &str) -> String {
    let mut text = super::catalog::catalog()
        .get(tool)
        .unwrap()
        .description
        .clone();
    // ADR 070 第 1 期 settings.get 的说明里不再列文字处理、识别记录（REWORDED_IN_070_1）同样还原
    // 第 4 步 4a automation.run 说明里的例子换成 music.player（REWORDED_IN_068_4A）同样还原
    // 第 4 步 8d-2b 审查 ui.open 的说明不再说插件页面列在 resourceUri 里、例子换成新地址（REWORDED_IN_068_8D）同样还原
    // 第 4 步 9e-1 说明里举的英雄联盟的例子换成通用的（REWORDED_IN_068_9E）最先还原（更早的几层照 9e-1 以前的说明比）
    // 发版前收尾小修第 11 期加的几句（REWORDED_IN_11：11b 的 tone、11e 的发起方）比 9e-1 还先还原
    for (t, now, was) in kotone_core::catalog::host::REWORDED_IN_11
        .iter()
        .chain(kotone_core::catalog::host::REWORDED_IN_068_9E)
        .chain(kotone_core::catalog::host::REWORDED_IN_069_4)
        .chain(kotone_core::catalog::host::REWORDED_IN_070_1)
        .chain(kotone_core::catalog::host::REWORDED_IN_068_4A)
        .chain(kotone_core::catalog::host::REWORDED_IN_068_8D)
    {
        if *t == tool {
            assert_eq!(text.matches(now).count(), 1, "{tool}：069 第 4 期那一句");
            text = text.replacen(now, was, 1);
        }
    }
    text
}

fn before_061(tool: &str) -> String {
    let mut text = catalog_description(tool);
    if tool == "automation.run" {
        assert_eq!(text.matches(HOLD_KEY_063_1).count(), 1, "063 第 1 期那一句");
        text = text.replacen(HOLD_KEY_063_1, "", 1);
        assert_eq!(text.matches(LISTEN_056_4).count(), 1, "056 第 4 期那一句");
        text = text.replacen(LISTEN_056_4, "", 1);
        assert_eq!(text.matches(DRAW_074_2).count(), 1, "074 第 2 期那一句");
        text = text.replacen(DRAW_074_2, "", 1);
        assert_eq!(text.matches(STATE_075_3).count(), 1, "075 第 3 期那一句");
        text = text.replacen(STATE_075_3, "", 1);
    }
    if tool == "automation.save" {
        assert_eq!(text.matches(WHEN_075_3).count(), 1, "075 第 3 期那一段");
        text = text.replacen(WHEN_075_3, "", 1);
    }
    for (t, now, before) in kotone_core::catalog::host::REWORDED_IN_061 {
        if *t == tool {
            assert!(text.contains(now), "{tool}");
            text = text.replace(now, before);
        }
    }
    text
}

/// 照合并、改名表把现在的样子还原成改名前的，逐项写明差异，并断言只有这些差异（ADR 061 第 2 期的统一参数先由
/// [`as_before_061_2`] 还原回 058 第 2 期的样子）：
/// - 伙伴：`say` 除名字外和以前的 `speak` 完全一样（位置、参数、说明；说明里“只调用 speak 时”跟着改成 say）；
/// - 外部 Agent：`say` 在以前 `agent.reply` 的位置；`event.read` 的说明（从事件目录生成）里事件跟着改名；
/// - 伙伴和外部 Agent：`automation.run` 的说明里举的例子 `speak` 换成 `say`；
/// - 自动化：`speak` 的说法换成 `say`；`agent.reply` 并进了 `say`（以前就找不到，现在没有这个名字）。
fn as_before_the_merge(mut current: Value, before: &Value) -> Value {
    let catalog = super::catalog::catalog();
    // 伙伴
    let old_list = before["companion"].as_array().unwrap();
    let list = current["companion"].as_array_mut().unwrap();
    assert!(!list.iter().any(|t| t["name"] == "speak"), "不留旧名");
    let at = position(list, "say");
    assert_eq!(at, position(old_list, "speak"), "位置不变");
    let hers = kotone_core::catalog::output::SAY_FOR_HER;
    assert!(hers.contains("只调用 say 时") && !hers.contains("External"));
    assert_eq!(
        json!(fingerprint(
            &hers.replace("只调用 say 时", "只调用 speak 时")
        )),
        old_list[at]["description"],
        "她那段说明照旧"
    );
    list[at]["name"] = json!("speak");
    list[at]["description"] = old_list[at]["description"].clone();
    // automation.run 的说明里“只有她在对话里有的”举的例子跟着改了名（speak → say）
    let run = before_061("automation.run");
    assert!(run.contains("only 琴音 has in conversation (say, web.search"));
    let run = json!(fingerprint(
        &run.replace("(say, web.search", "(speak, web.search")
    ));
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "automation.run");
        list[at]["description"] = run.clone();
    }
    // 外部 Agent
    let old_list = before["external"].as_array().unwrap();
    let list = current["external"].as_array_mut().unwrap();
    assert!(!list.iter().any(|t| t["name"] == "agent.reply"), "不留旧名");
    let at = position(list, "say");
    assert_eq!(at, position(old_list, "agent.reply"), "位置不变");
    list[at]["name"] = json!("agent.reply");
    // event.read 的说明从事件目录生成：里面的 agent.reply.delivered / failed 跟着改成了 say.delivered / failed
    let read = position(list, "event.read");
    // （ADR 062 第 3 期加的 kotone.stopped 由 [`as_before_062_3`] 查过，这里照样去掉）
    let text = catalog
        .get("event.read")
        .unwrap()
        .description
        .replacen(", kotone.stopped", "", 1)
        // ADR 069 第 4 期：game.state 删了，说明里“看 game.state”换成“登记在各插件的清单里”
        .replacen(
            "each plugin lists them in its manifest, e.g. the game library's game started / stopped",
            "game.state lists what each game can report",
            1,
        )
        .replace(
            "say.delivered, say.failed",
            "agent.reply.delivered, agent.reply.failed",
        );
    assert_ne!(list[read]["description"], old_list[read]["description"]);
    list[read]["description"] = json!(fingerprint(&text));
    // 自动化
    let programs = current["automation"].as_object_mut().unwrap();
    for (old, new, _) in MERGED {
        assert!(!programs.contains_key(*old), "不留旧名 {old}");
        assert!(programs.contains_key(*new));
    }
    let say = programs.remove("say").unwrap();
    let old_speak = before["automation"]["speak"].clone();
    assert_eq!(
        canonical(&say).to_string(),
        canonical(&old_speak).to_string().replace("speak", "say"),
        "程序里调 say 和以前调 speak 一样（只在和她的对话里用）"
    );
    programs.insert("speak".into(), old_speak);
    // agent.reply 并进了 say：以前程序里就找不到它，现在没有这个名字
    assert!(before["automation"]["agent.reply"]
        .as_object()
        .unwrap()
        .values()
        .all(|v| v.as_str().unwrap().contains("找不到工具 agent.reply")));
    programs.insert(
        "agent.reply".into(),
        before["automation"]["agent.reply"].clone(),
    );
    // ADR 059 第 3 期：权限页挪回「设置 → 权限」，ui.open 的说明跟着改（permissions 不再是角色页的分页）。还原回去以后要和
    // 登记前一样
    // （第 4 步 8d-2b 审查改的那一句先照 REWORDED_IN_068_8D 还原，[`catalog_description`]）
    let open = catalog_description("ui.open");
    let now = "opens a settings page (models, connections, sound, permissions, tuning, appearance, system, browser; plugins opens the plugin list; permissions is Settings → Permissions, the one permission table); call, reply, usage open those tabs on her character page (Wake-up, Interaction, Usage).";
    let then = "opens a settings page (models, connections, sound, tuning, appearance, system, browser; plugins opens the plugin list); call, reply, permissions, usage open those tabs on her character page (Wake-up, Interaction, Permissions, Usage).";
    assert!(open.contains(now), "ui.open 的说明写着「设置 → 权限」");
    let open = json!(fingerprint(&open.replace(now, then)));
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "ui.open");
        list[at]["description"] = open.clone();
    }
    // 同上：game.list 的说明里 allowAutomationInput 改成读「设置 → 权限」。ADR 069 第 4 期删了 game.list：它已经由
    // [`restore_removed_069_4`] 照快照原样放回去，这里不用再还原
    assert!(catalog.get("game.list").is_none());
    current
}

/// ADR 061 第 4 期有意的变化（快照不重新生成，逐项还原回去再比）：
/// - 读游戏聊天成了地基输出的入口：`companion.read_chat` 改名 `game_chat.read`（她和外部 Agent 那里位置、说明、参数、
///   副作用都不变；`kotone_core::upgrade::RENAMED_TOOLS` 同一张表）；
/// - 自动化也能用它（影响只读）：程序里 `tool("game_chat.read")` 以前“结果是别人写的字，调了也白调”，现在默认能调；
/// - 几条说明里跟着改名（`models.activate`、`game.focus`；`automation.run` 里“程序调不了的”那句由 [`as_before_061_2`] 照
///   `REWORDED_IN_061` 还原）。
fn as_before_061_4(mut current: Value, before: &Value) -> Value {
    const OLD: &str = "companion.read_chat";
    const NEW: &str = kotone_core::catalog::output::GAME_CHAT_READ;
    for exit in ["companion", "external"] {
        let old_list = before[exit].as_array().unwrap();
        let list = current[exit].as_array_mut().unwrap();
        assert!(!list.iter().any(|t| t["name"] == OLD), "{exit} 不留旧名");
        let at = position(list, NEW);
        assert_eq!(at, position(old_list, OLD), "{exit} 位置不变");
        list[at]["name"] = json!(OLD);
        for tool in ["models.activate", "game.focus"] {
            // game.focus 删了（ADR 069 第 4 期）：[`restore_removed_069_4`] 已经照快照原样放回去
            if super::catalog::catalog().get(tool).is_none() {
                continue;
            }
            let at = position(list, tool);
            assert_eq!(
                list[at]["description"],
                json!(fingerprint(&catalog_description(tool))),
                "{exit} {tool}"
            );
            list[at]["description"] = json!(fingerprint(&before_061(tool)));
        }
    }
    let programs = current["automation"].as_object_mut().unwrap();
    assert!(!programs.contains_key(OLD), "程序里不留旧名");
    let read = programs.remove(NEW).expect("程序里能查 game_chat.read");
    assert_eq!(
        read,
        json!({"saved": "Ready", "adhoc": "Ready"}),
        "默认：程序里能调（影响只读）"
    );
    let was = &before["automation"][OLD];
    assert!(was
        .as_object()
        .unwrap()
        .values()
        .all(|v| v.as_str().unwrap().contains("的结果是别人写的字")));
    programs.insert(OLD.into(), was.clone());
    current
}

/// ADR 060 第 3 期有意的变化：程序里 `tool("game.act")` 放开、照权限表判（默认设置下：保存的自动化要在「自动化」页确认，
/// 临时程序不能调）。别的往游戏里打字按键的（`game_chat.send`、`lol.shout`……）照旧拦——这里只认 `game.act` 这一项，
/// 还原回去以后要和登记前一样。
fn as_before_060_3(mut current: Value, before: &Value) -> Value {
    let programs = current["automation"].as_object_mut().unwrap();
    let act = programs.get_mut("game.act").expect("程序里有 game.act");
    assert_eq!(
        *act,
        json!({
            "saved": "Confirm(\"会在游戏里操作鼠标键盘\")",
            "adhoc": "Blocked(\"会在游戏里操作鼠标键盘：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许\")",
        }),
        "默认：要确认，不能直接跑"
    );
    let was = &before["automation"]["game.act"];
    assert!(was.as_object().unwrap().values().all(|v| v
        .as_str()
        .unwrap()
        .contains("会往游戏里打字或按键，程序里不能调")));
    *act = was.clone();
    current
}

/// ADR 062 第 2 期有意的变化：她的 `agent.start` 多了一个可选参数 `playerStarted`（“玩家开的”，停下不停），别的一字不变；
/// 只在她那里（后台的事只给她）。先查它是这个样子，再拿掉。
fn as_before_062_2(mut current: Value) -> Value {
    let list = current["companion"].as_array_mut().unwrap();
    let at = position(list, "agent.start");
    let properties = list[at]["parameters"]["properties"]
        .as_object_mut()
        .unwrap();
    let added = properties
        .remove("playerStarted")
        .expect("agent.start 有 playerStarted");
    assert_eq!(added["type"], "boolean");
    assert!(added["description"].as_str().unwrap().contains("停下"));
    assert!(
        !list[at]["parameters"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("playerStarted")),
        "可选"
    );
    current
}

/// ADR 062 第 3 期有意的变化：事件目录多了 `kotone.stopped`（给外部 Agent），`event.read` 的说明从目录生成，列表里跟着多了
/// 这一项，别的一字不变。先查说明就是现在生成的那一份，再按去掉这一项的说明比。
fn as_before_062_3(mut current: Value) -> Value {
    let now = kotone_tools::service_tools::event_read_description();
    assert!(now.contains(", kotone.stopped"), "{now}");
    let before = now.replacen(", kotone.stopped", "", 1);
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let Some(at) = list.iter().position(|t| t["name"] == "event.read") else {
            continue;
        };
        assert_eq!(list[at]["description"], json!(fingerprint(&now)), "{exit}");
        list[at]["description"] = json!(fingerprint(&before));
    }
    current
}

/// ADR 074 第 2 期有意的变化：她的清单里多了屏幕标注两条（地基的输出，后台的事拿、主会话不拿，和弹幕一样；参数、说明照目录），
/// 外部 Agent 也有（ADR 074 能力表“四出口”，审查后开；参数、说明、结果照目录，影响“动本机”）；程序里 `tool("overlay.draw")` 和
/// `tool("danmaku")` 一样调不了（程序用 `draw{}` / `clear()`）。先查是这个
/// 样子，再拿掉。
fn as_before_074_2(mut current: Value) -> Value {
    let catalog = super::catalog::catalog();
    let programs = current["automation"].as_object().unwrap().clone();
    let danmaku = programs["danmaku"].clone();
    for name in [
        kotone_core::catalog::output::OVERLAY_DRAW,
        kotone_core::catalog::output::OVERLAY_CLEAR,
    ] {
        let cap = catalog.get(name).unwrap();
        let list = current["companion"].as_array_mut().unwrap();
        let at = position(list, name);
        let mut parameters = cap.input.clone();
        parameters["type"] = json!("object");
        assert_eq!(
            list[at],
            json!({
                "name": name,
                "group": "game",
                "source": "Builtin",
                "untrusted": false,
                "main": false,
                "background": true,
                "ownWait": false,
                "bindable": false,
                "sideEffects": ["speaks-or-shows-text"],
                "parameters": parameters,
                "description": fingerprint(&cap.description),
            }),
            "{name}"
        );
        list.remove(at);
        // 外部 Agent（ADR 074 能力表“四出口”，审查后开）：参数、说明、结果照目录，影响“动本机”
        let list = current["external"].as_array_mut().unwrap();
        let at = position(list, name);
        assert_eq!(list[at]["inputSchema"], cap.input, "{name}");
        assert_eq!(
            list[at]["description"],
            json!(fingerprint(&cap.description)),
            "{name}"
        );
        assert_eq!(
            list[at]["outputSchema"],
            json!(fingerprint_json(cap.output.as_ref().unwrap())),
            "{name}"
        );
        assert_eq!(list[at]["effect"], "local", "{name}");
        assert_eq!(
            list[at]["sideEffects"],
            json!(["speaks-or-shows-text"]),
            "{name}"
        );
        list.remove(at);
        let program = current["automation"]
            .as_object_mut()
            .unwrap()
            .remove(name)
            .unwrap_or_else(|| panic!("程序里查得到 {name}"));
        let like_danmaku = serde_json::to_string(&danmaku)
            .unwrap()
            .replace("danmaku", name);
        assert_eq!(
            serde_json::to_string(&program).unwrap(),
            like_danmaku,
            "{name}"
        );
    }
    current
}

/// ADR 067 第 2 期有意的变化：多了 `automation.set_params`（改插件带的自动化的参数）。她的清单、外部 Agent 的列表里有它，样子和
/// `automation.save` 一样（同一组、同一个副作用标记、影响“动本机”、主会话和后台拿不拿也一样），只有名字、参数、说明、结果是它自己的
/// （照目录）；程序里和 `automation.save` 一样调不了（自动化自己的工具）。先查是这个样子，再拿掉。
fn as_before_067_2(mut current: Value) -> Value {
    let name = kotone_core::catalog::host::TOOL_AUTOMATION_SET_PARAMS;
    let save = kotone_core::catalog::host::TOOL_AUTOMATION_SAVE;
    let cap = super::catalog::catalog().get(name).unwrap().clone();
    // 她的清单
    let list = current["companion"].as_array_mut().unwrap();
    let mut like_save = list[position(list, save)].clone();
    let mut parameters = cap.input.clone();
    parameters["type"] = json!("object");
    like_save["name"] = json!(name);
    like_save["parameters"] = parameters;
    like_save["description"] = json!(fingerprint(&cap.description));
    let at = position(list, name);
    assert_eq!(list[at], like_save, "她的清单里的 {name}");
    list.remove(at);
    // 外部 Agent
    let list = current["external"].as_array_mut().unwrap();
    let mut like_save = list[position(list, save)].clone();
    like_save["name"] = json!(name);
    like_save["inputSchema"] = cap.input.clone();
    like_save["description"] = json!(fingerprint(&cap.description));
    like_save["outputSchema"] = json!(fingerprint_json(cap.output.as_ref().unwrap()));
    let at = position(list, name);
    assert_eq!(list[at], like_save, "外部 Agent 的列表里的 {name}");
    assert_eq!(list[at]["effect"], "local");
    list.remove(at);
    // 程序里
    let programs = current["automation"].as_object_mut().unwrap();
    let like_save = serde_json::to_string(&programs[save])
        .unwrap()
        .replace(save, name);
    let program = programs
        .remove(name)
        .unwrap_or_else(|| panic!("程序里查得到 {name}"));
    assert_eq!(
        serde_json::to_string(&program).unwrap(),
        like_save,
        "程序里的 {name}"
    );
    current
}

/// ADR 073 第 2 期有意的变化：多了配置目录的四个能力（`config.search` / `config.set` / `config.diff` / `config.revert`）和
/// `output.recent`。她的清单里在「设置」组，主会话和后台都拿（她当场查最近的输出、查配置、改、撤销）；`config.set` /
/// `config.revert` 的副作用是 `writes-config`（影响“动本机”，她默认允许、必出回执），另外三个只读（`output.recent` 的结果里有
/// 别人写的字，标不可信）。外部 Agent 的列表里参数、说明、结果照目录。程序里：四个配置目录的直接能调（玩家、她写的自动化
/// 借她那一行，`writes-config` 她默认允许；每次改都留回执），`output.recent` 结果不可信、程序里调不了。先查是这个样子，再拿掉。
fn as_before_073_2(mut current: Value) -> Value {
    use kotone_core::catalog::host as h;
    let catalog = super::catalog::catalog();
    for (name, writes) in [
        (h::TOOL_CONFIG_SEARCH, false),
        (h::TOOL_CONFIG_SET, true),
        (h::TOOL_CONFIG_DIFF, false),
        (h::TOOL_CONFIG_REVERT, true),
        (h::TOOL_OUTPUT_RECENT, false),
    ] {
        let cap = catalog.get(name).unwrap().clone();
        let untrusted = name == h::TOOL_OUTPUT_RECENT;
        let side_effects = if writes {
            json!([h::WRITES_CONFIG])
        } else {
            json!([])
        };
        // 她的清单
        let mut parameters = cap.input.clone();
        parameters["type"] = json!("object");
        let list = current["companion"].as_array_mut().unwrap();
        let at = position(list, name);
        assert_eq!(
            list[at],
            json!({
                "name": name,
                "group": "settings",
                "source": "Service",
                "untrusted": untrusted,
                "main": true,
                "background": true,
                "ownWait": false,
                "bindable": true,
                "sideEffects": side_effects,
                "parameters": parameters,
                "description": fingerprint(&cap.description),
            }),
            "她的清单里的 {name}"
        );
        list.remove(at);
        // 外部 Agent
        let list = current["external"].as_array_mut().unwrap();
        let at = position(list, name);
        assert_eq!(
            list[at],
            json!({
                "name": name,
                "version": 1,
                "status": "implemented",
                "ready": true,
                "notReadyReason": null,
                "dataEgress": "none",
                "sideEffects": side_effects,
                "inputSchema": cap.input,
                "outputSchema": fingerprint_json(cap.output.as_ref().unwrap()),
                "description": fingerprint(&cap.description),
                "effect": if writes { "local" } else { "read" },
            }),
            "外部 Agent 的列表里的 {name}"
        );
        list.remove(at);
        // 程序里
        let program = current["automation"]
            .as_object_mut()
            .unwrap()
            .remove(name)
            .unwrap_or_else(|| panic!("程序里查得到 {name}"));
        let expected = if untrusted {
            let blocked = format!(
                "Blocked({:?})",
                format!("{name} 的结果是别人写的字，程序拿不到（只回 status），调了也白调")
            );
            json!({"saved": blocked, "adhoc": blocked})
        } else {
            json!({"saved": "Ready", "adhoc": "Ready"})
        };
        assert_eq!(program, expected, "程序里的 {name}");
    }
    current
}

/// 第 4 步 6a（ADR 068 / 071）有意的变化：同传搬上插件桥。
/// - 她的清单多了“听”的六个（`interpreter.speaker.start / read`、`interpreter.mic.start / read`、`interpreter.stop`、
///   `interpreter.status`）：只给后台的事（不进主会话），开始听带标记，读到的是别人 / 玩家说的话（不可信）。程序里只多了停
///   （`interpreter.stop`）和在听什么（`interpreter.status`）：不读别人的话、不多录（开始、读只给她）。外部 Agent 一个都没有。先查是这个样子，再拿掉。
/// - 页面的三个按钮改名 `interpreter.page.*`（名字让给上面的新工具），和别的走插件桥的内置插件只给页面的工具一样
///   （[`PAGE_ONLY_069_4`]），外部 Agent 的列表、程序里都没有了（以前老表把它们列给工具服务、标 `_meta.ui.visibility = ["app"]`，
///   程序里调了被拒“只给插件的页面用”；页面照旧经外壳调它们）。先查是这个样子，再照快照放回去（以前的名字、以前的位置）。
/// - `interpreter.show` 逐格和以前一样（她的清单、外部 Agent 的列表、程序里能调），位置也一样（最后）。
fn as_before_068_6a(mut current: Value, before: &Value) -> Value {
    use kotone_plugin_interpreter as interpreter;
    const OLD_PAGE: [&str; 3] = [
        "interpreter.status",
        "interpreter.start",
        "interpreter.stop",
    ];
    let listen: [(&str, bool, &[&str]); 6] = [
        (
            interpreter::TOOL_SPEAKER_START,
            false,
            &["listens-to-game-audio"],
        ),
        (interpreter::TOOL_SPEAKER_READ, true, &[]),
        (
            interpreter::TOOL_MIC_START,
            false,
            &["listens-to-microphone"],
        ),
        (interpreter::TOOL_MIC_READ, true, &[]),
        (interpreter::TOOL_STOP, false, &[]),
        (interpreter::TOOL_STATUS, false, &[]),
    ];
    // 6b 换成了首页的两个（[`as_before_068_6b`] 先查过），照样哪个都不在她的清单里
    let page_now = [interpreter::TOOL_HOME, interpreter::TOOL_HOME_SAVE];
    // 她的清单：多的六个照写明的样子，拿掉；页面的哪个都没有
    let her = current["companion"].as_array_mut().unwrap();
    for (name, untrusted, effects) in listen {
        let at = position(her, name);
        let entry = her.remove(at);
        assert_eq!(entry["main"], false, "{name}：不进主会话");
        assert_eq!(entry["background"], true, "{name}：后台的事拿");
        assert_eq!(entry["untrusted"], untrusted, "{name}");
        assert_eq!(entry["sideEffects"], json!(effects), "{name}");
    }
    for name in page_now {
        assert!(her.iter().all(|t| t["name"] != name), "{name} 只给页面");
    }
    // 外部 Agent：新的、页面的都没有；以前列着的页面那三个照快照放回 interpreter.show 前面
    let external = current["external"].as_array_mut().unwrap();
    let ours: Vec<String> = external
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| n.starts_with("interpreter."))
        .map(str::to_string)
        .collect();
    assert_eq!(
        ours,
        ["interpreter.show"],
        "外部 Agent 只有 interpreter.show"
    );
    let at = position(external, "interpreter.show");
    for (offset, name) in OLD_PAGE.iter().enumerate() {
        let mut old =
            before["external"][position(before["external"].as_array().unwrap(), name)].clone();
        // 快照以后（058 第 3 期）外部 Agent 的每一项多了影响分级，后面 [`without_new_state`] 照副作用标记查了再拿掉
        assert_eq!(old["sideEffects"], json!([]), "{name}");
        old["effect"] = json!(kotone_core::catalog::effect_of::<&str>(&[]).as_str());
        external.insert(at + offset, old);
    }
    // 程序里：多了停、在听什么（能调）；页面那三个照快照放回去（以前调了被拒“只给插件的页面用”）
    let programs = current["automation"].as_object_mut().unwrap();
    for name in [interpreter::TOOL_STOP, interpreter::TOOL_STATUS] {
        let added = programs
            .remove(name)
            .unwrap_or_else(|| panic!("程序里有 {name}"));
        assert_eq!(added, json!({"saved": "Ready", "adhoc": "Ready"}), "{name}");
    }
    let ours: Vec<&String> = programs
        .keys()
        .filter(|n| n.starts_with("interpreter."))
        .collect();
    assert_eq!(ours, ["interpreter.show"]);
    for name in OLD_PAGE {
        let old = before["automation"][name].clone();
        assert!(
            old.to_string().contains("只给插件的页面用"),
            "{name}：以前程序里也调不了"
        );
        programs.insert(name.into(), old);
    }
    current
}

/// 第 4 步 6c（ADR 071 第 3 期）有意的变化：
/// - 旧的显示一句的 `interpreter.show` 删了（“删掉的”：显示是地基的输出）：外部 Agent 的列表、程序里都没有了（她的清单 6b 起就
///   没有）。先查哪儿都没有，再照快照放回去（外部 Agent 列表的最后、程序里能调）。
/// - 她的 `voice.listen.start` / `voice.listen.stop` 并成地基的 `hearing.listen_app`（`kotone_core::upgrade::RENAMED_TOOLS` /
///   `REMOVED_TOOLS`）：一样只给后台的事、不能绑热键、副作用 `listens-to-game-audio`、「游戏」组，参数多了 `stop`；程序里一样调不了
///   （“只在和她的对话里用”）；外部 Agent 一样没有。`hearing.listen_mic` 只给插件，哪个出口都不列。先查是这个样子，再照快照放回
///   以前的两个（她的清单里 `agent.stop` 后面）。
fn as_before_068_6c(mut current: Value, before: &Value) -> Value {
    let show = "interpreter.show";
    let app = kotone_core::listen_app::LISTEN_APP;
    let old_listen = ["voice.listen.start", "voice.listen.stop"];
    for exit in ["companion", "external"] {
        let list = current[exit].as_array().unwrap();
        assert!(
            list.iter().all(|t| t["name"] != show),
            "{exit}：{show} 删了"
        );
        assert!(
            list.iter()
                .all(|t| t["name"] != kotone_core::listen_app::LISTEN_MIC),
            "{exit}：听麦克风只给插件"
        );
        for name in old_listen {
            assert!(list.iter().all(|t| t["name"] != name), "{exit}：{name}");
        }
    }
    let external = current["external"].as_array_mut().unwrap();
    assert!(
        external.iter().all(|t| t["name"] != app),
        "外部 Agent 没有 {app}"
    );
    let mut old =
        before["external"][position(before["external"].as_array().unwrap(), show)].clone();
    let labels: Vec<&str> = old["sideEffects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    old["effect"] = json!(kotone_core::catalog::effect_of(&labels).as_str());
    external.push(old);
    let her = current["companion"].as_array_mut().unwrap();
    let entry = her.remove(position(her, app));
    assert_eq!(entry["main"], false, "{app}：不进主会话");
    assert_eq!(entry["background"], true, "{app}：后台的事拿");
    assert_eq!(entry["bindable"], false, "{app}");
    assert_eq!(entry["group"], "game", "{app}");
    assert_eq!(entry["sideEffects"], json!(["listens-to-game-audio"]));
    assert!(entry["parameters"]["properties"]["stop"].is_object());
    let old = before["companion"].as_array().unwrap();
    let at = position(her, "agent.stop") + 1;
    for (offset, name) in old_listen.iter().enumerate() {
        her.insert(at + offset, old[position(old, name)].clone());
    }
    let programs = current["automation"].as_object_mut().unwrap();
    assert!(!programs.contains_key(show), "程序里没有 {show}");
    let blocked = |name: &str| {
        let why = json!(format!(
            "Blocked({:?})",
            format!("{name} 只在和她的对话里用，程序里调不了")
        ));
        json!({"saved": why, "adhoc": why})
    };
    // 在列表里（能绑的工具目录里有它），程序里调不了
    let now = programs
        .remove(app)
        .unwrap_or_else(|| panic!("程序那一栏列着 {app}"));
    assert_eq!(now, blocked(app));
    for name in old_listen.into_iter().chain([show]) {
        programs.insert(name.into(), before["automation"][name].clone());
    }
    current
}

/// 第 4 步 6b（ADR 071 第 2 期）有意的变化：
/// - 她的清单多了地基的输出 `card`：只给后台的事（不进主会话；她当同传时 `card {key: "interpreter.match"}` 原地更新“这局的同传”）。
///   参数、说明和外部 Agent 的那份一样（同一个目录项，`output::card()`）。先查是这个样子，再拿掉。
/// - 她的清单里没有 `interpreter.show` 了（技能教她用 `card`，两套都给她会两边都做）；外部 Agent、程序里照旧。先查没有，再照快照
///   放回 6a 的位置（`interpreter.status` 后面，[`as_before_068_6a`] 接着拿掉“听”的六个）。
/// - 页面的三个按钮 `interpreter.page.*` 删了，换成只给首页的 `interpreter.home` / `interpreter.home.save`：哪个出口都没有（和以前一样
///   只给页面）。
/// - 程序里 `tool("card")` 照旧调不了（程序用 `card{}`），被拒的原因从“找不到工具 card”变成“只在和她的对话里用”（它现在在她的
///   目录里了）。先查是这个样子，再换回以前的原因（[`as_before_061_2`] 接着查）。
fn as_before_068_6b(mut current: Value, before: &Value) -> Value {
    use kotone_plugin_interpreter as interpreter;
    let card = kotone_core::catalog::output::CARD;
    let her = current["companion"].as_array_mut().unwrap();
    let entry = her.remove(position(her, card));
    assert_eq!(entry["main"], false, "card：不进主会话");
    assert_eq!(entry["background"], true, "card：后台的事拿");
    assert_eq!(entry["untrusted"], false);
    let external = current["external"].as_array().unwrap();
    let theirs = &external[position(external, card)];
    assert_eq!(
        entry["parameters"], theirs["inputSchema"],
        "和外部 Agent 的同一份参数"
    );
    let her = current["companion"].as_array_mut().unwrap();
    assert!(
        her.iter().all(|t| t["name"] != "interpreter.show"),
        "她的清单里没有 interpreter.show 了"
    );
    let old = before["companion"].as_array().unwrap();
    let show = old[position(old, "interpreter.show")].clone();
    let at = position(her, interpreter::TOOL_STATUS) + 1;
    her.insert(at, show);
    for exit in ["companion", "external"] {
        let list = current[exit].as_array().unwrap();
        for name in [interpreter::TOOL_HOME, interpreter::TOOL_HOME_SAVE] {
            assert!(
                list.iter().all(|t| t["name"] != name),
                "{exit}：{name} 只给页面"
            );
        }
    }
    let programs = current["automation"].as_object_mut().unwrap();
    for name in [interpreter::TOOL_HOME, interpreter::TOOL_HOME_SAVE] {
        assert!(!programs.contains_key(name), "程序里没有 {name}");
    }
    let blocked = |why: String| json!(format!("Blocked({why:?})"));
    let now = blocked(format!("{card} 只在和她的对话里用，程序里调不了"));
    assert_eq!(programs[card], json!({"saved": now, "adhoc": now}));
    let was = blocked(format!(
        "找不到工具 {card}（插件没装或被删了，或者名字写错了）"
    ));
    programs.insert(card.into(), json!({"saved": was, "adhoc": was}));
    current
}

/// 第 4 步 7a（ADR 068）有意的变化：CS2 搬上插件桥。她的清单、外部 Agent 的列表、程序里的 `cs2.state` / `cs2.rounds` 名字、
/// 说明、参数、副作用（没有）、马上返回、给谁都和以前一样，位置也一样（CS2 排在内置表最前面：照旧在 LoL 后面）。两处不同，先查
/// 是这个样子，再照快照放回去：
/// - 只给 CS2 页面的 `cs2.status` / `cs2.cfg`（清单 `visible_to = ["page"]`）：和别的走插件桥的内置插件只给页面的工具一样，外部
///   Agent 的列表、程序里都没有了（以前老表把它们列给工具服务、标 `_meta.ui.visibility = ["app"]`，程序里调了被拒“只给插件的页面
///   用”；页面照旧经外壳调它们）。
/// - 外部 Agent 列的 `cs2.state` 以前带 `_meta.ui.resourceUri = ui://kotone/cs2/match`（结果用外壳的“这一局”页面显示）：7a 没有
///   了；第 4 步 7b 在 Kotone 里补回成插件的“这一局”卡片 `ui://cs2/cards/match`（清单 `result_card`，旧地址照 CS2 的 `OLD_PAGES`
///   改到它），7b 审查后**对外不带**：插件桥的卡片不进工具服务的 `resources/list`，外部宿主读不到
///   （`builtin::without_cards_for_outside`）。以前那个外壳页面也不是 App 资源，`kotone.exe mcp` 照样不交给外部宿主（kotone-cli
///   的 `tool_meta` 只带读得到的），所以 MCP 那边看到的和以前一样。
fn as_before_068_7a(mut current: Value, before: &Value) -> Value {
    const STATE: &str = "cs2.state";
    const PAGE: &str = "ui://kotone/cs2/match";
    let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_cs2::MANIFEST).unwrap();
    let page_only: Vec<String> = manifest
        .tools
        .iter()
        .filter(|t| t.visible_to == [kotone_plugin::manifest::Audience::Page])
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(page_only, ["cs2.status", "cs2.cfg"]);
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        for name in &page_only {
            assert!(
                list.iter().all(|t| t["name"] != name.as_str()),
                "{name} 只给页面，{exit} 里不该有"
            );
        }
        // 卸载时宿主调的 cleanup 谁都不给
        assert!(list.iter().all(|t| t["name"] != "cs2.cleanup"), "{exit}");
    }
    let external = current["external"].as_array_mut().unwrap();
    let at = position(external, STATE);
    assert_eq!(
        external[at]["_meta"]["ui"],
        json!({"visibility": ["model", "app"]}),
        "7b 审查：cs2.state 的“这一局”卡片对外不带（外部宿主读不到）"
    );
    assert!(
        kotone_plugin_cs2::OLD_PAGES.contains(&(PAGE, kotone_plugin_cs2::MATCH_CARD)),
        "以前的页面地址改到这张卡片"
    );
    external[at]["_meta"]["ui"]["resourceUri"] = json!(PAGE);
    // 只给页面的两个照快照放回以前的位置（`cs2.rounds` 后面）
    let old_list = before["external"].as_array().unwrap();
    let after = position(external, "cs2.rounds") + 1;
    for (offset, name) in page_only.iter().enumerate() {
        let mut old = old_list[position(old_list, name)].clone();
        // 快照以后（058 第 3 期）外部 Agent 的每一项多了影响分级，后面 [`without_new_state`] 照副作用标记查了再拿掉
        assert_eq!(old["sideEffects"], json!([]), "{name}");
        old["effect"] = json!(kotone_core::catalog::effect_of::<&str>(&[]).as_str());
        external.insert(after + offset, old);
    }
    let programs = current["automation"].as_object_mut().unwrap();
    for name in &page_only {
        assert!(
            !programs.contains_key(name),
            "{name} 只给页面，程序里不该有"
        );
        let old = before["automation"][name].clone();
        assert!(
            old.to_string().contains("只给插件的页面用"),
            "{name}：以前程序里也调不了"
        );
        programs.insert(name.clone(), old);
    }
    assert!(!programs.contains_key("cs2.cleanup"));
    current
}

/// 第 4 步 4a（ADR 068）有意的变化：网易云音乐搬上插件桥，她放歌的工具 `music` 改名 `music.player`（`kotone_core::upgrade::
/// RENAMED_TOOLS`，参数一样）。别的都不变：她的清单（「游戏」组、主会话拿、能绑热键、结果不可信、副作用 `plays-media`）、外部
/// Agent 的列表（副作用、参数、说明、结果）、程序里能调；音乐页的 `music.*` 名字、副作用（没有）、只给页面都和以前一样。这里
/// 位置从老插件表那一段（`cs2` 之后、`interpreter` 之前）挪到了走插件桥的内置插件那一段（列表的顺序不影响谁能调）。只给音乐页
/// 的 `music.*` 不再列给外部 Agent 和程序（见函数里）。
/// `automation.run` 的说明里举的例子 `tool("music", …)` 跟着改成新名字（不然照着写调不到）：照
/// `kotone_core::catalog::host::REWORDED_IN_068_4A` 换回去以后和以前一字不差（[`catalog_description`]）。这里只把名字换回去、
/// 放回以前的位置，其余逐格和快照比。
/// 第 4 步 4b 改的 `music.player` 说明里的一句：（4a 的，现在的）。
const REWORDED_068_4B: (&str, &str) = (
    "请玩家在 Kotone 的网易云音乐插件页面或聊天页点“登录网易云音乐”",
    "请玩家点聊天里那张卡片上的“登录网易云音乐”（或者在 Kotone 的网易云音乐插件页面点）",
);

fn as_before_068_4a(mut current: Value, before: &Value) -> Value {
    const NEW: &str = "music.player";
    const OLD: &str = "music";
    let ours = |t: &Value| {
        t["name"]
            .as_str()
            .is_some_and(|n| n == OLD || n.starts_with("music."))
    };
    // 只给音乐页的 music.*（清单 visible_to = ["page"]）：和别的走插件桥的内置插件只给页面的工具一样（[`PAGE_ONLY_069_4`]），
    // 外部 Agent 的列表、程序里都没有了（以前老表把它们列给工具服务、标 `_meta.ui.visibility = ["app"]`，程序里调了被拒“只给
    // 插件的页面用”；页面照旧经外壳调它们）。先查是这个样子，再照快照放回去
    let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_music::MANIFEST).unwrap();
    let page_only: Vec<String> = manifest
        .tools
        .iter()
        .filter(|t| t.visible_to == [kotone_plugin::manifest::Audience::Page])
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(page_only.len(), 11);
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        assert!(
            list.iter().all(|t| t["name"] != OLD),
            "{exit} 里不该还有旧名字 {OLD}"
        );
        for name in &page_only {
            assert!(
                list.iter().all(|t| t["name"] != name.as_str()),
                "{name} 只给页面，{exit} 里不该有"
            );
        }
        let at = position(list, NEW);
        let mut entry = list.remove(at);
        entry["name"] = json!(OLD);
        // 第 4 步 4b 有意改的一句：need_login 时请玩家点哪里（聊天里那张卡片是“要登录提醒”“登录过期提醒”放的，ADR 066）。
        // 先查是现在清单里的说明，再照 4a 的说法比
        let now = manifest
            .tools
            .iter()
            .find(|t| t.name == NEW)
            .unwrap()
            .description
            .clone();
        assert_eq!(entry["description"], json!(fingerprint(&now)), "{exit}");
        let before_4b = now.replacen(REWORDED_068_4B.1, REWORDED_068_4B.0, 1);
        assert_ne!(before_4b, now, "4b 改的那一句在");
        entry["description"] = json!(fingerprint(&before_4b));
        // 整段放回以前那一段的位置（以前排在它们后面的那一个之前）：放歌是现在的（逐格比），只给页面的照快照
        let old_list = before[exit].as_array().unwrap();
        let first = old_list.iter().position(ours).expect("以前有放歌");
        let last = old_list.iter().rposition(ours).unwrap();
        let next = &old_list[last + 1]["name"];
        let at = list
            .iter()
            .position(|t| t["name"] == *next)
            .unwrap_or_else(|| panic!("{exit} 里没有 {next}"));
        for (offset, old) in old_list[first..=last].iter().enumerate() {
            let restored = if old["name"] == OLD {
                entry.clone()
            } else {
                assert!(
                    page_only.iter().any(|n| old["name"] == n.as_str()),
                    "{}",
                    old["name"]
                );
                let mut old = old.clone();
                if exit == "external" {
                    // 快照以后（058 第 3 期）外部 Agent 的每一项多了影响分级，后面 [`without_new_state`] 照副作用标记查了再拿掉
                    assert_eq!(old["sideEffects"], json!([]), "{}", old["name"]);
                    old["effect"] = json!(kotone_core::catalog::effect_of::<&str>(&[]).as_str());
                }
                old
            };
            list.insert(at + offset, restored);
        }
    }
    // automation.run 的说明：先查是目录现在的，再换成照 REWORDED_IN_068_4A 还原的（后面 [`as_before_061_2`] 照它接着还原）
    let run = super::catalog::catalog().get("automation.run").unwrap();
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "automation.run");
        assert_eq!(
            list[at]["description"],
            json!(fingerprint(&run.description))
        );
        list[at]["description"] = json!(fingerprint(&catalog_description("automation.run")));
    }
    let programs = current["automation"].as_object_mut().unwrap();
    assert!(!programs.contains_key(OLD), "程序里不该还有旧名字 {OLD}");
    let program = programs.remove(NEW).expect("程序里有 music.player");
    programs.insert(OLD.into(), program);
    for name in &page_only {
        assert!(
            !programs.contains_key(name),
            "{name} 只给页面，程序里不该有"
        );
        let old = before["automation"][name].clone();
        assert!(
            old.to_string().contains("只给插件的页面用"),
            "{name}：以前程序里也调不了"
        );
        programs.insert(name.clone(), old);
    }
    current
}

/// 第 4 步 3b（ADR 068，第 3 步待定第 25 条）有意的变化：地基的入口“说到游戏语音里”`game_voice.say` 开了出口——她的清单、外部
/// Agent 的列表、程序里都多了它（以前她、外部 Agent、程序调的是游戏语音插件的 `voice_chat.*`，插件的工具不在这份快照里）。
/// 先查是这个样子，再拿掉。
fn as_before_068_3b(mut current: Value) -> Value {
    use kotone_core::catalog::output::GAME_VOICE;
    let cap = super::catalog::catalog().get(GAME_VOICE).unwrap().clone();
    let effects = json!(["speaks-to-teammates"]);
    let description = json!(fingerprint(&cap.description));
    // 她的清单：「游戏」组、她的内置动作、主会话拿（以前插件的 voice_chat.say 标了马上返回）、后台没有、能绑热键
    let mut parameters = cap.input.clone();
    parameters["type"] = json!("object");
    let list = current["companion"].as_array_mut().unwrap();
    let at = position(list, GAME_VOICE);
    assert_eq!(
        list[at],
        json!({"name": GAME_VOICE, "group": "game", "source": "Builtin", "untrusted": false, "main": true,
               "background": false, "ownWait": false, "bindable": true, "sideEffects": effects,
               "parameters": parameters, "description": description}),
        "她的清单里的 {GAME_VOICE}"
    );
    list.remove(at);
    // 外部 Agent：对外（往游戏语音里放声音），参数和她的一样
    let list = current["external"].as_array_mut().unwrap();
    let at = position(list, GAME_VOICE);
    let got = &list[at];
    assert_eq!(
        (
            &got["description"],
            &got["sideEffects"],
            &got["effect"],
            &got["dataEgress"],
            &got["inputSchema"],
            &got["ready"]
        ),
        (
            &description,
            &effects,
            &json!("external"),
            &json!("none"),
            &cap.input,
            &json!(true)
        ),
        "外部 Agent 的列表里的 {GAME_VOICE}"
    );
    list.remove(at);
    // 程序里：保存的要玩家确认过（和以前插件的 voice_chat.say 一样），临时程序调不了
    let programs = current["automation"].as_object_mut().unwrap();
    let program = programs.remove(GAME_VOICE).expect("程序里有它");
    let reason = "会用麦克风对游戏里的队友说话";
    assert_eq!(
        program,
        json!({"saved": format!("Confirm({reason:?})"),
               "adhoc": format!("Blocked(\"{reason}：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许\")")}),
        "程序里的 {GAME_VOICE}"
    );
    current
}

/// ADR 075 第 1 期有意的变化：多了读共享世界状态表的 `state.get`（只读，四个出口）和 `state.schema`（只读，伙伴、外部
/// Agent）。和 `kotone.state` 一样交给宿主、没有副作用、不标不可信；她的清单里在「应用」组（和 `kotone.state` 同组），主会话
/// 不拿（和 `kotone.state` 一样只给后台的事，待玩家定）。程序里 `tool("state.get")` 能调，`state.schema` 不给自动化（程序里
/// 调不了、不能绑热键）。先查是这个样子，再拿掉。
fn as_before_075_1(mut current: Value) -> Value {
    use kotone_core::catalog::state;
    let catalog = super::catalog::catalog();
    let like = |list: &[Value]| list[position(list, state::NAME)].clone();
    for name in [state::GET, state::SCHEMA] {
        let cap = catalog.get(name).unwrap().clone();
        let for_programs = name == state::GET;
        // 她的清单：和 kotone.state 那一条只差名字、参数、说明（state.schema 程序里调不了，不能绑）
        let mut parameters = cap.input.clone();
        parameters["type"] = json!("object");
        let list = current["companion"].as_array_mut().unwrap();
        let mut expected = like(list);
        expected["name"] = json!(name);
        expected["parameters"] = parameters;
        expected["description"] = json!(fingerprint(&cap.description));
        expected["bindable"] = json!(for_programs);
        let at = position(list, name);
        assert_eq!(list[at], expected, "她的清单里的 {name}");
        list.remove(at);
        // 外部 Agent：和 kotone.state 那一条只差名字、参数、结果、说明
        let list = current["external"].as_array_mut().unwrap();
        let mut expected = like(list);
        expected["name"] = json!(name);
        expected["inputSchema"] = cap.input.clone();
        expected["outputSchema"] = json!(fingerprint_json(cap.output.as_ref().unwrap()));
        expected["description"] = json!(fingerprint(&cap.description));
        let at = position(list, name);
        assert_eq!(list[at], expected, "外部 Agent 的列表里的 {name}");
        list.remove(at);
        // 程序里
        let programs = current["automation"].as_object_mut().unwrap();
        let program = programs.remove(name);
        if for_programs {
            assert_eq!(
                program,
                Some(json!({"saved": "Ready", "adhoc": "Ready"})),
                "程序里能调 {name}"
            );
        } else {
            // 不给自动化：程序里调不了，说法是“只给她和外部 Agent 用”
            let blocked = format!(
                "Blocked({:?})",
                kotone_core::permissions::not_for_programs(name)
            );
            assert_eq!(
                program,
                Some(json!({"saved": blocked, "adhoc": blocked})),
                "程序里调不了 {name}"
            );
        }
    }
    current
}

/// ADR 075 第 3 期有意的变化：`automation.save` 的 `on` 多了状态条件触发的四个字段（`state`、`when`、`forSecs`、`resetWhen`），
/// `event` 不再必写（两种写法二选一，`on` 上多了一句说明）；说明里多的一段在 [`before_061`] 里去掉（[`WHEN_075_3`]）。
/// `automation.runs` 的说明里多了执行记录的 `when`（[`RUNS_WHEN_075_3`]）。`automation.run` 的说明里多的 `state(path)` 也在
/// [`before_061`] 里去掉（[`STATE_075_3`]）。先查是这个样子，再还原。
fn as_before_075_3(mut current: Value) -> Value {
    use kotone_core::catalog::host as h;
    let catalog = super::catalog::catalog();
    let save = catalog.get(h::TOOL_AUTOMATION_SAVE).unwrap();
    // ADR 069 第 4 期审查 4：on.event 的说明去掉了 game.phase_changed 的例子（ON_EVENT_069_4）：先还原，下面照它比
    let mut save_input = save.input.clone();
    let event = &mut save_input["properties"]["on"]["properties"]["event"]["description"];
    // 第 4 步 9e-1 换成通用的前缀（ON_EVENT_068_9E）先还原成 069 第 4 期的
    let (now, was) = h::ON_EVENT_068_9E;
    assert_eq!(*event, now);
    *event = json!(was);
    let (now, was) = h::ON_EVENT_069_4;
    assert_eq!(*event, now);
    *event = json!(was);
    let mut before = save_input.clone();
    let on = before["properties"]["on"].as_object_mut().unwrap();
    assert!(on.remove("description").is_some(), "on 上多了一句说明");
    let properties = on["properties"].as_object_mut().unwrap();
    for field in ["state", "when", "forSecs", "resetWhen"] {
        assert!(properties.remove(field).is_some(), "on 多了 {field}");
    }
    assert!(on.get("required").is_none(), "event 不再必写");
    on.insert("required".into(), json!(["event"]));
    let runs = catalog.get(h::TOOL_AUTOMATION_RUNS).unwrap();
    assert_eq!(runs.description.matches(RUNS_WHEN_075_3).count(), 1);
    let runs_before = runs.description.replacen(RUNS_WHEN_075_3, "", 1);
    // 她的清单
    let list = current["companion"].as_array_mut().unwrap();
    let at = position(list, h::TOOL_AUTOMATION_SAVE);
    let mut parameters = save.input.clone();
    parameters["type"] = json!("object");
    assert_eq!(list[at]["parameters"], parameters);
    let mut parameters = before.clone();
    parameters["type"] = json!("object");
    list[at]["parameters"] = parameters;
    let at = position(list, h::TOOL_AUTOMATION_RUNS);
    assert_eq!(
        list[at]["description"],
        json!(fingerprint(&runs.description))
    );
    list[at]["description"] = json!(fingerprint(&runs_before));
    // 外部 Agent
    let list = current["external"].as_array_mut().unwrap();
    let at = position(list, h::TOOL_AUTOMATION_SAVE);
    assert_eq!(list[at]["inputSchema"], save.input);
    list[at]["inputSchema"] = before;
    let at = position(list, h::TOOL_AUTOMATION_RUNS);
    assert_eq!(
        list[at]["description"],
        json!(fingerprint(&runs.description))
    );
    list[at]["description"] = json!(fingerprint(&runs_before));
    current
}

/// ADR 069 第 1 期有意的变化：游戏库（第一个走插件桥、编进 Kotone 的内置插件，`plugins::host::builtin`）的六个工具
/// `game-library.*` 进了程序（自动化的 `tool()`、热键）。第 1d 期删掉本体的 `game.*` 以前只给自动化（清单 `visible_to =
/// ["automation"]`）：她的清单、外部 Agent 的列表里没有（免得和本体的 `game.*` 两套重复）。程序里调它们怎么样（存下的要不要
/// 确认、临时程序能不能调）和本体同类的工具一样（开游戏、去更新 = `game.launch`，关游戏 = `game.close`，切前台 =
/// `game.focus`，找游戏 = `game.installed`，在玩什么 = `game.state`）。先查是这个样子，再拿掉。
fn as_before_069_1(mut current: Value, before: &Value) -> Value {
    let manifest =
        kotone_plugin::Manifest::from_toml(kotone_plugin_game_library::MANIFEST).unwrap();
    let like = |name: &str| match name {
        "game-library.find" => "game.installed",
        "game-library.launch" | "game-library.update" => "game.launch",
        "game-library.close" => "game.close",
        "game-library.focus" => "game.focus",
        "game-library.state" => "game.state",
        // ADR 069 第 2 期多的（[`as_before_069_2`] 另说）
        "game-library.export" | "game-library.import" | "game-library.channel.next" => "",
        // ADR 069 第 2 期下半：识别时的热词，宿主自己问，谁都不给（[`as_before_069_2`] 查它哪儿都没有）
        "game-library.hotwords" => "",
        // ADR 069 第 4 期：只给游戏库自己的页面的五个（[`as_before_069_4`] 查它们哪个出口都没有）
        name if PAGE_ONLY_069_4.contains(&name) => "",
        other => panic!("没想到的工具 {other}"),
    };
    assert_eq!(manifest.tools.len(), 15);
    for tool in &manifest.tools {
        let name = tool.name.as_str();
        if like(name).is_empty() {
            continue;
        }
        let old = like(name);
        // 她的清单、外部 Agent 的列表里没有（第 1d 期放开）
        for exit in ["companion", "external"] {
            assert!(
                current[exit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != name),
                "{name} 第 1d 期以前不该在 {exit} 里"
            );
        }
        // 程序里
        let programs = current["automation"].as_object_mut().unwrap();
        let state = programs
            .remove(name)
            .unwrap_or_else(|| panic!("程序里查得到 {name}"));
        // 本体那个工具 ADR 069 第 4 期删了：和快照里它的样子比
        let like = programs
            .get(old)
            .cloned()
            .unwrap_or_else(|| before["automation"][old].clone());
        assert_eq!(state, like, "{name} 和 {old}");
    }
    current
}

/// ADR 069 第 2 期有意的变化：游戏库多了导出游戏（`game-library.export`，只读）、导入游戏（`game-library.import`，改游戏库）两个
/// 工具，同样只给自动化（第 1e 期以前她和外部 Agent 还用本体的游戏配置那一套）。程序里调它们怎么样和本体同类的工具一样：导出 =
/// 列游戏配置的 `profiles.list`，导入 = 存游戏配置的 `profiles.save`。先查是这个样子，再拿掉。
///
/// 第 2 期下半（没有专门插件的游戏的聊天搬进游戏库）又多了切频道（`game-library.channel.next`，改这个游戏选的频道，副作用标记
/// `writes-profiles`）：同样只给自动化，程序里和 `profiles.save` 一样；热词（`game-library.hotwords`）谁都不给，哪个出口都没有。
fn as_before_069_2(mut current: Value, before: &Value) -> Value {
    for exit in ["companion", "external"] {
        assert!(current[exit]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["name"] != "game-library.hotwords"));
    }
    assert!(current["automation"].get("game-library.hotwords").is_none());
    for (name, old) in [
        ("game-library.export", "profiles.list"),
        ("game-library.import", "profiles.save"),
        ("game-library.channel.next", "profiles.save"),
    ] {
        for exit in ["companion", "external"] {
            assert!(
                current[exit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != name),
                "{name} 第 1e 期以前不该在 {exit} 里"
            );
        }
        let programs = current["automation"].as_object_mut().unwrap();
        let state = programs
            .remove(name)
            .unwrap_or_else(|| panic!("程序里查得到 {name}"));
        // 本体那个工具 ADR 069 第 4 期删了：和快照里它的样子比
        let like = programs
            .get(old)
            .cloned()
            .unwrap_or_else(|| before["automation"][old].clone());
        assert_eq!(state, like, "{name} 和 {old}");
    }
    current
}

/// ADR 069 第 4 期（第 1e 期）多的、只给游戏库自己的页面（`visible_to = ["page"]`）的工具：列游戏库、存一个游戏、删 / 恢复、
/// 图标、控制台通道的开关。
const PAGE_ONLY_069_4: [&str; 5] = [
    "game-library.games",
    "game-library.save",
    "game-library.remove",
    "game-library.icon",
    "game-library.console",
];

/// ADR 069 第 4 期（第 1e 期）有意的变化：「游戏库」页成了游戏库插件的 MCP App，页面经桥调的五个工具只给页面
/// （[`PAGE_ONLY_069_4`]）：她的清单、外部 Agent 的列表、程序里都没有。这里只查是这个样子，快照里本来就没有它们。
fn as_before_069_4(current: Value) -> Value {
    for name in PAGE_ONLY_069_4 {
        for exit in ["companion", "external"] {
            assert!(
                current[exit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != name),
                "{name} 只给页面，{exit} 里不该有"
            );
        }
        assert!(
            current["automation"].get(name).is_none(),
            "{name} 只给页面，程序里不该有"
        );
    }
    current
}

/// ADR 069 第 4 期下半（第 1f 期）删掉的本体工具：游戏中心的 `game.*` 和游戏配置的 `profiles.*`（游戏库插件的工具接替）。
const REMOVED_069_4: [&str; 9] = [
    "profiles.list",
    "profiles.save",
    "profiles.delete",
    "game.list",
    "game.focus",
    "game.launch",
    "game.close",
    "game.installed",
    "game.state",
];

/// ADR 069 第 4 期下半（第 1f 期）有意的变化：
/// - 本体的 [`REMOVED_069_4`] 删了：哪个出口都没有（先查；还原时由 [`restore_removed_069_4`] 照快照原样放回去）；
/// - 游戏库不是只给页面的九个工具（清单 `visible_to` 加了 `companion`、`external`）也给她和外部 Agent：她那里结果可信，主会话只拿
///   找、看、开、切、关五个，导入导出、去更新、切频道只给后台的事（ADR 029，审查 8）；外部 Agent 那里照插件的副作用标记算影响
///   分级。先查是这个样子，再从她和外部 Agent 那里拿掉（程序里的照旧由 [`as_before_069_1`] / [`as_before_069_2`] 查）。
fn as_before_069_4_removed(mut current: Value) -> Value {
    for name in REMOVED_069_4 {
        for exit in ["companion", "external"] {
            assert!(
                current[exit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != name),
                "{name} 删了，{exit} 里不该有"
            );
        }
        assert!(
            current["automation"].get(name).is_none(),
            "{name} 删了，程序里不该有"
        );
    }
    let manifest =
        kotone_plugin::Manifest::from_toml(kotone_plugin_game_library::MANIFEST).unwrap();
    let opened: Vec<&str> = manifest
        .tools
        .iter()
        .map(|t| t.name.as_str())
        .filter(|name| !PAGE_ONLY_069_4.contains(name) && *name != "game-library.hotwords")
        .collect();
    assert_eq!(opened.len(), 9, "{opened:?}");
    // companion.status 的说明：“当前游戏配置的说明和聊天区”换成“现在在玩的游戏（游戏库）和它的聊天区”（陪玩说明不再从这里给，
    // kotone-cli 的 MCP 快照测试同样还原）
    let status = super::catalog::catalog()
        .get("companion.status")
        .unwrap()
        .description
        .clone();
    let now = "the game being played now (from the game library) with its chat region";
    let then = "the active game profile's notes and remembered chat region";
    assert_eq!(status.matches(now).count(), 1, "069 第 4 期那一句");
    let status = json!(fingerprint(&status.replace(now, then)));
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "companion.status");
        list[at]["description"] = status.clone();
    }
    // 外部 Agent 看到的结果 Schema：profile 里不再有 notes（陪玩说明）
    let mut output = super::catalog::catalog()
        .get("companion.status")
        .unwrap()
        .output
        .clone()
        .unwrap();
    let profile = &mut output["properties"]["profile"]["description"];
    assert_eq!(*profile, "{id, chatRegion}");
    *profile = json!("{id, notes, chatRegion}");
    let external = current["external"].as_array_mut().unwrap();
    let at = position(external, "companion.status");
    external[at]["outputSchema"] = json!(fingerprint_json(&output));
    // 审查 4：说明里删掉的工具名换成了游戏库插件的工具、各插件的清单（REWORDED_IN_069_4）：还原回去。automation.save 的 on.event
    // 的说明去掉了 game.phase_changed 的例子（ON_EVENT_069_4），在 [`as_before_075_3`] 还原（它照目录的参数比）
    for (tool, _, _) in kotone_core::catalog::host::REWORDED_IN_069_4
        .iter()
        .chain(kotone_core::catalog::host::REWORDED_IN_070_1)
    {
        let was = json!(fingerprint(&catalog_description(tool)));
        for exit in ["companion", "external"] {
            let list = current[exit].as_array_mut().unwrap();
            if let Some(at) = list.iter().position(|t| t["name"] == *tool) {
                list[at]["description"] = was.clone();
            }
        }
    }
    // 她的 memory：参数 game 的说明里“游戏配置 id”改成“游戏 id”（游戏配置删了）
    let her = current["companion"].as_array_mut().unwrap();
    let at = position(her, "memory");
    let game = &mut her[at]["parameters"]["properties"]["game"]["description"];
    assert_eq!(*game, "target = game 时的游戏 id");
    *game = json!("target = game 时的游戏配置 id");
    for name in opened {
        let her = current["companion"].as_array_mut().unwrap();
        let entry = her.remove(position(her, name));
        // 主会话只给找、看、开、切、关（ADR 029，审查 8）；导入导出、去更新、切频道只给后台的事
        let main = !matches!(
            name,
            "game-library.import"
                | "game-library.export"
                | "game-library.update"
                | "game-library.channel.next"
        );
        assert_eq!(entry["main"], main, "{name} 主会话拿不拿：{entry}");
        assert_ne!(entry["untrusted"], true, "{name}：{entry}");
        let external = current["external"].as_array_mut().unwrap();
        let entry = external.remove(position(external, name));
        let labels: Vec<&str> = entry["sideEffects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            entry["effect"],
            json!(kotone_core::catalog::effect_of(&labels).as_str()),
            "{name}"
        );
    }
    current
}

/// 阶段 3B 有意的变化：语音输入插件新增游戏方案管理（只给页面）、切换频道、查询当前频道、发送游戏聊天：
/// - `voice-input.profiles.{list,save,delete,reset}` 只给页面：哪个出口都没有；
/// - `voice-input.channel.next`：她（不在主会话）、外部 Agent（local、`writes-profiles`）、程序（Confirm "会修改游戏配置"）；
/// - `voice-input.channel.current`：她（不在主会话）、程序（Ready）；不给外部 Agent；
/// - `voice-input.send`：她（不在主会话）、外部 Agent（external、`input`）、程序里调不了（用 `chat()`）。
fn as_before_3b(mut current: Value) -> Value {
    for page_only in [
        "voice-input.profiles.list",
        "voice-input.profiles.save",
        "voice-input.profiles.delete",
        "voice-input.profiles.reset",
    ] {
        for exit in ["companion", "external"] {
            assert!(
                current[exit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != page_only),
                "{page_only} 只给页面，{exit} 里不该有"
            );
        }
        assert!(
            current["automation"].get(page_only).is_none(),
            "{page_only}"
        );
    }

    // voice-input.channel.next
    const CH_NEXT: &str = "voice-input.channel.next";
    let her = current["companion"].as_array_mut().unwrap();
    let entry = her.remove(position(her, CH_NEXT));
    assert_eq!(entry["main"], false, "{entry}");
    let external = current["external"].as_array_mut().unwrap();
    let entry = external.remove(position(external, CH_NEXT));
    assert_eq!(entry["effect"], json!("local"), "{entry}");
    assert_eq!(entry["dataEgress"], json!("none"), "{entry}");
    assert_eq!(entry["sideEffects"], json!(["writes-profiles"]), "{entry}");
    let program = current["automation"]
        .as_object_mut()
        .unwrap()
        .remove(CH_NEXT)
        .expect("程序里能查 voice-input.channel.next");
    assert_eq!(
        program,
        json!({
            "saved": "Confirm(\"会修改游戏配置\")",
            "adhoc": "Blocked(\"会修改游戏配置：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许\")"
        })
    );

    // voice-input.channel.current
    const CH_CURRENT: &str = "voice-input.channel.current";
    let her = current["companion"].as_array_mut().unwrap();
    let entry = her.remove(position(her, CH_CURRENT));
    assert_eq!(entry["main"], false, "{entry}");
    assert!(
        current["external"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["name"] != CH_CURRENT),
        "{CH_CURRENT} 不给外部 Agent"
    );
    let program = current["automation"]
        .as_object_mut()
        .unwrap()
        .remove(CH_CURRENT)
        .expect("程序里能查 voice-input.channel.current");
    assert_eq!(program, json!({"saved": "Ready", "adhoc": "Ready"}));

    // voice-input.send
    const SEND: &str = "voice-input.send";
    let her = current["companion"].as_array_mut().unwrap();
    let entry = her.remove(position(her, SEND));
    assert_eq!(entry["main"], false, "{entry}");
    let external = current["external"].as_array_mut().unwrap();
    let entry = external.remove(position(external, SEND));
    assert_eq!(entry["effect"], json!("external"), "{entry}");
    assert_eq!(entry["dataEgress"], json!("none"), "{entry}");
    assert_eq!(entry["sideEffects"], json!(["input"]), "{entry}");
    let program = current["automation"].as_object_mut().unwrap().remove(SEND);
    let refused = json!("Blocked(\"voice-input.send 不给自动化用，程序里调不了\")");
    assert_eq!(
        program,
        Some(json!({"saved": refused, "adhoc": refused})),
        "程序里调不了 voice-input.send"
    );
    current
}

/// ADR 070 第 2 期有意的变化：
/// - 语音输入插件多了重发（`voice-input.resend`，替玩家往游戏聊天里打字，标记 `input`）：她（不在主会话里）、外部 Agent（对外，
///   不外发给服务商）有，程序里调不了（清单 `visible_to` 不给自动化，程序用 `chat()`）；
/// - 地基多了切频道（`game_chat.channel_next`，只给程序：“切换频道”那条自动化用）：她、外部 Agent 那里没有；程序里和改游戏配置
///   一样，存下的要在「自动化」页允许、临时程序调不了。
///
/// 先查是这个样子，再拿掉。
fn as_before_070_2(mut current: Value) -> Value {
    const RESEND: &str = "voice-input.resend";
    const CHANNEL_NEXT: &str = kotone_core::catalog::host::foundation::TOOL_GAME_CHAT_CHANNEL_NEXT;
    let her = current["companion"].as_array_mut().unwrap();
    let entry = her.remove(position(her, RESEND));
    assert_eq!(entry["main"], false, "{entry}");
    let external = current["external"].as_array_mut().unwrap();
    let entry = external.remove(position(external, RESEND));
    assert_eq!(entry["effect"], json!("external"), "{entry}");
    assert_eq!(entry["dataEgress"], json!("none"), "{entry}");
    assert_eq!(entry["sideEffects"], json!(["input"]), "{entry}");
    let program = current["automation"]
        .as_object_mut()
        .unwrap()
        .remove(RESEND);
    let refused = json!("Blocked(\"voice-input.resend 不给自动化用，程序里调不了\")");
    assert_eq!(
        program,
        Some(json!({"saved": refused, "adhoc": refused})),
        "程序里调不了重发"
    );
    for exit in ["companion", "external"] {
        assert!(
            current[exit]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["name"] != CHANNEL_NEXT),
            "{CHANNEL_NEXT} 只给程序，{exit} 里不该有"
        );
    }
    let program = current["automation"]
        .as_object_mut()
        .unwrap()
        .remove(CHANNEL_NEXT)
        .expect("程序里能查 game_chat.channel_next");
    assert_eq!(
        program,
        json!({
            "saved": "Confirm(\"会修改游戏配置\")",
            "adhoc": "Blocked(\"会修改游戏配置：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许\")"
        })
    );
    current
}

/// ADR 070 第 1 期删掉的本体工具：识别记录的 `history.*` 和文字处理的 `postprocess.*`（语音输入插件的工具接替）。
const REMOVED_070_1: [&str; 5] = [
    "history.list",
    "history.delete",
    "history.clear",
    "postprocess.processors",
    "postprocess.test",
];

/// ADR 070 第 1 期有意的变化：
/// - 本体的 [`REMOVED_070_1`] 删了：哪个出口都没有（先查；还原时和 [`REMOVED_069_4`] 一起由 [`restore_removed_069_4`] 照快照
///   原样放回去）；
/// - 语音输入插件（走插件桥的内置插件）给她、外部 Agent、程序的十个工具（`voice-input.*`，只给页面的两个哪儿都没有）：她那里都
///   不在主会话里（和以前的 `history.*` / `postprocess.*` 一样，ADR 029）；外部 Agent 那里照插件的副作用标记算影响分级（润色、翻译、试一试、处理一句外发给服务商，对外）；程序里
///   删识别记录的和以前 `history.delete` / `history.clear` 一样要确认，别的直接能调。先查是这个样子，再拿掉。
fn as_before_070_1(mut current: Value) -> Value {
    const SENDS_TO_PROVIDER: [&str; 4] = [
        "voice-input.polish",
        "voice-input.translate",
        "voice-input.try",
        "voice-input.process",
    ];
    for name in REMOVED_070_1 {
        for exit in ["companion", "external"] {
            assert!(
                current[exit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != name),
                "{name} 删了，{exit} 里不该有"
            );
        }
        assert!(
            current["automation"].get(name).is_none(),
            "{name} 删了，程序里不该有"
        );
    }
    let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_voice_input::MANIFEST).unwrap();
    let page_only = [
        "voice-input.audio",
        "voice-input.blocklist",
        "voice-input.profiles.list",
        "voice-input.profiles.save",
        "voice-input.profiles.delete",
        "voice-input.profiles.reset",
    ];
    let opened: Vec<&str> = manifest
        .tools
        .iter()
        .map(|t| t.name.as_str())
        .filter(|name| !page_only.contains(name))
        // 第 2 期加的重发、阶段 3B 加的切频道/查频道/发送已经由 [`as_before_070_2`] 和 [`as_before_3b`] 查过、拿掉了
        .filter(|name| {
            !matches!(
                *name,
                "voice-input.resend"
                    | "voice-input.channel.next"
                    | "voice-input.channel.current"
                    | "voice-input.send"
            )
        })
        .collect();
    assert_eq!(opened.len(), 10, "{opened:?}");
    for name in page_only {
        for exit in ["companion", "external"] {
            assert!(
                current[exit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != name),
                "{name} 只给页面，{exit} 里不该有"
            );
        }
        assert!(current["automation"].get(name).is_none(), "{name}");
    }
    for name in opened {
        let her = current["companion"].as_array_mut().unwrap();
        let entry = her.remove(position(her, name));
        assert_eq!(entry["main"], false, "{name} 不在主会话里：{entry}");
        let external = current["external"].as_array_mut().unwrap();
        let entry = external.remove(position(external, name));
        let labels: Vec<&str> = entry["sideEffects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        // 润色、翻译、试一试、处理一句会把玩家的话发给伙伴那条连接的服务商：对外（和以前本体的文字处理试跑一样）；别的照标记
        if SENDS_TO_PROVIDER.contains(&name) {
            assert_eq!(entry["effect"], json!("external"), "{name}");
            assert_eq!(entry["dataEgress"], json!("connection-dependent"), "{name}");
        } else {
            assert_eq!(
                entry["effect"],
                json!(kotone_core::catalog::effect_of(&labels).as_str()),
                "{name}"
            );
            assert_eq!(entry["dataEgress"], json!("none"), "{name}");
        }
        let program = current["automation"]
            .as_object_mut()
            .unwrap()
            .remove(name)
            .unwrap_or_else(|| panic!("程序里能查 {name}"));
        if name.starts_with("voice-input.records.") {
            // 和快照里以前的 history.delete / history.clear 一字不差
            assert_eq!(
                program,
                json!({
                    "saved": "Confirm(\"会删除数据\")",
                    "adhoc": "Blocked(\"会删除数据：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许\")"
                }),
                "{name}"
            );
        } else {
            assert_eq!(
                program,
                json!({"saved": "Ready", "adhoc": "Ready"}),
                "{name}"
            );
        }
    }
    current
}

/// [`as_before_069_4_removed`] 查过删了的 [`REMOVED_069_4`]（和 [`as_before_070_1`] 查过的 [`REMOVED_070_1`]）照快照原样放回去（她和外部 Agent 那里照快照里的位置，从前往后插；
/// 程序里照快照里的判断）。在 [`as_before_061_2`] 以后、[`as_before_061_4`] 以前调：那时她和外部 Agent 的清单除了这几个都和
/// 快照里同一个位置（后面几步要比位置）；快照里是 061 以前的样子，后面几步碰到它们时跳过（[`as_before_061_4`] 的
/// `game.focus` 说明、[`as_before_the_merge`] 的 `game.list` 说明）。
fn restore_removed_069_4(mut current: Value, before: &Value) -> Value {
    for exit in ["companion", "external"] {
        let old = before[exit].as_array().unwrap();
        let mut at: Vec<usize> = REMOVED_069_4
            .iter()
            .chain(REMOVED_070_1.iter())
            .filter_map(|name| old.iter().position(|t| t["name"] == *name))
            .collect();
        at.sort_unstable();
        let list = current[exit].as_array_mut().unwrap();
        for i in at {
            list.insert(i, old[i].clone());
        }
    }
    let programs = current["automation"].as_object_mut().unwrap();
    for name in REMOVED_069_4.into_iter().chain(REMOVED_070_1) {
        if let Some(state) = before["automation"].get(name) {
            programs.insert(name.into(), state.clone());
        }
    }
    current
}

/// ADR 069 第 3 期（第 1d 期）有意的变化：对局复盘成了游戏库自带的自动化（`plugins/game-library/automations/match-recap.luau`）。
/// - 删了 `game.recap`（以前一局结束时 Kotone 自己调一次模型整理，她和外部 Agent 也能叫它）：哪个出口都没有了，从快照里照原样
///   放回去再比；
/// - 她多了 `memory.match_log`（读一段时间的记录：对话、提醒、自动化，最多 3 万字，加这个游戏的记忆）：只给她（伙伴自己的东西），
///   主会话也拿（复盘叫她的 `ask()` 落在主会话），结果只当数据；程序、外部 Agent 没有；
/// - 多了 `companion.activity`（一段时间里有几条记录，只数条数）：她、外部 Agent、程序都能调，程序里不用确认（只读、不对外），
///   复盘的自动化先用它看这局有没有记录。
///
/// 先查是这个样子，再还原。
fn as_before_069_3(mut current: Value, before: &Value) -> Value {
    let recap = "game.recap";
    let log = kotone_agent::match_log::TOOL_MATCH_LOG;
    let activity = kotone_core::catalog::host::companion::TOOL_COMPANION_ACTIVITY;
    for exit in ["companion", "external"] {
        assert!(
            current[exit]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["name"] != recap),
            "{recap} 删了，{exit} 里不该有"
        );
    }
    assert!(current["automation"].get(recap).is_none());
    // 她的 memory.match_log：主会话拿、结果不可信、不给程序和外部 Agent
    let her = current["companion"].as_array_mut().unwrap();
    let at = position(her, log);
    let entry = her.remove(at);
    assert_eq!(entry["main"], true, "{entry}");
    assert_eq!(entry["untrusted"], true, "{entry}");
    assert_eq!(entry["bindable"], false, "{entry}");
    assert!(current["external"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["name"] != log));
    if let Some(state) = current["automation"].as_object_mut().unwrap().remove(log) {
        assert_ne!(state["adhoc"], "Ready", "程序调不到 {log}：{state}");
    }
    // companion.activity：只给自动化（审查），她和外部 Agent 那里没有，程序里直接能调
    for exit in ["companion", "external"] {
        assert!(
            current[exit]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["name"] != activity),
            "{activity} 只给自动化，{exit} 里不该有"
        );
    }
    let state = current["automation"]
        .as_object_mut()
        .unwrap()
        .remove(activity)
        .expect("程序里查得到 companion.activity");
    assert_eq!(state, json!({"saved": "Ready", "adhoc": "Ready"}));
    // game.recap 照原样放回去（快照里它在 roles.delete 后面）。外部 Agent 那份照现在的样子带上 ADR 058 第 3 期的影响分级
    // （`without_new_state` 查过再拿掉；它不在目录里了，照副作用标记算）
    for exit in ["companion", "external"] {
        let old = before[exit].as_array().unwrap();
        let mut entry = old[position(old, recap)].clone();
        if exit == "external" {
            let labels: Vec<&str> = entry["sideEffects"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            entry["effect"] = json!(kotone_core::catalog::effect_of(&labels).as_str());
        }
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "roles.delete") + 1;
        list.insert(at, entry);
    }
    current["automation"]
        .as_object_mut()
        .unwrap()
        .insert(recap.into(), before["automation"][recap].clone());
    current
}

/// 第 4 步 8a（ADR 068）有意的变化：英雄联盟多了只读工具 `lol.card`（四张大卡片的数据，按 key 取；审查后只给插件的页面——
/// 和 `lol.history` 一样 `app_only`）。她的清单里没有（先查）；外部 Agent 的列表里和 `lol.history` 一样列出来、标
/// `_meta.ui.visibility = ["app"]`、不可信、只读；程序里调了被拒“只给插件的页面用”。查是这个样子再拿掉。
///
/// 第 4 步 8d-2b：英雄联盟搬上插件桥，`lol.card` 照 0.2 清单只给页面，外部 Agent 的列表、程序里都没有了（[`as_before_068_8d`]
/// 先查过）：这时这一层没有可还原的，查它确实哪个出口都没有。
fn as_before_068_8a(mut current: Value) -> Value {
    const CARD: &str = "lol.card";
    let listed = |exit: &str| {
        current[exit]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == CARD)
    };
    if !listed("external") {
        assert!(!listed("companion"));
        assert!(current["automation"].get(CARD).is_none());
        return current;
    }
    assert!(
        current["companion"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["name"] != CARD),
        "{CARD} 不给她，companion 里不该有"
    );
    let external = current["external"].as_array_mut().unwrap();
    let at = position(external, CARD);
    let card = external.remove(at);
    assert_eq!(
        card["_meta"],
        json!({"ui": {"visibility": ["app"]}}),
        "{card}"
    );
    assert_eq!(card["plugin"], "lol");
    assert_eq!(card["untrustedResult"], true);
    assert_eq!(card["sideEffects"], json!([]));
    assert_eq!(card["dataEgress"], "none");
    let programs = current["automation"].as_object_mut().unwrap();
    let card = programs.remove(CARD).expect("程序里查得到 lol.card");
    let refused = format!("Blocked(\"{CARD} 只给插件的页面用，程序里调不了\")");
    assert_eq!(card, json!({"adhoc": refused, "saved": refused}));
    current
}

/// 第 4 步 8b-1 审查（ADR 068）有意的变化：`lol.match` 给程序的结构化数据多了 `gameId`（这局的编号，和局内事件的一样；自带的
/// “资源刷新提醒”等完以后看还是不是这一局），说明里多写了这一项。她和外部 Agent 的清单里都只有说明多了这一句（先查有、只有一处），
/// 拿掉。工具本身（参数、可信、只读、谁能调）不变。
fn as_before_068_8b(mut current: Value) -> Value {
    const MATCH: &str = "lol.match";
    const ADDED: &str = "gameId（这局的编号，和局内事件的一样，没有时 0）、";
    // 8d-2b 起英雄联盟走插件桥（老表空了）：照它在老表里的样子找（`builtins`）
    let now = crate::plugins::plugins::builtins()
        .flat_map(|p| p.tools())
        .find(|t| t.name == MATCH)
        .expect("英雄联盟有 lol.match")
        .description;
    assert_eq!(now.matches(ADDED).count(), 1, "{now}");
    let before = now.replacen(ADDED, "", 1);
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, MATCH);
        assert_eq!(list[at]["description"], json!(fingerprint(&now)), "{exit}");
        list[at]["description"] = json!(fingerprint(&before));
    }
    current
}

/// 第 4 步 8b-3（ADR 068）有意的变化：英雄联盟多了只读工具 `lol.shout_text`（一键喊话要喊的几行，只看不发；四条一键喊话成了
/// 自带的自动化，程序里用它拿几行、自己 `chat()` 发）。她的清单里有（和 `lol.shout` 一样 `visibility = ["model"]`，不给页面）、
/// 可信、没有副作用、在后台用得上；外部 Agent 的列表里同样；程序里调得了（存下的、临时的都是 Ready）。查是这个样子再拿掉。
/// `lol.shout` 本身不变（照旧有 `input` 副作用、程序里调不了）。
fn as_before_068_8b3(mut current: Value) -> Value {
    const TEXT: &str = "lol.shout_text";
    let companion = current["companion"].as_array_mut().unwrap();
    let at = position(companion, TEXT);
    let mine = companion.remove(at);
    assert_eq!(mine["source"], "Plugin { plugin: \"lol\" }", "{mine}");
    assert_eq!(mine["sideEffects"], json!([]), "{mine}");
    assert_eq!(mine["untrusted"], false, "{mine}");
    assert_eq!(mine["background"], true, "{mine}");
    assert_eq!(mine["group"], "game", "{mine}");
    assert_eq!(mine["parameters"]["required"], json!(["what"]), "{mine}");
    let external = current["external"].as_array_mut().unwrap();
    let at = position(external, TEXT);
    let theirs = external.remove(at);
    assert_eq!(
        theirs["_meta"],
        json!({"ui": {"visibility": ["model"]}}),
        "{theirs}"
    );
    assert_eq!(theirs["plugin"], "lol");
    assert_eq!(theirs["untrustedResult"], false);
    assert_eq!(theirs["sideEffects"], json!([]));
    assert_eq!(theirs["dataEgress"], "none");
    let programs = current["automation"].as_object_mut().unwrap();
    let text = programs.remove(TEXT).expect("程序里查得到 lol.shout_text");
    assert_eq!(text, json!({"adhoc": "Ready", "saved": "Ready"}));
    current
}

/// 第 4 步 9e-1（ADR 068 收尾，锚点文件夹规矩 3）有意的变化：本体的工具说明里举的英雄联盟的例子换成通用的。说明（指纹）照
/// `kotone_core::catalog::host::REWORDED_IN_068_9E` 还原（[`catalog_description`]，各层照它比）；`automation.save` 的 `on.event`
/// 参数说明照 `ON_EVENT_068_9E` 还原（[`as_before_075_3`]）；`ui.open` 的参数 `page`、`params` 的说明照 `UI_OPEN_PAGE_068_9E`、`UI_OPEN_PARAMS_068_9E` 在这里还原
/// （她的清单的 `parameters`、外部 Agent 的 `inputSchema`）。别的一字不变。
fn as_before_068_9e(mut current: Value) -> Value {
    let (now, was) = kotone_core::catalog::host::UI_OPEN_PAGE_068_9E;
    for (exit, schema) in [("companion", "parameters"), ("external", "inputSchema")] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "ui.open");
        let page = &mut list[at][schema]["properties"]["page"]["description"];
        assert_eq!(*page, now, "{exit}");
        *page = json!(was);
        // 9e-1 审查：参数 `params` 的说明（UI_OPEN_PARAMS_068_9E）
        let (now_params, was_params) = kotone_core::catalog::host::UI_OPEN_PARAMS_068_9E;
        let params = &mut list[at][schema]["properties"]["params"]["description"];
        assert_eq!(*params, now_params, "{exit}");
        *params = json!(was_params);
    }
    current
}

/// 第 4 步 8d-2b（ADR 068）有意的变化：英雄联盟搬上插件桥（老表的样子照 0.2 清单合成，`plugins::host::builtin`）。她的清单、
/// 外部 Agent 的列表里英雄联盟给她的工具名字、说明、参数、副作用、可不可信、给谁、位置都和以前一样。不同的几处，先查是这个样子，
/// 再照快照放回去：
/// - 只给页面的（0.2 清单 `visible_to = ["page"]`：`lol.game` / `lol.history` / `lol.champions` / `lol.source` /
///   `lol.augment_ocr`，8a 加的 `lol.card`，新的 `lol.control_get` / `lol.control_set`）：外部 Agent 的列表、程序里都没有了
///   （和 CS2 7a、别的走插件桥的内置插件一样；以前老表把只给页面的列给工具服务、标 `_meta.ui.visibility = ["app"]`，程序里调了被拒
///   “只给插件的页面用”；页面照旧经外壳调它们）。阶段 3A 删掉了选人阶段客户端发聊天工具 `lol.chat_send`，并同步去掉了 `lol.shout`
///   说明中“选英雄、房间里经客户端的聊天接口发（只有队伍频道），”一句。
/// - 外部 Agent 列的 `lol.scout` / `lol.player` / `lol.champion` / `lol.tier` 以前带 `_meta.ui.resourceUri = ui://kotone/lol/<页>`
///   （外壳把英雄联盟的页面当 App 资源给外部宿主）：8d-2b 起她调工具的结果是插件的卡片 `ui://lol/cards/<页>`（清单
///   `result_card`），插件桥的卡片对外不带（`builtin::without_cards_for_outside`，CS2 7b 审查定的）。**外部宿主（Claude 这类）
///   不再显示英雄联盟的 App**（以前 `resources/list` 里有英雄联盟的页面，插件桥的页面、卡片不进去）：报告里记待玩家定。
/// - `ui.open` 的说明（审查后）：不再说插件的页面列在每个工具的 `resourceUri` 里（外部宿主看不到英雄联盟的 App 了，维持现状、
///   文档不再承诺），例子换成清单里的新地址：照 `kotone_core::catalog::host::REWORDED_IN_068_8D` 还原（[`catalog_description`]，
///   kotone-cli 的 MCP 快照同样还原）。
/// - `lol.shout` 没变：0.2 清单不给自动化（`visible_to` 没有 `automation`），但照旧留在热键和程序用的目录里
///   （`plugins::host::builtin::KEPT_FOR_OLD_HOTKEYS`，以前绑的热键照旧能按），程序里照旧“会往游戏里打字或按键……”调不了
///   （审查后改回来的；热键那几格在权限快照里，一格没变）。
fn as_before_068_8d(mut current: Value, before: &Value) -> Value {
    use kotone_plugin::manifest::Audience;
    let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
    let page_only: BTreeSet<String> = manifest
        .tools
        .iter()
        .filter(|t| t.visible_to == [Audience::Page])
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(
        page_only,
        [
            "lol.game",
            "lol.history",
            "lol.champions",
            "lol.source",
            "lol.augment_ocr",
            "lol.card",
            // 以前也只给页面，要“操作客户端”开着（默认关），快照里本来就没有
            "lol.import",
            "lol.control_get",
            "lol.control_set"
        ]
        .into_iter()
        .map(String::from)
        .collect::<BTreeSet<_>>()
    );
    let nobody: Vec<&str> = manifest
        .tools
        .iter()
        .filter(|t| t.visible_to.is_empty())
        .map(|t| t.name.as_str())
        .collect();
    assert!(nobody.is_empty(), "{nobody:?}");
    let gone = |name: &str| page_only.contains(name) || nobody.contains(&name);
    for exit in ["companion", "external"] {
        for t in current[exit].as_array().unwrap() {
            let name = t["name"].as_str().unwrap_or("");
            assert!(!gone(name), "{name} 只给页面或谁都不给，{exit} 里不该有");
        }
    }
    // 阶段 3A：lol.shout 说明去掉了选人阶段客户端发聊天一句，先校验再还原指纹与快照比对
    const LOL_SHOUT_REMOVED: &str = "选英雄、房间里经客户端的聊天接口发（只有队伍频道），";
    const LOL_SHOUT_TAIL: &str = "对局里按键发、前台要是游戏（和 game_chat.send 同一个入口）。";
    let shout_now = manifest.tool("lol.shout").unwrap().description.as_str();
    assert!(
        shout_now.ends_with(LOL_SHOUT_TAIL) && !shout_now.contains(LOL_SHOUT_REMOVED),
        "{shout_now}"
    );
    let shout_was = shout_now.replace(
        LOL_SHOUT_TAIL,
        &format!("{LOL_SHOUT_REMOVED}{LOL_SHOUT_TAIL}"),
    );
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "lol.shout");
        assert_eq!(
            list[at]["description"],
            json!(fingerprint(shout_now)),
            "{exit}"
        );
        list[at]["description"] = json!(fingerprint(&shout_was));
    }
    // 结果页面：以前的外壳页面 → 插件的结果卡片，对外不带
    let external = current["external"].as_array_mut().unwrap();
    for page in ["match", "player", "champion", "tier"] {
        let tool = match page {
            "match" => "lol.scout".to_string(),
            other => format!("lol.{other}"),
        };
        let card = format!("ui://lol/cards/{page}");
        assert_eq!(
            manifest.tool(&tool).unwrap().result_card.as_deref(),
            Some(card.as_str()),
            "{tool}"
        );
        assert!(
            crate::plugins::host::builtin::card_of(&card).is_some(),
            "{card} 是插件的卡片"
        );
        let at = position(external, &tool);
        assert_eq!(
            external[at]["_meta"]["ui"],
            json!({"visibility": ["model", "app"]}),
            "{tool}：结果卡片对外不带"
        );
        external[at]["_meta"]["ui"]["resourceUri"] = json!(format!("ui://kotone/lol/{page}"));
    }
    // 只给页面的照快照放回以前的位置（`lol.player` 后面两个，`lol.shout` 后面三个）
    let old_list = before["external"].as_array().unwrap();
    for (after, names) in [
        ("lol.player", &["lol.game", "lol.history"][..]),
        (
            "lol.shout",
            &["lol.champions", "lol.source", "lol.augment_ocr"][..],
        ),
    ] {
        let at = position(external, after) + 1;
        for (offset, name) in names.iter().enumerate() {
            let mut old = old_list[position(old_list, name)].clone();
            assert_eq!(old["_meta"]["ui"]["visibility"], json!(["app"]), "{name}");
            // 快照以后（058 第 3 期）外部 Agent 的每一项多了影响分级，后面 [`without_new_state`] 照副作用标记查了再拿掉
            let effects: Vec<String> = old["sideEffects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e.as_str().unwrap().to_string())
                .collect();
            old["effect"] = json!(kotone_core::catalog::effect_of(&effects).as_str());
            external.insert(at + offset, old);
        }
    }
    let programs = current["automation"].as_object_mut().unwrap();
    for name in page_only
        .iter()
        .map(String::as_str)
        .chain(nobody.iter().copied())
    {
        assert!(!programs.contains_key(name), "{name} 程序里不该有");
    }
    for name in [
        "lol.game",
        "lol.history",
        "lol.champions",
        "lol.source",
        "lol.augment_ocr",
    ] {
        let old = before["automation"][name].clone();
        assert!(
            old.to_string().contains("只给插件的页面用"),
            "{name}：以前程序里也调不了"
        );
        programs.insert(name.to_string(), old);
    }
    // lol.shout 照旧在程序的目录里、照旧调不了，和以前一模一样（不还原，由后面整份比较查）
    assert!(
        programs["lol.shout"]
            .to_string()
            .contains("会往游戏里打字或按键"),
        "{}",
        programs["lol.shout"]
    );
    current
}

/// 收尾小修 11d（玩家 2026-12-05 定的 #2，ADR 075 施工后修订）有意的变化：主会话也拿共享世界状态表的三个只读能力
/// （`kotone.state`、`state.get`、`state.schema`；`kotone_agent::catalog::SERVICE_MAIN`）。她的清单里这三条只有 `main` 从 false
/// 变成 true，别的一字不变；先查是这个样子，再换回去。外部 Agent、程序里不变。
fn as_before_11d(mut current: Value) -> Value {
    use kotone_core::catalog::state;
    let list = current["companion"].as_array_mut().unwrap();
    for name in [state::NAME, state::GET, state::SCHEMA] {
        let at = position(list, name);
        assert_eq!(list[at]["main"], true, "{name} 进了主会话");
        assert_eq!(list[at]["background"], true, "{name} 后台照旧有");
        assert_eq!(list[at]["sideEffects"], json!([]), "{name} 只读");
        list[at]["main"] = json!(false);
    }
    current
}

#[test]
fn the_four_exits_list_what_they_listed_before_the_catalog() {
    let settings = Settings::default();
    let current = as_before_11d(now(&settings));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT);
    let before: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("快照文件在仓库里")).unwrap();
    let current = as_before_068_8d(as_before_068_9e(current), &before);
    let current = as_before_068_8a(as_before_068_8b(as_before_068_8b3(current)));
    let current = as_before_068_4a(
        as_before_068_6a(
            as_before_068_6b(
                as_before_068_6c(as_before_068_7a(current, &before), &before),
                &before,
            ),
            &before,
        ),
        &before,
    );
    let current = as_before_069_4_removed(as_before_070_1(as_before_070_2(as_before_3b(
        as_before_068_3b(current),
    ))));
    let current = as_before_062_3(as_before_062_2(as_before_074_2(as_before_067_2(
        as_before_073_2(as_before_075_1(as_before_075_3(as_before_069_1(
            as_before_069_2(as_before_069_3(as_before_069_4(current), &before), &before),
            &before,
        )))),
    ))));
    let current = as_before_061_2(without_new_state(current), &before);
    let current = restore_removed_069_4(current, &before);
    let current = as_before_061_4(current, &before);
    let current = as_before_the_merge(current, &before);
    let current = as_before_060_3(current, &before);
    for exit in ["companion", "automation", "external"] {
        let size = match &before[exit] {
            Value::Array(items) => items.len(),
            Value::Object(items) => items.len(),
            _ => 0,
        };
        assert!(size > 20, "{exit} 的快照不该是空的");
        if before[exit] != current[exit] {
            let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap();
            let (a, b) = (pretty(&before[exit]), pretty(&current[exit]));
            let line = a
                .lines()
                .zip(b.lines())
                .position(|(x, y)| x != y)
                .unwrap_or(0);
            panic!(
                "{exit} 和登记前不一样，第 {line} 行附近：\n之前：{}\n现在：{}",
                a.lines()
                    .skip(line.saturating_sub(3))
                    .take(8)
                    .collect::<Vec<_>>()
                    .join("\n"),
                b.lines()
                    .skip(line.saturating_sub(3))
                    .take(8)
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    }
}

/// ADR 061 第 2 期新的 `say` / `danmaku` / `card`：快照里还原时只和目录自己比，这里把三个出口（她的清单、外部 Agent 的
/// `system.capabilities`、MCP 列的工具）看到的写死，目录改了这里要跟着改（不从目录推）。
#[test]
fn the_outputs_are_listed_as_written() {
    let settings = Settings::default();
    let catalog = super::catalog::catalog();
    let say_input = json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
        "text": {"type": "string", "minLength": 1, "maxLength": 300, "description": "念出来的话"},
        "written": {"type": "string", "maxLength": 4000, "description": "可选：只显示在聊天窗口、不念的详细内容"},
        "urgency": {"type": "integer", "minimum": 0, "maximum": 3, "description": "多要紧，0–3，缺省 1；你（伙伴）自己的回答不用填"},
        "expires": {"type": "integer", "minimum": 1, "maximum": 600, "description": "多少秒以后就不用说了，缺省 10；你（伙伴）自己的回答不用填"},
        "fallback": {"type": "boolean", "description": "念不出来、过时了改成弹幕，缺省 true；你（伙伴）自己的回答不用填"}
    }});
    let danmaku_input = json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
        "text": {"type": "string", "minLength": 1, "maxLength": 300}
    }});
    let card_input = json!({"type": "object", "additionalProperties": false, "required": ["summary"], "properties": {
        "summary": {"type": "string", "minLength": 1, "maxLength": 40, "description": "一句文字摘要（一行）"},
        "key": {"type": "string", "minLength": 1, "maxLength": 64, "description": "同一个 key 再发是原地更新；缺省每次都是新的一张"},
        // 第 4 步 6b 审查：追加一行（她当同传时一局一张、一句一行）、不进悬浮窗（玩家选了弹幕）——只加了可选的两项
        "append": {"type": "object", "additionalProperties": false, "required": ["text"], "description": "往同一个 key 的卡片里追加一行（要带 key）", "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": 200, "description": "这一行的正文"},
            "detail": {"type": "string", "maxLength": 300, "description": "正文下面一行小字（可选）"}
        }},
        "floating": {"type": "boolean", "description": "false：不在悬浮窗显示，只记进聊天；缺省 true"},
        "tell_her": {"type": "boolean", "description": "true：摘要也进伙伴的上下文；缺省 false"},
        // 第 11b 期（玩家 2026-12-05 定，ADR 061 施工后修订）：好坏上色——只加了可选的这一项
        "tone": {"type": "string", "enum": ["good", "ok", "bad"], "description": "可选：这一行的好坏（上色）：good 好、ok 可以、bad 不好；缺省不上色"}
    }});
    // 她：say、danmaku（卡片不给她），say 的 text 排第一
    let her = crate::companion::agent::her_catalog(
        &settings,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let say = her.get("say").unwrap();
    assert_eq!(say.parameters, say_input);
    let keys: Vec<&String> = say.parameters["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["text", "written", "urgency", "expires", "fallback"]);
    assert!(say
        .description
        .starts_with("对玩家说话：text 会被原样念出来"));
    assert!(say
        .description
        .ends_with("你（伙伴）自己的回答不用填这三个参数；written 只有伙伴的回答能用。）"));
    assert_eq!(say.side_effects, ["speaks-or-shows-text"]);
    let danmaku = her.get("danmaku").unwrap();
    assert_eq!(danmaku.parameters, danmaku_input);
    assert_eq!(
        danmaku.description,
        "在玩家屏幕上显示一句弹幕（不出声）。后台做事时要给玩家看一句话时用，例如同传的翻译。"
    );
    // 第 4 步 6b：她也拿得到 card（只给后台的事：她当同传时原地更新“这局的同传”），和外部 Agent 同一份参数、说明
    let card = her.get("card").unwrap();
    assert!(!kotone_agent::catalog::main_offers(card));
    assert!(kotone_agent::catalog::subagent_offers(card));
    // 外部 Agent
    let external = kotone_tools::catalog::tool_specs(catalog, &all_ready());
    let spec = |name: &str| {
        external
            .iter()
            .find(|s| s["name"] == name)
            .cloned()
            .unwrap()
    };
    let say = spec("say");
    assert_eq!(say["inputSchema"], say_input);
    assert_eq!(
        say["outputSchema"],
        json!({"type": "object", "required": ["deliveryId", "status"], "additionalProperties": false, "properties": {
            "deliveryId": {"type": "string"},
            "status": {"enum": ["accepted"], "description": "受理即返回；交付结果见 say.delivered / say.failed 事件（带 deliveryId）"}
        }})
    );
    assert_eq!(
        (say["effect"].clone(), say["sideEffects"].clone()),
        (json!("local"), json!(["speaks-or-shows-text"]))
    );
    let danmaku = spec("danmaku");
    assert_eq!(danmaku["inputSchema"], danmaku_input);
    assert_eq!(danmaku["outputSchema"], json!({"type": "object"}));
    assert_eq!(danmaku["effect"], "local");
    let card = spec("card");
    assert_eq!(card["inputSchema"], card_input);
    assert_eq!(
        card["outputSchema"],
        json!({"type": "object", "required": ["outcome"], "properties": {"outcome": {"enum": ["posted", "updated", "unchanged"]}}})
    );
    assert_eq!(
        (card["effect"].clone(), card["dataEgress"].clone()),
        (json!("local"), json!("none"))
    );
    // MCP：名字加前缀，参数照抄，注解从影响分级推（动本机：不是只读、不对外）
    let mcp = kotone_cli::mcp_listed_tools(&external);
    for (name, input) in [
        ("kotone_say", &say_input),
        ("kotone_danmaku", &danmaku_input),
        ("kotone_card", &card_input),
    ] {
        let tool = mcp
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("MCP 没有 {name}"));
        assert_eq!(&tool["inputSchema"], input, "{name}");
        assert_eq!(
            tool["annotations"],
            json!({"readOnlyHint": false, "openWorldHint": false}),
            "{name}"
        );
    }
}

/// 目录里登记的“给自动化”（`exits.automation`）和程序里 `tool()` 真正的判断（`program_callable`，ADR 046 D2）对得上：
/// 第 1 期 effect、exits 只登记、不参与判断，这里保证登记的和行为一致。不给她的，程序里也调不了（目录里找不到）。
#[test]
fn registered_automation_exits_match_what_programs_can_call() {
    use kotone_core::catalog::Exit;
    let settings = Settings::default();
    let her = crate::foundation::hotkey_bind::catalog(&settings);
    for capability in super::catalog::catalog().entries() {
        let callable = her
            .get(&capability.name)
            .is_some_and(|entry| kotone_agent::permissions::program_callable(entry).is_ok());
        assert_eq!(
            capability.exits.contains(Exit::Automation),
            callable,
            "{}",
            capability.name
        );
        if capability.companion_only {
            assert!(
                !capability.exits.contains(Exit::External),
                "{}",
                capability.name
            );
        }
    }
}

/// 影响分级登记（第 1 期只登记、不参与判断）：锚点点名的几样在对的那一档；目录里每个标记都在对应表里（不靠“表里没有算
/// 对外”兜底）。
#[test]
fn every_capability_has_an_effect_from_the_table() {
    use kotone_core::catalog::{Effect, EFFECT_OF};
    let catalog = super::catalog::catalog();
    for capability in catalog.entries() {
        for label in &capability.side_effects {
            assert!(
                EFFECT_OF.iter().any(|(known, _)| known == label),
                "{} 的 {label} 不在对应表里",
                capability.name
            );
        }
    }
    let effect = |name: &str| catalog.get(name).unwrap().effect;
    assert_eq!(effect("screen.capture"), Effect::Read);
    assert_eq!(effect("ocr.recognize"), Effect::Read);
    assert_eq!(effect(kotone_core::catalog::state::NAME), Effect::Read);
    assert_eq!(effect("settings.update"), Effect::Local);
    assert_eq!(effect("automation.save"), Effect::Local);
    assert_eq!(effect("models.download"), Effect::Local);
    // 开游戏（以前本体的 game.launch，ADR 069 第 4 期删了；游戏库的 game-library.launch 标着同一个副作用）
    assert_eq!(
        kotone_core::catalog::effect_of(&["launches-program"]),
        Effect::Local
    );
    assert_eq!(effect("game.act"), Effect::Game);
    // 往高归的（UNSURE）：程序能发到游戏聊天、叫她、调任意工具；命令能联网花钱；在线识别上传计费
    assert_eq!(effect("automation.run"), Effect::External);
    assert_eq!(effect("shell.run"), Effect::External);
    assert_eq!(
        effect(kotone_core::listen_app::LISTEN_APP),
        Effect::External
    );
    assert_eq!(
        effect(kotone_core::listen_app::LISTEN_MIC),
        Effect::External
    );
    assert_eq!(effect("game_chat.send"), Effect::External);
    assert_eq!(effect("web.search"), Effect::External);
    assert_eq!(effect("companion.check"), Effect::External);
}

/// ADR 058 验收第 1 条：删掉目录里一条，四个出口同时少了它——她的清单、外部 Agent 的工具服务列表、MCP 列的工具、
/// 程序里的 `tool()`（找不到）。没删的那份里四处都有它（对照）。
#[test]
fn removing_a_capability_removes_it_from_every_exit() {
    let settings = Settings::default();
    let name = "settings.get";
    let full = super::catalog::assemble(&super::catalog::service_limits());
    assert_eq!(&full, super::catalog::catalog().as_ref());
    let fewer = full.clone().without(name);
    let saved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (catalog, present) in [(&full, true), (&fewer, false)] {
        let her = crate::companion::agent::her_catalog(
            &settings,
            catalog,
            &BTreeMap::new(),
            &[],
            &crate::plugins::plugins::offers_for(&settings),
        );
        assert_eq!(her.get(name).is_some(), present, "伙伴");
        let specs = kotone_tools::catalog::tool_specs(catalog, &all_ready());
        assert_eq!(
            specs.iter().any(|s| s["name"] == name),
            present,
            "外部 Agent"
        );
        let mcp = kotone_cli::mcp_listed_tools(&specs);
        assert_eq!(
            mcp.iter().any(|t| t["name"] == "kotone_settings_get"),
            present,
            "MCP"
        );
        let state = format!(
            "{:?}",
            crate::automation::ToolRules::with_catalog(settings.clone(), catalog)
                .state(name, Some(&saved))
        );
        assert_eq!(state == "Ready", present, "自动化：{state}");
        if !present {
            assert!(state.contains("找不到工具 settings.get"), "{state}");
        }
    }
}

// ---------- ADR 058“怎么验收”（第 3 期） ----------

/// 同一个能力在四个出口的名字、参数 Schema、权限判断一致（表驱动：能力 × 调用方 → 决定）。
///
/// - 名字：给哪个出口就在哪个出口叫同一个名字（她的清单、工具服务的列表、MCP 的 `kotone_<名字>`、程序里的 `tool("名字")`）；
/// - 参数：她拿到的、外部 Agent 拿到的、MCP 列出来的是同一份，说明也是（ADR 061 第 2 期删掉了 058 给 `say` 按出口给的视图，
///   没有例外了）；
/// - 权限：她（照权限表判）、玩家设下的热键、保存的自动化、临时程序，对同一个能力、同一张权限表的结论一致：允许 ↔ 直接跑、
///   询问 ↔ 要玩家确认一次（临时程序：调不了，先存起来让玩家允许）、禁止 ↔ 调不了。外部 Agent 这一期不经权限表（ADR 064 接上），
///   表里写成“不判”。插件桥出口还没有（ADR 065）。
#[test]
fn every_capability_has_one_name_one_schema_and_one_decision_on_every_exit() {
    use kotone_agent::permissions::{
        hotkey_standing, program_standing, Decide, Decision, Mode, Policy, Rule, Standing,
    };
    let settings = Settings::default();
    let catalog = super::catalog::catalog();
    let her = crate::companion::agent::her_catalog(
        &settings,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let external = kotone_tools::catalog::tool_specs(catalog, &all_ready());
    let mcp = kotone_cli::mcp_listed_tools(&external);
    let mut checked = 0;
    for cap in catalog.entries() {
        let name = cap.name.as_str();
        // 名字、参数
        let entry = her.get(name);
        assert_eq!(
            entry.is_some(),
            cap.exits.companion,
            "{name} 在不在她的清单里"
        );
        if let Some(entry) = entry {
            // 她拿到的整份参数：照目录的，顶层统一成 object（部分服务商只认 object，`kotone-agent` 的 normalize_schema）
            let mut expected = cap.input.clone();
            expected["type"] = json!("object");
            if expected.get("properties").is_none() {
                expected["properties"] = json!({});
            }
            assert_eq!(entry.parameters, expected, "{name}：她拿到的参数");
        }
        let spec = external.iter().find(|s| s["name"] == name);
        assert_eq!(
            spec.is_some(),
            cap.exits.external,
            "{name} 在不在外部 Agent 的列表里"
        );
        if let Some(spec) = spec {
            assert_eq!(
                spec["inputSchema"], cap.input,
                "{name}：外部 Agent 拿到的参数"
            );
            // MCP：除了和固定工具重复、不列的那两个（kotone_cli::MCP_UNLISTED），一定列出来；整份参数一样，只有 MCP 自己把
            // 顶层统一成 object
            let tool = mcp
                .iter()
                .find(|t| t["name"] == format!("kotone_{}", name.replace('.', "_")));
            if kotone_cli::MCP_UNLISTED.contains(&name) {
                assert!(tool.is_none(), "{name} 不列成 MCP 工具");
            } else {
                let tool = tool.unwrap_or_else(|| panic!("MCP 没有列出 {name}"));
                let mut schema = tool["inputSchema"].clone();
                schema["type"] = cap.input["type"].clone();
                assert_eq!(schema, cap.input, "{name}：MCP 列出来的参数");
                assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            }
        }
        if let (Some(entry), Some(spec)) = (entry, spec) {
            // 她和外部 Agent 看到的是同一份说明（ADR 061 删掉了 058 按出口给的视图，`say` 也一样）。她那边没就绪的工具
            // 说明前面会标“（当前不可用）”，这里全部就绪
            assert_eq!(
                entry.description,
                spec["description"].as_str().unwrap(),
                "{name}：说明"
            );
        }
        // 权限：能力 × 调用方 → 决定
        let Some(entry) = entry else { continue };
        let policies = [
            Policy::default(),
            Policy {
                mode: Mode::ReadOnly,
                ..Policy::default()
            },
            Policy {
                mode: Mode::AllowAll,
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Deny)]),
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Ask)]),
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Allow)]),
                ..Policy::default()
            },
        ];
        for policy in &policies {
            let hers = policy.decide(entry, &json!({}));
            let expected = match &hers {
                Decision::Allow => "run",
                Decision::Ask { .. } => "confirm",
                Decision::Deny { .. } => "refused",
            };
            let word = |d: &Standing| match d {
                Standing::Run => "run",
                Standing::Confirm { .. } => "confirm",
                Standing::Refused { .. } => "refused",
            };
            if entry.bindable() {
                assert_eq!(
                    word(&hotkey_standing(policy, entry, &json!({}), None)),
                    expected,
                    "{name}：热键和她的结论一致（{policy:?}）"
                );
            }
            if cap.exits.automation {
                assert_eq!(
                    word(&program_standing(policy, entry, None, true)),
                    expected,
                    "{name}：保存的自动化和她的结论一致（{policy:?}）"
                );
                let adhoc = word(&program_standing(policy, entry, None, false));
                let adhoc_expected = if expected == "confirm" {
                    "refused"
                } else {
                    expected
                };
                assert_eq!(adhoc, adhoc_expected, "{name}：临时程序（{policy:?}）");
            } else {
                assert_eq!(
                    word(&program_standing(policy, entry, None, true)),
                    "refused",
                    "{name}：不给自动化的，程序里调不了"
                );
            }
            checked += 1;
        }
    }
    assert!(checked > 100, "{checked}");
}

/// 全仓库没有第二处手写工具清单：`grep` 不到以前的静态表（ADR 058 验收第 3 条）。现在“有哪些”只在登记处，伙伴的筛选规则
/// （主会话拿哪些、要不要等：`SERVICE_MAIN`、`MAIN_OWN`、`OWN_WAIT`）留在 kotone-agent（ADR 058：“她这一轮拿哪些”，不是“有哪些”）。
#[test]
fn no_second_handwritten_tool_list_is_left() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let gone = [
        "BASE_TOOLS",
        "HOST_TOOLS",
        "HOST_BUILTINS",
        "UNTRUSTED_RESULTS",
        "NOT_FOR_COMPANION",
        "FOR_PLUGINS",
        "COMPANION_ONLY",
    ];
    let mut found = Vec::new();
    let mut stack = vec![root.join("crates"), root.join("apps/desktop/src-tauri/src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("exits_snapshot.rs")
            {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                for name in gone {
                    let hit = text.match_indices(name).any(|(i, _)| {
                        let before = text[..i].chars().next_back();
                        let after = text[i + name.len()..].chars().next();
                        let ident =
                            |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                        !ident(before) && !ident(after)
                    });
                    if hit {
                        found.push(format!("{} 里有 {name}", path.display()));
                    }
                }
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

const DOC_BEGIN: &str = "<!-- 下面这张表从能力目录生成（foundation/exits_snapshot.rs 的 the_tool_tables_in_the_docs_come_from_the_catalog），别手改 -->";
const DOC_END: &str = "<!-- 生成的表到这里 -->";

fn effect_zh(effect: kotone_core::catalog::Effect) -> &'static str {
    use kotone_core::catalog::Effect;
    match effect {
        Effect::Read => "只读",
        Effect::Local => "动本机",
        Effect::Game => "动游戏",
        Effect::External => "对外",
    }
}

fn owner_zh(owner: &kotone_core::catalog::Block) -> String {
    use kotone_core::catalog::Block;
    match owner {
        Block::Foundation => "地基".into(),
        Block::Companion => "伙伴".into(),
        Block::Automation => "自动化".into(),
        Block::Plugin { id } => format!("插件 `{id}`"),
    }
}

/// `docs/tool-service.md` 的工具一览（外部 Agent 列表里的，照 capabilities 的顺序）。
fn tool_service_table() -> String {
    let catalog = super::catalog::catalog();
    let mut out = vec![
        "| 工具 | 影响 | 也给 | 哪一块实现 |".to_string(),
        "| --- | --- | --- | --- |".to_string(),
    ];
    for cap in kotone_tools::catalog::listed(catalog) {
        let mut also = Vec::new();
        if cap.exits.companion {
            also.push("伙伴");
        }
        if cap.exits.automation {
            also.push("自动化 `tool()`");
        }
        if cap.exits.plugin {
            also.push("插件桥（ADR 065）");
        }
        out.push(format!(
            "| `{}` | {} | {} | {} |",
            cap.name,
            effect_zh(cap.effect),
            if also.is_empty() {
                "—".to_string()
            } else {
                also.join("、")
            },
            owner_zh(&cap.owner)
        ));
    }
    out.join("\n")
}

/// `integrations/skills/kotone/SKILL.md` 的工具一览（英文，给外部 Agent）。
fn skill_table() -> String {
    let catalog = super::catalog::catalog();
    let mut out = vec![
        "| Tool | Effect | readOnlyHint (MCP) |".to_string(),
        "| --- | --- | --- |".to_string(),
    ];
    for cap in kotone_tools::catalog::listed(catalog) {
        out.push(format!(
            "| `{}` | {} | {} |",
            cap.name,
            cap.effect.as_str(),
            cap.effect == kotone_core::catalog::Effect::Read
        ));
    }
    out.join("\n")
}

fn generated_section(text: &str) -> Option<&str> {
    let start = text.find(DOC_BEGIN)? + DOC_BEGIN.len();
    let end = text[start..].find(DOC_END)? + start;
    Some(text[start..end].trim())
}

/// 文档里的工具表从能力目录生成（ADR 058 第 3 期）：`docs/tool-service.md` 和 `integrations/skills/kotone/SKILL.md` 两处标出来
/// 的那张表和目录一致；`docs/tool-service.md` 手写的那些说明表里提到的工具名（每行第一格），都是目录里或内置插件的工具（不留
/// 旧名字）。改了目录要更新文档：`KOTONE_WRITE_DOCS=1 cargo test -p kotone-tauri the_tool_tables_in_the_docs`。
#[test]
fn the_tool_tables_in_the_docs_come_from_the_catalog() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for (file, table) in [
        ("docs/tool-service.md", tool_service_table()),
        ("integrations/skills/kotone/SKILL.md", skill_table()),
    ] {
        let path = root.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let current = generated_section(&text).unwrap_or_else(|| panic!("{file} 里没有生成的表"));
        if current.replace("\r\n", "\n") == table {
            continue;
        }
        // 只认 KOTONE_WRITE_DOCS=1，CI 上不写；写完照样失败，提示人检查后提交
        let write = std::env::var("KOTONE_WRITE_DOCS").as_deref() == Ok("1")
            && std::env::var_os("CI").is_none();
        if write {
            let start = text.find(DOC_BEGIN).unwrap() + DOC_BEGIN.len();
            let end = text[start..].find(DOC_END).unwrap() + start;
            let replaced = format!("{}\n{table}\n{}", &text[..start], &text[end..]);
            std::fs::write(&path, replaced).unwrap();
            panic!("{file} 的工具表已重新生成，请检查后提交");
        }
        panic!("{file} 的工具表和能力目录不一样（本机 KOTONE_WRITE_DOCS=1 重新生成）");
    }
    // 手写的说明表：第一格里反引号括起来的每个名字（有点没点都算，`say`、`music` 这种也查）都还在
    let text = std::fs::read_to_string(root.join("docs/tool-service.md")).unwrap();
    let known = known_tool_names();
    let section = &text[text.find("## 5. 已实现工具").unwrap()..text.find("## 6.").unwrap()];
    let mut seen = 0;
    for line in section.lines().filter(|l| l.starts_with("| `")) {
        let first = line.split('|').nth(1).unwrap_or("");
        for name in first.split('`').skip(1).step_by(2) {
            seen += 1;
            assert!(
                known.contains(name),
                "docs/tool-service.md 第 5 节提到的 {name} 不在能力目录里"
            );
        }
    }
    assert!(seen > 80, "{seen}");
    // SKILL.md 正文里反引号括起来、像工具名的词（命名空间是工具的命名空间、不是事件、不是设置项、不是通配）都还在
    let skill = std::fs::read_to_string(root.join("integrations/skills/kotone/SKILL.md")).unwrap();
    let body = &skill[..skill.find(DOC_BEGIN).unwrap()];
    let spaces: BTreeSet<&str> = known
        .iter()
        .filter_map(|n| n.split_once('.').map(|(p, _)| p))
        .collect();
    let events: BTreeSet<String> = crate::foundation::bus::event_catalog(&Settings::default())
        .entries()
        .iter()
        .map(|e| e.spec.kind.clone())
        .collect();
    let settings = serde_json::to_value(Settings::default()).unwrap();
    let is_setting = |path: &str| {
        path.split('.')
            .try_fold(&settings, |v, key| v.get(key))
            .is_some()
    };
    let mut checked = 0;
    for word in body.split('`').skip(1).step_by(2) {
        let looks = !word.is_empty()
            && word.contains('.')
            && word
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_');
        let Some((space, _)) = word.split_once('.') else {
            continue;
        };
        // 文件名（`kotone.exe`、`plugin.toml`……）不算
        let file = word.rsplit_once('.').is_some_and(|(_, ext)| {
            [
                "exe", "md", "json", "toml", "js", "ts", "rs", "py", "log", "zip", "png",
            ]
            .contains(&ext)
        });
        if !looks || file || !spaces.contains(space) || events.contains(word) || is_setting(word) {
            continue;
        }
        checked += 1;
        assert!(
            known.contains(word),
            "SKILL.md 提到的 {word} 不在能力目录里"
        );
    }
    assert!(checked > 20, "{checked}");
}

/// 能力目录里的名字，加上内置插件的工具名（插件的工具 ADR 065 以后也进目录）。
fn known_tool_names() -> BTreeSet<String> {
    let mut names: BTreeSet<String> = super::catalog::catalog()
        .entries()
        .iter()
        .map(|c| c.name.clone())
        .collect();
    // 走插件桥的内置插件（ADR 069 起；一期的老插件表 ADR 068 收尾删了）
    for plugin in crate::plugins::host::builtin::entries() {
        names.extend(plugin.tools().into_iter().map(|t| t.name));
    }
    names
}

/// 前端两张按工具名写的表（「已改了什么、在哪」`TOOL_LOCATIONS`、工具卡片的中文名 `toolLabels`）里的名字都在能力目录或内置
/// 插件里。工具卡片名还认几样只在旧对话里出现过的名字（存下来的对话还会画出来；每样写明是什么）。
#[test]
fn frontend_tool_tables_name_real_tools() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let keys = |file: &str, start: &str| -> Vec<String> {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let from = text
            .find(start)
            .unwrap_or_else(|| panic!("{file} 里没有 {start}"))
            + start.len();
        let end = text[from..].find("\n};").unwrap() + from;
        text[from..end]
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//") && !l.is_empty())
            .map(|l| {
                let key = l.split(':').next().unwrap().trim();
                key.trim_matches('"').to_string()
            })
            .collect()
    };
    // 旧对话里的名字（工具已经改名或并掉了，存下来的对话里还有）：卡片上照旧显示中文名
    const OLD_CONVERSATIONS: &[(&str, &str)] = &[
        ("reply.say", "早期的“播报”，后来并进 say"),
        (
            "session.spawn",
            "ADR 029 以前交给后台的事，现在是 agent.start",
        ),
        ("session.send", "同上，现在是 agent.followup"),
        ("session.list", "同上，现在是 agent.list"),
        ("session.history", "同上，后台的事的记录"),
        ("session.stop", "同上，现在是 agent.stop"),
        ("ask", "早期的问玩家，现在是 reply.ask"),
        (
            "game.list",
            "游戏中心的，ADR 069 第 4 期删了，现在是游戏库插件的 game-library.state",
        ),
        ("game.focus", "同上，现在是 game-library.focus"),
        ("game.launch", "同上，现在是 game-library.launch"),
        ("game.close", "同上，现在是 game-library.close"),
        ("game.installed", "同上，现在是 game-library.find"),
        ("game.state", "同上，现在是 game-library.state"),
        (
            "voice_chat.status",
            "游戏语音的，ADR 068 第 4 步 3b 改名 game-voice.status（新名字的显示名在插件清单里）",
        ),
        ("voice_chat.install", "同上，现在是 game-voice.install"),
        (
            "voice_chat.default_mic",
            "同上，现在是 game-voice.default_mic",
        ),
        ("voice_chat.say", "同上，现在经入口 game_voice.say"),
        ("voice_chat.test", "同上，现在是 game-voice.test"),
        (
            "music",
            "网易云音乐的，ADR 068 第 4 步 4a 改名 music.player（新名字的显示名在插件清单里）",
        ),
        (
            "voice.listen.stop",
            "她的“不听了”，第 4 步 6c 并进地基的 hearing.listen_app（stop = true），旧对话里的调用还显示",
        ),
        (
            "interpreter.show",
            "同传旧的显示一句，第 4 步 6c 删了（ADR 071 第 3 期，显示是地基的输出），旧对话里的调用还显示",
        ),
    ];
    let known = known_tool_names();
    let locations = keys(
        "src/lib/stores/navigation.ts",
        "const TOOL_LOCATIONS: Record<string, [string, string]> = {",
    );
    assert!(locations.len() > 10);
    for key in &locations {
        assert!(
            known.contains(key),
            "navigation.ts 的 TOOL_LOCATIONS 里 {key} 不是现在的工具"
        );
    }
    let labels = keys(
        "src/lib/agent.ts",
        "const toolLabels: Record<string, string> = {",
    );
    assert!(labels.len() > 40);
    for key in &labels {
        assert!(
            known.contains(key) || OLD_CONVERSATIONS.iter().any(|(old, _)| old == key),
            "agent.ts 的 toolLabels 里 {key} 不是现在的工具"
        );
    }
}

/// 交给宿主执行的每个能力（`Route::Host`）都有处理函数：照 `owner` 分到的那一块（[`super::catalog::host_block`]）的
/// `host_tools.rs` 里有它那一条（`c::TOOL_… =>`），不会落进“桌面端未实现工具”。按源码查，不真调（真调会改设置）。
#[test]
fn every_host_capability_has_a_handler_in_its_block() {
    use super::catalog::{host_block, HostBlock};
    use kotone_core::catalog::Route;
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/kotone-core/src/catalog/host");
    // TOOL_… 常量 → 工具名
    let mut consts = BTreeMap::new();
    for entry in std::fs::read_dir(&core).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("pub const ") {
                let (name, value) = rest.split_once(": &str = ").unwrap();
                consts.insert(
                    name.to_string(),
                    value.trim_end_matches(';').trim_matches('"').to_string(),
                );
            }
        }
    }
    let arms = |file: &str| -> BTreeSet<String> {
        let text = std::fs::read_to_string(src.join(file)).unwrap();
        let mut out = BTreeSet::new();
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix("c::").and_then(|l| l.split(" =>").next()) {
                if let Some(tool) = consts.get(name) {
                    out.insert(tool.clone());
                }
            }
            // 地基的“现在的状态”和读共享世界状态表的两个（ADR 058、075）：常量在 kotone_core::catalog::state
            for (arm, tool) in [
                (
                    "kotone_core::catalog::state::NAME =>",
                    kotone_core::catalog::state::NAME,
                ),
                (
                    "kotone_core::catalog::state::GET =>",
                    kotone_core::catalog::state::GET,
                ),
                (
                    "kotone_core::catalog::state::SCHEMA =>",
                    kotone_core::catalog::state::SCHEMA,
                ),
            ] {
                if line.starts_with(arm) {
                    out.insert(tool.to_string());
                }
            }
        }
        out
    };
    let handled = BTreeMap::from([
        (HostBlock::Foundation, arms("foundation/host_tools.rs")),
        (HostBlock::Companion, arms("companion/host_tools.rs")),
        (HostBlock::Automation, arms("automation/host_tools.rs")),
    ]);
    let mut checked = 0;
    for cap in super::catalog::catalog()
        .entries()
        .iter()
        .filter(|c| c.route == Route::Host)
    {
        let block = host_block(&cap.owner);
        assert!(
            handled[&block].contains(&cap.name),
            "{}（{:?}）在 {block:?} 的 host_tools.rs 里没有处理",
            cap.name,
            cap.owner
        );
        checked += 1;
    }
    // ADR 067 第 2 期加了 automation.set_params（67 → 68）；ADR 073 第 2 期加了配置目录的四个和 output.recent（68 → 73）；
    // ADR 075 第 1 期加了 state.get、state.schema（73 → 75）；ADR 069 第 4 期下半删了 game.* 六个、profiles.* 三个（75 → 66）；
    // ADR 070 第 1 期删了 history.* 三个、postprocess.* 两个（66 → 61，语音输入插件接替）；第 2 期加了 game_chat.channel_next
    // （61 → 62）
    assert_eq!(
        checked, 62,
        "58 个交给宿主的，加 kotone.state、state.get、state.schema"
    );
}
