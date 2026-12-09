//! 同传（第 4 步 6a，ADR 068 / 071）从老插件表搬上插件桥：她、自动化、外部 Agent、插件页在老表里看到的同传——工具、副作用标记
//! （询问规则照它）、给谁、马上返回没有、可不可信——“听”那六个、首页的两个照写明的；首页和给她的规矩 6b 换成 MCP App 首页和
//! 技能。6b 删了页面替玩家说一句（`interpreter.page.*`、`Host::player_says`），首页的“开始”跑自带的自动化
//! （`automation/interpreter_tests.rs`）。6c（ADR 071 第 3 期“删掉的”）删了旧的显示一句的工具、“这局的同传”推送、它的事件
//! 和外壳替它做的过渡那一层：这里锁它们都没了，旧对话里的旧卡片地址经 `OLD_PAGES` 落到她用 card 放的那一种样子。
//!
//! 以前在插件 crate 里（`src/lib.rs` 的 `manifest_and_tools_agree`、`messages_match_the_manifest`）：它们要老插件契约
//! （第 9d 期删了）的清单和宿主，插件搬上桥以后只依赖 `kotone-plugin`，所以搬到外壳这边；改了的写在旁边。

use kotone_core::catalog::tool::Visibility;
use kotone_core::catalog::Caller;
use kotone_plugin::host::{HostConfig, PluginHost, Services};
use kotone_plugin_interpreter as interpreter;
use serde_json::Map;

use super::*;
use crate::plugins::gate::{CallEnd, CallScope};

fn adapter() -> &'static Arc<PluginEntry> {
    entries()
        .iter()
        .find(|p| p.id == interpreter::ID)
        .expect("同传在插件表里")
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

/// 逐格。“听”的六个：给她
/// （后台的事；在听什么、停也给自动化，停也给首页）、不马上返回，开始听带标记，读到的是别人 / 玩家说的话（不可信）。6b 删了页面的
/// 三个按钮 `interpreter.page.*`（6a 以前叫 `interpreter.status / start / stop`；开始 / 停止替玩家对她说一句），换成只给首页的
/// `interpreter.home`（状态）、`interpreter.home.save`（改设置，`writes-settings`），首页的“开始”跑自带的自动化。6c 删了旧的显示一句的
/// `interpreter.show`（ADR 071 第 3 期“删掉的”：显示是地基的输出），以前它那一格（给模型和页面、`speaks-or-shows-text`）跟着删：
/// 现在锁它不在老表里、谁都看不到。
#[test]
fn interpreter_tools_keep_their_old_cells() {
    let model = vec![Visibility::Model];
    let both = vec![Visibility::Model, Visibility::App];
    let page = vec![Visibility::App];
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let expected: Vec<Cells> = vec![
        (
            interpreter::TOOL_SPEAKER_START.into(),
            s(&["listens-to-game-audio"]),
            both.clone(),
            true,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_MIC_START.into(),
            s(&["listens-to-microphone"]),
            both.clone(),
            true,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_STOP.into(),
            vec![],
            both.clone(),
            true,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_STATUS.into(),
            vec![],
            both.clone(),
            true,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_RECORD.into(),
            s(&["records-run"]),
            model.clone(),
            false,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_HOME.into(),
            vec![],
            page.clone(),
            false,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_PROCESSES.into(),
            vec![],
            page.clone(),
            false,
            false,
            vec![],
        ),
        (
            interpreter::TOOL_HOME_SAVE.into(),
            s(&["writes-settings"]),
            page.clone(),
            false,
            false,
            vec![],
        ),
    ];
    let now: Vec<Cells> = adapter().tools().iter().map(cells).collect();
    assert_eq!(now, expected);
    // 给谁：speaker.start / mic.start / stop / status 给主会话 + 自动化 + 页面；record 只给自动化；home / processes / home.save 只给页面
    let audiences = audiences();
    for tool in [
        interpreter::TOOL_SPEAKER_START,
        interpreter::TOOL_MIC_START,
        interpreter::TOOL_STOP,
        interpreter::TOOL_STATUS,
    ] {
        assert!(audiences.sees(tool, Audience::Companion), "{tool}");
        assert!(audiences.sees(tool, Audience::Automation), "{tool}");
        assert!(!audiences.sees(tool, Audience::External), "{tool}");
        assert!(audiences.sees(tool, Audience::Page), "{tool}");
    }
    assert!(audiences.sees(interpreter::TOOL_RECORD, Audience::Automation));
    assert!(!audiences.sees(interpreter::TOOL_RECORD, Audience::Companion));
    assert!(!audiences.sees(interpreter::TOOL_RECORD, Audience::External));
    assert!(!audiences.sees(interpreter::TOOL_RECORD, Audience::Page));
    assert!(!audiences.0.contains_key("interpreter.speaker.read"));
    assert!(!audiences.0.contains_key("interpreter.mic.read"));
    let _ = model;
    // 6c：旧的显示一句的工具没了：给谁那张表里没有它、老表里没有（外部 Agent、自动化、热键调它得到“没有这个工具”；升级时
    // 绑了它的热键、程序记一笔，`kotone_core::upgrade::REMOVED_TOOLS`）
    assert!(!audiences.0.contains_key("interpreter.show"));
    assert!(adapter()
        .tools()
        .iter()
        .all(|t| t.name != "interpreter.show"));
    assert!(kotone_core::upgrade::removed_tool("interpreter.show").is_some());
    for tool in [
        interpreter::TOOL_HOME,
        interpreter::TOOL_PROCESSES,
        interpreter::TOOL_HOME_SAVE,
    ] {
        assert!(audiences.sees(tool, Audience::Page), "{tool}");
        assert!(!audiences.sees(tool, Audience::Companion), "{tool}");
        assert!(!audiences.sees(tool, Audience::External), "{tool}");
    }
    // 内置插件里找得到（插件页、开关、她的清单这些路；老插件表 ADR 068 收尾删了）
    assert!(crate::plugins::plugins::builtins().any(|p| Arc::ptr_eq(p, adapter())));
    assert_eq!(enabled_by_default(interpreter::ID), Some(false));
}

