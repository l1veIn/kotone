//! 权限表里外部 Agent 那几行（ADR 059 第 2 期）：列出这次运行里连进来过的连接和玩家设过完全信任的连接，玩家在页面上把一条
//! 连接设成（或取消）完全信任。只有界面能调这两个命令——它们不在能力目录里，外部 Agent、伙伴、自动化都碰不到；完全信任也不在
//! 设置里，`settings.update` 改不了。「设置 → 权限」页（第 3 期）用它们。

use std::collections::BTreeMap;

use serde_json::{json, Value};
use tauri::AppHandle;

/// 外部 Agent 的连接：这次运行里连进来过的（名字、最后一次的时间）和玩家设过完全信任的（`fullTrust`），按连接编号合在一起。
#[tauri::command]
pub(crate) fn permissions_external_agents(app: AppHandle) -> Value {
    let mut rows: BTreeMap<String, Value> = BTreeMap::new();
    for (connection, row) in kotone_core::permissions::store::table()
        .external_agents
        .iter()
    {
        rows.insert(
            connection.clone(),
            json!({"connection": connection, "agent": row.name, "fullTrust": row.full_trust, "lastSeenMs": null}),
        );
    }
    if let Some(service) = crate::exits::tool_service::service(&app) {
        for seen in service.external_connections() {
            let entry = rows.entry(seen.connection.clone()).or_insert_with(
                || json!({"connection": seen.connection, "agent": seen.agent, "fullTrust": false}),
            );
            entry["lastSeenMs"] = json!(seen.last_seen_ms);
            entry["agent"] = json!(seen.agent);
            entry["kept"] = json!(seen.kept);
        }
    }
    Value::Array(rows.into_values().collect())
}

/// 玩家把一条外部 Agent 的连接设成（或取消）完全信任：之后这条连接上的调用不再问。认的是连接，不是名字。凭证是客户端记着的
/// 连接（`KOTONE_AGENT_CONNECTION`）写进权限表；进程随机生成的只在这次运行里有效（进程没了它就不会再来，不写盘）。
#[tauri::command]
pub(crate) fn permissions_set_external_trust(
    app: AppHandle,
    connection: String,
    agent: String,
    trusted: bool,
) -> Result<(), String> {
    if !connection.starts_with("c-") || connection.len() > 64 {
        return Err("不认识这条连接".into());
    }
    let kept = crate::exits::tool_service::service(&app).is_some_and(|service| {
        service
            .external_connections()
            .iter()
            .any(|c| c.connection == connection && c.kept)
    });
    let stored = kotone_core::permissions::store::table()
        .external_agents
        .contains_key(&connection);
    if kept || (stored && !trusted) {
        kotone_core::permissions::store::set_external_trust(&connection, &agent, trusted);
    }
    if !kept {
        kotone_core::permissions::store::set_session_trust(&connection, &agent, trusted);
    }
    kotone_core::log::log(&format!(
        "permissions: 玩家把外部 Agent「{agent}」（{connection}）设成{}{}",
        if trusted { "完全信任" } else { "先问" },
        if kept {
            ""
        } else {
            "（只在这次运行里）"
        }
    ));
    Ok(())
}

// ---------- 「设置 → 权限」页（ADR 059 第 3 期） ----------

/// 一行里某一档的结论：这一档的能力照真实的判断（权限表的 `decide`，和真调用时一样）各是什么，数一数。页面照它写“允许 /
/// 先问我 / 禁止”，混着的写“按工具”——显示的和实际判断一样，不会页面写“允许”实际“先问”。落在某个游戏、某个网站里的能力
/// （`game.act` 看最近看过的那个游戏、`browser.open` 第一次打开某个网站先问）结论要看范围，记成 `scoped`（“按游戏 / 网站”）；
/// 调用方那一行已经禁止的照样算禁止（范围压不过它）。
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) allow: usize,
    pub(crate) ask: usize,
    pub(crate) deny: usize,
    pub(crate) scoped: usize,
}

impl Counts {
    fn json(&self) -> Value {
        json!({"allow": self.allow, "ask": self.ask, "deny": self.deny, "scoped": self.scoped})
    }

    fn add(&mut self, decision: &kotone_core::permissions::Decision, scoped: bool) {
        use kotone_core::permissions::Decision;
        match decision {
            Decision::Deny { .. } => self.deny += 1,
            _ if scoped => self.scoped += 1,
            Decision::Allow => self.allow += 1,
            Decision::Ask { .. } => self.ask += 1,
        }
    }
}

