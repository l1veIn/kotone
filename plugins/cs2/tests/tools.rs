//! CS2 插件（第 4 步 7a 走插件桥）经假宿主调：清单、自带的自动化、技能、英文对得上；用临时目录当 CS2 的安装目录，真的往插件的
//! 端口发 GSI 的 POST（`tests/fixtures/` 里照 Valve 文档合成的样例）→ 事件、状态表、`cs2.state` / `cs2.rounds` / `cs2.status`；
//! cfg 的写、删、等 CS2 关了再写、备份；卸载时的 cleanup 删 cfg 放回备份；数据源状态。不碰真的 Steam / CS2（CS2 开没开着、
//! 装在哪是假系统说的），不占默认端口。
//!
//! 以前 `src/lib.rs` 的测试（老宿主的清单 / 工具说明）第 4 步 7a 换成这里：`manifest_and_tools_are_valid` → 清单校验 + 工具给谁
//! （老工具说明的“马上返回”“只给页面”这些搬到了外壳的内置插件表，逐格断言在外壳的 exits 快照）；以前查“没有数据开关”，现在
//! 有一个数据开关 `gsi`（`source.status` 要报在它上面），照样没有风险说明和许可；`prefs_default_to_writing_the_cfg_on_the_default_port`
//! → 端口、令牌记在数据目录（`the_address_is_kept_in_the_data_dir`）、“写入游戏的配置文件”缺省开（清单的 default）；
//! `messages_match_the_manifest` → 推送没了，旧页面的 Paraglide 文案对清单的那部分只剩名字、说明、事件（`old_page_messages_match_the_manifest`），
//! 插件自己的英文另查（`every_player_facing_text_has_an_english_translation`）。
//!
//! 第 4 步 7b（界面搬进插件）：`old_page_messages_match_the_manifest` 跟着旧页面的 Paraglide 文案（`messages/zh-CN.json`、
//! 外壳的 Paraglide 键）删了，它查的名字、说明、事件都在 `every_player_facing_text_has_an_english_translation` 的清单那几项里（照 5b
//! 原神的先例）；那一条加查页面、卡片里的字和嵌进页面的翻译。清单那一条从“页面 7b 才进清单、外壳的 SHELL_PAGES”改查 `[[pages]]`、
//! `[[cards]]`、旧地址表、首页只调给页面的工具。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cs2::cfg::{self, Where};
use cs2::system::System;
use kotone_plugin::bridge::Dirs;
use kotone_plugin::testing::{Fake, FakeHost};
use kotone_plugin_cs2 as cs2;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 假的这台电脑：CS2 开没开着由测试说；CS2 装在临时目录里（或者没装；测试能把它挪走），数着看了几次进程、找了几次。
struct FakeSystem {
    running: AtomicBool,
    install: std::sync::Mutex<Option<PathBuf>>,
    snapshots: AtomicUsize,
    locates: AtomicUsize,
}

impl System for FakeSystem {
    fn cs2_running(&self) -> bool {
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        self.running.load(Ordering::SeqCst)
    }

    fn cfg_where(&self) -> Where {
        self.locates.fetch_add(1, Ordering::SeqCst);
        match &*self.install.lock().unwrap() {
            Some(dir) => Where::Dir(cfg::cfg_dir_in(dir)),
            None => Where::NotInstalled,
        }
    }
}

fn dirs(root: &Path) -> Dirs {
    let text = |sub: &str| root.join(sub).to_string_lossy().into_owned();
    Dirs {
        data: text("data"),
        cache: text("cache"),
        logs: text("logs"),
    }
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

struct Rig {
    _tmp: tempfile::TempDir,
    cfg_dir: PathBuf,
    data: PathBuf,
    /// 起来以前记进数据目录的端口（插件照它开；真绑上的看 [`Rig::bound`]）。
    port: u16,
    system: Arc<FakeSystem>,
    /// 数据开关“收 CS2 的数据”（外壳交进来的那个，测试拨）。
    switch: Arc<AtomicBool>,
    host: FakeHost,
}

struct Setup {
    installed: bool,
    running: bool,
    settings: Map<String, Value>,
    /// 事先放在 cfg 目录里的同名文件（不是 Kotone 写的）。
    foreign: Option<&'static str>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            installed: true,
            running: false,
            settings: Map::new(),
            foreign: None,
        }
    }
}

impl Rig {
    /// 插件真绑上的端口：插件自己记在数据目录里的（`gsi.json`，开端口时换了端口就改写它，cfg 照它写）。第 4 步 9e-2：满负载下
    /// 测试取的空闲端口（[`Rig::port`]）在放掉以后、或者数据开关关着端口空出来的时候会被别的测试占走，插件照规矩往后换一个，
    /// 测试还连原来那个就连不上（`the_data_switch_is_honoured_all_the_way` 挂过“一直没有：端口开回来”）——照原神 8d-x，连端口都读这里。
    /// 9e-2 审查：文件还没有、读到的解析不了（插件现在是写临时文件再改名，这里照样不假设）就是 `None`，在 [`eventually`]
    /// 里当“还没好”。
    fn bound(&self) -> Option<u16> {
        let text = std::fs::read_to_string(self.data.join(cs2::upgrade::GSI_FILE)).ok()?;
        let saved: Value = serde_json::from_str(&text).ok()?;
        u16::try_from(saved.get("port")?.as_u64()?).ok()
    }

    /// 等到读得出插件真绑上的端口（[`Rig::bound`]）。
    async fn bound_port(&self) -> u16 {
        let mut port = None;
        eventually("读得出插件绑的端口", || {
            port = self.bound();
            port.is_some()
        })
        .await;
        port.unwrap()
    }
}

/// 装上插件：CS2 装在临时目录里（有 cfg 目录），端口和令牌事先写进数据目录（系统给的空闲端口，不占默认端口）。
async fn rig_with(setup: Setup) -> Rig {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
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
    if let Some(text) = setup.foreign {
        std::fs::write(cfg_dir.join(cfg::FILE), text).unwrap();
    }
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let port = {
        let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        probe.local_addr().unwrap().port()
    };
    std::fs::write(
        data.join(cs2::upgrade::GSI_FILE),
        json!({"port": port, "token": TOKEN}).to_string(),
    )
    .unwrap();
    let system = Arc::new(FakeSystem {
        running: AtomicBool::new(setup.running),
        install: std::sync::Mutex::new(setup.installed.then_some(install)),
        snapshots: AtomicUsize::new(0),
        locates: AtomicUsize::new(0),
    });
    let switch = Arc::new(AtomicBool::new(true));
    let host = FakeHost::start_with(
        cs2::server_switched(system.clone(), {
            let switch = switch.clone();
            Arc::new(move || switch.load(Ordering::SeqCst))
        }),
        Fake {
            builtin: true,
            dirs: Some(dirs(tmp.path())),
            settings: setup.settings,
            settings_version: 1,
            ..Fake::default()
        },
    )
    .await
    .expect("CS2 插件装得上");
    Rig {
        _tmp: tmp,
        cfg_dir,
        data,
        port,
        system,
        switch,
        host,
    }
}

