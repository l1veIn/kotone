//! CS2（第 4 步 7a，ADR 068）从老插件表搬上插件桥：她、自动化、外部 Agent、插件页在老表里看到的 CS2 和以前逐格一样——工具、
//! 副作用标记（询问规则照它）、给谁、马上返回没有、可不可信、要哪个数据开关、结果用哪个页面显示。新加的数据开关
//! “收 CS2 的数据”7a 审查后照开关做到底：这一局的两个工具要它开着。玩家在插件页关掉 CS2 时外壳先调 `cs2.cleanup` 再停（以前的
//! 老插件被关掉时也删 Kotone 写的 cfg）。
//!
//! 第 4 步 7b：页面搬进插件（MCP App：首页 `ui://cs2/home`，“这一局”“下包倒数”成了插件的两种卡片），老表不再列外壳的页面，
//! 以前的三个地址照 `OLD_PAGES` 改过来（`the_old_manifest_keeps_the_shell_pages_and_games` 改名
//! `the_old_manifest_keeps_the_games_and_the_old_pages_move`，查的从“老表照列三个外壳页面”换成“插件页给首页、旧地址改到哪”）；
//! `cs2.state` 的结果页面补回来（“这一局”卡片，在打的时候带；7b 审查后照清单 `[[tools]] result_card`，外壳不再有自己的表，
//! 对外不带卡片地址）。

use super::*;
use kotone_plugin_api::Visibility;

fn adapter() -> &'static Arc<dyn Plugin> {
    adapters()
        .iter()
        .find(|p| p.manifest().id == kotone_plugin_cs2::ID)
        .expect("CS2 包成了老插件")
}

/// 一个工具在老表里的一格一格：（名字，副作用标记，给谁，马上返回，不可信，要哪些数据开关，结果用哪个页面显示）。
type Cells = (
    String,
    Vec<String>,
    Vec<Visibility>,
    bool,
    bool,
    Vec<String>,
    Option<String>,
);

fn cells(spec: &ToolSpec) -> Cells {
    (
        spec.name.clone(),
        spec.side_effects.clone(),
        spec.visibility.clone(),
        spec.instant,
        spec.untrusted,
        spec.needs.clone(),
        spec.page.clone(),
    )
}

/// 逐格快照：和搬上桥以前 `kotone_plugin_cs2::specs()`（`git show 48e4d87c:plugins/cs2/src/lib.rs` 的 `specs()`）一格一格对。
/// 两格不同，都写在下面：
/// - 只给页面的 `cs2.cfg` 以前没标副作用，现在标 `writes-files`（新清单 `effect = "local"`，档位要有标记对得上；页面上玩家点的
///   不进询问规则，她、自动化、外部 Agent 都调不了它）。
/// - `cs2.state` 以前的结果用外壳的“这一局”页面显示（`page = ui://kotone/cs2/match`：她调了以后聊天里出一张这一局的卡片）；
///   7a 没有了，7b 补回：现在是插件的“这一局”卡片 `ui://cs2/cards/match`（旧地址照 `OLD_PAGES` 改到它；7b 审查后照清单的
///   `result_card`），同样只在打的时候带（[`the_result_card_comes_from_the_manifest`]）。
///
/// - `cs2.state` / `cs2.rounds` 以前不要数据开关（以前没有数据开关），7a 审查后要“收 CS2 的数据”（关着时她的清单里没有、
///   调了回“数据开关关着”）。
///
/// 新加的 `cs2.cleanup` 谁都不给，不进老表。
#[test]
fn cs2_tools_keep_their_old_cells() {
    let both = vec![Visibility::Model, Visibility::App];
    let app = vec![Visibility::App];
    let expected: Vec<Cells> = vec![
        (
            "cs2.state".into(),
            vec![],
            both.clone(),
            true,
            false,
            // 以前：vec![]
            vec!["gsi".into()],
            // 以前：Some("ui://kotone/cs2/match")（7a 是 None）；旧地址照 OLD_PAGES 改到它
            Some(kotone_plugin_cs2::MATCH_CARD.into()),
        ),
        (
            "cs2.rounds".into(),
            vec![],
            both.clone(),
            true,
            false,
            // 以前：vec![]
            vec!["gsi".into()],
            None,
        ),
        (
            "cs2.status".into(),
            vec![],
            app.clone(),
            false,
            false,
            vec![],
            None,
        ),
        (
            "cs2.cfg".into(),
            // 以前：vec![]
            vec!["writes-files".to_string()],
            app.clone(),
            false,
            false,
            vec![],
            None,
        ),
    ];
    let actual: Vec<Cells> = adapter().tools().iter().map(cells).collect();
    assert_eq!(actual, expected);
    // 说明一字不差搬过来（给她看的那两句的指纹在 exits 快照里逐格比）；cs2.cfg 的参数照旧
    let cfg = adapter()
        .tools()
        .into_iter()
        .find(|t| t.name == kotone_plugin_cs2::TOOL_CFG)
        .unwrap();
    assert_eq!(
        cfg.parameters,
        json!({"type": "object", "additionalProperties": false, "required": ["write"], "properties": {
            "write": {"type": "boolean", "description": "写不写"}
        }})
    );
    assert_eq!(
        kotone_plugin_cs2::OLD_PAGES
            .iter()
            .find(|(old, _)| *old == "ui://kotone/cs2/match")
            .map(|(_, new)| *new),
        Some(kotone_plugin_cs2::MATCH_CARD),
        "以前的结果页面就是现在的卡片"
    );
    // 只给页面的两个：她、外部 Agent、自动化都没有
    for name in [kotone_plugin_cs2::TOOL_STATUS, kotone_plugin_cs2::TOOL_CFG] {
        for audience in [
            Audience::Companion,
            Audience::External,
            Audience::Automation,
        ] {
            assert!(!audiences().sees(name, audience), "{name}");
        }
        assert!(audiences().sees(name, Audience::Page), "{name}");
    }
    for name in [
        kotone_plugin_cs2::TOOL_STATE,
        kotone_plugin_cs2::TOOL_ROUNDS,
    ] {
        for audience in [
            Audience::Companion,
            Audience::External,
            Audience::Automation,
            Audience::Page,
        ] {
            assert!(audiences().sees(name, audience), "{name}");
        }
    }
}

