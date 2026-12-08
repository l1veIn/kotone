//! 原神插件（第 4 步 5a 走插件桥）经假宿主调：清单、自带的自动化、卡片、英文、技能对得上；用合成的假安装（临时目录下）走一遍
//! run（经桥的 `desktop.open`，不起真程序）→ 真的往插件的接收端发 BetterGI 的通知 → 事件 → status；BetterGI 开着时只交计划；
//! 原神不允许自动化输入时不启动；一键填 Webhook 的备份和只改那两个键、BetterGI 开着时不写；卸载时改回去；状态表和数据源状态。
//! 不碰玩家的 BetterGI、不起真 BetterGI、不碰原神（BetterGI 开着没有是假系统说的）。
//!
//! 以前在 `src/tests.rs`（老宿主的假 `Host`），第 4 步 5a 搬到这里、换成插件桥的假宿主；每个测试原来查的都还在，改了的写在旁边。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use genshin::system::System;
use kotone_plugin::bridge::Dirs;
use kotone_plugin::testing::{Desktop, Fake, FakeHost};
use kotone_plugin_genshin as genshin;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 假的这台电脑：BetterGI 开没开着由测试说；找 BetterGI 照真的找（设置里填的临时目录），数着找了几次、看了几次进程。
/// `slow` 开着时每次找都要 [`SLOW_LOCATE`]（像满负载时那样慢）。
#[derive(Default)]
struct FakeSystem {
    running: AtomicBool,
    locates: AtomicUsize,
    snapshots: AtomicUsize,
    slow: AtomicBool,
}

/// 慢的时候找一次要多久：比测试里后台的一眼（20 毫秒）长好几倍，找的时候后台一定又看了几眼。
const SLOW_LOCATE: Duration = Duration::from_millis(100);

impl System for FakeSystem {
    fn bettergi_running(&self) -> bool {
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        self.running.load(Ordering::SeqCst)
    }

    fn locate(
        &self,
        setting: &str,
    ) -> Result<(genshin::bgi::Install, genshin::install::Found), Vec<String>> {
        self.locates.fetch_add(1, Ordering::SeqCst);
        if self.slow.load(Ordering::SeqCst) {
            std::thread::sleep(SLOW_LOCATE);
        }
        genshin::install::locate(setting)
    }
}

/// 合成的假安装：一个假的 BetterGI.exe、一条龙配置、配置组、计划、配置文件（键名照 0.67.0，值是假的）、日志。
fn fake_install(root: &Path) -> PathBuf {
    let dir = root.join("BetterGI");
    for (path, text) in [
        ("BetterGI.exe", "MZ"),
        ("User/OneDragon/默认配置.json", "{}"),
        ("User/ScriptGroup/锄地.json", "{\"name\":\"锄地\",\"projects\":[{}]}"),
        ("User/Pulonia/plans/pln_a.json", "{\"id\":\"pln_a\",\"name\":\"早上\"}"),
        (
            "User/config.json",
            "{\n  \"notificationConfig\": {\n    \"webhookEnabled\": false,\n    \"webhookEndpoint\": \"\",\n    \"webhookSendTo\": \"\"\n  },\n  \"selectedOneDragonFlowConfigName\": \"默认配置\",\n  \"hotKeyConfig\": {\n    \"cancelTaskHotkey\": \"\"\n  }\n}",
        ),
        ("log/better-genshin-impact20261128.log", "[09:00:00.000] [INF] [Primary:S1:P1:T1] X\n一条龙启动\n"),
    ] {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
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
    dir: PathBuf,
    data: PathBuf,
    port: u16,
    system: Arc<FakeSystem>,
    host: FakeHost,
}

/// 装上插件：BetterGI 在 `path`（设置里填的），接收端的地址事先写进数据目录（系统给的空闲端口，不占默认端口）。
/// 等后台第一眼做完（开了接收端、报了数据源状态）才回，`port` 是插件真绑的端口。
async fn rig_with(path: Option<&str>, fake: Fake) -> Rig {
    rig_ticking(path, fake, genshin::genshin::TICK).await
}

/// 同 [`rig_with`]，后台每 `tick` 看一眼。
async fn rig_ticking(path: Option<&str>, fake: Fake, tick: Duration) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let dir = fake_install(tmp.path());
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let hint = {
        let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        probe.local_addr().unwrap().port()
    };
    std::fs::write(
        data.join("webhook.json"),
        json!({"port": hint, "token": TOKEN}).to_string(),
    )
    .unwrap();
    let system = Arc::new(FakeSystem::default());
    let mut settings = Map::new();
    settings.insert(
        "path".into(),
        json!(path.map_or_else(|| dir.display().to_string(), str::to_string)),
    );
    let host = FakeHost::start_with(
        genshin::server_ticking(system.clone(), tick),
        Fake {
            builtin: true,
            dirs: Some(dirs(tmp.path())),
            settings,
            settings_version: 1,
            ..fake
        },
    )
    .await
    .expect("原神插件装得上");
    // 上面事先写的端口只是“先试这个”：测试放掉它到插件去绑之间，别的进程（满负载时别的测试的连接、同一批测试里另一个插件）
    // 可能先占了，插件就照它的规矩换一个系统给的端口、记进 webhook.json。所以等后台第一眼报了数据源状态（同一眼里先开接收端、
    // 再报，找没找到 BetterGI 都报），再照 webhook.json 拿插件真绑的端口。
    eventually("后台第一眼报了数据源状态", || {
        host.sources().contains_key(genshin::SOURCE)
    })
    .await;
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("webhook.json")).unwrap()).unwrap();
    assert_eq!(saved["token"], TOKEN, "令牌没换");
    let port = u16::try_from(saved["port"].as_u64().unwrap()).unwrap();
    Rig {
        _tmp: tmp,
        dir,
        data,
        port,
        system,
        host,
    }
}