async fn rig() -> Rig {
    rig_with(Setup::default()).await
}

/// 等后台（一启动就开端口、写 cfg、写状态）做完。
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "一直没有：{what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 调工具，回自动化拿到的那份：结构化的结果；没有结构化结果时是字（JSON，`cs2.state` 没在打时只回字，第 4 步 7b 审查）。
async fn call(rig: &Rig, tool: &str, args: Value) -> Value {
    let out = rig.host.call_tool(tool, args).await.unwrap();
    assert!(!out.is_error, "{tool}: {}", out.text);
    out.structured.unwrap_or_else(|| {
        serde_json::from_str(&out.text).unwrap_or_else(|e| panic!("{tool}: {e}: {}", out.text))
    })
}

/// 一份样例（`tests/fixtures/<name>.json`），可以改几处。
fn fixture(name: &str) -> Value {
    let text = match name {
        "menu" => include_str!("fixtures/menu.json"),
        "warmup" => include_str!("fixtures/warmup.json"),
        "planted" => include_str!("fixtures/live_bomb_planted.json"),
        "dead" => include_str!("fixtures/dead_spectating_teammate.json"),
        "spectating" => include_str!("fixtures/spectating_countdown.json"),
        "gameover" => include_str!("fixtures/gameover.json"),
        _ => panic!("{name}"),
    };
    serde_json::from_str(text).unwrap()
}

/// 像 CS2 那样往插件的端口 POST 一份，回状态行。
async fn post(rig: &Rig, body: &Value) -> String {
    let body = body.to_string();
    let port = rig.bound_port().await;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let request = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        port,
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    out.lines().next().unwrap_or_default().to_string()
}

fn events_named(rig: &Rig, name: &str) -> Vec<Value> {
    rig.host
        .events()
        .into_iter()
        .filter(|e| e.event == name)
        .map(|e| e.data)
        .collect()
}

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(cs2::MANIFEST).unwrap()
}

// ---------------------------------------------------------------- 清单、自动化、技能、英文

/// 清单合规、只依赖插件桥；工具给谁、事件、状态表、设置、数据开关、卸载时的 cleanup、首页和两种卡片、旧地址都在；首页只调这个
/// 插件给页面的工具。
#[test]
fn the_manifest_is_valid_and_the_crate_only_depends_on_the_bridge() {
    use kotone_plugin::manifest::{Activation, ActivationMode, Audience, Effect};
    let manifest = manifest();
    let problems: Vec<_> = manifest
        .validate(&kotone_plugin::Rules { builtin: true })
        .into_iter()
        .filter(|p| p.is_error())
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let cargo = include_str!("../Cargo.toml");
    for line in cargo
        .lines()
        .filter(|l| l.trim_start().starts_with("kotone"))
    {
        let name = line.trim_start().split(['.', ' ', '=']).next().unwrap();
        assert_eq!(name, "kotone-plugin", "{line}");
    }
    assert_eq!(manifest.id, cs2::ID);
    assert_eq!(
        manifest.activation,
        Some(Activation::Mode(ActivationMode::Always)),
        "CS2 只在启动时读 cfg：要在它开之前写好；插件页的状态 CS2 关着时也要看得到"
    );
    let everyone = [
        Audience::Companion,
        Audience::Automation,
        Audience::External,
        Audience::Page,
    ];
    let tool = |name: &str| manifest.tools.iter().find(|t| t.name == name).unwrap();
    for name in [cs2::TOOL_STATE, cs2::TOOL_ROUNDS] {
        assert_eq!(
            tool(name).visible_to,
            everyone,
            "{name}：和以前一样给模型、给页面"
        );
        assert_eq!(tool(name).effect, Effect::Read);
    }
    for name in [cs2::TOOL_STATUS, cs2::TOOL_CFG] {
        assert_eq!(tool(name).visible_to, [Audience::Page], "{name} 只给页面");
    }
    assert_eq!(
        tool(cs2::TOOL_CFG).effect,
        Effect::Local,
        "改游戏目录里的文件"
    );
    assert!(tool(cs2::TOOL_CLEANUP).visible_to.is_empty());
    let names: Vec<&str> = manifest.events.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "cs2.round_started",
            "cs2.round_ended",
            "cs2.bomb_planted",
            "cs2.bomb_defused",
            "cs2.bomb_exploded",
            "cs2.halftime",
            "cs2.match_point",
            "cs2.match_ended",
            "cs2.my_death",
            // 7a 审查加的：新的一张图（声明 starts_match）
            "cs2.match_started",
        ],
        "以前的九件事，名字一个没改；加了一件"
    );
    let started = manifest.event("cs2.match_started").unwrap();
    assert!(started.starts_match, "每局一次、每局叫她的次数按每张图清零");
    assert!(manifest.events.iter().filter(|e| e.starts_match).count() == 1);
    for event in &manifest.events {
        assert_eq!(event.needs, [cs2::SOURCE], "{}", event.name);
    }
    assert!(manifest.state.is_some());
    let declares = manifest.declares.as_ref().unwrap();
    assert_eq!(declares.cleanup.as_deref(), Some(cs2::TOOL_CLEANUP));
    assert_eq!(declares.external_writes.len(), 1);
    assert!(
        declares.external_writes[0].contains(cfg::FILE)
            && declares.external_writes[0].contains("备份")
    );
    assert!(declares.network.is_empty(), "只听本机");
    let settings = manifest.settings.as_ref().unwrap();
    assert_eq!(settings.version, cs2::upgrade::SETTINGS_VERSION);
    let fields: Vec<&str> = settings.fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(fields, [cs2::upgrade::WRITE_CFG]);
    assert_eq!(
        settings.fields[0].default,
        Some(json!(true)),
        "缺省就写（ADR 036 D9）"
    );
    assert!(settings.fields.iter().all(|f| !f.description.is_empty()));
    let sources: Vec<&str> = manifest.sources.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(sources, [cs2::SOURCE]);
    // GSI 是官方接口：没有风险说明、没有许可（ADR 043 D8：没有就不弹）
    assert!(manifest.sources[0].risk.is_empty() && manifest.notices.is_empty());
    // 首页、两种卡片 7b 做成插件的 MCP App（ADR 068“文件挪到哪”）：清单 [[pages]] / [[cards]]；以前外壳里的三个地址照旧地址表
    // 改过来（7a 的 SHELL_PAGES 删了）
    let pages: Vec<(&str, &str, &[String])> = manifest
        .pages
        .iter()
        .map(|p| (p.uri.as_str(), p.title.as_str(), p.needs.as_slice()))
        .collect();
    assert_eq!(
        pages,
        [(cs2::HOME_PAGE, "CS2", &[][..])],
        "首页不要数据开关：“收 CS2 的数据”关着时也打得开（说它关着、配置文件照旧能管）"
    );
    let cards: Vec<(&str, &str)> = manifest
        .cards
        .iter()
        .map(|c| (c.uri.as_str(), c.title.as_str()))
        .collect();
    assert_eq!(
        cards,
        [(cs2::BOMB_CARD, "下包倒数"), (cs2::MATCH_CARD, "这一局")]
    );
    assert_eq!(
        cs2::OLD_PAGES,
        [
            ("ui://kotone/cs2/home", cs2::HOME_PAGE),
            ("ui://kotone/cs2/match", cs2::MATCH_CARD),
            ("ui://kotone/cs2/bomb", cs2::BOMB_CARD),
        ]
    );
    // 首页只调这个插件给页面的工具（ADR 066）：读状态、改“写入游戏的配置文件”；卸载时的 cleanup 不调
    let page_tool = |name: &str| {
        let declared = manifest
            .tools
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("{name} 不是这个插件的工具"));
        assert!(
            declared.visible_to.contains(&Audience::Page),
            "{name} 不给页面"
        );
    };
    let app = cs2::HOME_APP;
    for name in [cs2::TOOL_STATUS, cs2::TOOL_CFG] {
        assert!(app.contains(&format!("call(\"{name}\"")), "{name}");
    }
    for app in [cs2::HOME_APP, cs2::BOMB_APP, cs2::MATCH_APP] {
        for (at, _) in app.match_indices("call(\"") {
            let name: String = serde_json::Deserializer::from_str(&app[at + 5..])
                .into_iter::<String>()
                .next()
                .unwrap()
                .unwrap();
            assert!(name.starts_with("cs2."), "{name}");
            assert_ne!(name, cs2::TOOL_CLEANUP, "卸载时宿主调的，页面不调");
            page_tool(&name);
        }
        // 不连任何网址、不用库
        assert!(!app.contains("http://") && !app.contains("https://"));
        assert!(!app.contains("<script src"));
    }
    // 卡片不调工具（数据是放卡片时给的）
    assert!(!cs2::BOMB_APP.contains("tools/call") && !cs2::MATCH_APP.contains("tools/call"));
    // 设置（宿主照清单画的表单、数据开关）：页面链过去
    assert!(app.contains("ui://kotone/cs2/settings"));
    assert_eq!(cs2::GAMES, ["cs2"]);
    // 第 4 步 9e-1：清单的 `games` 和它一样（外壳照清单认）
    assert_eq!(
        kotone_plugin::Manifest::from_toml(cs2::MANIFEST)
            .unwrap()
            .all_games(),
        cs2::GAMES
    );
}

