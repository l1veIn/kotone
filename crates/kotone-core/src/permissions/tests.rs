use super::*;
use crate::catalog::Author;
use crate::known_games::KnownGame;

/// 旧游戏配置文件（rc.17 的 `profiles/<id>.json`）的样子：`json` 盖在 id、名字上，读成按游戏的规则（[`GameRules::from_old_profile`]）。
fn old_profile(id: &str, name: &str, json: &str) -> serde_json::Value {
    let mut v = serde_json::json!({"id": id, "displayName": name});
    let patch: serde_json::Value = serde_json::from_str(json).unwrap();
    for (k, val) in patch.as_object().unwrap() {
        v[k] = val.clone();
    }
    v
}

fn lol(json: &str) -> (String, GameRules) {
    GameRules::from_old_profile(&old_profile("lol", "League of Legends", json)).unwrap()
}

/// 写一份旧游戏配置文件进 `<dir>/profiles/`（第一次建表时导入）。
fn write_old_profile(dir: &std::path::Path, id: &str, name: &str, json: &str) {
    let profiles = dir.join(store::OLD_PROFILES_DIR);
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join(format!("{id}.json")),
        old_profile(id, name, json).to_string(),
    )
    .unwrap();
}

/// 游戏库认得的一个游戏（权限表只看 id 和名字）。
fn known(id: &str, name: &str) -> KnownGame {
    KnownGame {
        id: id.into(),
        name: name.into(),
        process_names: Vec::new(),
        launch_path: String::new(),
        icon: None,
        needs_elevated_input: false,
        exclusive_fullscreen: false,
        chat_region: None,
    }
}

fn act() -> Request<'static> {
    Request::named(GAME_ACT, &["sends-game-input"])
}

fn in_lol(table: &ScopedTable, caller: &Caller) -> Decision {
    table.decide(caller, &act(), Some(&Scope::game("lol")))
}