async fn rig() -> Rig {
    rig_with(None, Fake::default()).await
}

/// 等后台（一启动就开接收端、写状态）做完。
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

/// 调工具，回结构化的结果。
async fn call(rig: &Rig, tool: &str, args: Value) -> Value {
    let out = rig.host.call_tool(tool, args).await.unwrap();
    assert!(!out.is_error, "{tool}: {}", out.text);
    out.structured.unwrap()
}

/// 像 BetterGI 那样往插件的接收端发一条通知（`WebhookNotifier.cs` 的 JSON，带一张假截图），回状态行。
async fn post_notice(rig: &Rig, event: &str, result: u8, message: &str) -> String {
    let body = json!({"send_to": "", "event": event, "result": result, "timestamp": "2026-11-28T09:00:00", "screenshot": "AAAA", "message": message, "data": null}).to_string();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", rig.port))
        .await
        .unwrap();
    let request = format!(
        "POST /genshin/{TOKEN} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        rig.port,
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

fn opened(rig: &Rig) -> Vec<String> {
    rig.host
        .desktop()
        .into_iter()
        .filter_map(|d| match d {
            Desktop::Open(command) => Some(command),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------- 清单、自动化、卡片、英文、技能

/// 清单合规、只依赖插件桥；工具给谁、事件、状态表、设置、数据开关和风险说明、许可、卸载时的 cleanup 都在。
/// （以前这里还查每个工具 `needs = [bettergi]`、`run` 的副作用标记、`status` 不可信、都马上返回：老工具说明的这些搬到了外壳的
/// 内置插件表，逐格的断言在外壳 `plugins/host/genshin_tests.rs`。）
#[test]
fn the_manifest_is_valid_and_the_crate_only_depends_on_the_bridge() {
    use kotone_plugin::manifest::{Activation, ActivationMode, Audience};
    let manifest = kotone_plugin::Manifest::from_toml(genshin::MANIFEST).unwrap();
    let problems: Vec<_> = manifest
        .validate(&kotone_plugin::Rules { builtin: true })
        .into_iter()
        .filter(|p| p.is_error())
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    // 第 4 步 9e-1：关联的游戏写在清单的 `games`（一直开着，不按游戏启动），和 crate 的 `GAMES` 一样
    assert_eq!(manifest.all_games(), genshin::GAMES);
    let cargo = include_str!("../Cargo.toml");
    for line in cargo
        .lines()
        .filter(|l| l.trim_start().starts_with("kotone"))
    {
        let name = line.trim_start().split(['.', ' ', '=']).next().unwrap();
        assert_eq!(name, "kotone-plugin", "{line}");
    }
    assert_eq!(manifest.id, genshin::ID);
    assert_eq!(
        manifest.activation,
        Some(Activation::Mode(ActivationMode::Always)),
        "原神关着时她也要能启动 BetterGI、收得到跑完的通知"
    );
    let everyone = [
        Audience::Companion,
        Audience::Automation,
        Audience::External,
        Audience::Page,
    ];
    for tool in [
        genshin::TOOL_LIST,
        genshin::TOOL_STATUS,
        genshin::TOOL_RUN,
        genshin::TOOL_STOP,
    ] {
        let declared = manifest.tools.iter().find(|t| t.name == tool).unwrap();
        assert_eq!(
            declared.visible_to, everyone,
            "{tool}：和以前一样给模型、给页面"
        );
    }
    let webhook = manifest
        .tools
        .iter()
        .find(|t| t.name == genshin::TOOL_WEBHOOK)
        .unwrap();
    assert_eq!(webhook.visible_to, [Audience::Page], "只给页面");
    let cleanup = manifest
        .tools
        .iter()
        .find(|t| t.name == genshin::TOOL_CLEANUP)
        .unwrap();
    assert!(cleanup.visible_to.is_empty());
    for event in [
        genshin::runs::EVENT_STARTED,
        genshin::runs::EVENT_UPDATED,
        genshin::runs::EVENT_FINISHED,
        genshin::runs::EVENT_FAILED,
    ] {
        let declared = manifest.event(event).unwrap();
        assert_eq!(declared.needs, [genshin::SOURCE], "{event}");
    }
    assert!(manifest.state.is_some());
    let declares = manifest.declares.as_ref().unwrap();
    assert_eq!(declares.cleanup.as_deref(), Some(genshin::TOOL_CLEANUP));
    assert_eq!(declares.external_writes.len(), 1);
    assert!(
        declares.external_writes[0].contains("备份")
            && declares.external_writes[0].contains("5 份")
    );
    assert!(declares.network.is_empty(), "只连本机");
    let settings = manifest.settings.as_ref().unwrap();
    assert_eq!(settings.version, genshin::upgrade::SETTINGS_VERSION);
    let fields: Vec<&str> = settings.fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(fields, [genshin::upgrade::PATH]);
    assert!(settings.fields.iter().all(|f| !f.description.is_empty()));
    let source = manifest
        .sources
        .iter()
        .find(|s| s.id == genshin::SOURCE)
        .unwrap();
    assert!(!source.risk.is_empty(), "风险说明在数据开关上（一个弹窗）");
    assert_eq!(manifest.notices.len(), 1);
    let cards: Vec<&str> = manifest.cards.iter().map(|c| c.uri.as_str()).collect();
    assert_eq!(cards, [genshin::RUN_CARD]);
    // 首页 5b 搬进插件（ADR 068“文件挪到哪”）：清单 [[pages]]；以前外壳里的首页、以前推送的卡片照旧地址表改过来
    let pages: Vec<(&str, &str)> = manifest
        .pages
        .iter()
        .map(|p| (p.uri.as_str(), p.title.as_str()))
        .collect();
    assert_eq!(pages, [(genshin::HOME_PAGE, "原神")]);
    assert_eq!(
        genshin::OLD_PAGES,
        [
            ("ui://kotone/genshin/run", genshin::RUN_CARD),
            ("ui://kotone/genshin/home", genshin::HOME_PAGE)
        ]
    );
    // 首页只调这个插件给页面的工具（ADR 066）：读状态、能跑的，跑、填 Webhook；“跑”调的就是她调的那个 genshin.run（记为玩家在
    // 页面上点的，插件照旧查原神“允许自动化输入”），不绕开
    let page_tool = |tool: &str| {
        let declared = manifest
            .tools
            .iter()
            .find(|t| t.name == tool)
            .unwrap_or_else(|| panic!("{tool} 不是这个插件的工具"));
        assert!(
            declared.visible_to.contains(&Audience::Page),
            "{tool} 不给页面"
        );
    };
    let app = genshin::HOME_APP;
    for tool in [
        genshin::TOOL_STATUS,
        genshin::TOOL_LIST,
        genshin::TOOL_RUN,
        genshin::TOOL_WEBHOOK,
    ] {
        assert!(app.contains(&format!("call(\"{tool}\"")), "{tool}");
        page_tool(tool);
    }
    for (at, _) in app.match_indices("call(\"") {
        let name: String = serde_json::Deserializer::from_str(&app[at + 5..])
            .into_iter::<String>()
            .next()
            .unwrap()
            .unwrap();
        assert!(name.starts_with("genshin."), "{name}");
        assert_ne!(name, genshin::TOOL_CLEANUP, "卸载时宿主调的，页面不调");
        page_tool(&name);
    }
    let run = manifest
        .tools
        .iter()
        .find(|t| t.name == genshin::TOOL_RUN)
        .unwrap();
    assert_eq!(
        run.effect,
        kotone_plugin::manifest::Effect::Game,
        "动游戏：她调时照权限表问玩家"
    );
    // 设置（BetterGI 在哪）在宿主照清单画的表单里：页面链过去；“允许自动化输入”在「设置 → 权限」（宿主白名单里的设置页）
    assert!(app.contains("ui://kotone/genshin/settings"));
    assert!(app.contains("ui://kotone/settings/permissions"));
}

/// 以前清单 `[agent]` 的规矩成了技能：工具名、“不要说已经停了”、卡片是自带的自动化放的。
#[test]
fn the_skill_carries_the_old_rule() {
    let (name, text) = genshin::SKILLS[0];
    assert_eq!(name, "genshin");
    for word in [
        genshin::TOOL_RUN,
        genshin::TOOL_LIST,
        genshin::TOOL_STATUS,
        genshin::TOOL_STOP,
        "不要说已经停了",
        "BetterGI 任务进度",
        // 卡片的一行字最多 40 个字，完整的原因在 status 的 last 里（5a 审查）
        "卡片只说个大概",
        "`last`",
    ] {
        assert!(text.contains(word), "{word}");
    }
    let description = text
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .unwrap();
    for must in [genshin::TOOL_RUN, genshin::TOOL_STOP, "不要说已经停了"] {
        assert!(description.contains(must), "{must}");
    }
    assert!(!text.contains("BetterGI 的运行"), "以前推送的名字");
}

/// 自带的自动化合规、全编进来、默认开、参数都有说明、放的是插件的卡片、听那四件事。
#[test]
fn the_bundled_automation_is_valid_and_embedded() {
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
    let embedded: Vec<(String, String)> = genshin::AUTOMATIONS
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    assert_eq!(embedded, on_disk);
    let (_, text) = genshin::AUTOMATIONS[0];
    let header = kotone_plugin::bundle::parse_automation(text).unwrap();
    assert_eq!(header.name, "BetterGI 任务进度");
    assert!(header.default_enabled, "默认开（和以前的推送一样）");
    let ids: Vec<&str> = header.params.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["tell_her", "show_steps", "player_runs"]);
    for param in &header.params {
        assert!(!param.description.is_empty(), "{}", param.id);
    }
    assert!(text.contains(genshin::RUN_CARD));
    for event in [
        genshin::runs::EVENT_STARTED,
        genshin::runs::EVENT_UPDATED,
        genshin::runs::EVENT_FINISHED,
        genshin::runs::EVENT_FAILED,
    ] {
        assert!(text.contains(&format!("\"{event}\"")), "{event}");
    }
}

/// 清单、自带的自动化、首页、卡片里给玩家看的字都有英文；英文里没有用不到的条目。页面的 HTML 嵌进翻译，其余一字不改。
/// （5b：旧页面的 `messages/zh-CN.json` 和外壳的 Paraglide 原神文案删了，翻译只剩这一份 `messages/en.json`，中文原文就是键；
/// 以前 `old_page_messages_match_the_manifest` 查的名字、说明、数据开关、事件、许可都在这里的清单那几项里。）
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let en: Map<String, Value> = serde_json::from_str(include_str!("../messages/en.json")).unwrap();
    let mut wanted: Vec<String> = Vec::new();
    for (app, tables, least) in [
        (genshin::RUN_APP, &["KINDS", "STATUSES"][..], 15),
        (
            genshin::HOME_APP,
            &["KINDS", "STATUSES", "PLAN_STATUSES", "FOUND"][..],
            60,
        ),
    ] {
        let before_count = wanted.len();
        for (at, _) in app.match_indices("t(\"") {
            let before = app[..at].chars().last();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let rest = &app[at + 2..];
            let literal: String = serde_json::Deserializer::from_str(rest)
                .into_iter::<String>()
                .next()
                .unwrap()
                .unwrap();
            wanted.push(literal);
        }
        // 页面里经表查的名字（KINDS、STATUSES……）
        for name in tables {
            let start = format!("var {name} = {{");
            let from = app.find(&start).unwrap() + start.len();
            let table = &app[from..from + app[from..].find("};").unwrap()];
            for part in table.split(',').filter(|p| p.contains(':')) {
                let value = part.split_once(':').unwrap().1.trim();
                wanted.push(serde_json::from_str::<String>(value).unwrap());
            }
        }
        let found = wanted.len() - before_count;
        assert!(found >= least, "页面里认出的字太少：{found}");
    }
    let manifest = kotone_plugin::Manifest::from_toml(genshin::MANIFEST).unwrap();
    wanted.push(manifest.name.clone());
    wanted.push(manifest.description.clone());
    wanted.extend(manifest.pages.iter().map(|p| p.title.clone()));
    // 数据开关用不了的原因（插件页上面那一行，宿主照这份翻译换）：没找到 BetterGI 那一句是定的；开不了端口那句带系统的错误，
    // 不翻
    wanted.push(genshin::genshin::NOT_FOUND_REASON.to_string());
    wanted.push(genshin::genshin::PORT_REASON.to_string());
    wanted.extend(manifest.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(manifest.events.iter().map(|e| e.label.clone()));
    for card in &manifest.cards {
        wanted.push(card.title.clone());
        wanted.push(card.description.clone());
    }
    for source in &manifest.sources {
        wanted.push(source.name.clone());
        wanted.push(source.description.clone());
        wanted.push(source.risk.clone());
    }
    for notice in &manifest.notices {
        wanted.push(notice.title.clone());
        wanted.push(notice.body.clone());
    }
    for (file, text) in genshin::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(!header.name.is_empty(), "{file}");
        wanted.push(header.name.clone());
        wanted.push(header.description.clone());
        for param in &header.params {
            wanted.push(param.label.clone());
            wanted.push(param.description.clone());
        }
    }
    for field in &manifest.settings.unwrap().fields {
        wanted.push(field.label.clone());
        wanted.push(field.description.clone());
    }
    wanted.retain(|w| !w.is_empty());
    let missing: Vec<&String> = wanted.iter().filter(|w| !en.contains_key(*w)).collect();
    assert!(missing.is_empty(), "没有英文：{missing:?}");
    let unused: Vec<&String> = en.keys().filter(|k| !wanted.contains(k)).collect();
    assert!(unused.is_empty(), "用不到的英文：{unused:?}");

    for app in [genshin::RUN_APP, genshin::HOME_APP] {
        let html = genshin::app_html(app);
        assert_eq!(app.matches(genshin::MESSAGES_SLOT).count(), 1);
        assert!(!html.contains(genshin::MESSAGES_SLOT));
        let start = html.find("var MESSAGES = ").unwrap() + "var MESSAGES = ".len();
        let end = start
            + html[start..]
                .find(";\r\n")
                .or_else(|| html[start..].find(";\n"))
                .unwrap();
        let embedded: Value = serde_json::from_str(&html[start..end]).unwrap();
        assert_eq!(
            embedded["en"]["BetterGI 任务进度"],
            "BetterGI task progress"
        );
        assert_eq!(embedded["en"]["最近的运行"], "Recent runs");
        assert!(!html[start..end].contains("</"));
        let (before, after) = app.split_once(genshin::MESSAGES_SLOT).unwrap();
        assert!(html.starts_with(before) && html.ends_with(after));
    }
}

// ---------------------------------------------------------------- 工具

#[tokio::test]
async fn list_reads_the_install() {
    let rig = rig().await;
    let v = call(&rig, genshin::TOOL_LIST, json!({})).await;
    assert_eq!(v["status"], "ok");
    assert_eq!(
        v["oneDragon"],
        json!([{"name": "默认配置", "selected": true}])
    );
    assert_eq!(v["groups"], json!([{"name": "锄地", "projects": 1}]));
    assert_eq!(v["plans"][0]["id"], "pln_a");
    // 假的 exe 读不出版本：有没有计划照文件夹
    assert_eq!(v["plansSupported"], true);
}

/// 找不到 BetterGI：几个工具都说没找到，什么都不启动；数据源报不可用（插件页看得到原因）。（以前这里还查数据开关关着时回
/// `disabled`：开关挡工具现在在外壳，见外壳的 `plugins/host/genshin_tests.rs`。）
#[tokio::test]
async fn nothing_works_without_bettergi() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("none").display().to_string();
    let rig = rig_with(Some(&missing), Fake::default()).await;
    // 参数照各自的 Schema 给（以前三个都给 {"kind": "dragon"}：老宿主不查参数，插件桥的宿主照清单查）
    for (tool, args) in [
        (genshin::TOOL_LIST, json!({})),
        (genshin::TOOL_RUN, json!({"kind": "dragon"})),
        (genshin::TOOL_WEBHOOK, json!({"action": "fill"})),
    ] {
        let v = call(&rig, tool, args).await;
        assert_eq!(v["status"], "not_found", "{tool}");
        assert!(v["text"].as_str().unwrap().contains("没找到 BetterGI"));
    }
    assert_eq!(
        call(&rig, genshin::TOOL_STATUS, json!({})).await["status"],
        "not_found"
    );
    assert!(opened(&rig).is_empty());
    eventually("数据源报不可用", || {
        rig.host
            .sources()
            .get(genshin::SOURCE)
            .is_some_and(|(available, why)| {
                !available
                    && why
                        .as_deref()
                        .is_some_and(|w| w.contains("没找到 BetterGI"))
            })
    })
    .await;
    assert_eq!(rig.host.state(), None, "不可用时状态表里没有");
}

/// 跑一条龙：经宿主打开的命令行只有 startOneDragon 和配置名，报 run_started（正在启动）；BetterGI 的通知真的发到插件的接收端，
/// 一路报同一次运行，跑完报 genshin.run_finished（只带事实，给她的一句由自动化拼）；status 里看得到，上次的结果带完整的原话；
/// 运行记录存进插件的数据目录。
#[tokio::test]
async fn run_then_notices_then_status() {
    let rig = rig().await;
    let v = call(
        &rig,
        genshin::TOOL_RUN,
        json!({"kind": "dragon", "name": "默认配置"}),
    )
    .await;
    assert_eq!(v["status"], "started", "{v}");
    // 以前还回进程号（4242）：那是 BetterGI 马上以管理员身份重开自己、退出的那一个，没用；经桥打开以后不回
    assert!(v.get("pid").is_none());
    assert_eq!(v["forwarded"], false);
    assert_eq!(v["webhookToKotone"], false);
    assert!(v["notes"].to_string().contains("Webhook"));
    let exe = rig.dir.join("BetterGI.exe");
    assert_eq!(
        opened(&rig),
        [format!("\"{}\" startOneDragon 默认配置", exe.display())]
    );
    let started = events_named(&rig, genshin::runs::EVENT_STARTED);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0]["run"]["status"], "starting");
    assert_eq!(started[0]["byKotone"], true);
    let key = started[0]["run"]["key"].clone();
    let game: Vec<Option<String>> = rig.host.events().into_iter().map(|e| e.game).collect();
    assert_eq!(game, [Some("genshin".to_string())], "报在原神上");

    eventually("接收端开着", || {
        rig.host.state().is_some_and(|s| s["listening"] == true)
    })
    .await;
    assert_eq!(
        post_notice(&rig, "dragon.start", 0, "一条龙启动").await,
        "HTTP/1.1 200 OK"
    );
    assert_eq!(
        post_notice(&rig, "dragon.end", 0, "一条龙和配置组任务结束").await,
        "HTTP/1.1 200 OK"
    );
    eventually("跑完了", || {
        !events_named(&rig, genshin::runs::EVENT_FINISHED).is_empty()
    })
    .await;
    let updated = events_named(&rig, genshin::runs::EVENT_UPDATED);
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0]["run"]["status"], "running");
    assert_eq!(updated[0]["run"]["key"], key, "同一次运行");
    let finished = events_named(&rig, genshin::runs::EVENT_FINISHED);
    assert_eq!(finished[0]["run"]["key"], key, "同一次运行");
    assert_eq!(finished[0]["run"]["status"], "succeeded");
    assert_eq!(finished[0]["name"], "默认配置");
    assert_eq!(finished[0]["result"], "success");
    assert_eq!(finished[0]["message"], "一条龙和配置组任务结束");
    // 以前带给她的一句 note（含“跑完了”）：5a 审查起事件只带事实，“跑完了”那句由自带的自动化拼（外壳的回放测试查）
    assert!(finished[0].get("note").is_none(), "{}", finished[0]);
    assert!(
        rig.host
            .events()
            .iter()
            .all(|e| e.game.as_deref() == Some("genshin")),
        "都报在原神上"
    );
    // 存进了插件的数据目录：插件重启（Kotone 重启）还记得
    let saved = std::fs::read_to_string(rig.data.join("runs.json")).unwrap();
    assert!(saved.contains("默认配置"));
    let status = rig
        .host
        .call_tool(genshin::TOOL_STATUS, json!({}))
        .await
        .unwrap();
    let brief: Value = serde_json::from_str(&status.text).unwrap();
    assert_eq!(brief["recent"][0]["status"], "succeeded");
    assert_eq!(brief["last"]["status"], "succeeded");
    assert_eq!(brief["last"]["name"], "默认配置");
    assert_eq!(brief["last"]["message"], "一条龙和配置组任务结束");
    assert_eq!(brief["running"], false);
    let full = status.structured.unwrap();
    assert_eq!(full["install"]["found"], "settings");
    assert_eq!(full["log"][0]["text"], "一条龙启动");
    assert_eq!(
        full["webhook"]["url"],
        format!("http://127.0.0.1:{}/genshin/{TOKEN}", rig.port)
    );
    assert_eq!(full["webhook"]["listening"], true);
    assert_eq!(full["automation"], json!({"allowed": true}));
    assert!(full["stop"]
        .as_str()
        .unwrap()
        .contains("没有给外部停止的接口"));
    // 错的令牌不收
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", rig.port))
        .await
        .unwrap();
    let body = "{\"event\":\"dragon.end\"}";
    let request = format!(
        "POST /genshin/{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: {}\r\n\r\n{body}",
        "f".repeat(32),
        rig.port,
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 404"), "{out}");
}