/// 她调 `cs2.state` 的结果在打的时候用“这一局”的卡片显示（以前 `with_page` 只在打的时候带页面）：清单的 `result_card`（第 4 步 7b
/// 审查：以前外壳里一张表）；这一次带不带看结果有没有结构化结果（没在打、数据开关关着时只回字，见下面几个调工具的测试）。
#[test]
fn the_match_card_is_the_state_tools_result_card() {
    let manifest = manifest();
    let cards: Vec<(&str, Option<&str>)> = manifest
        .tools
        .iter()
        .map(|t| (t.name.as_str(), t.result_card.as_deref()))
        .filter(|(_, card)| card.is_some())
        .collect();
    assert_eq!(cards, [(cs2::TOOL_STATE, Some(cs2::MATCH_CARD))]);
}

/// 以前清单 `[agent]` 的规矩成了技能：工具名、“没有的不要编”；自带的自动化的名字。
#[test]
fn the_skill_carries_the_old_rule() {
    let (name, text) = cs2::SKILLS[0];
    assert_eq!(name, "cs2");
    for word in [
        cs2::TOOL_STATE,
        cs2::TOOL_ROUNDS,
        "马上返回",
        "没有的不要编",
        "照它说的告诉玩家",
        "下包倒数",
        "赛点",
        "半场",
        "比赛结束",
        "write_cfg",
    ] {
        assert!(text.contains(word), "{word}");
    }
    let description = text
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .unwrap();
    for must in [cs2::TOOL_STATE, cs2::TOOL_ROUNDS, "没有的不要编"] {
        assert!(description.contains(must), "{must}");
    }
}

