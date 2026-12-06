//! 权限判断的快照（ADR 059 第 1 期的必须测试）：把散在各处的权限收进一张表（`kotone_core::permissions`）之前，先把
//! “每种调用方 × 每个工具（× 范围）→ 决定”存成快照（`snapshots/059-permissions-before.json`，跟仓库一起提交），改完照同一份
//! 比——**任何一条从“先问”变成“允许”都算失败**（ADR 059 风险一节）。
//!
//! - `defaults`：伙伴现在每个副作用标记单独出现时的默认规则（默认允许的 30 种、默认要问的 28 种、对应表里别的标记），加上
//!   三条按名字 / 参数的（`.delete`、`.clear` 结尾，AI 新写的程序第一次运行）和不认识的标记——ADR 说的“61 条默认规则”逐条在内；
//! - `tools`：她的清单和热键 / 程序能绑的清单里的每个工具 × 六种权限设置（默认、只读、全部允许、这个工具禁止 / 先问 / 允许）×
//!   调用方（她、后台的事、热键、热键确认过、保存的自动化、确认过的、临时程序、「自动化」页上那一行）；
//! - `games`：`game.act` × 游戏配置的两个开关（“允许自动化输入”“让她操作”）× 六种权限设置：她这一步的决定、真按的时候
//!   （所有调用方都查）的结论；自动化程序对这个游戏按键（“允许自动化输入”）；
//! - `sites`：浏览器第一次打开某个网站先问（同意过的网站、子域名、`www.`）；
//! - `external`：外部 Agent 这一期不经权限表（第 2 期接上）。
//!
//! 快照只在改之前生成过一次（`KOTONE_WRITE_PERMISSIONS_SNAPSHOT=1`，文件不存在时才写），不重新生成。改完以后唯一不一样的
//! 16 格逐条认出来（[`refused_up_front`]）：游戏配置说不行的，她这一步就照权限表拒（原来先问 / 先放行，真按的时候再以同一个
//! 原因拒）——没有一格从“先问”变成“允许”。ADR 060 第 3 期再加 36 格（[`opened_in_060_3`]）：程序里 `tool("game.act")` 从一律拒
//! 改成照权限表判，每一格写明变成什么。ADR 074 第 2 期她的清单里多了屏幕标注两条（`overlay.draw` / `overlay.clear`，输出第一档）：
//! 24 格是新的（之前没有），每一格和弹幕（`danmaku`）同一个设置、同一个调用方的那一格一样（[`added_in_074_2`]）。ADR 073 第 2 期
//! 多了配置目录的四个能力和 `output.recent`、一个新的副作用标记 `writes-config`：301 格是新的，每一格和同样样子的老工具那一格
//! 一样（[`added_in_073_2`]）。ADR 075 第 1 期多了读共享世界状态表的 `state.get` / `state.schema`：72 格是新的，每一格和
//! `kotone.state` 那一格一样（[`added_in_075_1`]）。ADR 069 第 1 期第一个走插件桥的内置插件（游戏库）的六个工具 `game-library.*`
//! 进了她的清单：360 格是新的，每一格和本体同类的 `game.*` 那一格一样（[`added_in_069_1`]）。ADR 069 第 2 期游戏库多了导出、
//! 导入两个工具，第 2 期下半又多了切频道：144 格是新的，每一格和本体同类的 `profiles.list` / `profiles.save` 那一格一样
//! （[`added_in_069_2`]）。ADR 069 第 3 期删了 `game.recap`，多了 `memory.match_log`、`companion.activity`（[`added_in_069_3`]）。
//! 第 4 步 3b 多了地基的入口 `game_voice.say`：60 格是新的，每一格和开机自启那一格一样、原因换成它自己的（[`added_in_068_3b`]）。
//! 第 4 步 6a 同传搬上插件桥，她多了“听”的六个、一个新的副作用标记 `listens-to-microphone`（默认直接做，和听程序的声音一样）：
//! 169 格是新的，每一格和同样样子的老工具那一格一样（[`added_in_068_6a`]）。
//! 第 4 步 8a 英雄联盟多了只读工具 `lol.card`（审查后只给插件的页面，和 `lol.history` 一样）：表里没有它的格子（[`added_in_068_8a`]）。
//! 第 4 步 8b-3 英雄联盟多了只读工具 `lol.shout_text`（一键喊话要喊的几行，只看不发，四条一键喊话自动化用它）：60 格是新的，每一格
//! 和同样只读、可信、没有副作用的 `lol.match` 那一格一样（[`added_in_068_8b3`]）。
//! 第 4 步 8d-2b 英雄联盟搬上插件桥：一格没变。`lol.shout` 照 0.2 清单不给自动化（`visible_to = ["companion", "external"]`），
//! 但照旧留在热键和程序用的目录里（`plugins::host::builtin::KEPT_FOR_OLD_HOTKEYS`：以前绑的热键照旧能按，程序里照旧调不了，
//! 审查后改的），48 格（热键两格、程序三格、「自动化」页三格）和以前一模一样。新的 `lol.control_get` / `lol.control_set` 只给
//! 页面，没有格子。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use kotone_core::known_games::KnownGame;
use kotone_core::permissions::GameRules;
use kotone_core::settings::Settings;

const SNAPSHOT: &str = "src/foundation/snapshots/059-permissions-before.json";

/// 默认允许的副作用（改之前 `kotone_agent::permissions::ALLOWED_EFFECTS` 的 30 种，照抄一份：快照的输入不跟代码走）。
const ALLOWED_LABELS: &[&str] = &[
    "creates-artifact",
    "registers-window-references",
    "releases-artifact",
    "creates-ocr-result",
    "mutates-chat-tracking",
    "captures-screen",
    "speaks-or-shows-text",
    "may-speak",
    "input",
    "records-run",
    "creates-reminder",
    "stops-automation",
    "cancels-download",
    "writes-automations",
    "focuses-window",
    "writes-memory",
    "spawns-session",
    "sends-session",
    "stops-session",
    "delegates-task",
    "stops-task",
    "listens-to-game-audio",
    "requests-credentials",
    "web-request",
    "runs-command",
    "writes-file",
    "browses-web",
    "plays-media",
    "shows-ui",
    "runs-confirmed-tools",
];

/// 默认要问的副作用（改之前 `ASK_EFFECTS` 的 28 种）。
const ASK_LABELS: &[&str] = &[
    "writes-settings",
    "writes-credentials",
    "deletes-credentials",
    "writes-profiles",
    "deletes-files",
    "deletes-history",
    "writes-files",
    "moves-files",
    "downloads-model",
    "writes-registry",
    "quits-application",
    "restarts-application",
    "shows-uac-prompt",
    "loads-local-model",
    "unloads-local-model",
    "may-register-hotkeys",
    "llm-request",
    "launches-program",
    "closes-program",
    "sends-game-input",
    "installs-driver",
    "writes-system-audio",
    "speaks-to-teammates",
    "writes-skills",
    "writes-soul",
    "controls-game-client",
    "third-party-action",
    "third-party-read",
];

/// 六种权限设置（第三到第六种是“这个工具”一条规则）。
const POLICIES: &[&str] = &["default", "readOnly", "allowAll", "deny", "ask", "allow"];

fn settings_with(policy: &str, tool: &str) -> Settings {
    use kotone_core::agent::{Mode, Rule};
    let mut settings = Settings::default();
    // 浏览器的工具也列进来（默认关着时她的清单里没有）
    settings.browser.enabled = true;
    let permissions = &mut settings.agent.permissions;
    match policy {
        "default" => {}
        "readOnly" => permissions.mode = Mode::ReadOnly,
        "allowAll" => permissions.mode = Mode::AllowAll,
        "deny" => {
            permissions.rules.insert(tool.into(), Rule::Deny);
        }
        "ask" => {
            permissions.rules.insert(tool.into(), Rule::Ask);
        }
        "allow" => {
            permissions.rules.insert(tool.into(), Rule::Allow);
        }
        other => panic!("{other}"),
    }
    settings
}

/// 写成一个词：允许 `allow`、先问 `ask:<原因>`、禁止 `deny:<原因>`；热键 / 程序 `run`、`confirm:<原因>`、`refused:<原因>`。
mod words {
    use kotone_core::permissions::{Decision, Standing};

    pub fn decision(d: &Decision) -> String {
        match d {
            Decision::Allow => "allow".into(),
            Decision::Ask { reason } => format!("ask:{reason}"),
            Decision::Deny { reason } => format!("deny:{reason}"),
        }
    }

    pub fn standing(d: &Standing) -> String {
        match d {
            Standing::Run => "run".into(),
            Standing::Confirm { reason } => format!("confirm:{reason}"),
            Standing::Refused { reason } => format!("refused:{reason}"),
        }
    }
}