/// BetterGI 开着：一条龙、配置组不启动（开着的那个只会把窗口拿到前面）；计划交给它（转过去）。
#[tokio::test]
async fn when_bettergi_is_open_only_plans_go_through() {
    let rig = rig().await;
    rig.system.running.store(true, Ordering::SeqCst);
    let v = call(&rig, genshin::TOOL_RUN, json!({"kind": "dragon"})).await;
    assert_eq!(v["status"], "busy");
    let v = call(
        &rig,
        genshin::TOOL_RUN,
        json!({"kind": "group", "name": "锄地"}),
    )
    .await;
    assert_eq!(v["status"], "busy");
    assert!(opened(&rig).is_empty());
    let v = call(
        &rig,
        genshin::TOOL_RUN,
        json!({"kind": "plan", "name": "早上"}),
    )
    .await;
    assert_eq!(
        (v["status"].as_str(), v["forwarded"].as_bool()),
        (Some("started"), Some(true))
    );
    let exe = rig.dir.join("BetterGI.exe");
    assert_eq!(
        opened(&rig),
        [format!("\"{}\" --pulonia-run pln_a", exe.display())]
    );
    // 名字不对：不启动
    let v = call(
        &rig,
        genshin::TOOL_RUN,
        json!({"kind": "plan", "name": "晚上"}),
    )
    .await;
    assert_eq!(v["status"], "not_found");
    assert_eq!(opened(&rig).len(), 1);
}