/// 自带的自动化合规、全编进来、默认开（和以前的推送一样）、参数有说明、放的是插件的卡片、听对的事件。
#[test]
fn the_bundled_automations_are_valid_and_embedded() {
    use kotone_plugin::bundle::{validate_path, Level};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let report = validate_path(dir, &kotone_plugin::Rules { builtin: true }).unwrap();
    let fails: Vec<String> = report
        .sections
        .iter()
        .flat_map(|s| &s.lines)
        .filter(|l| l.level == Level::Fail)
        .map(|l| l.text.clone())
        .collect();
    assert!(fails.is_empty(), "{fails:?}");
    let mut on_disk: Vec<(String, String)> = std::fs::read_dir(dir.join("automations"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "luau"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    on_disk.sort();
    let embedded: Vec<(String, String)> = cs2::AUTOMATIONS
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    assert_eq!(embedded, on_disk);
    let mut seen = Vec::new();
    for (file, text) in cs2::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(header.default_enabled, "{file}：默认开（和以前的推送一样）");
        for param in &header.params {
            assert!(!param.description.is_empty(), "{file} {}", param.id);
        }
        seen.push((header.id.clone(), header.name.clone()));
    }
    assert_eq!(
        seen,
        [
            ("bomb-countdown".to_string(), "下包倒数".to_string()),
            ("halftime".to_string(), "半场".to_string()),
            ("match-end".to_string(), "比赛结束".to_string()),
            ("match-point".to_string(), "赛点".to_string()),
        ]
    );
    let text = |file: &str| cs2::AUTOMATIONS.iter().find(|(f, _)| *f == file).unwrap().1;
    let bomb = kotone_plugin::bundle::parse_automation(text("bomb-countdown.luau")).unwrap();
    let ids: Vec<&str> = bomb.params.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["remind_seconds"], "剩几秒时提醒（ADR 068 表）");
    assert_eq!(bomb.params[0].default, Some(json!(10)), "以前是 10 秒");
    assert!(text("bomb-countdown.luau").contains(cs2::BOMB_CARD));
    assert!(text("bomb-countdown.luau").contains("\"cs2.bomb_planted\""));
    assert!(text("match-end.luau").contains(cs2::MATCH_CARD));
    assert!(text("match-end.luau").contains("\"cs2.match_ended\""));
    assert!(text("match-point.luau").contains("\"cs2.match_point\""));
    assert!(text("halftime.luau").contains("\"cs2.halftime\""));
}

/// 清单、页面、卡片、自带的自动化、数据源用不了的原因里给玩家看的字都有英文；英文里没有用不到的条目；翻译嵌进了页面。
/// （第 4 步 7b：以前 `old_page_messages_match_the_manifest` 查的名字、说明、事件都在这里的清单那几项里。）
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let en: Map<String, Value> = serde_json::from_str(include_str!("../messages/en.json")).unwrap();
    let manifest = manifest();
    let mut wanted: Vec<String> = vec![manifest.name.clone(), manifest.description.clone()];
    for (app, tables, least) in [
        (
            cs2::HOME_APP,
            &["PHASES", "RESULTS", "REASONS", "BOMB_STATES", "CFG_STATES"][..],
            40,
        ),
        (cs2::MATCH_APP, &["PHASES", "RESULTS", "REASONS"][..], 15),
        (cs2::BOMB_APP, &["STATES"][..], 6),
    ] {
        let before_count = wanted.len();
        for (at, _) in app.match_indices("t(\"") {
            let before = app[..at].chars().last();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let literal: String = serde_json::Deserializer::from_str(&app[at + 2..])
                .into_iter::<String>()
                .next()
                .unwrap()
                .unwrap();
            wanted.push(literal);
        }
        // 页面里经表查的名字（阶段、结果、炸弹、配置文件的状态……）
        for name in tables {
            let start = format!("var {name} = {{");
            let from = app.find(&start).unwrap_or_else(|| panic!("{name}")) + start.len();
            let table = &app[from..from + app[from..].find("};").unwrap()];
            for part in table.split(',').filter(|p| p.contains(':')) {
                let value = part.split_once(':').unwrap().1.trim();
                wanted.push(serde_json::from_str::<String>(value).unwrap());
            }
        }
        let found = wanted.len() - before_count;
        assert!(found >= least, "页面里认出的字太少：{found}");
    }
    wanted.extend(manifest.pages.iter().map(|p| p.title.clone()));
    for card in &manifest.cards {
        wanted.push(card.title.clone());
        wanted.push(card.description.clone());
    }
    wanted.extend(manifest.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(manifest.events.iter().map(|e| e.label.clone()));
    for source in &manifest.sources {
        wanted.push(source.name.clone());
        wanted.push(source.description.clone());
    }
    for field in &manifest.settings.as_ref().unwrap().fields {
        wanted.push(field.label.clone());
        wanted.push(field.description.clone());
    }
    for (file, text) in cs2::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(!header.name.is_empty(), "{file}");
        wanted.push(header.name.clone());
        wanted.push(header.description.clone());
        for param in &header.params {
            wanted.push(param.label.clone());
            wanted.push(param.description.clone());
        }
    }
    // 数据源用不了的原因（插件页上面那一行，宿主照这份翻译换；括号里的系统错误不翻）
    wanted.push(cs2::plugin::PORT_REASON.to_string());
    wanted.push(cs2::plugin::NOT_INSTALLED_REASON.to_string());
    wanted.push(cs2::plugin::CFG_REASON.to_string());
    wanted.retain(|w| !w.is_empty());
    let missing: Vec<&String> = wanted.iter().filter(|w| !en.contains_key(*w)).collect();
    assert!(missing.is_empty(), "没有英文：{missing:?}");
    let unused: Vec<&String> = en.keys().filter(|k| !wanted.contains(k)).collect();
    assert!(unused.is_empty(), "用不到的英文：{unused:?}");
    assert_eq!(en["下包倒数"], "Bomb countdown");

    for app in [cs2::HOME_APP, cs2::BOMB_APP, cs2::MATCH_APP] {
        let html = cs2::app_html(app);
        assert_eq!(app.matches(cs2::MESSAGES_SLOT).count(), 1);
        assert!(!html.contains(cs2::MESSAGES_SLOT));
        let start = html.find("var MESSAGES = ").unwrap() + "var MESSAGES = ".len();
        let end = start
            + html[start..]
                .find(";\r\n")
                .or_else(|| html[start..].find(";\n"))
                .unwrap();
        let embedded: Value = serde_json::from_str(&html[start..end]).unwrap();
        assert_eq!(embedded["en"]["下包倒数"], "Bomb countdown");
        assert_eq!(embedded["en"]["这一局"], "This match");
        assert!(!html[start..end].contains("</"));
        let (before, after) = app.split_once(cs2::MESSAGES_SLOT).unwrap();
        assert!(html.starts_with(before) && html.ends_with(after));
    }
}

/// 首页、两种卡片经插件桥读得到（`resources/read`）：是 MCP App，内容就是嵌了翻译的 HTML；不连外网，没有 CSP 声明。
#[tokio::test]
async fn the_pages_are_served_as_apps() {
    let rig = rig().await;
    for (uri, app) in [
        (cs2::HOME_PAGE, cs2::HOME_APP),
        (cs2::BOMB_CARD, cs2::BOMB_APP),
        (cs2::MATCH_CARD, cs2::MATCH_APP),
    ] {
        let resource = rig.host.read_resource(uri).await.unwrap();
        assert_eq!(
            resource.mime_type.as_deref(),
            Some(kotone_plugin::sdk::APP_MIME),
            "{uri}"
        );
        assert_eq!(resource.text, cs2::app_html(app), "{uri}");
        assert!(resource.meta.is_none(), "{uri}");
    }
}