// ---------- 现在怎么判：照权限表（ADR 059；改之前这几个函数照原来的代码写，生成了快照） ----------

use kotone_agent::catalog::ToolEntry;
use kotone_agent::permissions::{hotkey_standing, program_standing, request};
use kotone_core::catalog::Caller;
use kotone_core::permissions::{Decision, Request, Rule, Scope, Table};

fn table(settings: &Settings) -> Table {
    Table::with_companion(settings.agent.permissions.clone())
}

/// 她（`background`：后台的事）照权限表判这一次调用。
fn hers(settings: &Settings, entry: &ToolEntry, args: &Value, background: bool) -> String {
    let caller = Caller::Companion { background };
    words::decision(&table(settings).decide(&caller, &request(entry, args)))
}

/// 热键（玩家设下的）：确认过的是这个工具这时的副作用。
fn hotkey(settings: &Settings, entry: &ToolEntry, confirmed: bool) -> String {
    let effects: Vec<&str> = entry.side_effects.iter().map(String::as_str).collect();
    let confirmed = confirmed.then_some(effects.as_slice());
    words::standing(&hotkey_standing(
        &table(settings),
        entry,
        &json!({}),
        confirmed,
    ))
}

/// 程序里的 `tool()`：保存的自动化（确认过 / 没确认）、临时程序。
fn program(settings: &Settings, entry: &ToolEntry, confirmed: bool, saved: bool) -> String {
    let effects: Vec<&str> = entry.side_effects.iter().map(String::as_str).collect();
    let confirmed = confirmed.then_some(effects.as_slice());
    words::standing(&program_standing(&table(settings), entry, confirmed, saved))
}

/// 一个游戏的样子：认它的进程名（空 = 以前的“通用”游戏配置，匹配任何进程）和权限表里它的两个开关。快照的输入以前是游戏配置
/// （`kotone_core::profile`，ADR 069 第 4 期删了）：同样的 id、名字、进程名、两个开关，照以前游戏配置的认法（有进程名的先，
/// 再是“通用”）认，快照不变。
type Game = (KnownGame, GameRules);

fn find_game<'a>(games: &'a [Game], process: &str) -> Option<&'a Game> {
    games
        .iter()
        .find(|(g, _)| !g.process_names.is_empty() && g.matches(process))
        .or_else(|| games.iter().find(|(g, _)| g.process_names.is_empty()))
}

fn rules_of(games: &[Game]) -> Vec<(String, GameRules)> {
    games
        .iter()
        .map(|(g, rules)| (g.id.clone(), rules.clone()))
        .collect()
}

/// `game.act` 在某个游戏里：她这一步（照权限表 + 这个游戏的规则），和真按的时候（谁调都查，`computer::prepare`）。
fn game_act(settings: &Settings, entry: &ToolEntry, games: &[Game]) -> (String, String) {
    let game = find_game(games, "League of Legends.exe");
    let scope = game.map(|(g, _)| Scope::game(&g.id));
    let table = table(settings).import_games(&rules_of(games));
    let hers = table.decide(
        &Caller::companion(),
        &request(entry, &json!({})),
        scope.as_ref(),
    );
    // 真按的时候：外部 Agent 这一期不经表，只有游戏范围的禁止拦它（她那一行的禁止她这一步就拦了）
    let pressing = Request::named(kotone_core::permissions::GAME_ACT, &["sends-game-input"]);
    let run = match scope
        .as_ref()
        .map(|s| table.decide(&Caller::tool_service(), &pressing, Some(s)))
    {
        Some(Decision::Deny { reason }) => format!("deny:没有操作：{reason}"),
        _ => "ok".into(),
    };
    (words::decision(&hers), run)
}

/// 自动化程序对这个游戏按键（表里只有这几个游戏的规则；以前是游戏中心的 `game_tools::check_input`，ADR 069 第 4 期挪进
/// `foundation::computer`）。
fn automation_input(games: &[Game]) -> String {
    let table = Table::default().import_games(&rules_of(games));
    let known: Vec<KnownGame> = games.iter().map(|(g, _)| g.clone()).collect();
    let program = Caller::automation("program", kotone_core::catalog::Author::Player);
    match crate::foundation::computer::check_input_in(
        &table,
        &known,
        "League of Legends.exe",
        &program,
    ) {
        Ok(()) => "ok".into(),
        Err(e) => format!("err:{e}"),
    }
}

fn site(approved: &[&str], site: &str) -> String {
    let table = Table::default()
        .with_sites(approved.iter().map(|s| s.to_string()))
        .with_games(&[]);
    let request = Request::named(kotone_agent::browser::TOOL_OPEN, &["browses-web"]);
    match table.decide(
        &Caller::Companion { background: true },
        &request,
        Some(&Scope::site(site)),
    ) {
        Decision::Allow => "allow".into(),
        Decision::Ask { .. } => "not-allowed:ask".into(),
        other => format!("not-allowed:{}", words::decision(&other)),
    }
}

// ---------- 拼出整份 ----------

fn probe(name: &str, effects: &[&str]) -> ToolEntry {
    let catalog =
        kotone_core::catalog::CapabilityCatalog::new(vec![kotone_core::catalog::Capability::new(
            name,
            "探针",
            json!({"type": "object"}),
            effects,
            kotone_core::catalog::Route::ToolService,
        )])
        .unwrap();
    kotone_agent::catalog::Catalog::build(&catalog, &[], &[])
        .get(name)
        .cloned()
        .unwrap()
}

fn defaults() -> Value {
    let settings = Settings::default();
    let mut labels: BTreeSet<&str> = ALLOWED_LABELS.iter().chain(ASK_LABELS).copied().collect();
    labels.extend(
        kotone_core::catalog::capability::EFFECT_OF
            .iter()
            .map(|(l, _)| *l),
    );
    labels.insert("some-unknown-label");
    let mut out = serde_json::Map::new();
    for label in labels {
        let entry = probe("probe.tool", &[label]);
        out.insert(
            label.into(),
            json!(hers(&settings, &entry, &json!({}), false)),
        );
    }
    for (key, name, effects) in [
        ("no-effects", "probe.tool", &[][..]),
        (
            "name-ends-with-delete",
            "probe.delete",
            &["records-run"][..],
        ),
        ("name-ends-with-clear", "probe.clear", &[][..]),
    ] {
        let entry = probe(name, effects);
        out.insert(
            key.into(),
            json!(hers(&settings, &entry, &json!({}), false)),
        );
    }
    Value::Object(out)
}

fn tools() -> Value {
    let base = settings_with("default", "");
    let her = crate::companion::agent::her_catalog(
        &base,
        super::catalog::catalog(),
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&base),
    );
    let bindable = crate::foundation::hotkey_bind::catalog(&base);
    let names: BTreeSet<String> = her
        .entries()
        .iter()
        .chain(bindable.entries())
        .map(|e| e.name.clone())
        .collect();
    let mut out = serde_json::Map::new();
    for name in names {
        let mut per_policy = serde_json::Map::new();
        for policy in POLICIES {
            let settings = settings_with(policy, &name);
            let mut row = serde_json::Map::new();
            if let Some(entry) = her.get(&name) {
                row.insert(
                    "companion".into(),
                    json!(hers(&settings, entry, &json!({}), false)),
                );
                row.insert(
                    "background".into(),
                    json!(hers(&settings, entry, &json!({}), true)),
                );
                if name == "automation.run" {
                    for (key, args) in [
                        ("companionNewProgram", json!({"source": "say('hi')"})),
                        ("companionSavedProgram", json!({"id": "a-1"})),
                    ] {
                        row.insert(key.into(), json!(hers(&settings, entry, &args, false)));
                    }
                }
            }
            if let Some(entry) = bindable.get(&name).filter(|e| e.bindable()) {
                row.insert("hotkey".into(), json!(hotkey(&settings, entry, false)));
                row.insert(
                    "hotkeyConfirmed".into(),
                    json!(hotkey(&settings, entry, true)),
                );
                row.insert(
                    "saved".into(),
                    json!(program(&settings, entry, false, true)),
                );
                row.insert(
                    "savedConfirmed".into(),
                    json!(program(&settings, entry, true, true)),
                );
                row.insert(
                    "adhoc".into(),
                    json!(program(&settings, entry, false, false)),
                );
                // 「自动化」页“会调用：…”那一行（含玩家看到的原因）
                let rules = crate::automation::ToolRules::of(settings.clone());
                let effects: BTreeMap<String, Vec<String>> =
                    BTreeMap::from([(name.clone(), entry.side_effects.clone())]);
                row.insert(
                    "page".into(),
                    json!({
                        "saved": format!("{:?}", rules.state(&name, Some(&BTreeMap::new()))),
                        "savedConfirmed": format!("{:?}", rules.state(&name, Some(&effects))),
                        "adhoc": format!("{:?}", rules.state(&name, None)),
                    }),
                );
            }
            per_policy.insert((*policy).into(), Value::Object(row));
        }
        out.insert(name, Value::Object(per_policy));
    }
    Value::Object(out)
}