/// 合成的老清单：名字、说明、默认开照新清单。以前 `manifest_and_tools_agree` 查的都在：默认开、工具对得上清单。她的做法 6b 从
/// 老清单的 `[agent] rule` 并进技能（`skills/interpreter/SKILL.md`，ADR 071“一个技能”）：同样的几条（交给后台、标“玩家开的”、
/// 停下时 agent.stop、“别听了”）改在技能里查，用新工具和 card（技能写明不要拿伙伴的“听某个程序”当同传）。旧首页
/// （`ui://kotone/interpreter/home`）6b 换成 MCP App 首页，旧地址经 `OLD_PAGES` 改到新地址。
///
/// 6c（ADR 071 第 3 期“删掉的”：`lines` 推送、`interpreter.line` 事件和它的私有字段、`legacy.toml`）：以前这里锁老清单的旧卡片
/// 页面、推送“这局的同传”（卡片 + 一行、默认开）和事件“同传翻好一句”（`text` / `heard` / `app`、不可信、不给外部 Agent）照旧，
/// 还有她的设置说明里写着这条推送的开关——它们随推送、事件一起删了，改锁都没了：合成的老清单没有页面、推送、事件（事件目录、
/// 插件页照新清单），新清单里只有“听到一句”（不可信、不给外部 Agent）；旧卡片的地址落到她用 card 放的那一种样子；她的设置说明
/// 里写着同传、不再写推送。
#[test]
fn the_old_manifest_parts_carry_over() {
    let m: &PluginEntry = adapter();
    let bridge = parse(find(interpreter::ID).unwrap());
    assert_eq!(m.id, "interpreter");
    assert_eq!(
        (&m.name, &m.description),
        (&bridge.name, &bridge.description)
    );
    assert!(!m.enabled_by_default, "v0.2 起同传默认关，由引导按需开启");
    let view = m.manifest_view();
    assert!(view["pages"] == json!([]) && view["events"] == json!([]));
    // 给她的规矩并进了技能（以前查清单 `[agent]` 段的 rule 是空的；那一段 ADR 068 收尾整个删了，清单里写不了规矩）
    // 工具的检查（老插件契约的 `Manifest::check_tools`，第 9d 期跟着契约删了，照原样写在这里）：名字以 `<id>.` 开头（或就是
    // id）、不重名，至少给她或给页面，页面是清单里的（清单不列页面：就是没有），要的开关是自己的，参数顶层是 object
    let mut names = std::collections::HashSet::new();
    for tool in adapter().tools() {
        let ours = tool.name == m.id || tool.name.starts_with(&format!("{}.", m.id));
        assert!(ours && names.insert(tool.name.clone()), "{}", tool.name);
        assert!(!tool.visibility.is_empty(), "{}", tool.name);
        assert!(tool.page.is_none(), "{}", tool.name);
        assert!(
            tool.needs.iter().all(|n| m.source(n).is_some()),
            "{}",
            tool.name
        );
        assert_eq!(tool.parameters["type"], "object", "{}", tool.name);
    }
    // 她的做法（技能）：精简为直接调用 interpreter.* 控制听路，翻译与展示由事件驱动的自带自动化完成，支持 game-voice.say；
    // 写明不要拿伙伴的“听某个程序”当同传、缺 Key 时指到「设置 → API 连接」
    assert_eq!(bridge.uses, ["game-voice"]);
    let (_, skill) = interpreter::SKILLS
        .iter()
        .find(|(n, _)| *n == "interpreter")
        .unwrap();
    for word in [
        interpreter::TOOL_SPEAKER_START,
        interpreter::TOOL_MIC_START,
        interpreter::TOOL_STOP,
        interpreter::TOOL_STATUS,
        "队友外语同传",
        "我的发言同传",
        "game-voice.say",
        "停止同传",
        "别听了",
        "不要用 hearing.listen_app 当同传",
        "设置 → API 连接",
    ] {
        assert!(skill.contains(word), "{word}");
    }
    for gone in [
        "interpreter.show",
        "interpreter.speaker.read",
        "interpreter.mic.read",
        "agent.start",
    ] {
        assert!(!skill.contains(gone), "技能里不应再有 {gone}");
    }
    assert!(
        !view["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["uri"] == "ui://kotone/interpreter/home"),
        "旧首页换成 MCP App 首页"
    );
    assert_eq!(
        interpreter::OLD_PAGES,
        [
            ("ui://kotone/interpreter/home", interpreter::HOME_PAGE),
            (
                "ui://kotone/interpreter/lines",
                "ui://kotone/companion/lines"
            )
        ]
    );
    assert_eq!(
        moved_page("ui://kotone/interpreter/lines"),
        Some("ui://kotone/companion/lines")
    );
    // 没有适配器（老清单的 `adapter`；事件的范围就是插件 id）：发给界面的清单里这一项是 null，不是缺着
    assert_eq!(view.get("adapter"), Some(&Value::Null));
    assert!(m.games.is_empty());
    // 新清单：“听到一句”（不可信、不给外部 Agent）和“同传已停止”（可信、不给外部 Agent）
    let names: Vec<&str> = bridge.events.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [interpreter::EVENT_HEARD, interpreter::EVENT_STOPPED]
    );
    let heard = &bridge.events[0];
    assert!(heard.untrusted && !heard.external);
    let stopped = &bridge.events[1];
    assert!(!stopped.untrusted && !stopped.external);
    // 她的设置说明里写着同传（以前 `plugins::tests::every_push_switch_is_in_her_settings_guide` 照老插件表查，第 9b 期改名 `every_plugin_is_in_her_settings_guide`），不再写它的推送
    crate::plugins::host::builtin::guide_her_settings();
    let guide = kotone_core::config::foundation::describe(None)
        .into_iter()
        .find(|f| f.path == "plugins.*")
        .unwrap()
        .description;
    assert!(guide.contains(&format!("{}（{}", m.id, m.name)));
    assert!(!guide.contains("pushes.lines") && !guide.contains("interpreter.show"));
}

