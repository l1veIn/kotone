//! 原神（第 4 步 5a，ADR 068）从老插件表搬上插件桥：她、自动化、外部 Agent、插件页在老表里看到的原神和以前逐格一样——工具、
//! 副作用标记（询问规则照它）、给谁、马上返回没有、可不可信、要哪个数据开关；数据开关关着时工具不出现、调了回以前那句；数据开关、
//! 风险说明、许可照清单；首页 5b 搬进插件（以前的地址改到插件的首页）；以前推送的卡片地址显示成插件的卡片。

use super::*;
use kotone_core::catalog::tool::Visibility;

fn adapter() -> &'static Arc<PluginEntry> {
    entries()
        .iter()
        .find(|p| p.id == kotone_plugin_genshin::ID)
        .expect("原神在插件表里")
}

/// 一个工具在老表里的一格一格：（名字，副作用标记，给谁，马上返回，不可信，要哪些数据开关）。
type Cells = (
    String,
    Vec<String>,
    Vec<Visibility>,
    bool,
    bool,
    Vec<String>,
);

fn cells(spec: &ToolSpec) -> Cells {
    (
        spec.name.clone(),
        spec.side_effects.clone(),
        spec.visibility.clone(),
        spec.instant,
        spec.untrusted,
        spec.needs.clone(),
    )
}

/// 逐格快照：和搬上桥以前 `GenshinPlugin::tools()`（`git show fab49f45:plugins/genshin/src/lib.rs` 的 `tools()`）一格一格对。
/// 只有一格不同：只给页面的 `genshin.webhook` 以前没标副作用，现在标 `writes-files`（新清单 `effect = "local"`，档位要有标记
/// 对得上；页面上玩家点的不进询问规则，她、自动化、外部 Agent 都调不了它）。新加的 `genshin.cleanup` 谁都不给，不进老表。
#[test]
fn genshin_tools_keep_their_old_cells() {
    let both = vec![Visibility::Model, Visibility::App];
    let bettergi = vec!["bettergi".to_string()];
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let expected: Vec<Cells> = vec![
        (
            "genshin.list".into(),
            vec![],
            both.clone(),
            true,
            false,
            bettergi.clone(),
        ),
        (
            "genshin.status".into(),
            vec![],
            both.clone(),
            true,
            true,
            bettergi.clone(),
        ),
        (
            "genshin.run".into(),
            s(&["launches-program", "sends-game-input"]),
            both.clone(),
            true,
            false,
            bettergi.clone(),
        ),
        (
            "genshin.stop".into(),
            vec![],
            both.clone(),
            true,
            false,
            bettergi.clone(),
        ),
        (
            "genshin.webhook".into(),
            // 以前：vec![]
            s(&["writes-files"]),
            vec![Visibility::App],
            false,
            false,
            bettergi.clone(),
        ),
    ];
    let actual: Vec<Cells> = adapter().tools().iter().map(cells).collect();
    assert_eq!(actual, expected);
    // 每个工具的说明给她看的和清单一样；run 的说明里说的卡片是自带的自动化（不是以前推送的名字）
    let run = adapter()
        .tools()
        .into_iter()
        .find(|t| t.name == kotone_plugin_genshin::TOOL_RUN)
        .unwrap();
    assert!(run.description.contains("BetterGI 任务进度"));
    assert!(!run.description.contains("BetterGI 的运行"));
    // 要确认：sends-game-input 在能力目录里是“游戏”一档
    assert_eq!(run.effect().as_str(), "game");
}