// ---------------------------------------------------------------- 收数据、事件、状态表、工具

/// 起来就开端口、写 cfg（端口和令牌是数据目录里记的）；照样例一份份 POST：令牌不对 403、不是 CS2 的丢掉；下包 → 事件（带这颗包）
/// 和状态表（先写状态再报事件）；`cs2.state` 给她短的、给页面这一局；`cs2.rounds`；比赛结束带这一张图。事件都报在 CS2 上。
#[tokio::test]
async fn posts_become_events_state_and_tool_answers() {
    let rig = rig().await;
    eventually("cfg 写上", || rig.cfg_dir.join(cfg::FILE).exists()).await;
    let written = std::fs::read_to_string(rig.cfg_dir.join(cfg::FILE)).unwrap();
    assert_eq!(
        cfg::read_back(&written),
        Some((rig.bound_port().await, TOKEN.to_string()))
    );
    eventually("状态表", || rig.host.state().is_some()).await;
    assert_eq!(rig.host.state().unwrap(), json!({"connected": false}));
    assert_eq!(rig.host.sources().get(cs2::SOURCE), Some(&(true, None)));
    // 没收到数据：给她的一句
    let her = rig
        .host
        .call_tool(cs2::TOOL_STATE, json!({}))
        .await
        .unwrap();
    let short: Value = serde_json::from_str(&her.text).unwrap();
    assert_eq!(short["status"], "no_data");
    assert_eq!(short["text"], "CS2 没开");
    assert_eq!(her.structured, None, "没在打：只回字，没有卡片");

    // 令牌不对：403、什么都不报
    let mut bad = fixture("warmup");
    bad["auth"]["token"] = json!("ffffffffffffffffffffffffffffffff");
    assert!(post(&rig, &bad).await.contains("403"));
    // 不是 CS2 的：收下不重试，什么都不报
    let mut other = fixture("warmup");
    other["provider"]["appid"] = json!(570);
    assert!(post(&rig, &other).await.contains("200"));
    assert_eq!(rig.host.state().unwrap()["connected"], false);

    // 第一份：只记底（连上了，不报以前的）
    let mut live = fixture("planted");
    live["round"]["bomb"] = Value::Null;
    live["round"]["phase"] = json!("freezetime");
    assert!(post(&rig, &live).await.contains("200"));
    eventually("连上", || {
        rig.host
            .state()
            .is_some_and(|s| s["connected"] == true && s["map"] == "de_mirage")
    })
    .await;
    // 以前的事不补发；7a 审查加的“新的一张图”照样报一件
    let names: Vec<String> = rig.host.events().into_iter().map(|e| e.event).collect();
    assert_eq!(names, ["cs2.match_started"], "第一份只记底");
    let state = rig.host.state().unwrap();
    assert_eq!(state["myTeam"], "T");
    assert_eq!(
        (state["ctScore"].clone(), state["tScore"].clone()),
        (json!(4), json!(3))
    );
    assert_eq!(state["me"]["money"], 3200);
    assert_eq!(state["stats"]["kills"], 9);
    // 冻结时间结束、下包
    live["round"]["phase"] = json!("live");
    post(&rig, &live).await;
    post(&rig, &fixture("planted")).await;
    eventually("下包", || {
        !events_named(&rig, "cs2.bomb_planted").is_empty()
    })
    .await;
    assert_eq!(events_named(&rig, "cs2.round_started")[0]["round"], 8);
    let planted = &events_named(&rig, "cs2.bomb_planted")[0];
    assert_eq!(planted["round"], 8);
    assert_eq!(planted["seconds"], 40);
    assert_eq!(planted["bomb"]["state"], "planted");
    // 先写状态再报事件：报“下了”的那一刻状态表里已经有这颗包（自带的“下包倒数”马上读得到）
    let at = rig
        .host
        .events()
        .iter()
        .position(|e| e.event == "cs2.bomb_planted")
        .unwrap();
    let then = rig.host.states_at_events()[at].clone().unwrap();
    assert_eq!(then["bomb"], planted["bomb"]);
    assert!(rig
        .host
        .events()
        .iter()
        .all(|e| e.game.as_deref() == Some("cs2")));
    // 给她：这一局；给页面：结构化的这一局（以前的页面数据）
    let her = rig
        .host
        .call_tool(cs2::TOOL_STATE, json!({}))
        .await
        .unwrap();
    // 在打：第一行是“这一局”卡片的一句摘要（悬浮窗只显示它，第 4 步 7b 审查），下一行是给她的那份
    let (summary, rest) = her.text.split_once('\n').unwrap();
    assert_eq!(summary, "荒漠迷城 我们 3 : 4 对面 · 第 8 回合");
    assert!(summary.chars().count() <= 40);
    let short: Value = serde_json::from_str(rest).unwrap();
    assert_eq!(short["status"], "ok");
    assert_eq!(short["score"], "我们 3 : 4 对面");
    assert!(short["bomb"]
        .as_str()
        .unwrap()
        .starts_with("第 8 回合下了包"));
    let view = her.structured.unwrap();
    assert_eq!(view["playing"], true);
    assert_eq!(view["bomb"]["state"], "planted");
    let rounds = call(&rig, cs2::TOOL_ROUNDS, json!({})).await;
    assert_eq!(rounds["status"], "ok");
    // 比赛结束
    post(&rig, &fixture("gameover")).await;
    eventually("比赛结束", || {
        !events_named(&rig, "cs2.match_ended").is_empty()
    })
    .await;
    let ended = &events_named(&rig, "cs2.match_ended")[0];
    assert_eq!(ended["match"]["over"], true);
    assert_eq!(ended["match"]["mapName"], ended["match"]["mapName"]);
    assert!(ended["match"]["matchId"]
        .as_str()
        .unwrap()
        .starts_with("de_mirage-"));
    // 打完了：卡片的摘要写赢了还是输了
    let her = rig
        .host
        .call_tool(cs2::TOOL_STATE, json!({}))
        .await
        .unwrap();
    let (summary, _) = her.text.split_once('\n').unwrap();
    assert_eq!(summary, "荒漠迷城 我们 13 : 9 对面 · 赢了");
    assert_eq!(her.structured.unwrap()["over"], true);
    let status = call(&rig, cs2::TOOL_STATUS, json!({})).await;
    assert_eq!(status["connected"], true);
    assert_eq!(status["listening"], rig.bound_port().await);
    assert_eq!(status["rejected"], 1);
    assert_eq!(status["cfg"]["state"], "written");
    assert_eq!(status["cfg"]["writeCfg"], true);
}