/// 原神在「设置 → 权限」里不允许自动化输入（宿主照游戏库认出原神的进程名）：不启动、说去哪打开；status 里也看得到。（以前插件
/// 自己读权限表，这一条在 `launch.rs` 的 `automation_input_follows_the_permission_table_row_of_genshin`；查表那一半搬到了外壳，
/// 见 `plugins/host/mod.rs` 的 `game_input_follows_the_permission_table_row_of_the_game`。）
#[tokio::test]
async fn run_refuses_when_the_game_does_not_allow_automation_input() {
    let rig = rig_with(
        None,
        Fake {
            input_blocked: vec![("genshin".into(), "原神".into(), vec!["yuanshen.exe".into()])],
            ..Fake::default()
        },
    )
    .await;
    let v = call(&rig, genshin::TOOL_RUN, json!({"kind": "dragon"})).await;
    assert_eq!(v["status"], "not_allowed");
    let text = v["text"].as_str().unwrap();
    assert!(
        text.contains("允许自动化输入") && text.contains("原神"),
        "{text}"
    );
    assert!(opened(&rig).is_empty());
    assert!(events_named(&rig, genshin::runs::EVENT_STARTED).is_empty());
    let status = call(&rig, genshin::TOOL_STATUS, json!({})).await;
    assert_eq!(status["automation"]["allowed"], false);
}