/// 老表里的清单：名字、说明、默认关；数据开关“驱动 BetterGI”（风险说明在它上面，默认开）和许可照新清单；关联原神（和以前的老清单
/// `games = ["genshin"]` 一样，5a 审查：搬上桥时丢了）。首页 5b 搬进插件（ADR 068“文件挪到哪”）：老表里不再列外壳的页面，插件页照
/// 清单 `[[pages]]` 放插件自己的首页；以前的首页地址和以前推送的卡片地址都改到插件的（`ui.open`、旧对话里的卡片）。
#[test]
fn the_old_manifest_carries_sources_notices_and_the_moved_home_page() {
    let m: &PluginEntry = adapter();
    let bridge = kotone_plugin::Manifest::from_toml(kotone_plugin_genshin::MANIFEST).unwrap();
    assert_eq!(m.name, "原神");
    assert_eq!(m.description, bridge.description);
    assert!(!m.enabled_by_default);
    assert_eq!(
        m.games,
        ["genshin"],
        "插件信息、自动化页分组、开局 / 退出复位照它"
    );
    assert_eq!(m.games, kotone_plugin_genshin::GAMES);
    let [source] = m.sources.as_slice() else {
        panic!("{:?}", m.sources)
    };
    assert_eq!(source.id, kotone_plugin_genshin::SOURCE);
    assert_eq!(source.name, "驱动 BetterGI");
    assert!(source.enabled_by_default);
    assert!(source.risk.contains("米哈游"), "{}", source.risk);
    assert_eq!(m.notices.len(), 1);
    assert_eq!(m.notices[0].title, "BetterGI（GPL-3.0）");
    // 外壳里的页面删完了（5b）：老表不列页面，首页是插件清单里的
    assert_eq!(m.manifest_view()["pages"], json!([]));
    assert_eq!(
        page_of(kotone_plugin_genshin::HOME_PAGE),
        Some((kotone_plugin_genshin::ID.to_string(), "原神".to_string()))
    );
    assert_eq!(
        moved_page("ui://kotone/genshin/run"),
        Some(kotone_plugin_genshin::RUN_CARD)
    );
    assert_eq!(
        moved_page("ui://kotone/genshin/home"),
        Some(kotone_plugin_genshin::HOME_PAGE),
        "她的 ui.open、热键记着的旧首页地址落到插件的首页"
    );
    let described = describe(find(kotone_plugin_genshin::ID).unwrap());
    assert_eq!(
        described["pages"],
        json!([{"uri": kotone_plugin_genshin::HOME_PAGE, "title": "原神"}])
    );
    assert_eq!(
        described["oldPages"],
        json!({
            "ui://kotone/genshin/run": kotone_plugin_genshin::RUN_CARD,
            "ui://kotone/genshin/home": kotone_plugin_genshin::HOME_PAGE,
        })
    );
    assert_eq!(
        described["i18n"]["messages"]["en"]["驱动 BetterGI"],
        "Drive BetterGI"
    );
    assert_eq!(
        described["i18n"]["messages"]["en"]["最近的运行"], "Recent runs",
        "首页的字也在插件的翻译里"
    );
}

/// “驱动 BetterGI”关着：她、自动化、外部 Agent、页面的工具清单里没有 genshin.*（老表照 `needs` 认）；调了回以前那句（不叫插件）。
#[test]
fn the_source_switch_hides_and_refuses_the_tools() {
    let builtin = find(kotone_plugin_genshin::ID).unwrap();
    let plugin = entry_of(builtin);
    let PluginKind::Builtin { tools, needs } = &plugin.kind else {
        unreachable!("内置插件")
    };
    let mut settings = kotone_core::settings::Settings::default();
    let entry = settings
        .plugins
        .entry(kotone_plugin_genshin::ID.into())
        .or_default();
    entry.enabled = Some(true);
    let m = &plugin;
    for tool in tools {
        assert!(
            crate::plugins::plugins::source_enabled(&settings, m, &tool.needs[0]),
            "{}",
            tool.name
        );
    }
    settings
        .plugins
        .get_mut(kotone_plugin_genshin::ID)
        .unwrap()
        .sources
        .insert(kotone_plugin_genshin::SOURCE.into(), false);
    assert!(!crate::plugins::plugins::source_enabled(
        &settings,
        m,
        kotone_plugin_genshin::SOURCE
    ));
    for tool in [
        kotone_plugin_genshin::TOOL_LIST,
        kotone_plugin_genshin::TOOL_STATUS,
        kotone_plugin_genshin::TOOL_RUN,
        kotone_plugin_genshin::TOOL_STOP,
        kotone_plugin_genshin::TOOL_WEBHOOK,
    ] {
        let refused = source_off(&plugin, needs, tool, |_| false).expect(tool);
        assert_eq!(
            refused.content,
            json!({"status": "disabled", "text": "原神插件的“驱动 BetterGI”关着"}),
            "{tool}"
        );
        assert!(
            source_off(&plugin, needs, tool, |_| true).is_none(),
            "{tool}"
        );
    }
    // 别的插件的工具没写 needs：不挡
    let music = find("music").unwrap();
    assert!(source_off(&entry_of(music), music.needs, "music.state", |_| false).is_none());
}