/// 宿主给的服务：同传的设置（`plugins.interpreter.settings`）是测试给的。
struct Svc {
    settings: Map<String, Value>,
}

impl Services for Svc {
    fn plugin_settings(&self, _plugin: &str) -> kotone_plugin::host::settings::StoredSettings {
        kotone_plugin::host::settings::StoredSettings {
            version: interpreter::upgrade::SETTINGS_VERSION,
            values: self.settings.clone(),
        }
    }
}

/// 真宿主 + 真的同传插件（进程内）。
async fn plugin_host(settings: Value) -> (PluginHost, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let host = PluginHost::new(
        HostConfig::new(home.path(), "0.2.0-test"),
        Arc::new(Svc {
            settings: settings.as_object().unwrap().clone(),
        }),
        Arc::new(kotone_core::bus::Bus::default()),
    );
    let (manifest, launch) = launches()
        .into_iter()
        .find(|(m, _)| m.id == interpreter::ID)
        .expect("同传是内置插件");
    host.add(manifest, launch).expect("装得上");
    (host, home)
}

/// 一次调用的那一份（外壳的 `plugins::PluginScope::for_call`；“玩家开的”这里不标，用 `PlayerMarks` 默认的拒绝）。第 9c 期以前它还把报到游戏上的事记下来
/// （同传不该报）：老宿主报事件（`Host::game_event`）那一路 ADR 068 收尾删了，同传的事件走插件桥。
struct Scope;