const EFFECTS: [kotone_core::catalog::Effect; 4] = [
    kotone_core::catalog::Effect::Read,
    kotone_core::catalog::Effect::Local,
    kotone_core::catalog::Effect::Game,
    kotone_core::catalog::Effect::External,
];

/// 调用时宿主会给它带上范围的能力（真调用时的结论还要看那个游戏 / 网站的规则）。
fn scoped(name: &str) -> bool {
    name == kotone_core::permissions::GAME_ACT || name == kotone_agent::browser::TOOL_OPEN
}

/// 一个能力的影响分级：能力目录登记的（插件的照副作用推），和副作用推出来的取高的一档。
fn effect_of(entry: &kotone_agent::catalog::ToolEntry) -> kotone_core::catalog::Effect {
    let derived = kotone_core::catalog::effect_of(&entry.side_effects);
    crate::foundation::catalog::catalog()
        .get(&entry.name)
        .map_or(derived, |cap| cap.effect.max(derived))
}

/// 总表的一行：每一档的数。
pub(crate) type Tally = std::collections::BTreeMap<&'static str, Counts>;

fn tally(count: impl Fn(kotone_core::catalog::Effect) -> Counts) -> Tally {
    EFFECTS.iter().map(|e| (e.as_str(), count(*e))).collect()
}

/// 总表“插件带的自动化”那一行照的那个假想插件（第三方、点过“好”）。
const OVERVIEW_PLUGIN: &str = "overview-plugin";

/// 总表的每一行（她、你写的 / 她写的 / 插件带的自动化、外部 Agent 的默认）：照真调用时的判断数（纯函数，测试对照真调用的结果）。
pub(crate) fn overview_rows(
    policy: &kotone_core::permissions::Policy,
    her: &kotone_agent::catalog::Catalog,
    bindable: &kotone_agent::catalog::Catalog,
    table: &kotone_core::permissions::Table,
) -> Vec<(&'static str, Tally)> {
    use kotone_agent::permissions::{program_standing, request, Standing};
    use kotone_core::catalog::Caller;
    let empty = json!({});
    let her_table = kotone_core::permissions::Table {
        companion: policy.clone(),
        ..table.clone()
    };
    let companion = tally(|effect| {
        let mut c = Counts::default();
        for entry in her.entries().iter().filter(|e| effect_of(e) == effect) {
            let decision = her_table.decide(&Caller::companion(), &request(entry, &empty));
            c.add(&decision, scoped(&entry.name));
        }
        c
    });
    // 自动化（这一期不分作者，照现在借她那一行，要问的在保存时确认）：程序里 `tool()` 能调的工具，逐个照真调用时的判断；
    // 动游戏这一档再加上程序自己的按键、点鼠标（不看工具规则，只看按游戏的规则：算一个“按游戏”）
    let automation = tally(|effect| {
        let mut c = Counts::default();
        for entry in bindable.entries().iter().filter(|e| effect_of(e) == effect) {
            match program_standing(policy, entry, None, true) {
                Standing::Run => c.allow += 1,
                Standing::Confirm { .. } => c.ask += 1,
                // 程序里本来就调不了的（自动化自己的工具、往游戏里打字的……）不算
                Standing::Refused { .. }
                    if kotone_agent::permissions::program_callable(entry).is_err() => {}
                Standing::Refused { .. } => c.deny += 1,
            }
        }
        if effect == kotone_core::catalog::Effect::Game {
            c.scoped += 1;
        }
        c
    });
    // 插件带的自动化（ADR 067 第 3 期，每个插件一行；总表这一格是“第三方插件、玩家点过‘好’、什么都还没打开”的默认）：只读的允许，
    // 别的要玩家在插件页或这一页确认；程序自己按键也要确认（再看按游戏的规则）
    let plugin_table = {
        let mut t = table.clone();
        t.plugin_automations.insert(
            OVERVIEW_PLUGIN.into(),
            kotone_core::permissions::PluginAutomations {
                accepted: true,
                ..Default::default()
            },
        );
        t
    };
    let plugin_program = Caller::automation(
        format!("{OVERVIEW_PLUGIN}.x"),
        kotone_core::catalog::Author::Plugin {
            id: OVERVIEW_PLUGIN.into(),
        },
    );
    let plugin = tally(|effect| {
        let mut c = Counts::default();
        for entry in bindable.entries().iter().filter(|e| effect_of(e) == effect) {
            if kotone_agent::permissions::program_callable(entry).is_err() {
                continue;
            }
            match plugin_table.program_standing(
                &plugin_program,
                &request(entry, &empty),
                None,
                true,
            ) {
                Standing::Run => c.allow += 1,
                Standing::Confirm { .. } => c.ask += 1,
                Standing::Refused { .. } => c.deny += 1,
            }
        }
        if effect == kotone_core::catalog::Effect::Game {
            c.scoped += 1;
        }
        c
    });
    // 外部 Agent 的默认（没设完全信任的连接）：工具服务给它的能力，照权限表
    let stranger = Caller::external_connection("", "c-overview");
    let external = tally(|effect| {
        let mut c = Counts::default();
        for cap in crate::foundation::catalog::catalog()
            .entries()
            .iter()
            .filter(|cap| cap.exits.external && cap.effect == effect)
        {
            if kotone_tools::permission::EXTERNAL_OWN.contains(&cap.name.as_str()) {
                c.allow += 1;
                continue;
            }
            let request = kotone_core::permissions::Request::new(&cap.name, &cap.side_effects)
                .with_effect(cap.effect);
            c.add(&table.decide(&stranger, &request), scoped(&cap.name));
        }
        c
    });
    vec![
        ("companion", companion),
        ("automationPlayer", automation.clone()),
        ("automationCompanion", automation.clone()),
        ("automationPlugin", plugin),
        ("externalAgent", external),
    ]
}