/// 老表里的清单：名字、说明、默认开、关联 CS2（和以前的老清单一样）；页面 7b 是插件自己的 MCP App，老表不列，插件页的 `bridge`
/// 给首页（标题和以前的老清单一样）；以前的三个地址（她的 `ui.open`、热键、以前对话里的卡片记着的）照旧地址表改到首页、两种
/// 卡片。数据开关“收 CS2 的数据”是新的（以前没有数据开关：插件报“收不到数据”要报在一个开关上，ADR 075），没有风险说明、许可
/// （官方接口）。翻译里有自带的自动化的名字、页面的字。
#[test]
fn the_old_manifest_keeps_the_games_and_the_old_pages_move() {
    let m = adapter().manifest();
    let bridge = kotone_plugin::Manifest::from_toml(kotone_plugin_cs2::MANIFEST).unwrap();
    assert_eq!(m.name, "CS2");
    assert_eq!(m.description, bridge.description);
    assert!(m.enabled_by_default);
    assert_eq!(m.games, ["cs2"]);
    // 以前老清单的 [[pages]]（7a 照列的外壳页面）：首页 “CS2”、“这一局”、“下包倒数”。7b 起首页是插件清单的 [[pages]]（标题
    // 一样、不要数据开关），后两个是插件的卡片（标题一样）；老表不列
    assert!(m.pages.is_empty(), "{:?}", m.pages);
    let pages: Vec<(&str, &str, &[String])> = bridge
        .pages
        .iter()
        .map(|p| (p.uri.as_str(), p.title.as_str(), p.needs.as_slice()))
        .collect();
    assert_eq!(pages, [(kotone_plugin_cs2::HOME_PAGE, "CS2", &[][..])]);
    let cards: Vec<(&str, &str)> = bridge
        .cards
        .iter()
        .map(|c| (c.uri.as_str(), c.title.as_str()))
        .collect();
    assert_eq!(
        cards,
        [
            (kotone_plugin_cs2::BOMB_CARD, "下包倒数"),
            (kotone_plugin_cs2::MATCH_CARD, "这一局"),
        ]
    );
    for (old, new) in [
        ("ui://kotone/cs2/home", kotone_plugin_cs2::HOME_PAGE),
        ("ui://kotone/cs2/match", kotone_plugin_cs2::MATCH_CARD),
        ("ui://kotone/cs2/bomb", kotone_plugin_cs2::BOMB_CARD),
    ] {
        assert_eq!(moved_page(old), Some(new), "{old}");
        assert_eq!(moved_page(new), None);
    }
    // 她的 `ui.open` 打得开首页；两种卡片不是整页（和原神 5b 的卡片一样，`page_of` 不认）
    assert_eq!(
        page_of(kotone_plugin_cs2::HOME_PAGE),
        Some(("cs2".to_string(), "CS2".to_string()))
    );
    assert_eq!(page_of(kotone_plugin_cs2::MATCH_CARD), None);
    assert_eq!(page_of(kotone_plugin_cs2::BOMB_CARD), None);
    let [source] = m.sources.as_slice() else {
        panic!("{:?}", m.sources)
    };
    assert_eq!(source.id, kotone_plugin_cs2::SOURCE);
    assert_eq!(source.name, "收 CS2 的数据");
    assert!(source.enabled_by_default);
    assert!(source.risk.is_empty(), "官方接口，没有风险说明");
    assert!(m.notices.is_empty());
    let described = describe(find(kotone_plugin_cs2::ID).unwrap());
    assert_eq!(
        described["pages"],
        json!([{"uri": kotone_plugin_cs2::HOME_PAGE, "title": "CS2"}])
    );
    // 卡片的名字（她调 cs2.state 的结果卡片头上一行照它写，和以前的“这一局”一样）
    assert_eq!(
        described["cards"],
        json!([
            {"uri": kotone_plugin_cs2::BOMB_CARD, "title": "下包倒数"},
            {"uri": kotone_plugin_cs2::MATCH_CARD, "title": "这一局"},
        ])
    );
    assert_eq!(
        described["oldPages"],
        json!({
            "ui://kotone/cs2/home": kotone_plugin_cs2::HOME_PAGE,
            "ui://kotone/cs2/match": kotone_plugin_cs2::MATCH_CARD,
            "ui://kotone/cs2/bomb": kotone_plugin_cs2::BOMB_CARD,
        })
    );
    assert_eq!(
        described["i18n"]["messages"]["en"]["下包倒数"],
        "Bomb countdown"
    );
    assert_eq!(described["i18n"]["messages"]["en"]["这一局"], "This match");
    // 内置插件老表里都不列外壳的页面（外壳里的页面 7b 删完了）
    for plugin in adapters() {
        assert!(
            plugin.manifest().pages.is_empty(),
            "{}",
            plugin.manifest().id
        );
    }
    // 自带的自动化四条都交给宿主
    let bundled = automations();
    let (_, files) = bundled
        .iter()
        .find(|(id, _)| id == kotone_plugin_cs2::ID)
        .expect("CS2 带了自动化");
    assert_eq!(files.len(), 4);
}