fn games() -> Value {
    let base = settings_with("default", "");
    let her = crate::companion::agent::her_catalog(
        &base,
        super::catalog::catalog(),
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&base),
    );
    let entry = her.get("game.act").expect("她有 game.act");
    let generic = || -> Game {
        (
            KnownGame {
                id: kotone_core::known_games::NO_GAME_ID.into(),
                name: kotone_core::known_games::NO_GAME_NAME.into(),
                ..KnownGame::default()
            },
            GameRules {
                name: kotone_core::known_games::NO_GAME_NAME.into(),
                automation_input: true,
                act: Rule::Ask,
            },
        )
    };
    let mut variants: Vec<(String, Vec<Game>)> = vec![("noProfile".into(), vec![generic()])];
    for input in [true, false] {
        for (word, act) in [
            ("ask", Rule::Ask),
            ("allow", Rule::Allow),
            ("deny", Rule::Deny),
        ] {
            let lol = (
                KnownGame {
                    id: "lol".into(),
                    name: "League of Legends".into(),
                    process_names: vec!["League of Legends.exe".into()],
                    ..KnownGame::default()
                },
                GameRules {
                    name: "League of Legends".into(),
                    automation_input: input,
                    act,
                },
            );
            variants.push((format!("input={input},act={word}"), vec![lol, generic()]));
        }
    }
    let mut out = serde_json::Map::new();
    for (key, profiles) in variants {
        let mut per_policy = serde_json::Map::new();
        for policy in POLICIES {
            let settings = settings_with(policy, "game.act");
            let (hers, run) = game_act(&settings, entry, &profiles);
            per_policy.insert((*policy).into(), json!({"companion": hers, "run": run}));
        }
        per_policy.insert("automationInput".into(), json!(automation_input(&profiles)));
        out.insert(key, Value::Object(per_policy));
    }
    Value::Object(out)
}

fn sites() -> Value {
    let approved = ["music.163.com", "cn.bing.com"];
    let mut out = serde_json::Map::new();
    for case in [
        "music.163.com",
        "y.music.163.com",
        "www.music.163.com",
        "163.com",
        "cn.bing.com",
        "bing.com",
        "example.com",
    ] {
        out.insert(case.into(), json!(site(&approved, case)));
    }
    out.insert("nothingApproved".into(), json!(site(&[], "music.163.com")));
    Value::Object(out)
}

fn now() -> Value {
    json!({
        "defaults": defaults(),
        "tools": tools(),
        "games": games(),
        "sites": sites(),
        // 外部 Agent 这一期不经权限表（工具服务不判，第 2 期接上）
        "external": "unchecked",
    })
}

/// 从“先问 / 要确认”变成“允许 / 直接跑”：ADR 059 风险一节说这算失败。
fn loosened(before: &str, after: &str) -> bool {
    let asked = |w: &str| w.starts_with("ask:") || w.starts_with("confirm:");
    let let_through = |w: &str| w == "allow" || w == "run" || w == "ok";
    asked(before) && let_through(after)
}

/// `games/<游戏配置>/<权限设置>/companion` 从先问 / 允许变成禁止，而改之前这一格真按的时候（`run`）就是同一个原因的禁止：
/// 不是放宽，是早一步拒（不再弹一张点了也做不成的确认卡片）。
fn refused_up_front(old: &BTreeMap<String, String>, key: &str, now: &str) -> bool {
    let Some(prefix) = key
        .strip_prefix("/games/")
        .and_then(|k| k.strip_suffix("/companion"))
    else {
        return false;
    };
    let Some(reason) = now.strip_prefix("deny:") else {
        return false;
    };
    old.get(&format!("/games/{prefix}/run")).map(String::as_str)
        == Some(format!("deny:没有操作：{reason}").as_str())
}

/// ADR 060 第 3 期有意的变化：程序里 `tool("game.act")` 不再一律拒（“会往游戏里打字或按键，程序里不能调”），改成照权限表判
/// ——自动化借她那一行：她那一行先问（默认、这个工具先问）→ 保存的自动化要确认、确认过的跑、临时程序不能调；她那一行允许
/// （这个工具允许、全部允许）→ 跑；禁止、只读模式 → 拒。只认 `game.act` 程序那几格（`saved` / `savedConfirmed` / `adhoc` 和
/// 「自动化」页那三格）从旧的拒绝变成下面写明的值；别的往游戏里打字按键的工具一格不变。返回 `key` 现在应该是什么。
fn opened_in_060_3(key: &str, was: &str) -> Option<String> {
    let rest = key.strip_prefix("/tools/game.act/")?;
    let (policy, cell) = rest.split_once('/')?;
    let old_refusal =
        "game.act 会往游戏里打字或按键，程序里不能调：用程序自己的 chat() / key() / click()";
    let page = cell.strip_prefix("page/");
    let expected_was = match page {
        Some(_) => format!("Blocked(\"{old_refusal}\")"),
        None => format!("refused:{old_refusal}"),
    };
    if was != expected_was {
        return None;
    }
    let adhoc = "：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许";
    let asked = |reason: &str| match cell {
        "saved" => format!("confirm:{reason}"),
        "savedConfirmed" => "run".into(),
        "adhoc" => format!("refused:{reason}{adhoc}"),
        "page/saved" => format!("Confirm(\"{reason}\")"),
        "page/savedConfirmed" => "Ready".into(),
        "page/adhoc" => format!("Blocked(\"{reason}{adhoc}\")"),
        other => panic!("{other}"),
    };
    let refused = |reason: &str| match page {
        Some(_) => format!("Blocked(\"{reason}：去「设置 → 权限」里改\")"),
        None => format!("refused:{reason}"),
    };
    Some(match policy {
        "default" => asked("会在游戏里操作鼠标键盘"),
        "ask" => asked("用户设置为每次询问"),
        "allow" | "allowAll" if page.is_some() => "Ready".into(),
        "allow" | "allowAll" => "run".into(),
        "deny" => refused("用户设置为禁止"),
        "readOnly" => refused("当前是只读模式"),
        other => panic!("{other}"),
    })
}

/// 读游戏聊天现在和以前的名字（ADR 061 第 4 期）。
const READ_NOW: &str = "/tools/game_chat.read/";
const READ_BEFORE: &str = "/tools/companion.read_chat/";
/// 第 4 步 4a（ADR 068）：网易云音乐搬上插件桥，放歌的 `music` 改名 `music.player`（`kotone_core::upgrade::RENAMED_TOOLS`），
/// 每一格和以前一样：照旧名比。
const MUSIC_NOW: &str = "/tools/music.player/";
const MUSIC_BEFORE: &str = "/tools/music/";
/// 第 4 步 6c（ADR 071 第 3 期）：她的 `voice.listen.start` 改名地基的 `hearing.listen_app`（`kotone_core::upgrade::RENAMED_TOOLS`），
/// 每一格和以前一样（只给她、不能绑热键，副作用一样）：照旧名比（格子里写着名字的也换回旧名）。
const LISTEN_NOW: &str = "/tools/hearing.listen_app/";
const LISTEN_BEFORE: &str = "/tools/voice.listen.start/";

/// 第 4 步 6c 删了的格子：她的 `voice.listen.stop`（并进 `hearing.listen_app` 的 `stop = true`，`REMOVED_TOOLS`）的每一格；旧的
/// `interpreter.show` 剩下的格子（热键、程序、「自动化」页；她那两格 6b 就没了，[`moved_in_068_6b`]），ADR 071 第 3 期“删掉的”。
const REMOVED_IN_068_6C: &[&str] = &["/tools/voice.listen.stop/", "/tools/interpreter.show/"];