#[tokio::test]
async fn stop_says_there_is_no_stop_api_and_kills_nothing() {
    let rig = rig().await;
    rig.system.running.store(true, Ordering::SeqCst);
    let v = call(&rig, genshin::TOOL_STOP, json!({})).await;
    assert_eq!(v["status"], "no_stop_api");
    assert!(v["text"].as_str().unwrap().contains("不会结束它的进程"));
    assert!(v["text"].as_str().unwrap().contains("热键默认没设"));
    assert!(opened(&rig).is_empty());
    assert!(genshin::genshin::stop_text("Ctrl + F12").contains("Ctrl + F12"));
}

/// 一键填 Webhook：BetterGI 开着时不写；没开着时先备份、只改那两个键，地址是插件的接收端；已经指向 Kotone 时再点不再备份
/// （5a 审查）；备份最多留 5 份。
#[tokio::test]
async fn filling_the_webhook_backs_up_and_changes_only_two_keys() {
    let rig = rig().await;
    let config = rig.dir.join("User/config.json");
    let before = std::fs::read_to_string(&config).unwrap();
    rig.system.running.store(true, Ordering::SeqCst);
    assert_eq!(
        call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await["status"],
        "busy"
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        before,
        "开着时不写"
    );
    rig.system.running.store(false, Ordering::SeqCst);

    let v = call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    assert_eq!(v["status"], "filled", "{v}");
    let url = v["url"].as_str().unwrap().to_string();
    assert_eq!(
        url,
        format!("http://127.0.0.1:{}/genshin/{TOKEN}", rig.port)
    );
    let after = std::fs::read_to_string(&config).unwrap();
    let mut want: Value = serde_json::from_str(&before).unwrap();
    want["notificationConfig"]["webhookEnabled"] = json!(true);
    want["notificationConfig"]["webhookEndpoint"] = json!(url);
    assert_eq!(serde_json::from_str::<Value>(&after).unwrap(), want);
    assert_eq!(
        after.lines().count(),
        before.lines().count(),
        "原地改，不重排"
    );
    let backup = PathBuf::from(v["backup"].as_str().unwrap());
    assert!(backup.starts_with(rig.data.join("backups")));
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), before);
    // status 认得：指向 Kotone
    let status = rig
        .host
        .call_tool(genshin::TOOL_STATUS, json!({}))
        .await
        .unwrap();
    let brief: Value = serde_json::from_str(&status.text).unwrap();
    assert_eq!(brief["webhookToKotone"], true);
    // 已经指向 Kotone：再点几次都不再备份，页面照旧说备份在哪（以前每点一次备份一份）
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(2)).await;
        let again = call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
        assert_eq!(again["backup"], v["backup"]);
    }
    assert_eq!(
        std::fs::read_dir(rig.data.join("backups")).unwrap().count(),
        1
    );
    // 备份最多留 5 份：每次填之前玩家都把地址改成了别的（不指向 Kotone，每次都备份）
    for i in 0..7 {
        tokio::time::sleep(Duration::from_millis(2)).await;
        let elsewhere = after.replace(&url, &format!("https://player.example/hook{i}"));
        std::fs::write(&config, elsewhere).unwrap();
        call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    }
    assert_eq!(
        std::fs::read_dir(rig.data.join("backups")).unwrap().count(),
        genshin::genshin::BACKUPS_KEPT
    );
}

