//! CS2（第 4 步 7a，ADR 068）从老插件表搬上插件桥：她、自动化、外部 Agent、插件页在老表里看到的 CS2 和以前逐格一样——工具、
//! 副作用标记（询问规则照它）、给谁、马上返回没有、可不可信、要哪个数据开关；页面 7a 还在外壳里（老表照列）。新加的数据开关
//! “收 CS2 的数据”7a 审查后照开关做到底：这一局的两个工具、“这一局”“下包倒数”两个页面要它开着。玩家在插件页关掉 CS2 时
//! 外壳先调 `cs2.cleanup` 再停（以前的老插件被关掉时也删 Kotone 写的 cfg）。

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
///   新清单的工具没有“结果用哪个页面显示”这一格（MCP Apps 的 `_meta.ui.resourceUri`，内置插件的工具 7b 跟着页面一起做），7a
///   没有了：她调了只说话、不出卡片（报告里列为玩家看得到的变化）。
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
            // 以前：Some("ui://kotone/cs2/match")
            None,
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

/// 老表里的清单：名字、说明、默认开、关联 CS2（和以前的老清单一样）；三个页面 7a 还在外壳里，老表照列（地址、标题和以前一样，
/// 她的 `ui.open`、热键打得开）；插件页的 `bridge` 没有插件自己的页面。数据开关“收 CS2 的数据”是新的（以前没有数据开关：
/// 插件报“收不到数据”要报在一个开关上，ADR 075），没有风险说明、许可（官方接口）。翻译里有自带的自动化的名字。
#[test]
fn the_old_manifest_keeps_the_shell_pages_and_games() {
    let m = adapter().manifest();
    let bridge = kotone_plugin::Manifest::from_toml(kotone_plugin_cs2::MANIFEST).unwrap();
    assert_eq!(m.name, "CS2");
    assert_eq!(m.description, bridge.description);
    assert!(m.enabled_by_default);
    assert_eq!(m.games, ["cs2"]);
    let pages: Vec<(String, String)> = m
        .pages
        .iter()
        .map(|p| (p.uri.clone(), p.title.clone()))
        .collect();
    assert_eq!(
        pages,
        [
            ("ui://kotone/cs2/home".to_string(), "CS2".to_string()),
            ("ui://kotone/cs2/match".to_string(), "这一局".to_string()),
            ("ui://kotone/cs2/bomb".to_string(), "下包倒数".to_string()),
        ],
        "和以前的老清单 [[pages]] 一样"
    );
    // 以前都不要数据开关；7a 审查后“这一局”“下包倒数”要“收 CS2 的数据”开着（关着时没有这一局），首页不要
    let needs: Vec<Vec<String>> = m.pages.iter().map(|p| p.needs.clone()).collect();
    assert_eq!(
        needs,
        [vec![], vec!["gsi".to_string()], vec!["gsi".to_string()]]
    );
    let [source] = m.sources.as_slice() else {
        panic!("{:?}", m.sources)
    };
    assert_eq!(source.id, kotone_plugin_cs2::SOURCE);
    assert_eq!(source.name, "收 CS2 的数据");
    assert!(source.enabled_by_default);
    assert!(source.risk.is_empty(), "官方接口，没有风险说明");
    assert!(m.notices.is_empty());
    let described = describe(find(kotone_plugin_cs2::ID).unwrap());
    assert_eq!(described["pages"], json!([]), "7b 才有插件自己的页面");
    assert!(described.get("oldPages").is_none());
    assert_eq!(
        described["i18n"]["messages"]["en"]["下包倒数"],
        "Bomb countdown"
    );
    // 别的内置插件老表里不列外壳的页面（外壳里的页面只剩 CS2 的）
    for other in adapters()
        .iter()
        .filter(|p| p.manifest().id != kotone_plugin_cs2::ID)
    {
        assert!(other.manifest().pages.is_empty(), "{}", other.manifest().id);
    }
    // 自带的自动化四条都交给宿主
    let bundled = automations();
    let (_, files) = bundled
        .iter()
        .find(|(id, _)| id == kotone_plugin_cs2::ID)
        .expect("CS2 带了自动化");
    assert_eq!(files.len(), 4);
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