impl Scope {
    /// `caller` 调同传的工具那一次。
    fn new(caller: &Caller) -> (Self, CallEnd) {
        let (_scope, end) = CallScope::open(interpreter::ID, caller);
        (Self, end)
    }
}

impl crate::plugins::plugins::PlayerMarks for Scope {}

async fn call(
    host: &PluginHost,
    scope: &Scope,
    tool: &str,
    args: Value,
) -> Result<ToolResult, String> {
    call_on(host, "同传", tool, args, scope).await
}

/// 6c（ADR 071 第 3 期“删掉的”）：旧的显示一句的工具没了。以前这里的 `show_pushes_reports_and_answers_like_before` 锁它经真宿主
/// 推送“这局的同传”、报事件 `interpreter.line`、回 `shown`（外壳过渡那一层 `apply_legacy` 替它做）——推送、事件、那一层都随它删了，
/// 改锁经真宿主调它回错（插件没有这个工具）、什么都没推、没报事件；首页照常（下一条）。
#[tokio::test]
async fn the_old_show_tool_is_gone_and_reports_nothing() {
    let (host, _home) = plugin_host(json!({"target": "中文"})).await;
    let caller = Caller::automation("player.show-line", kotone_core::catalog::Author::Player);
    let (scope, _end) = Scope::new(&caller);
    assert!(call(
        &host,
        &scope,
        "interpreter.show",
        json!({"text": "我需要医疗包", "heard": "I need a medkit"}),
    )
    .await
    .is_err());
    // （以前还查没经老宿主报事件：那一路 ADR 068 收尾删了）
    host.stop(interpreter::ID).await;
}