/// 她调 `cs2.state` 的结果在打的时候带“这一局”的卡片（数据就是结构化结果）：第 4 步 7b 审查后照清单的 `result_card`（插件标准的
/// 一格，以前是外壳里一张 `RESULT_CARDS` 表加 CS2 给的判断）；这一次带不带看插件回没回结构化结果（没在打、数据开关关着时 CS2
/// 只回字，`kotone-plugin-cs2` 的测试锁着）。别的工具不带。对外（工具服务）不带：外部宿主读不到插件桥的卡片。
#[test]
fn the_result_card_comes_from_the_manifest() {
    assert_eq!(
        result_card(kotone_plugin_cs2::TOOL_STATE),
        Some(kotone_plugin_cs2::MATCH_CARD)
    );
    assert_eq!(result_card(kotone_plugin_cs2::TOOL_ROUNDS), None);
    let playing = json!({"playing": true, "map": "de_mirage"});
    let mut out = ToolResult::content(json!("荒漠迷城 我们 1 : 1 对面 · 第 3 回合"));
    out.structured_content = Some(playing.clone());
    let out = with_result_card(kotone_plugin_cs2::TOOL_STATE, out);
    assert_eq!(
        out.ui.as_ref().map(|u| u.uri.as_str()),
        Some(kotone_plugin_cs2::MATCH_CARD)
    );
    assert_eq!(out.structured_content, Some(playing.clone()));
    // 对外：卡片拿掉，结构化结果照给
    let outside = result_for_outside(out.clone()).to_service_json();
    assert!(outside.get("_meta").is_none(), "{outside}");
    assert_eq!(outside["structuredContent"], playing);
    // 没在打：只有字，没有卡片
    let out = with_result_card(
        kotone_plugin_cs2::TOOL_STATE,
        ToolResult::content(json!("{\"status\":\"menu\"}")),
    );
    assert!(out.ui.is_none());
    // 别的工具带了结构化结果也不带卡片
    let mut out = ToolResult::content(json!("回合"));
    out.structured_content = Some(playing);
    assert!(with_result_card(kotone_plugin_cs2::TOOL_ROUNDS, out)
        .ui
        .is_none());
    // 对外的工具清单不带卡片地址（插件页里照旧带：界面找“哪个工具开的这张卡片”）
    let spec = adapter()
        .tools()
        .into_iter()
        .find(|t| t.name == kotone_plugin_cs2::TOOL_STATE)
        .unwrap();
    assert_eq!(spec.page.as_deref(), Some(kotone_plugin_cs2::MATCH_CARD));
    let listed = without_cards_for_outside(spec.service_spec(kotone_plugin_cs2::ID));
    assert_eq!(
        listed["_meta"]["ui"],
        json!({"visibility": ["model", "app"]})
    );
    // 别的插件的页面地址（不是内置插件的卡片）照旧带
    let lol =
        json!({"_meta": {"ui": {"visibility": ["model"], "resourceUri": "ui://kotone/lol/tier"}}});
    assert_eq!(without_cards_for_outside(lol.clone()), lol);
}