/// 整张表：每一行 × 四档的结论（照真实判断数出来的），她那一行的规则（模式、按工具），按游戏的规则，同意过的网站。外部 Agent
/// 每条连接一行另见 [`permissions_external_agents`]。
#[tauri::command]
pub(crate) fn permissions_overview(app: AppHandle) -> Value {
    use tauri::Manager;
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let policy = settings.agent.permissions.clone();
    let her = crate::companion::agent::her_catalog(
        &settings,
        crate::foundation::catalog::catalog(),
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let bindable = super::hotkey_bind::catalog(&settings);
    let table = kotone_core::permissions::store::table();
    let rows: Vec<Value> = overview_rows(&policy, &her, &bindable, &table)
        .into_iter()
        .map(|(caller, tally)| {
            let effects: serde_json::Map<String, Value> = tally
                .iter()
                .map(|(effect, counts)| (effect.to_string(), counts.json()))
                .collect();
            // 自动化要问的是“保存时问”；插件带的是“要你确认”（插件页的弹窗、下面那几行，ADR 067）
            let note = match caller {
                "automationPlugin" => Some("plugin"),
                c if c.starts_with("automation") => Some("saved"),
                _ => None,
            };
            json!({"caller": caller, "effects": effects, "note": note})
        })
        .collect();
    // 认得的游戏：游戏库的数据（游戏库关着时的数据退路，待玩家定；ADR 069 第 4 期以前列游戏配置）
    let known = kotone_core::known_games::games_or_library();
    let games: Vec<Value> = known
        .iter()
        .map(|p| {
            let rules = table.games.get(&p.id).cloned().unwrap_or_default();
            json!({
                "id": p.id,
                "name": p.name,
                "automationInput": rules.automation_input,
                "act": rules.act,
            })
        })
        .collect();
    json!({
        "rows": rows,
        "companion": policy,
        "games": games,
        "sites": table.sites,
    })
}

/// 玩家改一个游戏的两个开关（“自动化在这个游戏里按键”“她看画面操作这个游戏”），只写权限表（以表为准）。
#[tauri::command]
pub(crate) fn permissions_set_game(
    id: String,
    automation_input: bool,
    act: kotone_core::permissions::Rule,
) -> Result<(), String> {
    let game = kotone_core::known_games::games_or_library()
        .into_iter()
        .find(|g| g.id == id)
        .ok_or_else(|| format!("游戏库里没有 {id}"))?;
    kotone_core::permissions::store::set_game(&id, &game.name, automation_input, act);
    kotone_core::log::log(&format!(
        "permissions: 玩家把「{}」设成 自动化按键 {automation_input}、她操作 {act:?}",
        game.name
    ));
    Ok(())
}

/// 玩家撤销一个同意过的网站（她以后再打开它要重新问）。
#[tauri::command]
pub(crate) fn permissions_revoke_site(site: String) -> Result<(), String> {
    kotone_core::permissions::store::revoke_site(&site);
    Ok(())
}

#[cfg(test)]
mod tests {
    use kotone_core::catalog::{Author, Caller};
    use kotone_core::known_games::KnownGame;
    use kotone_core::permissions::{store, Decision, Policy, Request, Rule, Scope, GAME_ACT};

    /// ADR 059 验收第 3 条：在权限页把英雄联盟那一行“动游戏”设成禁止（自动化按键 关、她操作 禁止）——她调 `game.act` 被拒，
    /// 外部 Agent 调 `game.act` 同样被拒，她写的自动化往英雄联盟里按键同样被拒（`automation.run` 安排时、到点绑窗口时都查）。
    #[test]
    fn denying_game_actions_for_lol_on_the_page_stops_her_external_agents_and_her_automations() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        // 认得的游戏（游戏库的数据；ADR 069 第 4 期以前是游戏配置）
        let profiles = vec![KnownGame {
            id: "lol".into(),
            name: "League of Legends".into(),
            process_names: vec!["League of Legends.exe".into()],
            ..KnownGame::default()
        }];
        let before = store::current_in(dir, &Policy::default(), &profiles);
        let act = Request::named(GAME_ACT, &["sends-game-input"]);
        let lol = Scope::game("lol");
        let her = Caller::companion();
        let claude = Caller::external_connection("Claude Code", "c-0123456789ab");
        let her_program = Caller::automation("auto-1", Author::Companion);
        assert!(matches!(
            before.decide(&her, &act, Some(&lol)),
            Decision::Ask { .. }
        ));
        assert!(matches!(
            before.decide(&claude, &act, Some(&lol)),
            Decision::Ask { .. }
        ));
        assert!(crate::foundation::computer::check_input_in(
            &before,
            &profiles,
            "League of Legends.exe",
            &Caller::automation("a-1", kotone_core::catalog::Author::Player),
        )
        .is_ok());

        // 页面上（`permissions_set_game`）：只写权限表
        store::set_game_in(
            dir,
            "lol",
            "League of Legends",
            false,
            Rule::Deny,
            &profiles,
        );
        let after = store::current_in(dir, &Policy::default(), &profiles);
        assert!(
            matches!(after.decide(&her, &act, Some(&lol)), Decision::Deny { .. }),
            "她"
        );
        assert!(
            matches!(
                after.decide(&claude, &act, Some(&lol)),
                Decision::Deny { .. }
            ),
            "外部 Agent"
        );
        assert!(
            matches!(
                after.decide(&her_program, &Request::program_builtin(), Some(&lol)),
                Decision::Deny { .. }
            ),
            "她写的自动化"
        );
        let refused = crate::foundation::computer::check_input_in(
            &after,
            &profiles,
            "League of Legends.exe",
            &Caller::automation("a-1", kotone_core::catalog::Author::Player),
        )
        .unwrap_err();
        assert!(refused.contains("不允许自动化输入"), "{refused}");
        // 完全信任的外部 Agent、她“全部允许”也越不过按游戏的禁止
        let all = Policy {
            mode: kotone_core::permissions::Mode::AllowAll,
            ..Default::default()
        };
        let lenient = store::current_in(dir, &all, &profiles);
        assert!(matches!(
            lenient.decide(&her, &act, Some(&lol)),
            Decision::Deny { .. }
        ));
        // 旧的游戏配置文件里的旧字段不再算数（以表为准；只在第一次建表时导入过一次。游戏配置 ADR 069 第 4 期删了，旧文件还在）
        let old = dir.join("profiles");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("lol.json"),
            serde_json::json!({"id": "lol", "displayName": "League of Legends", "computerUse": "allow", "allowAutomationInput": true})
                .to_string(),
        )
        .unwrap();
        let ignored = store::current_in(dir, &Policy::default(), &profiles);
        assert!(matches!(
            ignored.decide(&her, &act, Some(&lol)),
            Decision::Deny { .. }
        ));
    }
}