/// 端口和令牌记在插件的数据目录（`gsi.json`，升级时从以前的设置搬过来）：没有就生成一个令牌、记下来，cfg 照它写。
#[tokio::test]
async fn the_address_is_kept_in_the_data_dir() {
    let rig = rig().await;
    eventually("cfg 写上", || rig.cfg_dir.join(cfg::FILE).exists()).await;
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(rig.data.join(cs2::upgrade::GSI_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        saved,
        json!({"port": rig.port, "token": TOKEN}),
        "记下的照旧"
    );
    // 没记过：生成一个
    std::fs::remove_file(rig.data.join(cs2::upgrade::GSI_FILE)).unwrap();
    let other = rig_with(Setup::default()).await;
    std::fs::remove_file(other.data.join(cs2::upgrade::GSI_FILE)).unwrap();
    let fresh = {
        let root = other.data.parent().unwrap();
        FakeHost::start_with(
            cs2::server_with(other.system.clone()),
            Fake {
                builtin: true,
                dirs: Some(dirs(root)),
                settings_version: 1,
                ..Fake::default()
            },
        )
        .await
        .unwrap()
    };
    eventually("记下新的令牌", || {
        other.data.join(cs2::upgrade::GSI_FILE).exists()
    })
    .await;
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(other.data.join(cs2::upgrade::GSI_FILE)).unwrap(),
    )
    .unwrap();
    assert!(cs2::valid_token(saved["token"].as_str().unwrap()));
    assert_ne!(saved["token"], TOKEN);
    fresh.close().await;
}

/// cfg 的开关（插件页的 `cs2.cfg`，存进设置 `write_cfg`）：关掉就删掉我们写的；CS2 开着时等它关了再写 / 删（不动文件）；
/// 打开又写上。
#[tokio::test]
async fn the_cfg_switch_writes_and_removes_only_when_cs2_is_closed() {
    let rig = rig().await;
    let file = rig.cfg_dir.join(cfg::FILE);
    eventually("cfg 写上", || file.exists()).await;
    rig.system.running.store(true, Ordering::SeqCst);
    let status = call(&rig, cs2::TOOL_CFG, json!({"write": false})).await;
    assert_eq!(status["status"], "ok");
    assert_eq!(status["cfg"]["state"], "wait_remove");
    assert_eq!(status["cfg"]["writeCfg"], false);
    assert!(file.exists(), "CS2 开着不删");
    assert_eq!(rig.host.stored_settings().0["write_cfg"], false);
    rig.system.running.store(false, Ordering::SeqCst);
    let status = call(&rig, cs2::TOOL_CFG, json!({"write": false})).await;
    assert_eq!(status["cfg"]["state"], "absent");
    assert!(!file.exists());
    // 关着时收不到数据：给她的那一句照以前
    let short = call(&rig, cs2::TOOL_STATE, json!({})).await;
    assert_eq!(
        short["text"],
        "CS2 插件页上关了“写入游戏的配置文件”，收不到 CS2 的数据"
    );
    // 关着不算数据源用不了（玩家自己选的）
    assert_eq!(rig.host.sources().get(cs2::SOURCE), Some(&(true, None)));
    rig.system.running.store(true, Ordering::SeqCst);
    let status = call(&rig, cs2::TOOL_CFG, json!({"write": true})).await;
    assert_eq!(status["cfg"]["state"], "wait_write");
    let short = call(&rig, cs2::TOOL_STATE, json!({})).await;
    assert_eq!(
        short["text"],
        "CS2 开着，配置文件要等它关了才写上；下次打开 CS2 才有数据"
    );
    assert!(!file.exists());
    rig.system.running.store(false, Ordering::SeqCst);
    // 后台隔 5 秒看一眼它关了没有，关了就写上
    tokio::time::sleep(cs2::plugin::PENDING_CHECK).await;
    eventually("CS2 关了以后写上", || file.exists()).await;
    // 参数不对：说清楚（以前插件自己回 `{status: error}`；走插件桥以后参数照清单的 Schema 先查，不对的回错误，不进插件）
    let wrong = rig.host.call_tool(cs2::TOOL_CFG, json!({})).await.unwrap();
    assert!(
        wrong.is_error && wrong.text.contains("write"),
        "{}",
        wrong.text
    );
}

/// 写之前那里有一个同名的文件不是我们写的：先备份到插件的数据目录再写；卸载（`cs2.cleanup`）删掉我们写的、放回去，备份留着。
/// 验收（ADR 068“怎么验收”·CS2）：卸载时（临时的）游戏目录里的 cfg 被删、备份恢复。
#[tokio::test]
async fn cleanup_removes_the_cfg_and_restores_the_backup() {
    let rig = rig_with(Setup {
        foreign: Some("\"Someone\"\n{\n}\n"),
        ..Setup::default()
    })
    .await;
    let file = rig.cfg_dir.join(cfg::FILE);
    eventually("cfg 写上", || {
        std::fs::read_to_string(&file).is_ok_and(|t| cfg::ours(&t))
    })
    .await;
    let backups: Vec<PathBuf> = std::fs::read_dir(rig.data.join("backups"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        std::fs::read_to_string(&backups[0]).unwrap(),
        "\"Someone\"\n{\n}\n"
    );
    // CS2 开着也删（游戏只在启动时读它）
    rig.system.running.store(true, Ordering::SeqCst);
    let cleaned = call(&rig, cs2::TOOL_CLEANUP, json!({})).await;
    assert_eq!(cleaned["removed"], true);
    assert!(cleaned["restored"].as_str().unwrap().starts_with(cfg::FILE));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "\"Someone\"\n{\n}\n",
        "放回原来的"
    );
    assert!(backups[0].exists(), "备份留着");
    // 再来一次：那里是玩家的文件，不删不覆盖
    let again = call(&rig, cs2::TOOL_CLEANUP, json!({})).await;
    assert_eq!(
        (again["removed"].clone(), again["restored"].clone()),
        (json!(false), json!(""))
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "\"Someone\"\n{\n}\n"
    );
}