/// 卸载时的 cleanup（清单 `[declares] cleanup`）：把“一键填好”改的两个键改回 Kotone 改之前的样子，文件和改之前一字不差；玩家
/// 后来在 BetterGI 里改的别的设置不动；BetterGI 开着时不写；没改过、已经不指向 Kotone 的什么都不做。
#[tokio::test]
async fn cleanup_puts_the_webhook_back() {
    let rig = rig().await;
    let config = rig.dir.join("User/config.json");
    let before = std::fs::read_to_string(&config).unwrap();
    let nothing = call(&rig, genshin::TOOL_CLEANUP, json!({})).await;
    assert_eq!(nothing["restored"], false, "没改过");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before);

    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(2)).await;
        call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    }
    assert_ne!(std::fs::read_to_string(&config).unwrap(), before);
    rig.system.running.store(true, Ordering::SeqCst);
    let busy = call(&rig, genshin::TOOL_CLEANUP, json!({})).await;
    assert_eq!(busy["restored"], false, "开着时不写");
    assert_ne!(std::fs::read_to_string(&config).unwrap(), before);
    rig.system.running.store(false, Ordering::SeqCst);

    let done = call(&rig, genshin::TOOL_CLEANUP, json!({})).await;
    assert_eq!(done["restored"], true, "{done}");
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        before,
        "改回原样（几次填好的备份里，照最早那份还没指向 Kotone 的）"
    );
    let again = call(&rig, genshin::TOOL_CLEANUP, json!({})).await;
    assert_eq!(again["restored"], false, "已经不指向 Kotone");

    // 填好以后玩家在 BetterGI 里改了别的设置：只改回那两个键，别的留着
    call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    let filled = std::fs::read_to_string(&config).unwrap();
    let changed = filled.replace(
        "\"cancelTaskHotkey\": \"\"",
        "\"cancelTaskHotkey\": \"F12\"",
    );
    assert_ne!(changed, filled);
    std::fs::write(&config, &changed).unwrap();
    assert_eq!(
        call(&rig, genshin::TOOL_CLEANUP, json!({})).await["restored"],
        true
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        before.replace(
            "\"cancelTaskHotkey\": \"\"",
            "\"cancelTaskHotkey\": \"F12\""
        )
    );
}