/// ADR 061 第 4 期有意的变化：读游戏聊天（以前的 `companion.read_chat`）自动化也能用（影响只读）——程序里不再一律拒（“结果是
/// 别人写的字，调了也白调”），照权限表判：她那一行（默认、允许、全部允许、只读模式）允许 → 跑；先问 → 保存的自动化要确认、
/// 确认过的跑、临时程序不能调；禁止 → 拒。只认它程序那几格（`saved` / `savedConfirmed` / `adhoc` 和「自动化」页那三格）。
/// 返回 `key` 现在应该是什么。
fn opened_in_061_4(key: &str, was: &str) -> Option<String> {
    let rest = key.strip_prefix(READ_BEFORE)?;
    let (policy, cell) = rest.split_once('/')?;
    let old_refusal =
        "companion.read_chat 的结果是别人写的字，程序拿不到（只回 status），调了也白调";
    let page = cell.strip_prefix("page/");
    let expected_was = match page {
        Some(_) => format!("Blocked(\"{old_refusal}\")"),
        None => format!("refused:{old_refusal}"),
    };
    if was != expected_was {
        return None;
    }
    let adhoc = "：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许";
    let run = || match page {
        Some(_) => "Ready".to_string(),
        None => "run".to_string(),
    };
    Some(match (policy, cell) {
        ("default" | "allow" | "allowAll" | "readOnly", _) => run(),
        ("ask", "saved") => "confirm:用户设置为每次询问".into(),
        ("ask", "savedConfirmed") => "run".into(),
        ("ask", "adhoc") => format!("refused:用户设置为每次询问{adhoc}"),
        ("ask", "page/saved") => "Confirm(\"用户设置为每次询问\")".into(),
        ("ask", "page/savedConfirmed") => "Ready".into(),
        ("ask", "page/adhoc") => format!("Blocked(\"用户设置为每次询问{adhoc}\")"),
        ("deny", _) if page.is_some() => {
            "Blocked(\"用户设置为禁止：去「设置 → 权限」里改\")".into()
        }
        ("deny", _) => "refused:用户设置为禁止".into(),
        (other, cell) => panic!("{other} {cell}"),
    })
}

/// ADR 074 第 2 期新加的屏幕标注那几格：和弹幕同一格的决定一样（同属输出第一档；`overlay.clear` 不算“会删除数据”）。返回
/// 弹幕那一格的决定（不是这两条的格子返回 None）。
fn added_in_074_2(new: &BTreeMap<String, String>, key: &str) -> Option<String> {
    let rest = [
        kotone_core::catalog::output::OVERLAY_DRAW,
        kotone_core::catalog::output::OVERLAY_CLEAR,
    ]
    .iter()
    .find_map(|name| key.strip_prefix(&format!("/tools/{name}/")))?;
    new.get(&format!("/tools/danmaku/{rest}")).cloned()
}

/// ADR 067 第 2 期新加的 `automation.set_params`（改插件带的自动化的参数）那几格：和 `automation.save` 同一格的决定一样（同一个副作用
/// 标记 `writes-automations`，影响“动本机”，照权限表）。返回 `automation.save` 那一格的决定（不是它的格子返回 None）。
fn added_in_067_2(new: &BTreeMap<String, String>, key: &str) -> Option<String> {
    let name = kotone_core::catalog::host::TOOL_AUTOMATION_SET_PARAMS;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    let save = kotone_core::catalog::host::TOOL_AUTOMATION_SAVE;
    new.get(&format!("/tools/{save}/{rest}"))
        .map(|decision| decision.replace(save, name))
}