/// 原来没有同名文件：卸载只删我们写的。
#[tokio::test]
async fn cleanup_without_a_backup_only_removes_our_cfg() {
    let rig = rig().await;
    let file = rig.cfg_dir.join(cfg::FILE);
    eventually("cfg 写上", || file.exists()).await;
    let cleaned = call(&rig, cs2::TOOL_CLEANUP, json!({})).await;
    assert_eq!(
        (cleaned["removed"].clone(), cleaned["restored"].clone()),
        (json!(true), json!(""))
    );
    assert!(!file.exists());
}

/// 数据源 `gsi`：要写 cfg 但没找到 CS2 时报不可用（宿主清掉状态表，插件页写原因）；关了“写入游戏的配置文件”就不算（玩家自己
/// 选的），报回可用、整份重写状态表。端口开不了时也报不可用（原因是固定的一句加括号里的系统错误）。
#[tokio::test]
async fn the_source_is_unavailable_without_cs2_or_a_port() {
    let rig = rig_with(Setup {
        installed: false,
        ..Setup::default()
    })
    .await;
    eventually("数据源用不了", || {
        rig.host.sources().get(cs2::SOURCE).is_some_and(|s| !s.0)
    })
    .await;
    assert_eq!(
        rig.host.sources()[cs2::SOURCE],
        (false, Some(cs2::plugin::NOT_INSTALLED_REASON.to_string()))
    );
    let short = call(&rig, cs2::TOOL_STATE, json!({})).await;
    assert_eq!(
        short["text"],
        "这台电脑上没找到 Steam 里的 CS2，收不到它的数据"
    );
    call(&rig, cs2::TOOL_CFG, json!({"write": false})).await;
    eventually("关了以后可用", || {
        rig.host.sources().get(cs2::SOURCE) == Some(&(true, None))
    })
    .await;
    eventually("整份重写状态表", || rig.host.state().is_some()).await;

    // 端口被占（往后 20 个都被占）
    let tmp_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("tmp")
        .join("cs2-tests");
    let tmp = tempfile::tempdir_in(&tmp_root).unwrap();
    let held;
    let base = loop {
        let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        if port > 60000 {
            continue;
        }
        let taken: Vec<_> = (port..port + cs2::server::TRIES)
            .filter_map(|p| std::net::TcpListener::bind(("127.0.0.1", p)).ok())
            .collect();
        if taken.len() == cs2::server::TRIES as usize {
            held = taken;
            break port;
        }
    };
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join(cs2::upgrade::GSI_FILE),
        json!({"port": base, "token": TOKEN}).to_string(),
    )
    .unwrap();
    let host = FakeHost::start_with(
        cs2::server_with(rig.system.clone()),
        Fake {
            builtin: true,
            dirs: Some(dirs(tmp.path())),
            settings_version: 1,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    eventually("端口开不了", || {
        host.sources().get(cs2::SOURCE).is_some_and(|s| !s.0)
    })
    .await;
    let reason = host.sources()[cs2::SOURCE].1.clone().unwrap();
    assert!(
        reason.starts_with(&format!("{}（", cs2::plugin::PORT_REASON)),
        "{reason}"
    );
    drop(held);
    host.close().await;
}

/// 常驻开销（5a 审查的教训）：CS2 关着、cfg 写好了时，后台不拍进程快照、不再找 CS2（只在要写 / 删又碰上 CS2 开着时隔 5 秒看
/// 一眼）。
#[tokio::test]
async fn the_background_does_not_poll_when_nothing_is_pending() {
    let rig = rig().await;
    eventually("cfg 写上", || rig.cfg_dir.join(cfg::FILE).exists()).await;
    let snapshots = rig.system.snapshots.load(Ordering::SeqCst);
    let locates = rig.system.locates.load(Ordering::SeqCst);
    assert_eq!(locates, 1, "找一次就记住");
    tokio::time::sleep(cs2::plugin::TICK_IDLE + Duration::from_millis(500)).await;
    assert_eq!(rig.system.snapshots.load(Ordering::SeqCst), snapshots);
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), locates);
}

/// 改了设置（宿主照清单画的表单里关了“写入游戏的配置文件”）：马上删掉我们写的。
#[tokio::test]
async fn changing_the_setting_applies_the_cfg_at_once() {
    let rig = rig().await;
    let file = rig.cfg_dir.join(cfg::FILE);
    eventually("cfg 写上", || file.exists()).await;
    let mut values = Map::new();
    values.insert(cs2::upgrade::WRITE_CFG.into(), json!(false));
    rig.host
        .set_settings(values, std::collections::BTreeMap::new())
        .await;
    eventually("删掉", || !file.exists()).await;
}

/// 7a 审查：数据开关“收 CS2 的数据”照开关做到底。关了：`cs2.state` / `cs2.rounds` 马上回“数据开关关着”、收到的 POST 丢掉
/// （不发事件）；后台一轮以内关掉端口、状态表清空；cfg 照“写入游戏的配置文件”留着。再打开：端口开回来、状态表整份重写、收到的照常
/// 变成事件。
#[tokio::test]
async fn the_data_switch_is_honoured_all_the_way() {
    let rig = rig().await;
    let file = rig.cfg_dir.join(cfg::FILE);
    eventually("cfg 写上", || file.exists()).await;
    eventually("状态表", || {
        rig.host.state().is_some_and(|s| s["connected"] == false)
    })
    .await;
    let port = rig.bound_port().await;
    rig.switch.store(false, Ordering::SeqCst);
    for tool in [cs2::TOOL_STATE, cs2::TOOL_ROUNDS] {
        let out = call(&rig, tool, json!({})).await;
        assert_eq!(out["status"], "disabled", "{tool}");
        assert_eq!(out["text"], cs2::plugin::SWITCH_OFF_REASON, "{tool}");
    }
    // 关着：`cs2.state` 只回字，没有“这一局”卡片
    let her = rig
        .host
        .call_tool(cs2::TOOL_STATE, json!({}))
        .await
        .unwrap();
    assert_eq!(her.structured, None);
    // 端口还没关的这一会儿收到的：丢掉，不发事件
    if let Ok(mut stream) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
        let body = fixture("warmup").to_string();
        let request = format!(
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out).await;
    }
    eventually("端口关掉", || {
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
    })
    .await;
    eventually("状态表清空", || rig.host.state() == Some(json!({}))).await;
    assert!(rig.host.events().is_empty(), "关着时不发事件");
    let status = call(&rig, cs2::TOOL_STATUS, json!({})).await;
    assert_eq!(status["dataOn"], false);
    assert_eq!(status["offReason"], cs2::plugin::SWITCH_OFF_REASON);
    assert!(file.exists(), "cfg 照“写入游戏的配置文件”");

    rig.switch.store(true, Ordering::SeqCst);
    // 关着的这一会儿端口空着，可能被别的程序占了：插件往后换一个（记进数据目录、cfg 跟着改），连插件真绑上的那个
    eventually("端口开回来", || {
        rig.bound()
            .is_some_and(|port| std::net::TcpStream::connect(("127.0.0.1", port)).is_ok())
    })
    .await;
    eventually("状态表整份重写", || {
        rig.host.state().is_some_and(|s| s["connected"] == false)
    })
    .await;
    assert!(post(&rig, &fixture("warmup")).await.contains("200"));
    eventually("照常发事件", || !rig.host.events().is_empty()).await;
    let out = call(&rig, cs2::TOOL_STATE, json!({})).await;
    assert_ne!(out["status"], "disabled");
}