/// 玩家原来有自己的 Webhook，“一键填好”点了 6 次以上（5a 审查：以前每点一次备份一份、只留 5 份，Kotone 改之前的那份被挤掉，
/// 卸载时改不回去）：卸载时照另存的原值改回，一字不差；改回以后原值删掉。
#[tokio::test]
async fn cleanup_restores_the_players_webhook_after_many_fills() {
    let rig = rig().await;
    let config = rig.dir.join("User/config.json");
    let mine = std::fs::read_to_string(&config)
        .unwrap()
        .replace("\"webhookEnabled\": false", "\"webhookEnabled\": true")
        .replace(
            "\"webhookEndpoint\": \"\"",
            "\"webhookEndpoint\": \"https://player.example/hook\"",
        );
    std::fs::write(&config, &mine).unwrap();
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(2)).await;
        call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    }
    assert_ne!(std::fs::read_to_string(&config).unwrap(), mine);
    let done = call(&rig, genshin::TOOL_CLEANUP, json!({})).await;
    assert_eq!(done["restored"], true, "{done}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), mine);
    assert!(!rig.data.join(genshin::genshin::ORIGINAL).exists());
}

/// 接收端的端口被占、换过以后（5a 审查）：BetterGI 的配置里还是以前那个端口的地址，路径 `/genshin/<令牌>` 是 Kotone 的——认得是
/// Kotone 填的：再填不备份、原值不动；卸载时照原值改回。通知收不收得到另算（status 说不指向 Kotone）。
#[tokio::test]
async fn cleanup_restores_the_original_after_the_port_changed() {
    let rig = rig().await;
    let config = rig.dir.join("User/config.json");
    let mine = std::fs::read_to_string(&config)
        .unwrap()
        .replace("\"webhookEnabled\": false", "\"webhookEnabled\": true")
        .replace(
            "\"webhookEndpoint\": \"\"",
            "\"webhookEndpoint\": \"https://player.example/hook\"",
        );
    std::fs::write(&config, &mine).unwrap();
    call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    let moved =
        |text: String| text.replace(&format!("127.0.0.1:{}/", rig.port), "127.0.0.1:40001/");
    let old_port = moved(std::fs::read_to_string(&config).unwrap());
    assert!(old_port.contains(&format!("127.0.0.1:40001/genshin/{TOKEN}")));
    std::fs::write(&config, &old_port).unwrap();
    let status = rig
        .host
        .call_tool(genshin::TOOL_STATUS, json!({}))
        .await
        .unwrap();
    let brief: Value = serde_json::from_str(&status.text).unwrap();
    assert_eq!(brief["webhookToKotone"], false, "端口不对，通知收不到");
    // 再填：配置里那个是 Kotone 填的，不备份
    tokio::time::sleep(Duration::from_millis(2)).await;
    call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    assert_eq!(
        std::fs::read_dir(rig.data.join("backups")).unwrap().count(),
        1
    );
    // 又换了端口才卸载
    std::fs::write(&config, moved(std::fs::read_to_string(&config).unwrap())).unwrap();
    let done = call(&rig, genshin::TOOL_CLEANUP, json!({})).await;
    assert_eq!(done["restored"], true, "{done}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), mine);
}

/// 原来没有 Webhook（关着、空地址）：卸载时改回没有，一字不差；配置里原来连那两个键都没有的，改回关着、空地址（BetterGI 的默认）。
#[tokio::test]
async fn cleanup_puts_back_no_webhook_when_there_was_none() {
    let rig = rig().await;
    let config = rig.dir.join("User/config.json");
    let before = std::fs::read_to_string(&config).unwrap();
    for _ in 0..2 {
        tokio::time::sleep(Duration::from_millis(2)).await;
        call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    }
    assert_eq!(
        call(&rig, genshin::TOOL_CLEANUP, json!({})).await["restored"],
        true
    );
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before);

    let bare = before.replace(
        "    \"webhookEnabled\": false,\n    \"webhookEndpoint\": \"\",\n",
        "",
    );
    assert_ne!(bare, before);
    std::fs::write(&config, &bare).unwrap();
    call(&rig, genshin::TOOL_WEBHOOK, json!({"action": "fill"})).await;
    assert_eq!(
        call(&rig, genshin::TOOL_CLEANUP, json!({})).await["restored"],
        true
    );
    let after: Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    let mut want: Value = serde_json::from_str(&bare).unwrap();
    want["notificationConfig"]["webhookEnabled"] = json!(false);
    want["notificationConfig"]["webhookEndpoint"] = json!("");
    assert_eq!(after, want);
}