/// ADR 073 第 2 期新加的配置目录四个能力和 `output.recent` 那几格，加上新的副作用标记 `writes-config` 默认那一格（ADR 073
/// “玩家定的”第一条：她默认允许，必出回执）。每一格和一个同样样子的老工具同一格一样（名字换掉）：
/// - `config.search` / `config.diff`：只读、没有副作用，和 `settings.describe` 一样；
/// - `config.set` / `config.revert`：一个默认允许的“动本机”副作用（`writes-config`），和 `game.focus`（`focuses-window`）一样——
///   她默认直接做、只读模式拒、玩家设成先问 / 禁止照常生效；
/// - `output.recent`：只读、结果是别人写的字（不可信），和 `chat.track.read` 一样（程序里调不了）。
///
/// 返回那一格应该是什么（不是这几条的格子返回 None）。
fn added_in_073_2(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    use kotone_core::catalog::host as h;
    if key == format!("/defaults/{}", h::WRITES_CONFIG) {
        return Some("allow".into());
    }
    let (name, like) = [
        (h::TOOL_CONFIG_SEARCH, h::TOOL_SETTINGS_DESCRIBE),
        (h::TOOL_CONFIG_DIFF, h::TOOL_SETTINGS_DESCRIBE),
        (h::TOOL_CONFIG_SET, "game.focus"),
        (h::TOOL_CONFIG_REVERT, "game.focus"),
        (h::TOOL_OUTPUT_RECENT, "chat.track.read"),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    like_cell(old, new, &format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// ADR 075 第 1 期新加的 `state.get` / `state.schema`（读共享世界状态表）那几格：都只读、没有副作用、不标不可信，和
/// `kotone.state` 同一个设置、同一个调用方的那一格一样（名字换掉）。`state.schema` 不给自动化（程序里调不了、不能绑热键），只有
/// 她和后台的事那几格。返回那一格应该是什么（不是这两条的格子返回 None）。
fn added_in_075_1(new: &BTreeMap<String, String>, key: &str) -> Option<String> {
    use kotone_core::catalog::state;
    let name = [state::GET, state::SCHEMA]
        .into_iter()
        .find(|name| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    new.get(&format!("/tools/{}/{rest}", state::NAME))
        .map(|decision| decision.replace(state::NAME, name))
}

/// ADR 069 第 1 期游戏库（`plugins::host::builtin`）的六个工具那几格（第 1d 期以前只给自动化：热键、程序、「自动化」页那几格，
/// 没有她、后台的事）：副作用标记和本体同类的工具一样，所以每一格和它同一个设置、同一个调用方的那一格一样（名字换掉）——开游戏、去更新和 `game.launch` 一样（默认先问），关游戏和 `game.close` 一样，
/// 切前台和 `game.focus` 一样，找游戏和 `game.installed` 一样，在玩什么和 `game.state` 一样（只读）。返回那一格应该是什么
/// （不是这几条的格子返回 None）。
fn added_in_069_1(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    let (name, like) = [
        ("game-library.find", "game.installed"),
        ("game-library.launch", "game.launch"),
        ("game-library.update", "game.launch"),
        ("game-library.close", "game.close"),
        ("game-library.focus", "game.focus"),
        ("game-library.state", "game.state"),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    like_cell(old, new, &format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// ADR 069 第 2 期游戏库多的两个工具那几格（同样只给自动化）：导出游戏（只读）和本体列游戏配置的 `profiles.list` 一样，导入游戏
/// （改游戏库，副作用标记 `writes-profiles`）和本体存游戏配置的 `profiles.save` 一样；第 2 期下半的切频道（改这个游戏选的频道，
/// 也标 `writes-profiles`）也和 `profiles.save` 一样。返回那一格应该是什么（不是这几条的格子返回 None）。
fn added_in_069_2(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    let (name, like) = [
        ("game-library.export", "profiles.list"),
        ("game-library.import", "profiles.save"),
        ("game-library.channel.next", "profiles.save"),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    like_cell(old, new, &format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// ADR 069 第 3 期（第 1d 期）：对局复盘成了游戏库自带的自动化。`game.recap` 删了（它的格子都没有了，[`REMOVED_IN_069_3`]）；
/// 她多了 `memory.match_log`（读一段时间的记录，只给她，主会话也拿）：只读、没有副作用，每一格和她读技能的 `skill.view`（同样只给
/// 她、没有副作用）那一格一样；多了 `companion.activity`（一段时间里有几条记录，只数条数）：只读、不对外，每一格和她的连接状态
/// `companion.status`（同一块、同样只读）那一格一样。返回那一格应该是什么（不是这两条的格子返回 None）。
fn added_in_069_3(new: &BTreeMap<String, String>, key: &str) -> Option<String> {
    let (name, like) = [
        (kotone_agent::match_log::TOOL_MATCH_LOG, "skill.view"),
        (
            kotone_core::catalog::host::companion::TOOL_COMPANION_ACTIVITY,
            "companion.status",
        ),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    new.get(&format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// ADR 069 第 3 期删掉的工具（ADR 069“对局复盘……成了游戏库自带的自动化”）：快照里它的格子现在都没有了。
const REMOVED_IN_069_3: &str = "/tools/game.recap/";

/// ADR 069 第 4 期下半删掉的本体工具（游戏中心的 `game.*`、游戏配置的 `profiles.*`，游戏库插件的工具接替）：快照里它们的格子
/// 现在都没有了。
const REMOVED_IN_069_4: [&str; 9] = [
    "/tools/game.list/",
    "/tools/game.focus/",
    "/tools/game.launch/",
    "/tools/game.close/",
    "/tools/game.installed/",
    "/tools/game.state/",
    "/tools/profiles.list/",
    "/tools/profiles.save/",
    "/tools/profiles.delete/",
];

/// ADR 070 第 1 期删掉的本体工具（识别记录的 `history.*`、文字处理的 `postprocess.*`，语音输入插件的工具接替）：快照里它们的
/// 格子现在都没有了。
const REMOVED_IN_070_1: [&str; 5] = [
    "/tools/history.list/",
    "/tools/history.delete/",
    "/tools/history.clear/",
    "/tools/postprocess.processors/",
    "/tools/postprocess.test/",
];

/// ADR 070 第 1 期：语音输入插件（走插件桥的内置插件）的十个工具进了她的清单、热键和程序能绑的清单。每一格和它接替的本体工具
/// 那一格一样（照快照）：看、删识别记录和 `history.list` / `delete` / `clear` 一样（删的默认先问）；`status` 和
/// `postprocess.processors`、`try` 和 `postprocess.test` 一样；单做一步的屏蔽词、润色、翻译和 `postprocess.test` 一样（只读、
/// 没有副作用标记；润色、翻译和以前的试跑一样会把文字发给伙伴的连接，默认直接做）。处理一句、记下发没发出去往自己的识别记录里
/// 写一条（`records-run`，动本机、默认直接做）：和同样只带一个默认允许的动本机标记的切前台（`game.focus`，`focuses-window`）
/// 那一格一样。返回那一格应该是什么（不是这几条的格子返回 None）。
fn added_in_070_1(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    let (name, like) = [
        ("voice-input.records.delete", "history.delete"),
        ("voice-input.records.clear", "history.clear"),
        ("voice-input.records", "history.list"),
        ("voice-input.status", "postprocess.processors"),
        ("voice-input.try", "postprocess.test"),
        ("voice-input.filter", "postprocess.test"),
        ("voice-input.polish", "postprocess.test"),
        ("voice-input.translate", "postprocess.test"),
        ("voice-input.process", "game.focus"),
        ("voice-input.mark", "game.focus"),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    like_cell(old, new, &format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// 阶段 3B：语音输入新增 `voice-input.send`（同 `game_chat.send`，只给她和后台，12 格）、
/// `voice-input.channel.next`（同 `game-library.channel.next`，60 格）、
/// `voice-input.channel.current`（同 `voice-input.status`，60 格）。
/// `voice-input.profiles.*` 只给页面，没有格子。
fn added_in_3b(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    let (name, like) = [
        ("voice-input.send", "game_chat.send"),
        ("voice-input.channel.next", "game-library.channel.next"),
        ("voice-input.channel.current", "postprocess.processors"),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    like_cell(old, new, &format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// ADR 070 第 2 期：语音输入的重发（`voice-input.resend`，替玩家往游戏聊天里打字，标记 `input`）每一格和地基的
/// `game_chat.send` 那一格一样（她、后台的事两格；程序里没有）；地基的切频道（`game_chat.channel_next`，只给程序，改游戏库里选的
/// 频道）每一格和游戏库的 `game-library.channel.next`（同样 `writes-profiles`）那一格一样（热键两格、程序三格、「自动化」页三格；
/// 她、后台的事没有）。返回那一格应该是什么（不是这两条的格子返回 None）。
fn added_in_070_2(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    let (name, like) = [
        ("voice-input.resend", "game_chat.send"),
        ("game_chat.channel_next", "game-library.channel.next"),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    if name == "game_chat.channel_next"
        && (rest.ends_with("/companion") || rest.ends_with("/background"))
    {
        return None;
    }
    like_cell(old, new, &format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// 第 4 步 3b（ADR 068）：地基的入口“说到游戏语音里”（`game_voice.say`）开了出口，进了她的清单、热键和程序能绑的清单（以前
/// 她、热键、程序调的是游戏语音插件的 `voice_chat.say`，插件的工具不在这份快照里）：60 格是新的。它只带一个默认要问的标记
/// `speaks-to-teammates`，每一格和同样只带一个默认要问的标记的开机自启（`autostart.set`，`writes-system-settings`）那一格一样，
/// 原因换成它自己的（“会用麦克风对游戏里的队友说话”，和以前 `voice_chat.say` 一样）：默认她和后台先问、热键和保存的程序要玩家
/// 确认、临时程序调不了。返回那一格应该是什么（不是它的格子返回 None）。
fn added_in_068_3b(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    let name = kotone_core::catalog::output::GAME_VOICE;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    like_cell(old, new, &format!("/tools/autostart.set/{rest}"))
        .map(|decision| decision.replace("会修改开机自启", "会用麦克风对游戏里的队友说话"))
}

/// 第 4 步 6a（ADR 068 / 071）：同传搬上插件桥，她多了“听”的六个，加上新的副作用标记 `listens-to-microphone` 默认那一格（ADR 056
/// “读麦克风算只读，不另加限制，但‘谁在听’一定显示在悬浮窗上”：和听程序的声音 `listens-to-game-audio` 一样默认直接做；审查后
/// 从“先问”改的）。每一格和一个同样样子的老工具同一格一样（名字换掉）：
/// - `interpreter.speaker.start` / `interpreter.mic.start`：只给她、标一个默认直接做、影响算对外的听的标记，和她自己听某个程序的
///   `voice.listen.start` 一样；
/// - `interpreter.speaker.read` / `mic.read`：只给她、只读、没有副作用，和她读技能的 `skill.view` 一样（读到的不可信不影响她那
///   两格）；
/// - `interpreter.stop`、`interpreter.status`：只读、没有副作用、也给自动化（停：玩家能写“游戏关了就停同传”，审查后加的），和
///   `kotone.state` 一样。
///
/// `interpreter.show` 的格子和以前一样；页面的三个按钮（以前也不在她的清单、能绑的清单里）没有格子。返回那一格应该是什么（不是
/// 这几条的格子返回 None）。
fn added_in_068_6a(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    use kotone_plugin_interpreter as interpreter;
    if key == "/defaults/listens-to-microphone" {
        return Some(old["/defaults/listens-to-game-audio"].clone());
    }
    let (name, like) = [
        (interpreter::TOOL_SPEAKER_START, "voice.listen.start"),
        (interpreter::TOOL_MIC_START, "voice.listen.start"),
        (interpreter::TOOL_SPEAKER_READ, "skill.view"),
        (interpreter::TOOL_MIC_READ, "skill.view"),
        (interpreter::TOOL_STOP, kotone_core::catalog::state::NAME),
        (interpreter::TOOL_STATUS, kotone_core::catalog::state::NAME),
    ]
    .into_iter()
    .find(|(name, _)| key.starts_with(&format!("/tools/{name}/")))?;
    let rest = key.strip_prefix(&format!("/tools/{name}/"))?;
    like_cell(old, new, &format!("/tools/{like}/{rest}"))
        .map(|decision| decision.replace(like, name))
}

/// 第 4 步 6b（ADR 071 第 2 期）：她（主会话、后台的事那两格）不再拿 `interpreter.show`（技能教她用地基的 `card` 原地更新
/// “这局的同传”），拿到了 `card`（只给后台的事；目录里本来有，以前只给外部 Agent、程序）。`card` 她那两格每一格和以前
/// `interpreter.show` 同一格一样（同样是给玩家看一句的输出）。是她那两格的 `interpreter.show`（`true`）。
fn moved_in_068_6b(key: &str) -> bool {
    key.starts_with("/tools/interpreter.show/")
        && (key.ends_with("/companion") || key.ends_with("/background"))
}

/// [`moved_in_068_6b`]：`card` 她那两格应该是什么（不是这几格返回 None）。
fn added_in_068_6b(old: &BTreeMap<String, String>, key: &str) -> Option<String> {
    let rest = key.strip_prefix("/tools/card/")?;
    if !(rest.ends_with("/companion") || rest.ends_with("/background")) {
        return None;
    }
    old.get(&format!("/tools/interpreter.show/{rest}")).cloned()
}

/// 第 4 步 8a（ADR 068）英雄联盟多的只读工具 `lol.card`（四张大卡片的数据，按 key 取）：审查后只给插件的页面（`app_only`，和
/// `lol.history` 一样）——她、后台的事、热键、程序、「自动化」页都调不到，所以这张表里没有它的格子。`key` 是它的格子就失败。
fn added_in_068_8a(key: &str) {
    for page_only in ["lol.card", "lol.history"] {
        assert!(
            !key.starts_with(&format!("/tools/{page_only}/")),
            "{key}：{page_only} 只给插件的页面，表里不该有格子"
        );
    }
}

/// 第 4 步 8b-3（ADR 068）英雄联盟多的只读工具 `lol.shout_text`（一键喊话要喊的几行，只看不发）：她、后台的事、热键、程序、
/// 「自动化」页每一格都和 `lol.match`（同一个插件、只读、可信、没有副作用）同一格一样（原因里有工具名的换掉）。不是它的格子返回 None。
fn added_in_068_8b3(new: &BTreeMap<String, String>, key: &str) -> Option<String> {
    const TEXT: &str = "lol.shout_text";
    let rest = key.strip_prefix(&format!("/tools/{TEXT}/"))?;
    new.get(&format!("/tools/lol.match/{rest}"))
        .map(|decision| decision.replace("lol.match", TEXT))
}

/// 拿来比的那个老工具同一格现在的决定；老工具 ADR 069 第 4 期删了（[`REMOVED_IN_069_4`]）的，照快照里它那一格。
fn like_cell(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    new.get(key).or_else(|| old.get(key)).cloned()
}

fn flatten(prefix: &str, value: &Value, out: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                flatten(&format!("{prefix}/{k}"), v, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        other => {
            out.insert(prefix.to_string(), other.to_string());
        }
    }
}

#[test]
fn every_caller_and_tool_decides_as_before_the_table() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT);
    let current = now();
    if !path.exists() && std::env::var("KOTONE_WRITE_PERMISSIONS_SNAPSHOT").as_deref() == Ok("1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&current).unwrap() + "\n",
        )
        .unwrap();
        panic!("快照写好了（{}），检查后提交，再跑一次", path.display());
    }
    let before: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("快照文件在仓库里")).unwrap();
    let (mut old, mut new) = (BTreeMap::new(), BTreeMap::new());
    flatten("", &before, &mut old);
    flatten("", &current, &mut new);
    // ADR 061 第 4 期：companion.read_chat 改名 game_chat.read（`kotone_core::upgrade::RENAMED_TOOLS`）：照旧名比
    let new: BTreeMap<String, String> = new
        .into_iter()
        .map(|(key, value)| match key.strip_prefix(READ_NOW) {
            Some(rest) => (format!("{READ_BEFORE}{rest}"), value),
            None => (key, value),
        })
        .map(|(key, value)| match key.strip_prefix(MUSIC_NOW) {
            Some(rest) => (format!("{MUSIC_BEFORE}{rest}"), value),
            None => (key, value),
        })
        .map(|(key, value)| match key.strip_prefix(LISTEN_NOW) {
            Some(rest) => (
                format!("{LISTEN_BEFORE}{rest}"),
                value.replace(kotone_core::listen_app::LISTEN_APP, "voice.listen.start"),
            ),
            None => (key, value),
        })
        .collect();
    assert!(
        new.keys().any(|k| k.starts_with(LISTEN_BEFORE)),
        "听某个程序在（照旧名比）"
    );
    assert!(
        new.keys().any(|k| k.starts_with(MUSIC_BEFORE)),
        "放歌在（照旧名比）"
    );
    assert!(old.len() > 3000, "快照不该这么小：{}", old.len());
    let mut loosened_rows = Vec::new();
    let mut changed = Vec::new();
    let mut tightened = Vec::new();
    let mut opened = Vec::new();
    let mut read_opened = Vec::new();
    // ADR 059 第 3 期：权限页挪到「设置 → 权限」，指去改的地方跟着改了写法（「自动化」页、热键上的，按游戏的两个开关的拒绝
    // 原因）——每一格的判断没变：先把改之前的写法换成现在的再比
    let moved = |text: &str| {
        text.replace("去她的「权限」里改", "去「设置 → 权限」里改")
            .replace("（可以在「游戏适配」里打开）", "（去「设置 → 权限」里改）")
            .replace("（可以在「游戏列表」里改）", "（去「设置 → 权限」里改）")
    };
    let mut relabelled = 0;
    let old: BTreeMap<String, String> = old
        .into_iter()
        .map(|(key, was)| {
            let now = moved(&was);
            if now != was {
                relabelled += 1;
            }
            (key, now)
        })
        .collect();
    let mut recap_removed = 0;
    let mut hub_removed = 0;
    let mut voice_input_removed = 0;
    let (mut show_moved, mut card_added) = (0, 0);
    let mut removed_6c = BTreeMap::<&str, usize>::new();
    for (key, was) in &old {
        let now = new.get(key).map(String::as_str).unwrap_or("<没有了>");
        if let Some(prefix) = REMOVED_IN_068_6C
            .iter()
            .find(|p| key.starts_with(*p) && !moved_in_068_6b(key))
        {
            assert_eq!(now, "<没有了>", "{key}：第 4 步 6c 删了");
            *removed_6c.entry(prefix).or_default() += 1;
            continue;
        }
        if moved_in_068_6b(key) {
            assert_eq!(
                now, "<没有了>",
                "{key}：第 4 步 6b 她不拿 interpreter.show 了"
            );
            show_moved += 1;
            continue;
        }
        if key.starts_with(REMOVED_IN_069_3) {
            assert_eq!(now, "<没有了>", "{key}：game.recap 删了");
            recap_removed += 1;
            continue;
        }
        if REMOVED_IN_069_4.iter().any(|p| key.starts_with(p)) {
            assert_eq!(now, "<没有了>", "{key}：ADR 069 第 4 期删了");
            hub_removed += 1;
            continue;
        }
        if REMOVED_IN_070_1.iter().any(|p| key.starts_with(p)) {
            assert_eq!(now, "<没有了>", "{key}：ADR 070 第 1 期删了");
            voice_input_removed += 1;
            continue;
        }
        if was != now {
            if loosened(was, now) {
                loosened_rows.push(format!("{key}: {was} → {now}"));
            }
            if refused_up_front(&old, key, now) {
                tightened.push(key.clone());
                continue;
            }
            if let Some(expected) = opened_in_060_3(key, was) {
                assert_eq!(now, expected, "{key}：ADR 060 第 3 期写明的变化");
                opened.push(key.clone());
                continue;
            }
            if let Some(expected) = opened_in_061_4(key, was) {
                assert_eq!(now, expected, "{key}：ADR 061 第 4 期写明的变化");
                read_opened.push(key.clone());
                continue;
            }
            changed.push(format!("{key}: {was} → {now}"));
        }
    }
    assert!(relabelled > 0, "指去改的地方换了写法");
    // 唯一的变化：游戏配置说不行的（“允许自动化输入”关了、“让她操作”不许），她这一步就照权限表拒，不再先问（或先放行）
    // 再在真按的时候拒——结果一样是没做、原因一样（ADR 059：范围里的规则也在 decide 里）。
    assert_eq!(tightened.len(), 16, "{tightened:#?}");
    let was = |prefix: &str| {
        tightened
            .iter()
            .filter(|k| old[k.as_str()].starts_with(prefix))
            .count()
    };
    assert_eq!(
        (was("ask:"), was("allow")),
        (8, 8),
        "8 格先问 → 禁止、8 格允许 → 禁止：{tightened:#?}"
    );
    // ADR 060 第 3 期：game.act 程序那几格（6 种权限设置 × 程序 3 格 + 「自动化」页 3 格）全部照写明的变了，别的一格没动；
    // 其中没有一格是从“先问 / 要确认”变来的（以前全是拒），默认和“先问”那两种设置下是“要确认”，不是直接跑
    assert_eq!(opened.len(), 36, "{opened:#?}");
    for key in ["/tools/game.act/default/saved", "/tools/game.act/ask/saved"] {
        assert!(new[key].starts_with("confirm:"), "{key}: {}", new[key]);
    }
    // ADR 061 第 4 期：读游戏聊天程序那几格（6 种权限设置 × 程序 3 格 + 「自动化」页 3 格）照写明的变了，别的一格没动
    assert_eq!(read_opened.len(), 36, "{read_opened:#?}");
    let mut drawing = 0;
    let mut set_params = 0;
    let mut config_tools = 0;
    let (mut state_get, mut state_schema) = (0, 0);
    let mut game_library = 0;
    let mut game_library_2 = 0;
    let (mut match_log, mut activity) = (0, 0);
    let mut voice_input = 0;
    let (mut resend, mut channel_next) = (0, 0);
    let (mut send_3b, mut channel_next_3b, mut channel_current_3b) = (0, 0, 0);
    let mut game_voice = 0;
    let mut interpreter_6a = BTreeMap::<String, usize>::new();
    let mut shout_text = 0;
    for key in new.keys().filter(|k| !old.contains_key(*k)) {
        added_in_068_8a(key);
        if let Some(like) = added_in_068_8b3(&new, key) {
            assert_eq!(new[key], like, "{key}：和 lol.match 那一格一样");
            shout_text += 1;
            continue;
        }
        if let Some(like) = added_in_068_6b(&old, key) {
            assert_eq!(new[key], like, "{key}：第 4 步 6b 写明的样子");
            card_added += 1;
            continue;
        }
        if let Some(like) = added_in_068_6a(&old, &new, key) {
            assert_eq!(new[key], like, "{key}：第 4 步 6a 写明的样子");
            let tool = key.split('/').nth(2).unwrap_or("").to_string();
            *interpreter_6a.entry(tool).or_default() += 1;
            continue;
        }
        if let Some(like) = added_in_068_3b(&old, &new, key) {
            assert_eq!(new[key], like, "{key}：第 4 步 3b 写明的样子");
            game_voice += 1;
            continue;
        }
        if let Some(like) = added_in_3b(&old, &new, key) {
            assert_eq!(new[key], like, "{key}：阶段 3B 写明的样子");
            if key.starts_with("/tools/voice-input.send/") {
                send_3b += 1;
            } else if key.starts_with("/tools/voice-input.channel.next/") {
                channel_next_3b += 1;
            } else {
                channel_current_3b += 1;
            }
            continue;
        }
        if let Some(like) = added_in_070_2(&old, &new, key) {
            assert_eq!(new[key], like, "{key}：ADR 070 第 2 期写明的样子");
            if key.starts_with("/tools/voice-input.resend/") {
                resend += 1;
            } else {
                channel_next += 1;
            }
            continue;
        }
        if let Some(like) = added_in_070_1(&old, &new, key) {
            assert_eq!(new[key], like, "{key}：和它接替的本体工具那一格一样");
            voice_input += 1;
            continue;
        }
        if let Some(like) = added_in_069_3(&new, key) {
            assert_eq!(new[key], like, "{key}：ADR 069 第 3 期写明的样子");
            if key.starts_with(&format!(
                "/tools/{}/",
                kotone_agent::match_log::TOOL_MATCH_LOG
            )) {
                match_log += 1;
            } else {
                activity += 1;
            }
            continue;
        }
        if let Some(like_game) = added_in_069_1(&old, &new, key) {
            assert_eq!(new[key], like_game, "{key}：和本体同类的 game.* 那一格一样");
            game_library += 1;
            continue;
        }
        if let Some(like_profiles) = added_in_069_2(&old, &new, key) {
            assert_eq!(
                new[key], like_profiles,
                "{key}：和本体同类的 profiles.* 那一格一样"
            );
            game_library_2 += 1;
            continue;
        }
        if let Some(like_danmaku) = added_in_074_2(&new, key) {
            assert_eq!(new[key], like_danmaku, "{key}：和弹幕那一格一样");
            drawing += 1;
            continue;
        }
        if let Some(like_save) = added_in_067_2(&new, key) {
            assert_eq!(new[key], like_save, "{key}：和 automation.save 那一格一样");
            set_params += 1;
            continue;
        }
        if let Some(expected) = added_in_073_2(&old, &new, key) {
            assert_eq!(new[key], expected, "{key}：ADR 073 第 2 期写明的样子");
            config_tools += 1;
            continue;
        }
        if let Some(like_state) = added_in_075_1(&new, key) {
            assert_eq!(new[key], like_state, "{key}：和 kotone.state 那一格一样");
            if key.starts_with(&format!("/tools/{}/", kotone_core::catalog::state::GET)) {
                state_get += 1;
            } else {
                state_schema += 1;
            }
            continue;
        }
        changed.push(format!("{key}: <之前没有> → {}", new[key]));
    }
    // 第 4 步 6a：默认那一格；开始、读 6 种权限设置 × 她、后台的事；停、在听什么 6 种权限设置 × 10 格（她、后台、热键两格、
    // 程序三格、「自动化」页三格）
    assert_eq!(
        interpreter_6a,
        BTreeMap::from([
            ("listens-to-microphone".to_string(), 1),
            ("interpreter.mic.read".to_string(), 12),
            ("interpreter.mic.start".to_string(), 12),
            ("interpreter.speaker.read".to_string(), 12),
            ("interpreter.speaker.start".to_string(), 12),
            ("interpreter.status".to_string(), 60),
            ("interpreter.stop".to_string(), 60),
        ]),
        "第 4 步 6a 的同传"
    );
    // 第 4 步 6b：interpreter.show 她那两格（6 种权限设置 × 她、后台的事）没有了，card 她那两格照它；别的格子（热键、程序、
    // 「自动化」页）照旧
    assert_eq!(
        (show_moved, card_added),
        (12, 12),
        "第 4 步 6b 的 card / interpreter.show"
    );
    assert_eq!(new["/tools/card/default/background"], "allow");
    // 第 4 步 6c：她的“不听了”6 种权限设置 × 她、后台的事；旧的显示一句剩下的 6 种权限设置 × 8 格（热键两格、程序三格、
    // 「自动化」页三格），都没了；改名的“听某个程序”每一格照旧（上面照旧名比过）
    assert_eq!(
        removed_6c,
        BTreeMap::from([
            ("/tools/interpreter.show/", 48),
            ("/tools/voice.listen.stop/", 12)
        ]),
        "第 4 步 6c 删了的格子"
    );
    assert!(!new
        .keys()
        .any(|k| k.starts_with("/tools/interpreter.show/")));
    assert_eq!(
        new["/tools/voice.listen.start/default/companion"],
        old["/tools/voice.listen.start/default/companion"]
    );
    assert_eq!(new["/defaults/listens-to-microphone"], "allow");
    assert_eq!(
        new["/tools/interpreter.mic.start/default/companion"], "allow",
        "ADR 056：读麦克风不另加限制"
    );
    assert_eq!(new["/tools/interpreter.stop/default/adhoc"], "run");
    assert_eq!(
        new["/tools/interpreter.speaker.start/default/companion"],
        "allow"
    );
    assert_eq!(
        new["/tools/interpreter.mic.start/readOnly/companion"],
        "deny:当前是只读模式"
    );
    // 第 4 步 3b：game_voice.say 6 种权限设置 × 10 格（她、后台、热键两格、程序三格、「自动化」页三格）；默认她先问
    assert_eq!(game_voice, 60, "第 4 步 3b 的 game_voice.say");
    // 第 4 步 8b-3：lol.shout_text 6 种权限设置 × 10 格（她、后台、热键两格、程序三格、「自动化」页三格）；默认都直接做
    assert_eq!(shout_text, 60, "第 4 步 8b-3 的 lol.shout_text");
    assert_eq!(new["/tools/lol.shout_text/default/companion"], "allow");
    assert_eq!(new["/tools/lol.shout_text/default/saved"], "run");
    // 第 4 步 8d-2b（审查后）：lol.shout 6 种权限设置 × 10 格（她、后台、热键两格、程序三格、「自动化」页三格）和以前一模一样：
    // 以前绑的热键照旧“直接做”，程序里照旧拒
    let shout: Vec<&String> = old
        .keys()
        .filter(|k| k.starts_with("/tools/lol.shout/"))
        .collect();
    assert_eq!(shout.len(), 60, "lol.shout 的格子");
    for key in shout {
        assert_eq!(new.get(key), old.get(key), "{key}");
    }
    assert_eq!(new["/tools/lol.shout/default/hotkey"], "run");
    assert!(
        new["/tools/lol.shout/default/saved"].starts_with("refused:lol.shout 会往游戏里打字或按键")
    );
    // 第 4 步 8a：lol.card 只给页面，一格都没有（上面每个新格子都查过）；只给页面的 lol.history 一直也没有
    assert!(!new
        .keys()
        .any(|k| k.starts_with("/tools/lol.card/") || k.starts_with("/tools/lol.history/")));
    assert_eq!(
        new["/tools/game_voice.say/default/companion"],
        "ask:会用麦克风对游戏里的队友说话"
    );
    // 2 条 × 6 种权限设置 × 她、后台的事（程序里调不了，没有热键、程序那几格）
    assert_eq!(drawing, 24, "ADR 074 第 2 期的屏幕标注");
    assert_eq!(new["/tools/overlay.clear/default/companion"], "allow");
    // ADR 067 第 2 期：automation.set_params 每一格都和 automation.save 一样（至少她那一行的六种设置都有）；默认直接做
    assert!(
        set_params >= 6,
        "ADR 067 第 2 期的 automation.set_params：{set_params}"
    );
    assert_eq!(
        new["/tools/automation.set_params/default/companion"],
        "allow"
    );
    // ADR 073 第 2 期：5 个能力 × 6 种权限设置 × 10 格（她、后台、热键两格、程序三格、「自动化」页三格），加默认那一格；
    // 她默认直接改配置（必出回执），外部 Agent 不在这张快照里（`kotone-core` 的 config_tools_follow_the_table 管）
    assert_eq!(config_tools, 301, "ADR 073 第 2 期的配置目录");
    assert_eq!(new["/tools/config.set/default/companion"], "allow");
    assert_eq!(
        new["/tools/config.set/ask/companion"],
        "ask:用户设置为每次询问"
    );
    assert!(new["/tools/output.recent/default/adhoc"].starts_with("refused:"));
    // ADR 075 第 1 期：state.get 6 种权限设置 × 10 格（她、后台、热键两格、程序三格、「自动化」页三格）；state.schema 程序里
    // 调不了、不能绑热键：6 种权限设置 × 她、后台的事
    assert_eq!(
        (state_get, state_schema),
        (60, 12),
        "ADR 075 第 1 期的 state.get / state.schema"
    );
    assert_eq!(new["/tools/state.get/default/companion"], "allow");
    assert_eq!(new["/tools/state.get/default/adhoc"], "run");
    assert_eq!(new["/tools/state.schema/default/companion"], "allow");
    // ADR 069 第 1 期：6 个工具 × 6 种权限设置 × 8 格（热键两格、程序三格、「自动化」页三格）；第 4 期下半（第 1f 期）删了本体的
    // game.*，它们也给她：再加她、后台的事两格（6 × 6 × 10），每一格和删以前本体那个工具同一格一样（照快照）
    assert_eq!(game_library, 360, "ADR 069 第 1 期的游戏库工具");
    // ADR 069 第 2 期：导出、导入、切频道（第 2 期下半）3 个工具 × 6 种权限设置 × 8 格，第 1f 期同样加她、后台的事两格（3 × 6 × 10）；
    // 热词工具谁都不给，没有格子
    assert_eq!(game_library_2, 180, "ADR 069 第 2 期的游戏库工具");
    assert!(!new
        .keys()
        .any(|k| k.starts_with("/tools/game-library.hotwords/")));
    // 只给页面的那几个哪一格都没有（[`crate::foundation::exits_snapshot`] 的 PAGE_ONLY_069_4）
    for page_only in ["games", "save", "remove", "icon", "console"] {
        assert!(!new
            .keys()
            .any(|k| k.starts_with(&format!("/tools/game-library.{page_only}/"))));
    }
    assert_eq!(
        new["/tools/game-library.launch/default/hotkey"],
        old["/tools/game.launch/default/hotkey"].replace("game.launch", "game-library.launch")
    );
    assert_eq!(
        new["/tools/game-library.launch/default/companion"],
        old["/tools/game.launch/default/companion"].replace("game.launch", "game-library.launch")
    );
    // ADR 069 第 4 期下半：game.*、profiles.* 的格子都没有了
    assert!(hub_removed > 0, "快照里有 game.* / profiles.*");
    // ADR 070 第 1 期：history.*、postprocess.* 的格子都没有了；语音输入的十个工具 × 6 种权限设置 × 10 格（她、后台、热键两格、
    // 程序三格、「自动化」页三格），每一格和它接替的那个一样；只给页面的两个（放录音、默认屏蔽词表）哪一格都没有
    assert!(
        voice_input_removed > 0,
        "快照里有 history.* / postprocess.*"
    );
    assert_eq!(voice_input, 600, "ADR 070 第 1 期的语音输入工具");
    // ADR 070 第 2 期：重发 6 种权限设置 × 她、后台的事；切频道 6 种权限设置 × 8 格（热键两格、程序三格、「自动化」页三格）
    assert_eq!((resend, channel_next), (12, 48), "ADR 070 第 2 期");
    // 阶段 3B：发送聊天 12 格（同 game_chat.send）、切频道 60 格（同 game-library.channel.next）、查当前频道 60 格（只读）
    assert_eq!(
        (send_3b, channel_next_3b, channel_current_3b),
        (12, 60, 60),
        "阶段 3B 语音输入新增工具"
    );
    for page_only in [
        "profiles.list",
        "profiles.save",
        "profiles.delete",
        "profiles.reset",
    ] {
        assert!(!new
            .keys()
            .any(|k| k.starts_with(&format!("/tools/voice-input.{page_only}/"))));
    }
    assert_eq!(
        new["/tools/voice-input.resend/default/companion"],
        new["/tools/game_chat.send/default/companion"]
    );
    assert!(new["/tools/game_chat.channel_next/default/saved"].starts_with("confirm:"));
    assert_eq!(
        new["/tools/voice-input.records.clear/default/companion"],
        old["/tools/history.clear/default/companion"]
    );
    assert!(new["/tools/voice-input.records.clear/default/companion"].starts_with("ask:"));
    assert_eq!(new["/tools/voice-input.process/default/saved"], "run");
    for page_only in ["audio", "blocklist"] {
        assert!(!new
            .keys()
            .any(|k| k.starts_with(&format!("/tools/voice-input.{page_only}/"))));
    }
    // ADR 069 第 3 期：game.recap 的格子都没有了；memory.match_log 只给她（6 种权限设置 × 她、后台的事），程序里调不了；
    // companion.activity 只给自动化（审查）：6 种权限设置 × 8 格（热键两格、程序三格、「自动化」页三格），没有她、后台的事那两格，
    // 有的格子和 companion.status 一样，程序里直接能调
    assert!(recap_removed > 0, "快照里有 game.recap");
    assert_eq!(
        (match_log, activity),
        (12, 48),
        "ADR 069 第 3 期的 memory.match_log / companion.activity"
    );
    assert_eq!(new["/tools/memory.match_log/default/companion"], "allow");
    assert_eq!(new["/tools/companion.activity/default/adhoc"], "run");
    assert!(new
        .keys()
        .filter(|k| k.starts_with("/tools/companion.activity/"))
        .all(|k| !k.ends_with("/companion") && !k.ends_with("/background")));
    assert!(
        loosened_rows.is_empty(),
        "从先问变成了允许（{} 条）：\n{}",
        loosened_rows.len(),
        loosened_rows.join("\n")
    );
    assert!(
        changed.is_empty(),
        "和改之前不一样（{} 条）：\n{}",
        changed.len(),
        changed
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// ADR 063 第 2 期：以前的“调一个工具”热键升级成一条玩家写的自动化 `tool("<工具>", <参数>)`（只有程序里能调的，
/// `hotkey_bind::program_kind`）——**生成的自动化不能比原来的热键更放行**。审查后：生成的自动化**不继承**热键上的确认（那份确认只对
/// 玩家按这个键有效），所以谁来运行它都一样：玩家按热键、她的 `saved.<id>`（这里用她调 `automation.run {id}` 那一格）、外部 Agent
/// 的 `automation.run`——能运行它的，程序里这个工具也照“保存的、没确认过的”判。每个能变成自动化的工具 × 六种权限设置 × 热键上
/// 确认过 / 没确认 × 三种发起方：原来的热键（没确认时）不是“跑”的，生成的自动化也不是“跑”；热键上确认过的，生成的自动化照样
/// 要在「自动化」页允许（要问的不会因为升级就不问）。“打开页面”变成的 `ui.open` 在里面。
#[test]
fn hotkeys_turned_into_automations_never_run_what_the_hotkey_would_not() {
    use kotone_core::upgrade::ToolInProgram;
    let base = settings_with("default", "");
    let bindable = crate::foundation::hotkey_bind::catalog(&base);
    let run_entry = bindable
        .get("automation.run")
        .expect("automation.run 能绑")
        .clone();
    let run_args = json!({"id": "hotkey-t"});
    let mut checked = 0;
    let mut loosened = Vec::new();
    for entry in bindable.entries().iter().filter(|e| e.bindable()) {
        if matches!(
            crate::foundation::hotkey_bind::program_kind(&base, &bindable, &entry.name),
            ToolInProgram::Refused | ToolInProgram::Unknown
        ) {
            continue;
        }
        for policy in POLICIES {
            let settings = settings_with(policy, &entry.name);
            // 谁能把这条自动化跑起来
            let starters = [
                (
                    "玩家按热键",
                    words::standing(&hotkey_standing(
                        &table(&settings),
                        &run_entry,
                        &run_args,
                        None,
                    )),
                ),
                (
                    "她的 saved.<id>",
                    hers(&settings, &run_entry, &run_args, false),
                ),
                (
                    "外部 Agent",
                    words::decision(&table(&settings).decide(
                        &Caller::ExternalAgent {
                            name: "test".into(),
                            connection: None,
                        },
                        &request(&run_entry, &run_args),
                    )),
                ),
            ];
            // 生成的自动化没有确认：程序里这个工具照“保存的、没确认过的”判，和谁跑起来的无关
            let after = program(&settings, entry, false, true);
            for confirmed_on_hotkey in [false, true] {
                let before = hotkey(&settings, entry, false);
                for (starter, may_start) in &starters {
                    checked += 1;
                    let starts = may_start == "run" || may_start == "allow";
                    if starts && before != "run" && after == "run" {
                        loosened.push(format!(
                            "{} {policy} 热键上确认过={confirmed_on_hotkey} {starter}: {before} → {after}"
                            , entry.name
                        ));
                    }
                    // 热键上确认过、原来要问的：升级以后照样要问（不继承）
                    if confirmed_on_hotkey
                        && starts
                        && before.starts_with("confirm")
                        && !after.starts_with("confirm")
                    {
                        loosened.push(format!(
                            "{} {policy} {starter}: 继承了确认？{after}",
                            entry.name
                        ));
                    }
                }
            }
        }
    }
    assert!(checked > 300, "能变成自动化的工具不该没几个：{checked}");
    assert!(loosened.is_empty(), "比原来的热键放行了：{loosened:#?}");
    assert_eq!(
        crate::foundation::hotkey_bind::program_kind(&base, &bindable, "ui.open"),
        ToolInProgram::Runs,
        "打开页面变成的 ui.open 程序里能调、不用问"
    );
}