/// 首页（6b，换掉旧页面的 `interpreter.page.*`）经真宿主调真插件：状态带着设置和能选的语言（以前 `page.status` 的那几样），在听
/// 什么照插件自己的 `sessions`（6a 的“并进她的耳朵”那层近似去掉了：旧测试 `the_old_page_also_shows_what_the_plugin_listens_to`
/// 测的就是那层近似，跟着删的 `pluginApps` 指令一起换成这里）；页面的旧按钮名调不到了（以前页面点了才放行的“替玩家说一句”整个
/// 没了：替代它的是首页跑自带的自动化，`automation/interpreter_tests.rs`）。
#[tokio::test]
async fn the_home_page_reads_its_own_state_and_the_old_buttons_are_gone() {
    let (host, _home) = plugin_host(json!({"app": "KOOK.exe", "display": "danmaku"})).await;
    let (scope, _end) = Scope::new(&Caller::Player);
    let out = call(&host, &scope, interpreter::TOOL_HOME, json!({}))
        .await
        .unwrap();
    let home = out.structured_content.unwrap_or(out.content);
    assert_eq!(
        home["prefs"],
        json!({
            "app": "KOOK.exe",
            "target": "中文",
            "display": "danmaku",
            "speakOutput": "chat",
            "speakTarget": "",
            "engineTool": "llm.complete"
        })
    );
    assert_eq!(home["targets"], json!(interpreter::TARGETS));
    assert_eq!(home["sessions"], json!([]));
    assert!(home.get("listening").is_none() && home.get("sessionListeners").is_none());
    for old in [
        "interpreter.page.status",
        "interpreter.page.start",
        "interpreter.page.stop",
    ] {
        let (scope, _end) = Scope::new(&Caller::Player);
        assert!(call(&host, &scope, old, json!({})).await.is_err(), "{old}");
    }
    host.stop(interpreter::ID).await;
}

/// ADR 071 验收第 3 条（第 4 步 6b）：玩家关掉同传插件，她后台那件事接着调同传的工具时拿到“插件没在运行”（插件进程停了：
/// `call_on` 照 `NOT_RUNNING` 写；还没停、开关先关了的那一下，`plugins::run_call` 回“插件关着”）；技能写明这两种都说一声同传停了、
/// 结束、不重试。
#[tokio::test]
async fn a_switched_off_interpreter_answers_not_running_and_the_skill_says_stop() {
    let (host, _home) = plugin_host(json!({})).await;
    let (scope, _end) = Scope::new(&Caller::companion());
    host.stop(interpreter::ID).await;
    for (tool, args) in [
        (
            interpreter::TOOL_SPEAKER_START,
            json!({"apps": ["Discord.exe"]}),
        ),
        (interpreter::TOOL_STATUS, json!({})),
    ] {
        let error = call(&host, &scope, tool, args).await.unwrap_err();
        assert!(
            error.starts_with(&format!("「同传」{}", kotone_plugin::host::NOT_RUNNING)),
            "{tool}：{error}"
        );
    }
    let (_, skill) = interpreter::SKILLS
        .iter()
        .find(|(n, _)| *n == "interpreter")
        .unwrap();
    let rule = skill
        .lines()
        .find(|l| l.contains(kotone_plugin::host::NOT_RUNNING))
        .expect("技能写了插件没在运行时怎么办");
    assert!(rule.contains("插件关着"), "{rule}");
    assert!(
        rule.contains("同传停了") && rule.contains("不要重试"),
        "{rule}"
    );
}

/// 审查 2：插件只在调标了这一路副作用的工具时能经桥开始听——听程序认 `speaker.start`（`listens-to-game-audio`），听麦克风认
/// `mic.start`（`listens-to-microphone`）；别的工具（读、停、旧的）、标错了路的都不认。
#[test]
fn only_the_start_tools_may_open_their_own_kind_of_listening() {
    use kotone_plugin::bridge::ListenSource::{Mic, Speaker};
    assert!(listens(interpreter::TOOL_SPEAKER_START, Speaker));
    assert!(listens(interpreter::TOOL_MIC_START, Mic));
    assert!(!listens(interpreter::TOOL_SPEAKER_START, Mic));
    assert!(!listens(interpreter::TOOL_MIC_START, Speaker));
    for tool in [
        interpreter::TOOL_STOP,
        interpreter::TOOL_STATUS,
        interpreter::TOOL_RECORD,
        interpreter::TOOL_HOME,
        interpreter::TOOL_PROCESSES,
        interpreter::TOOL_HOME_SAVE,
    ] {
        assert!(!listens(tool, Speaker) && !listens(tool, Mic), "{tool}");
    }
}