/// 7a 审查：玩家在插件页关掉 CS2（[`follow_switch`]）→ 外壳先调 `cs2.cleanup` 再停：Kotone 写的 cfg 删了，Kotone 写之前那里
/// 玩家的同名文件放回去（以前的老插件被关掉时也删）。假的这台电脑：CS2 装在 `target/tmp` 下的临时目录、没开着；端口用系统给的
/// 空闲端口（不占默认端口）。插件停了以后不会再写回去。
#[test]
fn turning_cs2_off_removes_our_cfg_and_puts_the_players_file_back() {
    use kotone_plugin::host::{HostConfig, NoServices, PluginHost, Status};
    use kotone_plugin_cs2::cfg::{self, Where};
    use std::path::PathBuf;

    struct FakeSystem {
        install: PathBuf,
    }
    impl kotone_plugin_cs2::system::System for FakeSystem {
        fn cs2_running(&self) -> bool {
            false
        }
        fn cfg_where(&self) -> Where {
            Where::Dir(cfg::cfg_dir_in(&self.install))
        }
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("target")
        .join("tmp")
        .join("cs2-tests");
    std::fs::create_dir_all(&root).unwrap();
    let tmp = tempfile::tempdir_in(&root).unwrap();
    let install = tmp.path().join("Counter-Strike Global Offensive");
    let cfg_dir = cfg::cfg_dir_in(&install);
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let file = cfg_dir.join(cfg::FILE);
    let players = "\"Someone\" {}";
    std::fs::write(&file, players).unwrap();

    tauri::async_runtime::block_on(async {
        let host = PluginHost::with_runtime(
            HostConfig::new(tmp.path().join("home"), "0.2.0-test"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        let data = host.plugin_dir(kotone_plugin_cs2::ID).join("data");
        std::fs::create_dir_all(&data).unwrap();
        let port = {
            let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        std::fs::write(
            data.join(kotone_plugin_cs2::upgrade::GSI_FILE),
            json!({"port": port, "token": "0123456789abcdef0123456789abcdef"}).to_string(),
        )
        .unwrap();
        let system: Arc<dyn kotone_plugin_cs2::system::System> = Arc::new(FakeSystem { install });
        let cs2 = BUILTINS
            .iter()
            .find(|b| b.manifest == kotone_plugin_cs2::MANIFEST)
            .unwrap();
        host.add(
            parse(cs2),
            Launch::in_process(move || kotone_plugin_cs2::server_with(system.clone())),
        )
        .unwrap();
        host.ensure_started(kotone_plugin_cs2::ID).await.unwrap();
        let started = std::time::Instant::now();
        while !std::fs::read_to_string(&file).is_ok_and(|t| cfg::ours(&t)) {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "cfg 一直没写上"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        follow_switch(&host, kotone_plugin_cs2::ID, false).await;
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            players,
            "删掉 Kotone 写的、放回玩家原来的"
        );
        assert_eq!(
            host.status(kotone_plugin_cs2::ID).unwrap().status,
            Status::Stopped
        );
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            players,
            "停了不再写回去"
        );
        host.shutdown().await;
    });
}
