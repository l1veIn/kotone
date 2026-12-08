//! 当前 0.2.0 权限矩阵核心不变量测试（ADR 059 / 063 / 067 / 原则 7–8）。
//!
//! 锁住核心不变量：
//! - 高危 / 对外 / 动游戏工具对外部 Agent 与伙伴默认不越权（按连接隔离 `full_trust`，按游戏范围禁止不可绕过）；
//! - 只读工具默认放行，页面点击（`Caller::Player`）不被伙伴只读模式或规则误拦；
//! - `automation.run` 发起方取严（第二档输出同时受发起方权限约束，热键 / 事件 / 页面点击不受影响）；
//! - 插件自动化两档默认策略（第三方未接受全拒、接受后一档放行 / 二档默认关、内置默认开可单关）；
//! - 热键升级为自动化绝不放宽权限、不继承热键确认。

use serde_json::json;

use kotone_agent::permissions::{hotkey_standing, program_standing, request};
use kotone_core::agent::{Mode, Rule};
use kotone_core::catalog::{Author, Caller, Effect};
use kotone_core::known_games::KnownGame;
use kotone_core::permissions::{
    Decision, ExternalAgentRow, GameRules, PluginAutomations, Request, Scope, Standing, Table,
    FIRST_TIER_OUTPUTS, MAX_ASKS_PER_DAY, PERMISSION_DENIED, PROGRAM_INPUT, SECOND_TIER_OUTPUTS,
};
use kotone_core::settings::Settings;

const POLICIES: &[&str] = &["default", "readOnly", "allowAll", "deny", "ask", "allow"];