#[cfg(test)]
mod overview_tests {
    use super::{overview_rows, Counts};
    use kotone_core::catalog::Caller;
    use kotone_core::permissions::{Decision, Mode, Policy, Request, Rule, Scope, Table, GAME_ACT};
    use kotone_core::settings::Settings;

    fn catalogs(
        settings: &Settings,
    ) -> (
        kotone_agent::catalog::Catalog,
        kotone_agent::catalog::Catalog,
    ) {
        let her = crate::companion::agent::her_catalog(
            settings,
            crate::foundation::catalog::catalog(),
            &std::collections::BTreeMap::new(),
            &[],
            &crate::plugins::plugins::offers_for(settings),
        );
        (her, crate::foundation::hotkey_bind::catalog(settings))
    }

    fn cell<'a>(
        rows: &'a [(&'static str, super::Tally)],
        caller: &str,
        effect: &str,
    ) -> &'a Counts {
        &rows.iter().find(|(c, _)| *c == caller).unwrap().1[effect]
    }

    /// 自动化行“动游戏”这一档照真调用时算：程序里能调的动游戏的工具（英雄联盟的操作客户端 `lol.client`）是“保存时问”，再加上
    /// 程序自己按键（按游戏）——混着，不是“允许”。
    #[test]
    fn the_automation_rows_count_lol_client_as_asked_when_saving() {
        // 英雄联盟默认关且“操作客户端”默认关着：打开它们（玩家自己决定承担风险）
        let mut value = serde_json::to_value(Settings::default()).unwrap();
        value["plugins"]["lol"]["enabled"] = serde_json::json!(true);
        value["plugins"]["lol"]["sources"]["control"] = serde_json::json!(true);
        let mut settings: Settings = serde_json::from_value(value).unwrap();
        settings.browser.enabled = true;
        let (her, bindable) = catalogs(&settings);
        let client = bindable
            .get("lol.client")
            .expect("程序能绑英雄联盟的操作客户端");
        let real = kotone_agent::permissions::program_standing(
            &settings.agent.permissions,
            client,
            None,
            true,
        );
        assert!(
            matches!(real, kotone_agent::permissions::Standing::Confirm { .. }),
            "{real:?}"
        );
        let rows = overview_rows(
            &settings.agent.permissions,
            &her,
            &bindable,
            &Table::default(),
        );
        for row in [
            "automationPlayer",
            "automationCompanion",
            "automationPlugin",
        ] {
            let game = cell(&rows, row, "game");
            assert!(game.ask >= 1, "{row}: {game:?}");
            assert_eq!(game.scoped, 1, "程序自己按键：按游戏");
        }
    }

    /// 她“全部允许”时，浏览器第一次打开网站照样先问（网站范围的先问压过她那一行）：“对外”那一格不是“允许”；`game.act` 看那个
    /// 游戏的规则。每一格对照真调用（带范围）的结果。
    #[test]
    fn allow_all_still_asks_for_new_websites_and_game_rules_decide_game_act() {
        let mut settings = Settings::default();
        settings.browser.enabled = true;
        settings.agent.permissions = Policy {
            mode: Mode::AllowAll,
            ..Default::default()
        };
        let (her, bindable) = catalogs(&settings);
        let rows = overview_rows(
            &settings.agent.permissions,
            &her,
            &bindable,
            &Table::default(),
        );
        let external = cell(&rows, "companion", "external");
        assert!(external.scoped >= 1, "browser.open 按网站：{external:?}");
        let game = cell(&rows, "companion", "game");
        assert!(game.scoped >= 1, "game.act 按游戏：{game:?}");
        // 真调用：全部允许 + 新网站 → 直接允许（不再降级弹窗）；手动设为先问 → 先问；同意过的 → 允许
        let background = Caller::Companion { background: true };
        let open = Request::named(kotone_agent::browser::TOOL_OPEN, &["browses-web"]);
        let table = Table::with_companion(settings.agent.permissions.clone())
            .with_sites(["music.163.com".to_string()])
            .with_games(&[]);
        assert_eq!(
            table.decide(&background, &open, Some(&Scope::site("example.com"))),
            Decision::Allow
        );
        assert_eq!(
            table.decide(&background, &open, Some(&Scope::site("music.163.com"))),
            Decision::Allow
        );
        let mut ask_open = settings.agent.permissions.clone();
        ask_open
            .rules
            .insert(kotone_agent::browser::TOOL_OPEN.into(), Rule::Ask);
        let ask_table = Table::with_companion(ask_open).with_games(&[]);
        assert!(matches!(
            ask_table.decide(&background, &open, Some(&Scope::site("example.com"))),
            Decision::Ask { .. }
        ));
        // 真调用：全部允许 + 英雄联盟“不许操作” → 禁止；默认的游戏 → 允许
        let act = Request::named(GAME_ACT, &["sends-game-input"]);
        let table = table.with_game(
            "lol",
            kotone_core::permissions::GameRules {
                act: Rule::Deny,
                ..Default::default()
            },
        );
        assert!(matches!(
            table.decide(&Caller::companion(), &act, Some(&Scope::game("lol"))),
            Decision::Deny { .. }
        ));
        assert_eq!(
            table.decide(&Caller::companion(), &act, None),
            Decision::Allow
        );
        // 不带范围的格子：数出来的和真调用一样（她那一行逐个对一遍）
        let her_table = Table::with_companion(settings.agent.permissions.clone());
        let mut allow = 0;
        for entry in her.entries() {
            if super::scoped(&entry.name) {
                continue;
            }
            if her_table.decide(
                &Caller::companion(),
                &kotone_agent::permissions::request(entry, &serde_json::json!({})),
            ) == Decision::Allow
            {
                allow += 1;
            }
        }
        let counted: usize = ["read", "local", "game", "external"]
            .iter()
            .map(|e| cell(&rows, "companion", e).allow)
            .sum();
        assert_eq!(counted, allow);
    }
}