/// 第 4 步 9e-2（满负载偶发的根因）：数据开关关着时端口空出来，被别的程序占了；再打开时插件往后换一个端口，记进数据目录、cfg
/// 跟着改成新端口，照常收数据。测试自己占住原来的端口，每次都逼出这一段（以前 `the_data_switch_is_honoured_all_the_way` 连原来的
/// 端口，碰上了就“一直没有：端口开回来”）。
#[tokio::test]
async fn a_port_taken_while_switched_off_moves_on() {
    let rig = rig().await;
    let file = rig.cfg_dir.join(cfg::FILE);
    eventually("cfg 写上", || file.exists()).await;
    eventually("状态表", || {
        rig.host.state().is_some_and(|s| s["connected"] == false)
    })
    .await;
    let before = rig.bound_port().await;
    rig.switch.store(false, Ordering::SeqCst);
    // 关着：后台下一轮才关端口，连一下让它马上往下走
    let _ = std::net::TcpStream::connect(("127.0.0.1", before));
    eventually("状态表清空", || rig.host.state() == Some(json!({}))).await;
    // 别的程序占住原来的端口（插件关端口和清空状态表是一起的，清空了端口就放掉了）
    let mut held = None;
    eventually("占住原来的端口", || {
        held = std::net::TcpListener::bind(("127.0.0.1", before)).ok();
        held.is_some()
    })
    .await;
    rig.switch.store(true, Ordering::SeqCst);
    eventually("换了端口", || {
        rig.bound().is_some_and(|port| port != before)
    })
    .await;
    let after = rig.bound_port().await;
    let status = call(&rig, cs2::TOOL_STATUS, json!({})).await;
    assert_eq!(status["listening"], after);
    assert_eq!(status["cfg"]["port"], after);
    eventually("cfg 改成新端口", || {
        std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| cfg::read_back(&text))
            == Some((after, TOKEN.to_string()))
    })
    .await;
    assert!(post(&rig, &fixture("warmup")).await.contains("200"));
    eventually("照常发事件", || !rig.host.events().is_empty()).await;
    drop(held);
}

/// 7a 审查：没连上时被问 `cs2.state` / `cs2.rounds`，现拍一次进程快照（以前用最后一次对 cfg 时记的：CS2 后来开了还说“CS2 没开”）。
/// 后台照旧不拍。
#[tokio::test]
async fn asking_while_not_connected_looks_if_cs2_is_open() {
    let rig = rig().await;
    eventually("cfg 写上", || rig.cfg_dir.join(cfg::FILE).exists()).await;
    let short = call(&rig, cs2::TOOL_STATE, json!({})).await;
    assert_eq!(short["text"], "CS2 没开");
    rig.system.running.store(true, Ordering::SeqCst);
    let opened = "CS2 开着，但还没收到它的数据：配置文件是这次 CS2 启动以后才写上的，要重启 CS2";
    let short = call(&rig, cs2::TOOL_STATE, json!({})).await;
    assert_eq!(short["text"], opened);
    rig.system.running.store(false, Ordering::SeqCst);
    let rounds = call(&rig, cs2::TOOL_ROUNDS, json!({})).await;
    assert_eq!(rounds["text"], "CS2 没开");
}

/// 7a 审查：找到的 cfg 目录没了（CS2 卸了、挪了地方）时忘掉记住的、马上重新找（以前找到一次就一直用它，一直报找不到 cfg 目录）。
#[tokio::test]
async fn a_vanished_cfg_dir_is_looked_up_again() {
    let rig = rig().await;
    eventually("cfg 写上", || rig.cfg_dir.join(cfg::FILE).exists()).await;
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 1);
    // 挪到别处
    let moved = rig
        .data
        .parent()
        .unwrap()
        .join("moved")
        .join("Counter-Strike Global Offensive");
    let moved_cfg = cfg::cfg_dir_in(&moved);
    std::fs::create_dir_all(&moved_cfg).unwrap();
    std::fs::remove_dir_all(
        rig.cfg_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap(),
    )
    .unwrap();
    *rig.system.install.lock().unwrap() = Some(moved);
    // 插件页过一会儿来看（隔 PENDING_CHECK 以上才重新对 cfg）
    tokio::time::sleep(cs2::plugin::PENDING_CHECK + Duration::from_millis(200)).await;
    let status = call(&rig, cs2::TOOL_STATUS, json!({})).await;
    assert_eq!(status["cfg"]["error"], "", "{status}");
    assert_eq!(status["cfg"]["state"], "written");
    assert!(moved_cfg.join(cfg::FILE).exists(), "写到新地方");
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 2, "重新找了一次");
}

/// 7a 审查：关掉“写入游戏的配置文件”时，删掉 Kotone 写的以后放回玩家原来的同名文件（和卸载同一段）。
#[tokio::test]
async fn turning_the_cfg_off_puts_the_players_file_back() {
    let rig = rig_with(Setup {
        foreign: Some("\"Someone\" {}"),
        ..Setup::default()
    })
    .await;
    let file = rig.cfg_dir.join(cfg::FILE);
    eventually("cfg 写上", || {
        std::fs::read_to_string(&file).is_ok_and(|t| cfg::ours(&t))
    })
    .await;
    call(&rig, cs2::TOOL_CFG, json!({"write": false})).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "\"Someone\" {}");
}