fn settings_with(policy: &str, tool: &str) -> Settings {
    let mut settings = Settings::default();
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

fn table(settings: &Settings) -> Table {
    Table::with_companion(settings.agent.permissions.clone())
}

/// 高危 / 对外 / 动游戏工具对外部 Agent 与伙伴默认不越权，游戏范围与连接隔离均生效。
#[test]
fn high_risk_tools_do_not_bypass_for_external_agent_or_companion() {
    let settings = Settings::default();
    let default_table = table(&settings);
    let catalog = super::catalog::catalog();
    let external = Caller::ExternalAgent {
        name: "AgentA".into(),
        connection: Some("conn-1".into()),
    };

    // 1. 外部 Agent 默认：只读与第一档输出放行；其余动本机 / 动游戏 / 对外一律先问
    for cap in catalog.entries().iter().filter(|c| c.exits.external) {
        let effects: Vec<&str> = cap.side_effects.iter().map(String::as_str).collect();
        let req = Request::named(&cap.name, &effects).with_effect(cap.effect);
        let decision = default_table.decide(&external, &req);
        if cap.effect == Effect::Read || FIRST_TIER_OUTPUTS.contains(&cap.name.as_str()) {
            assert_eq!(decision, Decision::Allow, "外部 Agent 应放行 {}", cap.name);
        } else {
            assert!(
                matches!(decision, Decision::Ask { .. }),
                "外部 Agent 调用高危工具 {} 必须先问，实际：{decision:?}",
                cap.name
            );
        }
    }

    // 2. 外部 Agent 的完全信任按连接隔离：换一条连接冒用同名不继承
    let mut trusted_table = Table::default();
    trusted_table.external_agents.insert(
        "conn-1".into(),
        ExternalAgentRow {
            name: "AgentA".into(),
            full_trust: true,
        },
    );
    let high_risk =
        Request::named("settings.update", &["writes-settings"]).with_effect(Effect::Local);
    assert_eq!(trusted_table.decide(&external, &high_risk), Decision::Allow);
    let impostor = Caller::ExternalAgent {
        name: "AgentA".into(),
        connection: Some("conn-2".into()),
    };
    assert!(matches!(
        trusted_table.decide(&impostor, &high_risk),
        Decision::Ask { .. }
    ));

    // 3. 伙伴默认策略：所有敏感副作用、删除/清空、未知副作用、AI 临时程序一律先问
    for (name, effect) in [
        ("settings.update", "writes-settings"),
        ("connections.set", "writes-credentials"),
        ("connections.delete", "deletes-credentials"),
        ("game.act", "sends-game-input"),
        ("game-voice.say", "speaks-to-teammates"),
        ("app.quit", "quits-application"),
        ("app.restart", "restarts-application"),
        ("plugin.action", "third-party-action"),
        ("plugin.read", "third-party-read"),
        ("mystery.tool", "unknown-future-side-effect"),
    ] {
        let req = Request::named(name, &[effect]);
        assert!(
            matches!(
                default_table.decide(&Caller::companion(), &req),
                Decision::Ask { .. }
            ),
            "伙伴默认调用 {name} ({effect}) 必须先问"
        );
    }
    let delete_req = Request::named("items.delete", &[]);
    let clear_req = Request::named("items.clear", &[]);
    let new_prog = Request::named("automation.run", &[]).with_new_program(Some("say('hi')"));
    for req in [&delete_req, &clear_req, &new_prog] {
        assert!(matches!(
            default_table.decide(&Caller::companion(), req),
            Decision::Ask { .. }
        ));
    }

    // 快捷轮盘（ADR 076）：radial.list 只读默认放行；radial.set_slot / radial.clear_slot 改设置，伙伴与外部 Agent 默认先问
    for name in ["radial.list"] {
        let cap = catalog.get(name).expect(name);
        let effects: Vec<&str> = cap.side_effects.iter().map(String::as_str).collect();
        let req = Request::named(&cap.name, &effects).with_effect(cap.effect);
        assert_eq!(
            default_table.decide(&Caller::companion(), &req),
            Decision::Allow,
            "伙伴默认应放行 {name}"
        );
        assert_eq!(
            default_table.decide(&external, &req),
            Decision::Allow,
            "外部 Agent 默认应放行 {name}"
        );
    }
    for name in ["radial.set_slot", "radial.clear_slot"] {
        let cap = catalog.get(name).expect(name);
        let effects: Vec<&str> = cap.side_effects.iter().map(String::as_str).collect();
        let req = Request::named(&cap.name, &effects).with_effect(cap.effect);
        assert!(
            matches!(
                default_table.decide(&Caller::companion(), &req),
                Decision::Ask { .. }
            ),
            "伙伴默认调用 {name} 必须先问"
        );
        assert!(
            matches!(
                default_table.decide(&external, &req),
                Decision::Ask { .. }
            ),
            "外部 Agent 默认调用 {name} 必须先问"
        );
    }

    // 4. 伙伴显式禁止压过 AllowAll，只读模式拦截非只读工具
    let mut allow_all = Settings::default();
    allow_all.agent.permissions.mode = Mode::AllowAll;
    allow_all
        .agent
        .permissions
        .rules
        .insert("settings.update".into(), Rule::Deny);
    assert!(matches!(
        table(&allow_all).decide(&Caller::companion(), &high_risk),
        Decision::Deny { .. }
    ));

    // 5. 游戏范围规则：禁止自动化输入 / 禁止操作不可绕过；“一直允许”仅对伙伴生效
    let game_id = "demo-game";
    let known = vec![KnownGame {
        id: game_id.into(),
        name: "Demo".into(),
        process_names: vec!["demo.exe".into()],
        ..KnownGame::default()
    }];
    let act_req = Request::named(kotone_core::permissions::GAME_ACT, &["sends-game-input"])
        .with_effect(Effect::Game);
    let no_input = Table::default().import_games(&[(
        game_id.into(),
        GameRules {
            name: "Demo".into(),
            automation_input: false,
            act: Rule::Allow,
        },
    )]);
    for caller in [Caller::companion(), external.clone()] {
        assert!(matches!(
            no_input.decide(&caller, &act_req, Some(&Scope::game(game_id))),
            Decision::Deny { .. }
        ));
    }
    let program = Caller::automation("macro", Author::Player);
    assert!(
        crate::foundation::computer::check_input_in(&no_input, &known, "demo.exe", &program)
            .is_err()
    );

    let allow_her_only = Table::default().import_games(&[(
        game_id.into(),
        GameRules {
            name: "Demo".into(),
            automation_input: true,
            act: Rule::Allow,
        },
    )]);
    assert_eq!(
        allow_her_only.decide(&Caller::companion(), &act_req, Some(&Scope::game(game_id))),
        Decision::Allow
    );
    assert!(matches!(
        allow_her_only.decide(&external, &act_req, Some(&Scope::game(game_id))),
        Decision::Ask { .. }
    ));
}

/// 只读工具默认放行，页面点击（`Caller::Player`）不被伙伴只读模式或单条禁止误拦，网站白名单按域与子域匹配。
#[test]
fn read_only_tools_and_page_clicks_are_never_over_blocked() {
    let catalog = super::catalog::catalog();
    let default_table = Table::default();

    let mut strict_companion = Settings::default();
    strict_companion.agent.permissions.mode = Mode::ReadOnly;
    strict_companion
        .agent
        .permissions
        .rules
        .insert("settings.update".into(), Rule::Deny);
    let strict_table = table(&strict_companion);

    let external = Caller::ExternalAgent {
        name: "Claude".into(),
        connection: None,
    };

    for cap in catalog.entries() {
        let effects: Vec<&str> = cap.side_effects.iter().map(String::as_str).collect();
        let req = Request::named(&cap.name, &effects).with_effect(cap.effect);

        // 页面点击 / 玩家直接操作绝不被误拦
        assert_eq!(
            strict_table.decide(&Caller::Player, &req),
            Decision::Allow,
            "玩家点击 {} 不应被拦截",
            cap.name
        );

        // 只读能力（且非 .delete / .clear）对伙伴和外部 Agent 默认放行
        if cap.effect == Effect::Read
            && !cap.name.ends_with(".delete")
            && !cap.name.ends_with(".clear")
        {
            assert_eq!(
                default_table.decide(&Caller::companion(), &req),
                Decision::Allow,
                "伙伴调用只读能力 {} 应默认放行",
                cap.name
            );
            assert_eq!(
                default_table.decide(&external, &req),
                Decision::Allow,
                "外部 Agent 调用只读能力 {} 应默认放行",
                cap.name
            );
        }
    }

    // 网站范围：同意主域覆盖 www 与子域名，未同意站点先问
    let scoped = Table::default()
        .with_sites(["music.163.com".into()])
        .with_games(&[]);
    let browse = Request::named("browser.open", &["browses-web"]);
    assert_eq!(
        scoped.decide(
            &Caller::companion(),
            &browse,
            Some(&Scope::site("www.music.163.com"))
        ),
        Decision::Allow
    );
    assert_eq!(
        scoped.decide(
            &Caller::companion(),
            &browse,
            Some(&Scope::site("api.music.163.com"))
        ),
        Decision::Allow
    );
    assert!(matches!(
        scoped.decide(
            &Caller::companion(),
            &browse,
            Some(&Scope::site("example.com"))
        ),
        Decision::Ask { .. }
    ));
}

/// `automation.run` 发起方取严（原则 7）：伙伴或外部 Agent 发起运行时，第二档输出同时过发起方权限行，
/// 禁止或需询问均拒（`PERMISSION_DENIED`）；第一档输出与无发起方（热键 / 事件 / 页面点击）不受影响。
#[test]
fn automation_run_enforces_stricter_initiator_permissions() {
    use crate::automation::grants::initiator_gate;

    let untrusted = Caller::ExternalAgent {
        name: "Ext".into(),
        connection: Some("conn-untrusted".into()),
    };
    let trusted = Caller::ExternalAgent {
        name: "Ext".into(),
        connection: Some("conn-trusted".into()),
    };
    let mut t = Table::default();
    t.external_agents.insert(
        "conn-trusted".into(),
        ExternalAgentRow {
            name: "Ext".into(),
            full_trust: true,
        },
    );

    // 未完全信任的外部 Agent：全部第二档输出均拒（PERMISSION_DENIED）；第一档输出放行
    for output in SECOND_TIER_OUTPUTS {
        let err = initiator_gate(&t, std::slice::from_ref(&untrusted), output)
            .expect_err("未信任外部 Agent 不应通过第二档输出");
        assert!(err.starts_with(PERMISSION_DENIED), "{output}: {err}");
        assert!(
            initiator_gate(&t, std::slice::from_ref(&trusted), output).is_ok(),
            "完全信任外部 Agent 应放行 {output}"
        );
        // 热键 / 事件 / 页面 ▶ 点击（无发起方）：不受发起方取严影响
        assert!(
            initiator_gate(&t, &[], output).is_ok(),
            "无发起方应放行 {output}"
        );
    }
    for first_tier in FIRST_TIER_OUTPUTS {
        assert!(
            initiator_gate(&t, std::slice::from_ref(&untrusted), first_tier).is_ok(),
            "第一档输出 {first_tier} 不受发起方取严限制"
        );
    }

    // 伙伴：默认 game-voice.say 需先问 → 运行中无法弹窗，按最保守拒绝；设成只读或显式禁止 game_chat.send 亦拒
    let err = initiator_gate(
        &t,
        &[Caller::companion()],
        kotone_core::permissions::OUTPUT_GAME_VOICE,
    )
    .expect_err("伙伴默认 game-voice.say 需先问，自动化内应拒");
    assert!(err.starts_with(PERMISSION_DENIED), "{err}");

    let mut deny_chat = Table::default();
    deny_chat
        .companion
        .rules
        .insert(kotone_core::catalog::output::GAME_CHAT.into(), Rule::Deny);
    let err = initiator_gate(
        &deny_chat,
        &[Caller::companion()],
        kotone_core::catalog::output::GAME_CHAT,
    )
    .expect_err("伙伴显式禁止 game_chat.send 时应拒");
    assert!(err.starts_with(PERMISSION_DENIED), "{err}");
}

/// 插件自带自动化的两档默认策略（ADR 067 / 原则 8）：
/// - 第三方未点“好”：一档、二档、输入全拒；
/// - 第三方点“好”后：第一档默认开，第二档全部默认关（`PERMISSION_DENIED`），打开单项才放行；
/// - 内置插件：一档与二档默认开，显式关闭单项即拒，叫伙伴默认每日 20 次上限。
#[test]
fn plugin_second_tier_outputs_follow_two_tier_defaults() {
    let mut t = Table::default();
    let third_party = Caller::automation(
        "demo",
        Author::Plugin {
            id: "third-party".into(),
        },
    );
    let builtin = Caller::automation(
        "demo",
        Author::Plugin {
            id: "builtin-demo".into(),
        },
    );

    // 1. 第三方未登记 / 未点“好”：第一档与第二档均拒
    for out in FIRST_TIER_OUTPUTS.iter().chain(SECOND_TIER_OUTPUTS) {
        assert!(
            matches!(
                t.decide(&third_party, &Request::named(out, &[])),
                Decision::Deny { .. }
            ),
            "未接受的第三方插件不应允许 {out}"
        );
    }

    // 2. 第三方点过“好”：第一档允许，第二档默认全拒（带 PERMISSION_DENIED），程序按键默认拒
    t.plugin_automations.insert(
        "third-party".into(),
        PluginAutomations {
            name: "第三方测试".into(),
            builtin: false,
            accepted: true,
            ..PluginAutomations::default()
        },
    );
    for out in FIRST_TIER_OUTPUTS {
        assert_eq!(
            t.decide(&third_party, &Request::named(out, &[])),
            Decision::Allow,
            "已接受的第三方插件应允许第一档 {out}"
        );
    }
    for out in SECOND_TIER_OUTPUTS {
        let dec = t.decide(&third_party, &Request::named(out, &[]));
        assert!(
            matches!(&dec, Decision::Deny { reason } if reason.starts_with(PERMISSION_DENIED)),
            "第三方插件第二档 {out} 默认必须关且带 PERMISSION_DENIED，实际：{dec:?}"
        );
    }
    assert!(matches!(
        t.decide(&third_party, &Request::program_builtin()),
        Decision::Deny { .. }
    ));

    // 单独打开 game_chat.send 后，仅该项放行，其余第二档仍关
    t.plugin_automations
        .get_mut("third-party")
        .unwrap()
        .outputs
        .insert(kotone_core::catalog::output::GAME_CHAT.into(), true);
    assert_eq!(
        t.decide(
            &third_party,
            &Request::named(kotone_core::catalog::output::GAME_CHAT, &[])
        ),
        Decision::Allow
    );
    assert!(matches!(
        t.decide(
            &third_party,
            &Request::named(kotone_core::catalog::output::ASK, &[])
        ),
        Decision::Deny { .. }
    ));

    // 3. 内置插件默认两档全开，显式关掉单项即拒，且 ask_limit 默认不限（None）、手动设上限封顶
    let mut builtin_row = PluginAutomations {
        name: "内置测试".into(),
        builtin: true,
        accepted: true,
        ..PluginAutomations::default()
    };
    assert_eq!(builtin_row.ask_limit(), None);
    builtin_row.asks_per_day = Some(99_999);
    assert_eq!(builtin_row.ask_limit(), Some(MAX_ASKS_PER_DAY));
    builtin_row.asks_per_day = Some(0);
    assert_eq!(builtin_row.ask_limit(), None);
    builtin_row.asks_per_day = None;
    builtin_row
        .outputs
        .insert(kotone_core::permissions::OUTPUT_GAME_VOICE.into(), false);
    t.plugin_automations
        .insert("builtin-demo".into(), builtin_row);

    assert_eq!(
        t.decide(
            &builtin,
            &Request::named(kotone_core::catalog::output::GAME_CHAT, &[])
        ),
        Decision::Allow
    );
    assert_eq!(
        t.decide(
            &builtin,
            &Request::named(kotone_core::catalog::output::ASK, &[])
        ),
        Decision::Allow
    );
    assert!(matches!(
        t.decide(&builtin, &Request::named(kotone_core::permissions::OUTPUT_GAME_VOICE, &[])),
        Decision::Deny { reason } if reason.starts_with(PERMISSION_DENIED)
    ));
    assert_eq!(
        t.decide(&builtin, &Request::program_builtin()),
        Decision::Allow
    );
    let _ = PROGRAM_INPUT;
}

/// ADR 063：热键升级为玩家自动化时绝不放宽权限，也不继承热键上的确认。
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
            let tbl = table(&settings);
            let starters = [
                (
                    "玩家按热键",
                    matches!(
                        hotkey_standing(&tbl, &run_entry, &run_args, None),
                        Standing::Run
                    ),
                ),
                (
                    "她的 saved.<id>",
                    matches!(
                        tbl.decide(&Caller::companion(), &request(&run_entry, &run_args)),
                        Decision::Allow
                    ),
                ),
                (
                    "外部 Agent",
                    matches!(
                        tbl.decide(
                            &Caller::ExternalAgent {
                                name: "test".into(),
                                connection: None,
                            },
                            &request(&run_entry, &run_args),
                        ),
                        Decision::Allow
                    ),
                ),
            ];
            let before = hotkey_standing(&tbl, entry, &json!({}), None);
            let after = program_standing(&tbl, entry, None, true);
            for (starter, starts) in starters {
                checked += 1;
                if starts && !matches!(before, Standing::Run) && matches!(after, Standing::Run) {
                    loosened.push(format!(
                        "{} {policy} {starter}: {before:?} → {after:?}",
                        entry.name
                    ));
                }
                if starts
                    && matches!(before, Standing::Confirm { .. })
                    && !matches!(after, Standing::Confirm { .. })
                {
                    loosened.push(format!(
                        "{} {policy} {starter}: 确认被绕过或变更：{after:?}",
                        entry.name
                    ));
                }
            }
        }
    }
    assert!(checked > 300, "能变成自动化的工具数量异常：{checked}");
    assert!(loosened.is_empty(), "比原来的热键放行了：{loosened:#?}");
    assert_eq!(
        crate::foundation::hotkey_bind::program_kind(&base, &bindable, "ui.open"),
        ToolInProgram::Runs,
        "打开页面变成的 ui.open 程序里能调、不用问"
    );
}