/// 后台每一眼要便宜（5a 审查：插件一直开着，玩家玩别的游戏时也是；以前每 5 秒读设置、找遍各盘和开始菜单、读配置和版本、拍进程
/// 快照）：找到的 BetterGI 记住、不反复找；没有运行开着、没人调工具时不看进程，状态表里也没有 running。调了工具（插件页开着时
/// 每 5 秒调一次 status）才看；改了设置马上重新找。
#[tokio::test]
async fn the_background_does_not_keep_searching_when_nothing_runs() {
    let rig = rig_ticking(None, Fake::default(), Duration::from_millis(20)).await;
    eventually("状态表", || {
        rig.host.state().is_some_and(|s| s["listening"] == true)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 1, "找到的记住");
    assert_eq!(
        rig.system.snapshots.load(Ordering::SeqCst),
        0,
        "没在跑、没人看：不看进程"
    );
    assert!(rig.host.state().unwrap().get("running").is_none());
    // 调了工具：status 看一次，接下来后台也看；不重新找
    call(&rig, genshin::TOOL_STATUS, json!({})).await;
    eventually("后台也看进程", || {
        rig.host
            .state()
            .is_some_and(|s| s.get("running") == Some(&json!(false)))
    })
    .await;
    assert!(rig.system.snapshots.load(Ordering::SeqCst) >= 2);
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 1);
    // 改了设置：马上重新找，之后照旧记住。找得慢（满负载时）也只找一遍：找的时候后台又看了几眼，以前它们也看见“没记住”、
    // 各找一遍（完整验收里挂过 3 对 2）
    rig.system.slow.store(true, Ordering::SeqCst);
    let mut values = Map::new();
    values.insert("path".into(), json!(rig.dir.display().to_string()));
    rig.host
        .set_settings(values, std::collections::BTreeMap::new())
        .await;
    eventually("重新找", || {
        rig.system.locates.load(Ordering::SeqCst) == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 2);
}

/// 正在找（找得慢）的时候玩家又改了设置，值和刚才一样：找完以后照样重新找一遍（以前正在找的找完会把结果写回去，改设置那一眼
/// 当成刚找过、不再找）。
#[tokio::test]
async fn changing_the_settings_while_searching_searches_again() {
    let rig = rig().await;
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 1);
    rig.system.slow.store(true, Ordering::SeqCst);
    let same = || {
        let mut values = Map::new();
        values.insert("path".into(), json!(rig.dir.display().to_string()));
        values
    };
    rig.host
        .set_settings(same(), std::collections::BTreeMap::new())
        .await;
    // 第二次找开始了（还要找 SLOW_LOCATE 那么久）：这时再改一次，值不变
    eventually("开始重新找", || {
        rig.system.locates.load(Ordering::SeqCst) == 2
    })
    .await;
    rig.host
        .set_settings(same(), std::collections::BTreeMap::new())
        .await;
    eventually("改了设置又找一遍", || {
        rig.system.locates.load(Ordering::SeqCst) == 3
    })
    .await;
    tokio::time::sleep(SLOW_LOCATE * 3).await;
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 3, "之后照旧记住");
}

/// 找不到 BetterGI 时也不每一眼都找（越隔越久，至少 5 分钟）；调工具的，刚找过（不到 30 秒）也不再找。
#[tokio::test]
async fn the_background_backs_off_when_bettergi_is_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("none").display().to_string();
    let rig = rig_ticking(Some(&missing), Fake::default(), Duration::from_millis(20)).await;
    eventually("数据源报不可用", || {
        rig.host
            .sources()
            .get(genshin::SOURCE)
            .is_some_and(|(available, _)| !available)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 1);
    assert_eq!(
        call(&rig, genshin::TOOL_LIST, json!({})).await["status"],
        "not_found"
    );
    assert_eq!(rig.system.locates.load(Ordering::SeqCst), 1);
    assert_eq!(rig.system.snapshots.load(Ordering::SeqCst), 0);
}

/// 状态表：找到了 BetterGI、开没开着、接收端开着、Webhook 指没指向 Kotone、正在跑什么、上次结果（变了才写）；数据源可用。
/// BetterGI 开没开着只在有运行开着、或者有人调过工具时看（5a 审查；以前一直写着 running = false）。
#[tokio::test]
async fn the_state_table_and_the_source_status() {
    let rig = rig().await;
    eventually("状态表", || {
        rig.host.state().is_some_and(|s| s["listening"] == true)
    })
    .await;
    assert_eq!(rig.host.sources().get(genshin::SOURCE), Some(&(true, None)));
    let state = rig.host.state().unwrap();
    assert_eq!(state["found"], true);
    assert!(
        state.get("running").is_none(),
        "没有运行开着、没人调工具：不看进程"
    );
    assert_eq!(state["webhookToKotone"], false);
    assert_eq!(state["current"], json!([]));
    assert!(state.get("last").is_none(), "还没跑过");
    assert!(state.get("version").is_none(), "假的 exe 读不出版本");
    call(&rig, genshin::TOOL_RUN, json!({"kind": "dragon"})).await;
    rig.system.running.store(true, Ordering::SeqCst);
    eventually("正在跑的写进状态表", || {
        rig.host
            .state()
            .is_some_and(|s| s["running"] == true && s["current"][0]["status"] == "starting")
    })
    .await;
    assert_eq!(rig.host.state().unwrap()["current"][0]["kind"], "dragon");
    // 跑完：上次结果
    post_notice(&rig, "dragon.start", 0, "一条龙启动").await;
    post_notice(&rig, "dragon.end", 1, "进不去游戏").await;
    eventually("上次结果写进状态表", || {
        rig.host
            .state()
            .is_some_and(|s| s["last"]["status"] == "failed" && s["current"] == json!([]))
    })
    .await;
    let last = &rig.host.state().unwrap()["last"];
    assert_eq!(last["kind"], "dragon");
    assert!(last["finishedAtMs"].is_u64());
}