/// 原来游戏配置里判“让她操作”的测试（`profile.rs` 的 `the_player_decides_per_game`），跟着判断挪进权限表：先看“允许自动化输入”，
/// 再看“让她操作”；哪些游戏能让她操作由玩家自己判断，不区分竞技对局。
#[test]
fn the_player_decides_per_game() {
    let her = Caller::companion();
    let ask = Table::default().import_games(&[lol("{}")]);
    assert_eq!(lol("{}").1.act, Rule::Ask, "旧字段没写 = 先问");
    // 先问：她照她那一行（默认要问“会在游戏里操作鼠标键盘”）
    assert_eq!(
        in_lol(&ask, &her),
        Decision::Ask {
            reason: "会在游戏里操作鼠标键盘".into()
        }
    );
    let allow = Table::default().import_games(&[lol(r#"{"computerUse": "allow"}"#)]);
    assert_eq!(in_lol(&allow, &her), Decision::Allow);
    let deny = Table::default().import_games(&[lol(r#"{"computerUse": "deny"}"#)]);
    assert!(
        matches!(in_lol(&deny, &her), Decision::Deny { reason } if reason.contains("不许操作"))
    );
    let no_input = Table::default().import_games(&[lol(
        r#"{"computerUse": "allow", "allowAutomationInput": false}"#,
    )]);
    assert!(matches!(
        in_lol(&no_input, &her),
        Decision::Deny { reason } if reason.contains("自动化输入")
    ));
    // 没有这个游戏的配置：照她那一行
    assert_eq!(
        Table::default()
            .with_games(&[])
            .decide(&her, &act(), Some(&Scope::game("lol"))),
        Table::default().decide(&her, &act())
    );
}

/// 范围里的规则：禁止谁调都拒（外部 Agent、热键真按的时候也查）；“一直允许”只对她；她那一行的禁止、只读模式压过范围里的允许。
#[test]
fn game_rules_deny_everyone_but_only_let_her_through() {
    let allow = Table::default().import_games(&[lol(r#"{"computerUse": "allow"}"#)]);
    assert!(matches!(
        in_lol(&allow, &Caller::hotkey()),
        Decision::Ask { .. }
    ));
    assert!(matches!(
        in_lol(&allow, &Caller::tool_service()),
        Decision::Ask { .. }
    ));
    let deny = Table::default().import_games(&[lol(r#"{"computerUse": "deny"}"#)]);
    for caller in [
        Caller::companion(),
        Caller::Companion { background: true },
        Caller::hotkey(),
        Caller::tool_service(),
    ] {
        assert!(
            matches!(in_lol(&deny, &caller), Decision::Deny { .. }),
            "{caller:?}"
        );
    }
    let mut denied = Policy::default();
    denied.rules.insert(GAME_ACT.into(), Rule::Deny);
    let table = Table::with_companion(denied).import_games(&[lol(r#"{"computerUse": "allow"}"#)]);
    assert_eq!(
        in_lol(&table, &Caller::companion()),
        Decision::Deny {
            reason: "用户设置为禁止".into()
        }
    );
    let read_only = Table::with_companion(Policy {
        mode: Mode::ReadOnly,
        ..Default::default()
    })
    .import_games(&[lol(r#"{"computerUse": "allow"}"#)]);
    assert!(matches!(
        in_lol(&read_only, &Caller::companion()),
        Decision::Deny { .. }
    ));
}

/// 程序自己按键（“允许自动化输入”）：关了谁都按不了；开着照现在不看工具规则（只读模式、她的规则都不管它）。
#[test]
fn programs_press_keys_unless_the_game_says_no() {
    let program = Caller::automation("a-1", Author::Companion);
    let read_only = Table::with_companion(Policy {
        mode: Mode::ReadOnly,
        ..Default::default()
    });
    let on = read_only.clone().import_games(&[lol("{}")]);
    let builtin = Request::program_builtin();
    assert_eq!(
        on.decide(&program, &builtin, Some(&Scope::game("lol"))),
        Decision::Allow
    );
    let off = read_only.import_games(&[lol(r#"{"allowAutomationInput": false}"#)]);
    for caller in [program, Caller::plugin("genshin")] {
        assert!(matches!(
            off.decide(&caller, &builtin, Some(&Scope::game("lol"))),
            Decision::Deny { reason } if reason.contains("不允许自动化输入")
        ));
    }
}

/// 浏览器第一次打开某个网站先问；同意过的（含子域名、`www.`）不问；她那一行的禁止照样禁止。
#[test]
fn sites_ask_the_first_time() {
    let background = Caller::Companion { background: true };
    let open = Request::named("browser.open", &["browses-web"]);
    let table = Table::default()
        .with_sites(["www.music.163.com".to_string()])
        .with_games(&[]);
    for site in ["music.163.com", "y.music.163.com", "www.music.163.com"] {
        assert_eq!(
            table.decide(&background, &open, Some(&Scope::site(site))),
            Decision::Allow,
            "{site}"
        );
    }
    assert_eq!(
        table.decide(&background, &open, Some(&Scope::site("163.com"))),
        Decision::Ask {
            reason: "第一次打开 163.com".into()
        }
    );
    let mut denied = Policy::default();
    denied.rules.insert("browser.open".into(), Rule::Deny);
    let table = Table::with_companion(denied)
        .with_sites(["music.163.com".to_string()])
        .with_games(&[]);
    assert!(matches!(
        table.decide(&background, &open, Some(&Scope::site("music.163.com"))),
        Decision::Deny { .. }
    ));
    assert_eq!(Scope::parse("site:www.x.com"), Some(Scope::site("x.com")));
    assert_eq!(Scope::parse("game:lol").unwrap().label(), "game:lol");
    assert_eq!(Scope::parse("lol"), None);

    // 完全权限模式：打开未批准过的公开网站不再降级为弹窗（手动设成 Ask 或 Deny 仍生效）
    let allow_all = Policy {
        mode: Mode::AllowAll,
        ..Policy::default()
    };
    let table = Table::with_companion(allow_all).with_games(&[]);
    assert_eq!(
        table.decide(&background, &open, Some(&Scope::site("example.com"))),
        Decision::Allow
    );
}

/// ADR 074 第 2 期：屏幕标注（`overlay.draw` / `overlay.clear`）和弹幕同属输出第一档——她、后台的事、自动化默认都直接画、
/// 直接清（`overlay.clear` 名字以 `.clear` 结尾，但它只收起自己画的临时标注，不算“会删除数据”）；玩家设了先问 / 禁止照样管。
/// 别的以 `.clear` 结尾的照旧先问。
#[test]
fn drawing_on_the_screen_is_a_first_tier_output() {
    let her = Caller::companion();
    let program = Caller::Automation {
        id: "a-1".into(),
        author: crate::catalog::caller::Author::Companion,
    };
    let table = Table::default();
    for name in ["overlay.draw", "overlay.clear"] {
        let request = Request::named(name, &["speaks-or-shows-text"]);
        assert_eq!(table.decide(&her, &request), Decision::Allow, "{name}");
        assert_eq!(
            table.decide(&Caller::Companion { background: true }, &request),
            Decision::Allow,
            "{name}"
        );
        assert_eq!(table.decide(&program, &request), Decision::Allow, "{name}");
    }
    assert!(matches!(
        table.decide(
            &her,
            &Request::named("voice-input.records.clear", &["deletes-history"])
        ),
        Decision::Ask { .. }
    ));
    assert!(matches!(
        table.decide(&her, &Request::named("memory.clear", &[])),
        Decision::Ask { .. }
    ));
}

/// 外部 Agent 那一行（第 2 期工具服务接上）：只读、输出第一档允许，别的先问；完全信任都允许；游戏范围的禁止照样拒。
#[test]
fn external_agents_ask_unless_fully_trusted() {
    let claude = Caller::external_connection("claude", "c-1");
    let mut table = Table::default();
    assert_eq!(
        table.decide(&claude, &Request::named("settings.get", &[])),
        Decision::Allow
    );
    // 输出的第一档（ADR 061 第 2 期登记进目录）：说一句、弹幕、卡片、问玩家
    for name in ["say", "danmaku", "card", "ask_player"] {
        assert_eq!(
            table.decide(&claude, &Request::named(name, &["speaks-or-shows-text"])),
            Decision::Allow,
            "{name}"
        );
    }
    for (name, effects) in [
        ("settings.update", &["writes-settings"][..]),
        ("game.act", &["sends-game-input"][..]),
        ("game_chat.send", &["input"][..]),
    ] {
        assert!(
            matches!(
                table.decide(&claude, &Request::named(name, effects)),
                Decision::Ask { .. }
            ),
            "{name}"
        );
    }
    // 完全信任认的是连接：同名的另一条连接、没有连接的都不继承
    table.external_agents.insert(
        "c-1".into(),
        ExternalAgentRow {
            name: "claude".into(),
            full_trust: true,
        },
    );
    let update = Request::named("settings.update", &["writes-settings"]);
    assert_eq!(table.decide(&claude, &update), Decision::Allow);
    for spoof in [
        Caller::external_connection("claude", "c-2"),
        Caller::external_agent("claude"),
    ] {
        assert!(
            matches!(table.decide(&spoof, &update), Decision::Ask { .. }),
            "{spoof:?}"
        );
    }
    // 目录登记的影响比副作用推出来的高：照高的（automation.run 是对外，不当只读放过）
    assert!(matches!(
        Table::default().decide(
            &Caller::external_connection("x", "c-9"),
            &Request::named("automation.run", &[]).with_effect(crate::catalog::Effect::External)
        ),
        Decision::Ask { .. }
    ));
    let table = table.import_games(&[lol(r#"{"computerUse": "deny"}"#)]);
    assert!(matches!(in_lol(&table, &claude), Decision::Deny { .. }));
}

/// 玩家自己、地基自己不看表；插件进程这一期没有自己的一行。第 4 步 6c 起插件进程照她那一行的“只读”模式：只读的照样允许，不是
/// 只读的拒（以前这里锁插件进程只读模式下也一律允许：经插件桥开始听不看只读模式，和伙伴那一路对不上）；不是只读模式时照旧允许。
#[test]
fn the_player_and_kotone_are_always_allowed() {
    let update = Request::named("settings.update", &["writes-settings"]);
    let read_only = Table::with_companion(Policy {
        mode: Mode::ReadOnly,
        ..Default::default()
    });
    for caller in [Caller::Player, Caller::Kotone] {
        assert_eq!(read_only.decide(&caller, &update), Decision::Allow);
    }
    let lol = Caller::plugin("lol");
    assert_eq!(
        read_only.decide(&lol, &update),
        Decision::Deny {
            reason: "当前是只读模式".into()
        }
    );
    let read = Request::named("screen.ocr", &[]).with_effect(crate::catalog::Effect::Read);
    assert_eq!(read_only.decide(&lol, &read), Decision::Allow);
    // 插件替玩家按键（程序自己按键）照旧不看只读模式，只看游戏范围（`programs_press_keys_unless_the_game_says_no`）
    assert_eq!(
        read_only.decide(&lol, &Request::program_builtin()),
        Decision::Allow
    );
    for mode in [Mode::Default, Mode::AllowAll] {
        let table = Table::with_companion(Policy {
            mode,
            ..Default::default()
        });
        assert_eq!(table.decide(&lol, &update), Decision::Allow, "{mode:?}");
    }
}

/// 热键、保存的自动化：要问的设下的时候确认一次（记下当时的副作用），后来多了副作用要重新确认；临时程序要确认的不能调。
#[test]
fn standings_confirm_once_and_programs_cannot_skip_it() {
    let table = Table::default();
    let effects = ["writes-settings"];
    let update = Request::new("settings.update", &effects).with_bindable(true);
    let automation = Caller::automation("a-1", Author::Player);
    assert_eq!(
        table.standing(&Caller::hotkey(), &update, None),
        Standing::Confirm {
            reason: "会修改设置".into()
        }
    );
    assert_eq!(
        table.standing(&Caller::hotkey(), &update, Some(&["writes-settings"])),
        Standing::Run
    );
    let grown_effects = ["writes-settings", "launches-rockets"];
    let grown = Request::new("settings.update", &grown_effects).with_bindable(true);
    assert!(matches!(
        table.standing(&Caller::hotkey(), &grown, Some(&["writes-settings"])),
        Standing::Confirm { .. }
    ));
    assert_eq!(
        table.program_standing(&automation, &update, Some(&["writes-settings"]), true),
        Standing::Run
    );
    let Standing::Refused { reason } =
        table.program_standing(&automation, &update, Some(&["writes-settings"]), false)
    else {
        panic!("临时程序不能调要确认的");
    };
    assert!(reason.contains("先存成自动化"), "{reason}");
    // 程序里调不了的（她对话里才有的）
    let say = Request::named("say", &["speaks-or-shows-text"]);
    assert!(matches!(
        table.program_standing(&automation, &say, None, true),
        Standing::Refused { .. }
    ));
}

/// ADR 059 验收第 4 条：现有配置读进新表——她的权限（含第三方插件工具的“总是允许”）、按游戏的两个开关、浏览器同意过的
/// 网站都能在新表里查到；读旧的、写新的、旧文件不删不改。
#[test]
fn existing_settings_are_read_into_the_new_table() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let config = r#"{"agent": {"permissions": {"mode": "default", "rules": {
        "settings.update": "allow", "app.quit": "deny", "srv.add": "allow"}}}}"#;
    std::fs::write(dir.join("config.json"), config).unwrap();
    let sites = r#"{"sites": ["music.163.com", "www.cn.bing.com"]}"#;
    std::fs::write(dir.join(store::OLD_SITES_FILE), sites).unwrap();
    write_old_profile(
        dir,
        "lol",
        "League of Legends",
        r#"{"allowAutomationInput": false}"#,
    );
    write_old_profile(
        dir,
        "cs2",
        "Counter-Strike 2",
        r#"{"computerUse": "allow"}"#,
    );
    let profiles = vec![
        known("lol", "League of Legends"),
        known("cs2", "Counter-Strike 2"),
        known("generic", "通用（任意前台窗口）"),
    ];

    let table = store::load_in(dir, None, &profiles);
    // 她的权限
    assert_eq!(table.companion.rules["settings.update"], Rule::Allow);
    assert_eq!(table.companion.rules["app.quit"], Rule::Deny);
    let her = Caller::companion();
    assert_eq!(
        table.decide(
            &her,
            &Request::named("srv.add", &["third-party-action"]),
            None
        ),
        Decision::Allow,
        "第三方插件工具的“总是允许”"
    );
    assert!(matches!(
        table.decide(
            &her,
            &Request::named("app.quit", &["quits-application"]),
            None
        ),
        Decision::Deny { .. }
    ));
    // 按游戏的两个开关
    assert!(!table.games["lol"].automation_input);
    assert_eq!(table.games["cs2"].act, Rule::Allow);
    assert!(
        matches!(in_lol(&table, &her), Decision::Deny { reason } if reason.contains("自动化输入"))
    );
    assert_eq!(
        table.decide(&her, &act(), Some(&Scope::game("cs2"))),
        Decision::Allow
    );
    // 浏览器同意过的网站
    assert!(table.site_approved("y.music.163.com"));
    assert!(table.site_approved("cn.bing.com"));
    assert!(!table.site_approved("example.com"));

    // 写成了新表，旧文件原样留着
    let written: Table =
        serde_json::from_str(&std::fs::read_to_string(dir.join(store::FILE)).unwrap()).unwrap();
    assert_eq!(written, *table);
    assert_eq!(
        std::fs::read_to_string(dir.join("config.json")).unwrap(),
        config
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(store::OLD_SITES_FILE)).unwrap(),
        sites
    );

    // 再同意一个网站：只写进新表
    store::approve_site_in(dir, "www.example.com", &profiles);
    let again = store::load_in(dir, None, &profiles);
    assert!(again.site_approved("example.com"));
    assert_eq!(
        std::fs::read_to_string(dir.join(store::OLD_SITES_FILE)).unwrap(),
        sites
    );
    // 她那一行照 config.json 刷新（「设置 → 权限」页改的就是它）；两个开关第 3 期起以新表为准（ADR 059 第 3 期，
    // 原来这里断言“照游戏配置刷新”：页面挪好以后游戏配置里的旧字段不再读）
    let mut changed = table.companion.clone();
    changed.rules.insert("settings.update".into(), Rule::Ask);
    // 旧游戏配置文件后来又改了（或者新来了一份）：不再读
    write_old_profile(dir, "lol", "League of Legends", "{}");
    write_old_profile(dir, "zzz", "绝区零", r#"{"computerUse": "deny"}"#);
    let profiles = vec![
        known("lol", "League of Legends"),
        known("generic", "通用（任意前台窗口）"),
        known("zzz", "绝区零"),
    ];
    let now = store::current_in(dir, &changed, &profiles);
    assert_eq!(now.companion.rules["settings.update"], Rule::Ask);
    assert!(
        !now.games["lol"].automation_input,
        "游戏配置里改回去不算：以表为准"
    );
    assert_eq!(now.games["cs2"].act, Rule::Allow, "游戏配置没了，规则留着");
    // 表里还没有的（新建的、导入别人的配置包的）按默认，游戏配置里的旧字段只在第一次建表时导入（ADR 059 第 3 期审查后）
    assert_eq!(
        now.games["zzz"].act,
        Rule::Ask,
        "表里还没有的按默认，不照旧字段"
    );
    assert!(now.games["zzz"].automation_input);
    assert!(now.site_approved("example.com"), "网站还在");
    // 玩家在页面上改：只写新表
    store::set_game_in(dir, "lol", "英雄联盟", true, Rule::Deny, &profiles);
    let now = store::current_in(dir, &changed, &profiles);
    assert!(now.games["lol"].automation_input);
    assert_eq!(now.games["lol"].act, Rule::Deny);
    assert!(matches!(in_lol(&now, &her), Decision::Deny { .. }));
    let written: Table =
        serde_json::from_str(&std::fs::read_to_string(dir.join(store::FILE)).unwrap()).unwrap();
    assert_eq!(written, *now);
}

/// 新表读不懂（或没有）就从旧的重新导入；读不懂的那份先改名成 `.bad`（已有就加序号）留着，不覆盖。
#[test]
fn an_unreadable_table_is_imported_again() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    std::fs::write(dir.join(store::FILE), "{not json").unwrap();
    std::fs::write(dir.join(store::OLD_SITES_FILE), r#"{"sites": ["a.com"]}"#).unwrap();
    let table = store::load_in(dir, Some(&Policy::default()), &[]);
    assert!(table.site_approved("a.com"));
    let text = std::fs::read_to_string(dir.join(store::FILE)).unwrap();
    assert!(serde_json::from_str::<Table>(&text).is_ok());
    // 读不懂的那份没被覆盖：改名留着
    let bad = dir.join(format!("{}.bad", store::FILE));
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{not json");
    // 再坏一次：已经有 .bad 了，加序号，前一份不动
    std::fs::write(dir.join(store::FILE), "[1, 2").unwrap();
    store::load_in(dir, Some(&Policy::default()), &[]);
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{not json");
    assert_eq!(
        std::fs::read_to_string(dir.join(format!("{}.bad.1", store::FILE))).unwrap(),
        "[1, 2"
    );
    assert!(serde_json::from_str::<Table>(
        &std::fs::read_to_string(dir.join(store::FILE)).unwrap()
    )
    .is_ok());
    // 不认识的规则值宁可多问，不当成损坏
    let odd: Table = serde_json::from_str(
        r#"{"companion": {"mode": "yolo", "rules": {"x": "maybe"}}, "games": {"lol": {"act": "??"}}}"#,
    )
    .unwrap();
    assert_eq!(odd.companion.mode, Mode::Default);
    assert_eq!(odd.companion.rules["x"], Rule::Ask);
    assert_eq!(odd.games["lol"].act, Rule::Ask);
    assert!(odd.games["lol"].automation_input);
}

/// `game.state` 给外部 Agent 时去掉不给它的事件（ADR 057 第 4 期）：这条规则在权限表里查得到。
#[test]
fn external_agents_only_get_events_marked_for_them() {
    assert!(!event_reaches(&Caller::tool_service(), false));
    assert!(event_reaches(&Caller::tool_service(), true));
    for caller in [
        Caller::companion(),
        Caller::hotkey(),
        Caller::plugin("lol"),
        Caller::Player,
    ] {
        assert!(event_reaches(&caller, false), "{caller:?}");
    }
}

/// 不可信数据：别人说的原话标着（事件目录），表里写着是哪几类。
#[test]
fn untrusted_sources_are_written_down_and_marked() {
    let catalog = crate::catalog::EventCatalog::generic();
    assert!(catalog.info("voice.heard").unwrap().untrusted);
    assert!(UNTRUSTED_SOURCES
        .iter()
        .any(|(what, _)| what.contains("voice.heard") && what.contains("同传")));
    assert!(UNTRUSTED_SOURCES
        .iter()
        .any(|(what, _)| what.contains("第三方插件")));
}

/// 后来才出现的旧游戏配置文件（导入别人的配置包、新建配置）：旧字段不导进权限表，游戏库认得的新游戏按默认（只在第一次建表时
/// 导入一次）。
#[test]
fn a_new_profile_never_brings_its_old_switches_into_the_table() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    write_old_profile(
        dir,
        "lol",
        "League of Legends",
        r#"{"computerUse": "allow"}"#,
    );
    let first = vec![
        known("generic", "通用（任意前台窗口）"),
        known("lol", "League of Legends"),
    ];
    // 第一次建表：照旧字段导入一次
    let table = store::current_in(dir, &Policy::default(), &first);
    assert_eq!(table.games["lol"].act, Rule::Allow);
    // 之后来了一份带 computerUse: allow、不许自动化输入的新配置（导入的配置包），游戏库也认得了这个游戏
    write_old_profile(
        dir,
        "imported-pack",
        "绝区零",
        r#"{"computerUse": "allow", "allowAutomationInput": false}"#,
    );
    let mut now = first.clone();
    now.push(known("imported-pack", "绝区零"));
    let table = store::current_in(dir, &Policy::default(), &now);
    assert_eq!(table.games["imported-pack"].act, Rule::Ask, "新游戏按默认");
    assert!(table.games["imported-pack"].automation_input);
    assert_eq!(table.games["lol"].act, Rule::Allow, "表里已有的不动");
}

/// 只在这次运行里有效的完全信任（进程随机生成的连接）：取表时有，文件里没有。
#[test]
fn session_trust_is_not_written_down() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    store::set_session_trust_in(dir, "c-session0001", "Claude Code", true);
    let table = store::current_in(dir, &Policy::default(), &[]);
    assert!(table.external_agents["c-session0001"].full_trust);
    // 按目录分开：别的目录（别的 KOTONE_HOME、并行的测试）的表上没有它
    let elsewhere = tempfile::tempdir().unwrap();
    let other = store::current_in(elsewhere.path(), &Policy::default(), &[]);
    assert!(!other.external_agents.contains_key("c-session0001"));
    let written: Table =
        serde_json::from_str(&std::fs::read_to_string(dir.join(store::FILE)).unwrap()).unwrap();
    assert!(!written.external_agents.contains_key("c-session0001"));
    store::set_session_trust_in(dir, "c-session0001", "Claude Code", false);
    let table = store::current_in(dir, &Policy::default(), &[]);
    assert!(!table.external_agents.contains_key("c-session0001"));
    // 记着的连接写盘
    store::set_external_trust_in(dir, "c-kept000001", "Codex", true, &[]);
    let written: Table =
        serde_json::from_str(&std::fs::read_to_string(dir.join(store::FILE)).unwrap()).unwrap();
    assert!(written.external_agents["c-kept000001"].full_trust);
}

/// ADR 060 第 3 期验收：自动化程序里 `tool("game.act")` 照权限表判（表驱动）。玩家写的自动化借她那一行（059 第 1 期的保守做法），
/// `game.act` 对她默认“先问” → 程序里“要确认”（「自动化」页允许以后才跑），确认过的跑，临时程序不能调；她那一行禁止、只读
/// 模式拒；她那一行允许（这个工具一直允许、整体全部允许）就跑；游戏范围禁止（“允许自动化输入”关了、“让她操作”不许）时一律
/// 拒；范围里的“让她操作：一直允许”只对她，自动化照旧要确认——没有一种设置让本来要确认的变成直接跑。
#[test]
fn automation_game_act_follows_the_table() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Want {
        Confirm,
        Run,
        Refused,
    }
    use Want::*;
    let policy = |word: &str| {
        let mut p = Policy::default();
        match word {
            "default" => {}
            "readOnly" => p.mode = Mode::ReadOnly,
            "allowAll" => p.mode = Mode::AllowAll,
            "deny" => {
                p.rules.insert(GAME_ACT.into(), Rule::Deny);
            }
            "ask" => {
                p.rules.insert(GAME_ACT.into(), Rule::Ask);
            }
            "allow" => {
                p.rules.insert(GAME_ACT.into(), Rule::Allow);
            }
            other => panic!("{other}"),
        }
        p
    };
    // 她那一行 → （保存的没确认、保存的确认过、临时程序）
    let rows: &[(&str, [Want; 3])] = &[
        ("default", [Confirm, Run, Refused]),
        ("ask", [Confirm, Run, Refused]),
        ("allow", [Run, Run, Run]),
        ("allowAll", [Run, Run, Run]),
        ("deny", [Refused, Refused, Refused]),
        ("readOnly", [Refused, Refused, Refused]),
    ];
    // 游戏范围 → 会不会拒（None = 认不出是哪个游戏，没有范围）
    let games: &[(Option<&str>, bool)] = &[
        (None, false),
        (Some("{}"), false),
        (Some(r#"{"computerUse": "allow"}"#), false),
        (Some(r#"{"computerUse": "deny"}"#), true),
        (Some(r#"{"allowAutomationInput": false}"#), true),
        (
            Some(r#"{"allowAutomationInput": false, "computerUse": "allow"}"#),
            true,
        ),
    ];
    let request = act().with_bindable(true);
    let effects = ["sends-game-input"];
    // 三种作者（你写的、她写的、外部 Agent 写的）都借她那一行，结果一样。插件带的从 ADR 067 第 3 期起按它自己那一行（两档），
    // 在下面单独锁
    for (author, id) in [
        (Author::Player, "a-1"),
        (Author::Companion, "a-2"),
        (
            Author::ExternalAgent {
                name: "Claude".into(),
            },
            "a-3",
        ),
    ] {
        let program = Caller::automation(id, author.clone());
        for (word, row) in rows {
            for (game, game_denies) in games {
                let table = match game {
                    Some(json) => Table::with_companion(policy(word)).import_games(&[lol(json)]),
                    None => Table::with_companion(policy(word)).with_games(&[]),
                };
                let scope = game.map(|_| Scope::game("lol"));
                let cases = [
                    (None, true, row[0]),
                    (Some(&effects[..]), true, row[1]),
                    (None, false, row[2]),
                ];
                for (confirmed, saved, by_row) in cases {
                    let want = if *game_denies { Refused } else { by_row };
                    let got = table.program_standing_in(
                        &program,
                        &request,
                        confirmed,
                        saved,
                        scope.as_ref(),
                    );
                    let kind = match &got {
                        Standing::Confirm { .. } => Confirm,
                        Standing::Run => Run,
                        Standing::Refused { .. } => Refused,
                    };
                    assert_eq!(
                        kind,
                        want,
                        "{author:?} {word} {game:?} confirmed={} saved={saved}: {got:?}",
                        confirmed.is_some()
                    );
                    // 是游戏范围拒的（不是她那一行、不是临时程序），说去哪改
                    if *game_denies && by_row != Refused {
                        let Standing::Refused { reason } = &got else {
                            unreachable!()
                        };
                        assert!(reason.contains("去「设置 → 权限」里改"), "{reason}");
                    }
                }
            }
        }
    }
    // 插件带的（ADR 067 第 3 期）：不看她那一行，看插件那一行——第三方点过“好”、没确认 game.act → 要确认（确认过 → 跑；临时程序
    // 不存在：插件带的都是保存的）；没点过“好”→ 拒；内置 → 跑。游戏范围拒的照样拒。
    let plugin = Caller::automation("lol.x", Author::Plugin { id: "lol".into() });
    for (game, game_denies) in games {
        // 内置：清单里没声明 game.act 的照样要确认，声明了的直接跑（ADR 067“内置的照清单里声明的”，审查后）
        for (builtin, accepted, declared, unconfirmed, confirmed) in [
            (false, true, false, Confirm, Run),
            (false, false, false, Refused, Refused),
            (true, false, false, Confirm, Run),
            (true, false, true, Run, Run),
        ] {
            let mut table = Table::default();
            table.plugin_automations.insert(
                "lol".into(),
                PluginAutomations {
                    builtin,
                    accepted,
                    declared_tools: if declared {
                        vec![GAME_ACT.into()]
                    } else {
                        Vec::new()
                    },
                    ..PluginAutomations::default()
                },
            );
            let table = match game {
                Some(json) => table.import_games(&[lol(json)]),
                None => table.with_games(&[]),
            };
            let scope = game.map(|_| Scope::game("lol"));
            for (seen, want) in [(None, unconfirmed), (Some(&effects[..]), confirmed)] {
                let got = table.program_standing_in(&plugin, &request, seen, true, scope.as_ref());
                let kind = match &got {
                    Standing::Confirm { .. } => Confirm,
                    Standing::Run => Run,
                    Standing::Refused { .. } => Refused,
                };
                let want = if *game_denies { Refused } else { want };
                assert_eq!(
                    kind, want,
                    "plugin builtin={builtin} accepted={accepted} {game:?}: {got:?}"
                );
            }
        }
    }
    // 默认（她那一行先问）：要确认的原因说的是“动游戏”那一条
    let Standing::Confirm { reason } = Table::default().with_games(&[]).program_standing_in(
        &Caller::automation("a-1", Author::Player),
        &request,
        None,
        true,
        None,
    ) else {
        panic!("默认要确认")
    };
    assert!(!reason.is_empty());
}

// ---------- 插件带的自动化那一行（ADR 067 第 3 期） ----------

fn plugin_program(plugin: &str) -> Caller {
    Caller::automation(format!("{plugin}.x"), Author::Plugin { id: plugin.into() })
}

fn plugin_row(builtin: bool, accepted: bool) -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        "hello".into(),
        PluginAutomations {
            name: "你好".into(),
            builtin,
            accepted,
            ..PluginAutomations::default()
        },
    );
    table
}

/// ADR 067 两档：第三方插件没点过“好”什么都不能用；点过以后第一档允许、第二档默认关（拒，带 PERMISSION_DENIED）、打开了允许；
/// 内置插件第二档默认开（每条自动化自己的开关管它）。表里还没有的插件按第三方没点过算。
#[test]
fn plugin_automations_follow_the_two_tiers() {
    let program = plugin_program("hello");
    let say = Request::named(crate::catalog::output::SAY, &[]);
    let card = Request::named(crate::catalog::output::CARD, &[]);
    let ask_player = Request::named(crate::catalog::output::ASK_PLAYER, &[]);
    let chat = Request::named(crate::catalog::output::GAME_CHAT, &[]);
    let voice = Request::named(crate::permissions::OUTPUT_GAME_VOICE, &[]);
    let ask = Request::named(crate::catalog::output::ASK, &[]);

    // 表里还没有、或者第三方没点过“好”：一样都不能用
    for table in [Table::default(), plugin_row(false, false)] {
        for request in [&say, &card, &chat, &ask] {
            assert!(
                matches!(table.decide(&program, request), Decision::Deny { .. }),
                "{}",
                request.name
            );
        }
    }

    // 第三方点过“好”：第一档允许，第二档默认关
    let mut table = plugin_row(false, true);
    for request in [&say, &card, &ask_player] {
        assert_eq!(
            table.decide(&program, request),
            Decision::Allow,
            "{}",
            request.name
        );
    }
    for request in [&chat, &voice, &ask] {
        let Decision::Deny { reason } = table.decide(&program, request) else {
            panic!("{} 默认关", request.name)
        };
        assert!(reason.starts_with(PERMISSION_DENIED), "{reason}");
        assert!(reason.contains("你好"), "{reason}");
    }
    // 打开“发到游戏聊天”：它能用，别的第二档照旧关
    table
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .outputs
        .insert(crate::catalog::output::GAME_CHAT.into(), true);
    assert_eq!(table.decide(&program, &chat), Decision::Allow);
    assert!(matches!(
        table.decide(&program, &ask),
        Decision::Deny { .. }
    ));

    // 内置：第二档默认开，玩家可以关
    let mut builtin = plugin_row(true, false);
    for request in [&say, &chat, &voice, &ask] {
        assert_eq!(
            builtin.decide(&program, request),
            Decision::Allow,
            "{}",
            request.name
        );
    }
    builtin
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .outputs
        .insert(crate::catalog::output::ASK.into(), false);
    assert!(matches!(
        builtin.decide(&program, &ask),
        Decision::Deny { .. }
    ));

    // 只有插件带的自动化走这一行：玩家写的自动化照旧借她那一行
    let player = Caller::automation("p", Author::Player);
    assert_eq!(Table::default().decide(&player, &chat), Decision::Allow);
}

/// ADR 067：输出以外的工具——只读的直接允许；第三方动本机 / 动游戏 / 对外的要确认（确认记在这一行，副作用多了要重新确认）；
/// 内置照清单允许。程序自己按键：内置允许，第三方确认过才允许。
#[test]
fn plugin_automation_tools_need_the_players_confirmation() {
    let program = plugin_program("hello");
    let read = Request::named("hello.greet", &[]).with_effect(Effect::Read);
    let local = Request::named("hello.quit", &["writes-settings"]).with_bindable(true);
    let mut table = plugin_row(false, true);
    assert_eq!(table.decide(&program, &read), Decision::Allow);
    assert!(matches!(
        table.decide(&program, &local),
        Decision::Ask { .. }
    ));
    assert!(matches!(
        table.standing(&program, &local, None),
        Standing::Confirm { .. }
    ));
    assert!(matches!(
        table.decide(&program, &Request::program_builtin()),
        Decision::Deny { .. }
    ));
    // 玩家确认了
    {
        let row = table.plugin_automations.get_mut("hello").unwrap();
        row.tools
            .insert("hello.quit".into(), vec!["writes-settings".into()]);
        row.tools.insert(PROGRAM_INPUT.into(), Vec::new());
    }
    let seen = table.plugin_confirmed("hello", "hello.quit");
    assert_eq!(
        table.standing(&program, &local, seen.as_deref()),
        Standing::Run
    );
    assert_eq!(
        table.decide(&program, &Request::program_builtin()),
        Decision::Allow
    );
    // 工具后来多了副作用：要重新确认
    let more = Request::named("hello.quit", &["writes-settings", "deletes-files"]);
    assert!(matches!(
        table.standing(&program, &more, seen.as_deref()),
        Standing::Confirm { .. }
    ));
    // 内置：清单里声明过的才直接允许（ADR 067“内置的照清单里声明的”），没声明的照样要确认
    let mut builtin = plugin_row(true, false);
    assert!(matches!(
        builtin.decide(&program, &local),
        Decision::Ask { .. }
    ));
    builtin
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .declared_tools = vec!["hello.quit".into()];
    assert_eq!(builtin.decide(&program, &local), Decision::Allow);
    builtin
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .declared_tools = vec!["hello.*".into()];
    assert_eq!(builtin.decide(&program, &local), Decision::Allow);
    let other = Request::named("helloworld.quit", &["writes-settings"]);
    assert!(
        matches!(builtin.decide(&program, &other), Decision::Ask { .. }),
        "前缀要到点为止"
    );
    assert_eq!(
        builtin.decide(&program, &Request::program_builtin()),
        Decision::Allow
    );
}

/// ADR 067：叫伙伴每天默认 20 次，玩家能调（有上限）；宿主登记名字和“内置”不动玩家改的。改的时候先在副本上改：没改成的不写一半；
/// 没登记过的插件报错、不建这一行。卸载时去掉这一行，同名再装回来要重新点“好”。
#[test]
fn plugin_rows_keep_what_the_player_set() {
    let dir = tempfile::tempdir().unwrap();
    assert!(store::set_plugin_automations_in(dir.path(), "nobody", |_| Ok(()), &[]).is_err());
    assert!(!store::load_in(dir.path(), None, &[])
        .plugin_automations
        .contains_key("nobody"));
    store::note_plugin_in(dir.path(), "hello", "你好", false, Vec::new(), &[]);
    let row = store::set_plugin_automations_in(
        dir.path(),
        "hello",
        |row| {
            row.accepted = true;
            row.asks_per_day = Some(5);
            Ok(())
        },
        &[],
    )
    .unwrap();
    assert_eq!(row.ask_limit(), Some(5));
    // 改到一半出错：什么都不写
    assert!(store::set_plugin_automations_in(
        dir.path(),
        "hello",
        |row| {
            row.asks_per_day = Some(9);
            Err("坏了".into())
        },
        &[],
    )
    .is_err());
    store::note_plugin_in(dir.path(), "hello", "你好呀", false, Vec::new(), &[]);
    let table = store::load_in(dir.path(), None, &[]);
    let row = &table.plugin_automations["hello"];
    assert!(row.accepted && row.ask_limit() == Some(5) && row.name == "你好呀");
    store::forget_plugin_in(dir.path(), "hello", &[]);
    store::note_plugin_in(dir.path(), "hello", "你好", false, Vec::new(), &[]);
    let again = &store::load_in(dir.path(), None, &[]).plugin_automations["hello"];
    assert!(
        !again.accepted && again.ask_limit() == Some(DEFAULT_ASKS_PER_DAY),
        "重装要重新点“好”"
    );
    assert_eq!(
        PluginAutomations::default().ask_limit(),
        Some(DEFAULT_ASKS_PER_DAY)
    );
    assert_eq!(DEFAULT_ASKS_PER_DAY, 20);
    let huge = PluginAutomations {
        asks_per_day: Some(1_000_000),
        ..PluginAutomations::default()
    };
    assert_eq!(huge.ask_limit(), Some(MAX_ASKS_PER_DAY));
    // 内置插件默认不限（None），可手动设上限，也可设为 0（不限）；第三方设 0 亦为不限
    let builtin_default = PluginAutomations {
        builtin: true,
        ..PluginAutomations::default()
    };
    assert_eq!(builtin_default.ask_limit(), None);
    let builtin_capped = PluginAutomations {
        builtin: true,
        asks_per_day: Some(12),
        ..PluginAutomations::default()
    };
    assert_eq!(builtin_capped.ask_limit(), Some(12));
    let builtin_huge = PluginAutomations {
        builtin: true,
        asks_per_day: Some(1_000_000),
        ..PluginAutomations::default()
    };
    assert_eq!(builtin_huge.ask_limit(), Some(MAX_ASKS_PER_DAY));
    let builtin_zero = PluginAutomations {
        builtin: true,
        asks_per_day: Some(0),
        ..PluginAutomations::default()
    };
    assert_eq!(builtin_zero.ask_limit(), None);
    let third_party_zero = PluginAutomations {
        builtin: false,
        asks_per_day: Some(0),
        ..PluginAutomations::default()
    };
    assert_eq!(third_party_zero.ask_limit(), None);
}

/// ADR 073 第 2 期的五个能力照权限表（“玩家定的”第一条）：查、看偏离、最近输出只读，谁都直接给；`config.set` / `config.revert`
/// 是动本机——她（主会话、后台的事）默认直接改（每次留带「撤销」的回执），玩家写的自动化程序里直接调，外部 Agent 照它的规矩
/// 先问（完全信任的不问）；玩家把她那一行设成先问 / 禁止、只读模式照样管；插件带的自动化要玩家确认。
#[test]
fn config_tools_follow_the_table() {
    use crate::catalog::host;
    let caps = crate::catalog::host::host_capabilities();
    let request = |name: &str| {
        let cap = caps.iter().find(|c| c.name == name).unwrap();
        (cap.side_effects.clone(), cap.effect)
    };
    let her = Caller::companion();
    let background = Caller::Companion { background: true };
    let claude = Caller::external_connection("claude", "c-1");
    let mine = Caller::automation("a-1", Author::Player);
    let farm = Caller::automation("farm.tidy", Author::Plugin { id: "farm".into() });
    let table = Table::default();
    for name in [
        host::TOOL_CONFIG_SEARCH,
        host::TOOL_CONFIG_DIFF,
        host::TOOL_OUTPUT_RECENT,
    ] {
        let (effects, effect) = request(name);
        assert_eq!(effect, crate::catalog::Effect::Read, "{name}");
        let req = Request::new(name, &effects).with_effect(effect);
        for caller in [&her, &background, &claude, &mine] {
            assert_eq!(
                table.decide(caller, &req),
                Decision::Allow,
                "{name} {caller:?}"
            );
        }
        // 第三方插件带的自动化：没点过“好”只读的也不能用；点过的只读直接给
        assert!(
            matches!(table.decide(&farm, &req), Decision::Deny { .. }),
            "{name}"
        );
        let mut accepted = Table::default();
        accepted.plugin_automations.insert(
            "farm".into(),
            PluginAutomations {
                accepted: true,
                ..Default::default()
            },
        );
        assert_eq!(accepted.decide(&farm, &req), Decision::Allow, "{name}");
    }
    for name in [host::TOOL_CONFIG_SET, host::TOOL_CONFIG_REVERT] {
        let (effects, effect) = request(name);
        assert_eq!(effects, [host::WRITES_CONFIG], "{name}");
        assert_eq!(effect, crate::catalog::Effect::Local, "{name}");
        let req = Request::new(name, &effects).with_effect(effect);
        assert_eq!(table.decide(&her, &req), Decision::Allow, "{name}");
        assert_eq!(table.decide(&background, &req), Decision::Allow, "{name}");
        assert_eq!(table.standing(&mine, &req, None), Standing::Run, "{name}");
        assert!(
            matches!(table.decide(&claude, &req), Decision::Ask { ref reason } if reason.contains("动本机")),
            "{name}"
        );
        // 插件带的自动化：第三方没点过“好”什么都不能用；点过的要玩家确认这一个工具
        assert!(
            matches!(table.decide(&farm, &req), Decision::Deny { .. }),
            "{name}"
        );
        let mut accepted = Table::default();
        accepted.plugin_automations.insert(
            "farm".into(),
            PluginAutomations {
                accepted: true,
                ..Default::default()
            },
        );
        assert!(
            matches!(accepted.decide(&farm, &req), Decision::Ask { .. }),
            "{name}"
        );
        // 玩家设的规矩照样管
        for (policy, want) in [
            (
                Policy {
                    mode: Mode::ReadOnly,
                    rules: Default::default(),
                },
                "deny",
            ),
            (
                Policy {
                    mode: Mode::Default,
                    rules: [(name.to_string(), Rule::Ask)].into(),
                },
                "ask",
            ),
            (
                Policy {
                    mode: Mode::Default,
                    rules: [(name.to_string(), Rule::Deny)].into(),
                },
                "deny",
            ),
        ] {
            let got = Table::with_companion(policy).decide(&her, &req);
            let word = match got {
                Decision::Allow => "allow",
                Decision::Ask { .. } => "ask",
                Decision::Deny { .. } => "deny",
            };
            assert_eq!(word, want, "{name}");
        }
        // 外部 Agent 设成完全信任：不问
        let mut trusted = Table::default();
        trusted.external_agents.insert(
            "c-1".into(),
            ExternalAgentRow {
                name: "claude".into(),
                full_trust: true,
            },
        );
        assert_eq!(trusted.decide(&claude, &req), Decision::Allow, "{name}");
    }
    // 改设置的老路照旧先问（没放宽）
    assert!(matches!(
        table.decide(
            &her,
            &Request::named(
                "settings.update",
                &["writes-settings", "may-register-hotkeys"]
            )
        ),
        Decision::Ask { .. }
    ));
}

/// ADR 075 第 1 期：`state.get` / `state.schema` 只读、没有副作用，照权限表和 `kotone.state` 一样判：她、后台的事、外部
/// Agent、玩家写的自动化直接给；第三方插件带的自动化没点过“好”不能用、点过直接给（`state.schema` 程序里本来就调不了，
/// 出口不给自动化）。
#[test]
fn state_tools_follow_the_table_like_kotone_state() {
    use crate::catalog::state;
    let her = Caller::companion();
    let background = Caller::Companion { background: true };
    let claude = Caller::external_connection("claude", "c-1");
    let mine = Caller::automation("a-1", Author::Player);
    let farm = Caller::automation("farm.tidy", Author::Plugin { id: "farm".into() });
    let table = Table::default();
    let mut accepted = Table::default();
    accepted.plugin_automations.insert(
        "farm".into(),
        PluginAutomations {
            accepted: true,
            ..Default::default()
        },
    );
    let like = state::capability();
    let like_req = Request::new(&like.name, &like.side_effects).with_effect(like.effect);
    for cap in [state::get_capability(), state::schema_capability()] {
        assert!(cap.side_effects.is_empty(), "{}", cap.name);
        assert_eq!(cap.effect, crate::catalog::Effect::Read, "{}", cap.name);
        let req = Request::new(&cap.name, &cap.side_effects).with_effect(cap.effect);
        for caller in [&her, &background, &claude, &mine] {
            assert_eq!(
                table.decide(caller, &req),
                Decision::Allow,
                "{} {caller:?}",
                cap.name
            );
            assert_eq!(
                table.decide(caller, &req),
                table.decide(caller, &like_req),
                "{} {caller:?}",
                cap.name
            );
        }
        assert!(
            matches!(table.decide(&farm, &req), Decision::Deny { .. }),
            "{}",
            cap.name
        );
        assert_eq!(
            accepted.decide(&farm, &req),
            Decision::Allow,
            "{}",
            cap.name
        );
    }
}

#[test]
fn llm_complete_follows_caller_rules() {
    use crate::catalog::host::foundation::TOOL_LLM_COMPLETE;
    let caps = crate::catalog::host::host_capabilities();
    let cap = caps.iter().find(|c| c.name == TOOL_LLM_COMPLETE).unwrap();
    assert!(!cap.untrusted);
    assert_eq!(cap.effect, crate::catalog::Effect::External);
    let req = Request::new(&cap.name, &cap.side_effects)
        .with_effect(cap.effect)
        .with_bindable(true);

    let builtin_prog = Caller::automation(
        "interpreter.translate",
        Author::Plugin {
            id: "interpreter".into(),
        },
    );
    let third_party_prog = Caller::automation("tp.auto", Author::Plugin { id: "tp".into() });
    let player_prog = Caller::automation("user.auto", Author::Player);
    let her = Caller::companion();
    let external = Caller::external_connection("claude", "c-1");

    let mut table = Table::default();
    table.plugin_automations.insert(
        "interpreter".into(),
        PluginAutomations {
            builtin: true,
            ..Default::default()
        },
    );
    table.plugin_automations.insert(
        "tp".into(),
        PluginAutomations {
            builtin: false,
            accepted: false,
            ..Default::default()
        },
    );

    // Built-in plugin automation is allowed directly even without declared_tools
    assert_eq!(table.decide(&builtin_prog, &req), Decision::Allow);
    assert_eq!(
        table.program_standing(&builtin_prog, &req, None, true),
        Standing::Run
    );

    // Third-party plugin automation: unaccepted -> Deny; accepted -> Ask (Confirm)
    assert!(matches!(
        table.decide(&third_party_prog, &req),
        Decision::Deny { .. }
    ));
    table.plugin_automations.get_mut("tp").unwrap().accepted = true;
    assert!(matches!(
        table.decide(&third_party_prog, &req),
        Decision::Ask { .. }
    ));
    assert!(matches!(
        table.program_standing(&third_party_prog, &req, None, true),
        Standing::Confirm { .. }
    ));

    // User automation, companion, external agent follow llm-request default Ask
    assert!(matches!(
        table.decide(&player_prog, &req),
        Decision::Ask { .. }
    ));
    assert!(matches!(
        table.program_standing(&player_prog, &req, None, true),
        Standing::Confirm { .. }
    ));
    assert!(matches!(table.decide(&her, &req), Decision::Ask { .. }));
    assert!(matches!(
        table.decide(&external, &req),
        Decision::Ask { .. }
    ));
}
