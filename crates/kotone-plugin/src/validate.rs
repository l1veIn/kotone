//! 清单读进来以后的检查（插件标准 0.2，ADR 065）：命名空间、引用（`needs`、方法和观察项指向的工具、设置测试……）、
//! 取值范围、二选一 / 三选一。结果是一串 [`Problem`]：[`Severity::Error`] 要先改，[`Severity::Warning`] 是提醒。
//!
//! 宿主装插件、`kotone-cli plugin validate` 用的是同一份检查。

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use crate::manifest::{
    Compare, Entry, Event, FieldGroup, FieldKind, FieldSpec, Manifest, Method, Resource,
    ResourceKind, Scene, Start, Tool,
};
use crate::naming::{self, valid_game_id, valid_key};
use crate::schema_check::check_object_schema;

/// 说明（事件的 label）最多几个字。
pub const MAX_LABEL: usize = 64;
/// 名字、标题最多几个字。
pub const MAX_TITLE: usize = 64;
/// 风险说明最多几个字。
pub const MAX_RISK: usize = 2000;
/// 按键里每个等待最多多少毫秒。
pub const MAX_KEY_DELAY_MS: u32 = 2000;
/// 按键里几个等待加起来要少于多少毫秒（入口回调持锁的硬上限是 3 秒）。
pub const MAX_KEY_TOTAL_MS: u32 = 3000;
/// 键名最多几个字。
pub const MAX_KEY_NAME: usize = 32;
/// 第三方插件写了 `[[cards]] page`、`[[settings.pages]]` 时的提醒（第 4 步 8e：0.2.0 宿主只接了 Kotone 自己带的插件）。
const THIRD_PARTY_PAGE: &str =
    "0.2.0 只认 Kotone 自己带的插件：第三方插件写了也先用不上（悬浮窗里点卡片照旧打开 Kotone、定位到聊天里的卡片；设置里不显示这个入口）";

/// 一条问题有多严重。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    /// 提醒：Kotone 照样能用。
    Warning,
    /// 要先改：Kotone 不会装 / 不会用这一项。
    Error,
}

/// 一条问题。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub severity: Severity,
    /// 在清单里的哪儿（`tools[0].name`、`settings.fields[2]`；整份清单是空字符串）。
    pub at: String,
    pub text: String,
}

impl Problem {
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// 检查时的选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rules {
    /// 检查的是 Kotone 自己带的内置插件：可以用内置插件的 id。
    pub builtin: bool,
}

/// 收集问题。
#[derive(Default)]
struct Out {
    problems: Vec<Problem>,
}

impl Out {
    fn error(&mut self, at: impl Into<String>, text: impl Into<String>) {
        self.problems.push(Problem {
            severity: Severity::Error,
            at: at.into(),
            text: text.into(),
        });
    }

    fn warn(&mut self, at: impl Into<String>, text: impl Into<String>) {
        self.problems.push(Problem {
            severity: Severity::Warning,
            at: at.into(),
            text: text.into(),
        });
    }

    fn result(&mut self, at: &str, result: Result<(), String>) {
        if let Err(e) = result {
            self.error(at, e);
        }
    }
}

fn blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// `https://` 开头、后面有东西、不带空白。
fn full_https(link: &str) -> bool {
    link.strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty() && !rest.chars().any(char::is_whitespace))
}

/// 域名（不带协议、路径、端口以外的东西）：`op.gg`、`api.example.com`、`localhost`。
fn domain(text: &str) -> bool {
    let host = text.split_once(':').map_or(text, |(h, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() {
            h
        } else {
            "/"
        }
    });
    let host = host.strip_prefix("*.").unwrap_or(host);
    (host == "localhost" || host.contains('.'))
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

impl Manifest {
    /// 检查整份清单。
    pub fn validate(&self, rules: &Rules) -> Vec<Problem> {
        let mut out = Out::default();
        self.check_top(rules, &mut out);
        let sources: BTreeSet<&str> = self.sources.iter().map(|s| s.id.as_str()).collect();
        self.check_tools(&mut out);
        self.check_events(rules, &sources, &mut out);
        self.check_state(&mut out);
        self.check_methods(*rules, &sources, &mut out);
        self.check_hotwords(&mut out);
        self.check_resources(&mut out);
        self.check_activation(&mut out);
        self.check_dependencies(&mut out);
        self.check_ui(rules, &sources, &mut out);
        self.check_settings(rules, &mut out);
        self.check_sources_and_notices(&mut out);
        self.check_declares(&mut out);
        self.check_i18n(&mut out);
        self.check_watches(&mut out);
        self.check_redact(&mut out);
        out.problems
    }

    fn check_top(&self, rules: &Rules, out: &mut Out) {
        if self.manifest_version != crate::MANIFEST_VERSION {
            out.error(
                "manifest_version",
                format!("要写 {}", crate::MANIFEST_VERSION),
            );
        }
        match semver::VersionReq::parse(&self.kotone) {
            Err(e) => out.error(
                "kotone",
                format!("“{}” 不是版本要求（写成 \">=0.2\" 这样）：{e}", self.kotone),
            ),
            Ok(req) => {
                if crate::kotone_satisfies(&self.kotone, "0.1.99") == Ok(true) {
                    out.warn(
                        "kotone",
                        "版本要求包含 0.1：0.1 的 Kotone 不认 0.2 的清单，写 \">=0.2\" 就够了",
                    );
                }
                if req.comparators.iter().any(|c| !c.pre.is_empty()) {
                    out.warn(
                        "kotone",
                        "版本要求里不用写预发布号：比较时 Kotone 会去掉自己版本号的预发布部分（0.2.0-rc.17 当 0.2.0 算）",
                    );
                }
            }
        }
        if self.bridge_api == 0 || self.bridge_api > crate::BRIDGE_API {
            out.error(
                "bridge_api",
                format!(
                    "写的是 {}：这一版 Kotone 的插件桥是 {}",
                    self.bridge_api,
                    crate::BRIDGE_API
                ),
            );
        }
        out.result("id", naming::check_id(&self.id, rules.builtin));
        if blank(&self.name) || chars(&self.name) > MAX_TITLE {
            out.error("name", format!("要有名字（不超过 {MAX_TITLE} 个字）"));
        }
        if let Err(e) = semver::Version::parse(&self.version) {
            out.error(
                "version",
                format!(
                    "“{}” 不是 semver 版本（写成 \"0.2.0\" 这样）：{e}",
                    self.version
                ),
            );
        }
        if chars(&self.description) > 200 {
            out.warn("description", "一句话就够了（不超过 200 个字）");
        }
    }

    /// 被方法、观察项、设置测试、清理用到的工具（这些工具可以谁都看不到）。
    fn used_tools(&self) -> BTreeSet<&str> {
        let mut used: BTreeSet<&str> = BTreeSet::new();
        used.extend(self.methods.iter().filter_map(|m| m.tool.as_deref()));
        used.extend(
            self.methods
                .iter()
                .filter_map(|m| m.channel_next.as_deref()),
        );
        used.extend(self.hotwords.iter().map(|h| h.tool.as_str()));
        used.extend(self.watches.iter().map(|w| w.tool.as_str()));
        used.extend(
            self.settings
                .iter()
                .filter_map(|s| s.test.as_ref())
                .map(|t| t.tool.as_str()),
        );
        used.extend(self.declares.iter().filter_map(|d| d.cleanup.as_deref()));
        used.extend(
            self.settings
                .iter()
                .filter_map(|s| s.login.as_ref())
                .map(|l| l.tool.as_str()),
        );
        used
    }

    fn check_tools(&self, out: &mut Out) {
        let used = self.used_tools();
        let mut seen = BTreeSet::new();
        for (i, tool) in self.tools.iter().enumerate() {
            let at = format!("tools[{i}]");
            check_tool(&self.id, tool, &at, out);
            if !seen.insert(tool.name.as_str()) {
                out.error(format!("{at}.name"), format!("工具 {} 写了两次", tool.name));
            }
            if tool.visible_to.is_empty() && !used.contains(tool.name.as_str()) {
                out.warn(
                    format!("{at}.visible_to"),
                    format!("工具 {} 谁都看不到，也没有方法、观察项用它", tool.name),
                );
            }
            if let Some(card) = &tool.result_card {
                if !self.cards.iter().any(|c| &c.uri == card) {
                    out.error(
                        format!("{at}.result_card"),
                        format!(
                            "工具 {} 的结果卡片 {card} 不是本插件 [[cards]] 里声明的卡片",
                            tool.name
                        ),
                    );
                }
            }
        }
    }

    fn check_events(&self, rules: &Rules, sources: &BTreeSet<&str>, out: &mut Out) {
        let mut seen = BTreeSet::new();
        for (i, event) in self.events.iter().enumerate() {
            let at = format!("events[{i}]");
            check_event(&self.id, event, &at, out);
            if !seen.insert(event.name.as_str()) {
                out.error(
                    format!("{at}.name"),
                    format!("事件 {} 写了两次", event.name),
                );
            }
            check_needs(&event.needs, sources, &format!("{at}.needs"), out);
        }
        self.check_signals(rules, out);
    }

    /// 事件的 `signal`（[`crate::Signal`]）：每种信号最多一件事；声明了的 `schema` 里要有必填的字符串字段 `game`；第三方插件
    /// 声明了不算数（地基只认 Kotone 自己带的插件的），提醒一句。
    fn check_signals(&self, rules: &Rules, out: &mut Out) {
        let mut seen = BTreeSet::new();
        for (i, event) in self.events.iter().enumerate() {
            // 一局的开始（`starts_match`）也只认 Kotone 自己带的插件声明的
            if event.starts_match && !rules.builtin {
                out.warn(
                    format!("events[{i}].starts_match"),
                    "Kotone 只认自己带的插件报的“一局开始”：第三方插件写了也不会让每局的计数清零",
                );
            }
            let Some(signal) = event.signal else {
                continue;
            };
            let at = format!("events[{i}].signal");
            if !seen.insert(signal) {
                out.error(&at, format!("信号 {} 只能由一件事来报", signal.as_str()));
            }
            let game_is_string = event
                .schema
                .pointer("/properties/game/type")
                .and_then(Value::as_str)
                == Some("string");
            let game_required = event
                .schema
                .get("required")
                .and_then(Value::as_array)
                .is_some_and(|r| r.iter().any(|f| f.as_str() == Some("game")));
            if !game_is_string || !game_required {
                out.error(
                    &at,
                    "报游戏开了 / 关了的事件，schema 里要有必填的字符串字段 game（游戏 id）",
                );
            }
            if !rules.builtin {
                out.warn(
                    &at,
                    "Kotone 只认自己带的插件报的游戏开了 / 关了：第三方插件写了也不会让等游戏的插件启动",
                );
            }
        }
    }

    fn check_state(&self, out: &mut Out) {
        let Some(state) = &self.state else {
            return;
        };
        if let Err(e) = check_object_schema(&state.schema) {
            out.error("state.schema", format!("不是合法的 JSON Schema：{e}"));
            return;
        }
        match state.schema.get("properties") {
            Some(Value::Object(props)) if !props.is_empty() => {
                for (name, prop) in props {
                    if prop
                        .get("description")
                        .and_then(Value::as_str)
                        .is_none_or(blank)
                    {
                        out.warn(
                            format!("state.schema.properties.{name}"),
                            "写一句 description（含单位），伙伴靠它知道这个字段是什么",
                        );
                    }
                }
            }
            _ => out.warn(
                "state.schema",
                "没写 properties：伙伴看不到状态里有哪些字段",
            ),
        }
    }

    fn check_methods(&self, rules: Rules, sources: &BTreeSet<&str>, out: &mut Out) {
        let mut seen = BTreeSet::new();
        for (i, method) in self.methods.iter().enumerate() {
            let at = format!("methods[{i}]");
            if !seen.insert(method.name.as_str()) {
                out.error(
                    format!("{at}.name"),
                    format!("方法 {} 写了两次", method.name),
                );
            }
            self.check_method(method, &at, out);
            self.check_windows(method, sources, &at, out);
            // 选人阶段经客户端发的窗口（第 4 步 8c）也只给 Kotone 自己带的插件：前台是登记的窗口时替玩家发言整个交给它
            if !rules.builtin && !method.windows.is_empty() {
                out.error(
                    format!("{at}.windows"),
                    "windows（选人阶段经游戏客户端发）只给 Kotone 自己带的插件用",
                );
            }
            // 两样只给 Kotone 自己带的插件（ADR 069 第 2 期下半审查）：状态表里的按键数据（`keys_in_state`，含“没对上游戏时”的
            // `*`，等于接管所有没有专门插件的游戏）和控制台通道（往游戏目录写 cfg 文件）。第三方插件写了不让装
            if !rules.builtin {
                if method.keys_in_state.is_some() {
                    out.error(
                        format!("{at}.keys_in_state"),
                        "keys_in_state 只给 Kotone 自己带的插件（游戏库）用：第三方插件按游戏写 keys",
                    );
                }
                if method.keys.as_ref().is_some_and(|k| {
                    k.console.is_some() || k.channels.iter().any(|c| c.console.is_some())
                }) {
                    out.error(
                        format!("{at}.keys.console"),
                        "控制台通道（往游戏目录写 cfg）只给 Kotone 自己带的插件用",
                    );
                }
            }
        }
    }

    fn check_method(&self, method: &Method, at: &str, out: &mut Out) {
        out.result(
            &format!("{at}.name"),
            naming::check_full_name(&self.id, &method.name, "方法"),
        );
        check_games(&method.games, &format!("{at}.games"), out);
        // 发聊天、读聊天是“这个游戏怎么做”：要写给哪些游戏，一个插件不能靠“哪个游戏都行”接管所有游戏（065 第 3 期审查）。
        // 按键数据在状态表里的（`keys_in_state`）给哪些游戏由那一项的键决定
        if method.games.is_empty()
            && method.keys_in_state.is_none()
            && matches!(method.entry, Entry::GameChatSend | Entry::GameChatRead)
        {
            out.error(
                format!("{at}.games"),
                format!("{} 的方法要写 games（给哪些游戏）", method.entry.as_str()),
            );
        }
        let given = [
            method.keys.is_some(),
            method.keys_in_state.is_some(),
            method.tool.is_some(),
        ];
        if given.iter().filter(|g| **g).count() != 1 {
            out.error(
                at,
                "方法的内容是按键数据（keys）、状态表里的按键数据（keys_in_state）或者一个工具（tool），三选一",
            );
            return;
        }
        if (method.keys.is_some() || method.keys_in_state.is_some())
            && method.entry != Entry::GameChatSend
        {
            out.error(
                format!("{at}.keys"),
                format!(
                    "按键数据只给 game_chat.send；{} 的方法要给一个工具",
                    method.entry.as_str()
                ),
            );
        }
        if let Some(keys) = &method.keys {
            for problem in key_sequence_problems(keys) {
                let sub = if problem.at.is_empty() {
                    String::new()
                } else {
                    format!(".{}", problem.at)
                };
                out.error(format!("{at}.keys{sub}"), problem.text);
            }
        }
        if let Some(key) = &method.keys_in_state {
            if !method.games.is_empty() {
                out.error(
                    format!("{at}.games"),
                    "写了 keys_in_state 就不写 games：给哪些游戏由状态表里那一项的键决定",
                );
            }
            let declared = self
                .state
                .as_ref()
                .and_then(|s| s.schema.get("properties"))
                .and_then(Value::as_object)
                .is_some_and(|props| props.contains_key(key));
            if !declared {
                out.error(
                    format!("{at}.keys_in_state"),
                    format!("状态表里没有 {key} 这一项（要写进 [state] 的 properties）"),
                );
            }
        }
        if let Some(tool) = &method.tool {
            if self.tool(tool).is_none() {
                out.error(
                    format!("{at}.tool"),
                    format!("工具 {tool} 不在 [[tools]] 里"),
                );
            }
        }
        // 选的频道、切频道的工具（ADR 070）：只给发聊天的方法
        if (method.channel_in_state.is_some() || method.channel_next.is_some())
            && method.entry != Entry::GameChatSend
        {
            out.error(
                at,
                "channel_in_state、channel_next 只给 game_chat.send 的方法",
            );
        }
        if let Some(key) = &method.channel_in_state {
            let declared = self
                .state
                .as_ref()
                .and_then(|s| s.schema.get("properties"))
                .and_then(Value::as_object)
                .is_some_and(|props| props.contains_key(key));
            if !declared {
                out.error(
                    format!("{at}.channel_in_state"),
                    format!("状态表里没有 {key} 这一项（要写进 [state] 的 properties）"),
                );
            }
        }
        if let Some(tool) = &method.channel_next {
            if self.tool(tool).is_none() {
                out.error(
                    format!("{at}.channel_next"),
                    format!("工具 {tool} 不在 [[tools]] 里"),
                );
            }
        }
    }

    /// 选人阶段方法的窗口和它要的数据开关（第 4 步 8c）：`windows` 只能写在 `game_chat.send` 的 `scene = "champSelect"` +
    /// `tool` 方法上；`needs` 只和 `windows` 一起写（插件或这些开关关着时前台是这些窗口就不替玩家发）。
    fn check_windows(&self, method: &Method, sources: &BTreeSet<&str>, at: &str, out: &mut Out) {
        if method.windows.is_empty() {
            if !method.needs.is_empty() {
                out.error(
                    format!("{at}.needs"),
                    "needs 只和 windows 一起写（前台是这些窗口时要哪些数据开关开着）",
                );
            }
            return;
        }
        if method.entry != Entry::GameChatSend
            || method.scene != Some(Scene::ChampSelect)
            || method.tool.is_none()
        {
            out.error(
                format!("{at}.windows"),
                "windows 只能写在 entry = \"game_chat.send\"、scene = \"champSelect\"、给一个工具（tool）的方法上",
            );
        }
        let mut seen = BTreeSet::new();
        for (j, window) in method.windows.iter().enumerate() {
            if !valid_window(window) {
                out.error(
                    format!("{at}.windows[{j}]"),
                    format!("窗口“{window}”要写进程名（例如 LeagueClientUx.exe）：以 .exe 结尾，最多 64 个字，不带路径"),
                );
            }
            if !seen.insert(window.to_ascii_lowercase()) {
                out.error(
                    format!("{at}.windows[{j}]"),
                    format!("窗口 {window} 写了两次"),
                );
            }
        }
        check_needs(&method.needs, sources, &format!("{at}.needs"), out);
    }

    fn check_hotwords(&self, out: &mut Out) {
        let Some(hotwords) = &self.hotwords else {
            return;
        };
        match self.tool(&hotwords.tool) {
            None => out.error(
                "hotwords.tool",
                format!("工具 {} 不在 [[tools]] 里", hotwords.tool),
            ),
            Some(tool) if tool.effect != crate::manifest::Effect::Read => out.error(
                "hotwords.tool",
                format!(
                    "给热词的工具 {} 要是只读的（effect = \"read\"）",
                    hotwords.tool
                ),
            ),
            Some(_) => {}
        }
    }

    fn check_resources(&self, out: &mut Out) {
        let mut ids = BTreeSet::new();
        for (i, resource) in self.resources.iter().enumerate() {
            let at = format!("resources[{i}]");
            if !valid_key(&resource.id) {
                out.error(format!("{at}.id"), key_rule(&resource.id));
            }
            if !ids.insert(resource.id.as_str()) {
                out.error(format!("{at}.id"), format!("资源 {} 写了两次", resource.id));
            }
            check_resource(resource, &at, out);
        }
    }

    fn check_activation(&self, out: &mut Out) {
        match self.start() {
            None => out.error(
                "activation",
                "写 activation = \"always\" / \"on_demand\"，或 activation = { on_game = [\"<游戏 id>\"] }；表里只能写一种",
            ),
            Some(Start::OnGame(games)) => {
                if games.is_empty() {
                    out.error("activation.on_game", "至少写一个游戏 id");
                }
                check_games(&games, "activation.on_game", out);
            }
            Some(Start::OnDemand) => {
                let watched: BTreeSet<&str> =
                    self.watches.iter().map(|w| w.event.as_str()).collect();
                let pushes = self
                    .events
                    .iter()
                    .any(|e| !watched.contains(e.name.as_str()))
                    || self.state.is_some();
                if pushes {
                    out.warn(
                        "activation",
                        "插件自己发事件或状态，但只在第一次有人用它的工具时才启动（没写 [activation] 就是这样）：一般要 always 或 on_game",
                    );
                }
            }
            Some(Start::Always) => {}
        }
        check_games(&self.games, "games", out);
    }

    fn check_dependencies(&self, out: &mut Out) {
        let mut all = BTreeMap::new();
        for (list, name) in [(&self.requires, "requires"), (&self.uses, "uses")] {
            for (i, id) in list.iter().enumerate() {
                let at = format!("{name}[{i}]");
                if !naming::valid_id(id) || id == naming::KOTONE {
                    out.error(&at, format!("“{id}” 不是插件 id"));
                }
                if *id == self.id {
                    out.error(&at, "不能依赖自己");
                }
                if let Some(first) = all.insert(id.as_str(), name) {
                    out.error(&at, format!("{id} 已经写在 {first} 里了"));
                }
            }
        }
    }

    fn check_ui(&self, rules: &Rules, sources: &BTreeSet<&str>, out: &mut Out) {
        // 素材（第 4 步 8c）：只认 Kotone 自己带的插件；页面的地址不能落在素材的 `assets/` 下面
        if self.ui.as_ref().is_some_and(|ui| ui.assets) {
            if !rules.builtin {
                out.error(
                    "ui.assets",
                    "页面素材经桥读（[ui] assets）只给 Kotone 自己带的插件用：第三方插件的图片放进页面里，或者在资源的 csp.resourceDomains 里声明网址",
                );
            }
            let assets = format!("ui://{}/{}", self.id, crate::assets::ASSETS_DIR);
            for uri in self.ui_uris() {
                if uri.starts_with(&assets) {
                    out.error(
                        "ui.assets",
                        format!("页面 {uri} 在素材的地方（{assets}…）：换个地址"),
                    );
                }
            }
        }
        let mut pages = BTreeSet::new();
        for (i, page) in self.pages.iter().enumerate() {
            let at = format!("pages[{i}]");
            out.result(
                &format!("{at}.uri"),
                naming::check_ui_uri(&self.id, &page.uri),
            );
            if !pages.insert(page.uri.as_str()) {
                out.error(format!("{at}.uri"), format!("页面 {} 写了两次", page.uri));
            }
            if blank(&page.title) || chars(&page.title) > MAX_TITLE {
                out.error(format!("{at}.title"), "页面要有标题");
            }
            check_needs(&page.needs, sources, &format!("{at}.needs"), out);
        }
        let mut cards = BTreeSet::new();
        for (i, card) in self.cards.iter().enumerate() {
            let at = format!("cards[{i}]");
            out.result(
                &format!("{at}.uri"),
                naming::check_ui_uri(&self.id, &card.uri),
            );
            if !cards.insert(card.uri.as_str()) {
                out.error(format!("{at}.uri"), format!("卡片 {} 写了两次", card.uri));
            }
            if blank(&card.title) || chars(&card.title) > MAX_TITLE {
                out.error(format!("{at}.title"), "卡片要有标题");
            }
            if let Some(page) = &card.page {
                if !self.pages.iter().any(|p| &p.uri == page) {
                    out.error(
                        format!("{at}.page"),
                        format!("页面 {page} 不在 [[pages]] 里"),
                    );
                } else if !rules.builtin {
                    // 0.2.0 宿主只给 Kotone 自己带的插件接了（同 app_nav）：第三方的照旧打开 Kotone、定位到聊天里的卡片
                    out.warn(format!("{at}.page"), THIRD_PARTY_PAGE);
                }
            }
        }
        if let Some(sidebar) = &self.sidebar {
            out.result("sidebar.uri", naming::check_ui_uri(&self.id, &sidebar.uri));
        }
    }

    fn check_settings(&self, rules: &Rules, out: &mut Out) {
        let Some(settings) = &self.settings else {
            return;
        };
        if settings.version == 0 {
            out.error("settings.version", "从 1 开始");
        }
        let mut ids = BTreeSet::new();
        for (i, group) in settings.groups.iter().enumerate() {
            let at = format!("settings.groups[{i}]");
            if !valid_key(&group.id) {
                out.error(format!("{at}.id"), key_rule(&group.id));
            }
            if !ids.insert(group.id.as_str()) {
                out.error(format!("{at}.id"), format!("分组 {} 写了两次", group.id));
            }
            if blank(&group.label) {
                out.error(format!("{at}.label"), "分组要有标题");
            }
            if !settings
                .fields
                .iter()
                .any(|f| f.group.as_deref() == Some(group.id.as_str()))
            {
                out.warn(at.clone(), format!("分组 {} 里没有字段", group.id));
            }
        }
        out.problems.extend(check_fields(
            &settings.fields,
            &settings.groups,
            "settings.fields",
        ));
        // Kotone 自己在 plugins.<id>.settings 里记的东西（第三方插件的信任）：字段不能叫这些名字，免得玩家存的值顶掉它
        for (i, field) in settings.fields.iter().enumerate() {
            if crate::naming::RESERVED_SETTING_IDS.contains(&field.id.as_str()) {
                out.error(
                    format!("settings.fields[{i}].id"),
                    format!("{} 是 Kotone 自己用的设置名，换一个", field.id),
                );
            }
        }
        if let Some(test) = &settings.test {
            match self.tool(&test.tool) {
                None => out.error(
                    "settings.test.tool",
                    format!("工具 {} 不在 [[tools]] 里", test.tool),
                ),
                Some(tool) if tool.effect != crate::manifest::Effect::Read => out.warn(
                    "settings.test.tool",
                    format!("工具 {} 不是只读的：保存前的测试最好只读", test.tool),
                ),
                Some(_) => {}
            }
        }
        self.check_settings_pages(settings, rules, out);
        if let Some(login) = &settings.login {
            match self.tool(&login.tool) {
                None => out.error(
                    "settings.login.tool",
                    format!("工具 {} 不在 [[tools]] 里", login.tool),
                ),
                Some(tool) if !tool.visible_to.contains(&crate::manifest::Audience::Page) => out
                    .error(
                        "settings.login.tool",
                        format!(
                            "工具 {} 要给页面（visible_to 里有 page）：“重新登录”是插件页上点的",
                            login.tool
                        ),
                    ),
                Some(_) => {}
            }
            if let Some(page) = &login.page {
                if !self.pages.iter().any(|p| &p.uri == page) {
                    out.error(
                        "settings.login.page",
                        format!("页面 {page} 不在 [[pages]] 里"),
                    );
                }
            }
            if let Some(key) = &login.state {
                let declared = self
                    .state
                    .as_ref()
                    .and_then(|s| s.schema.get("properties"))
                    .and_then(|p| p.get(key.as_str()));
                match declared {
                    None => out.error(
                        "settings.login.state",
                        format!("状态 {key} 不在 [state] 的 schema 里"),
                    ),
                    Some(spec) if spec.get("type").and_then(|t| t.as_str()) != Some("boolean") => {
                        out.error(
                            "settings.login.state",
                            format!("状态 {key} 要是 boolean（登录了是 true）"),
                        )
                    }
                    Some(_) => {}
                }
            }
        }
    }

    /// 设置里去插件某一页的入口（`[[settings.pages]]`，第 4 步 8e）：页面要在 `[[pages]]`、要有标题、不重复。
    fn check_settings_pages(
        &self,
        settings: &crate::manifest::Settings,
        rules: &Rules,
        out: &mut Out,
    ) {
        let mut seen = BTreeSet::new();
        for (i, entry) in settings.pages.iter().enumerate() {
            let at = format!("settings.pages[{i}]");
            if i == 0 && !rules.builtin {
                // 0.2.0 宿主只给 Kotone 自己带的插件接了（同 app_nav）：第三方的设置里不显示这些入口
                out.warn("settings.pages", THIRD_PARTY_PAGE);
            }
            if !self.pages.iter().any(|p| p.uri == entry.uri) {
                out.error(
                    format!("{at}.uri"),
                    format!("页面 {} 不在 [[pages]] 里", entry.uri),
                );
            }
            if !seen.insert(entry.uri.as_str()) {
                out.error(format!("{at}.uri"), format!("页面 {} 写了两次", entry.uri));
            }
            if blank(&entry.label) || chars(&entry.label) > MAX_TITLE {
                out.error(format!("{at}.label"), "入口要有标题");
            }
        }
    }

    fn check_sources_and_notices(&self, out: &mut Out) {
        let mut ids = BTreeSet::new();
        for (i, source) in self.sources.iter().enumerate() {
            let at = format!("sources[{i}]");
            if !valid_key(&source.id) {
                out.error(format!("{at}.id"), key_rule(&source.id));
            }
            if !ids.insert(source.id.as_str()) {
                out.error(
                    format!("{at}.id"),
                    format!("数据开关 {} 写了两次", source.id),
                );
            }
            if blank(&source.name) {
                out.error(format!("{at}.name"), "数据开关要有名字");
            }
            if chars(&source.risk) > MAX_RISK {
                out.error(
                    format!("{at}.risk"),
                    format!("风险说明最多 {MAX_RISK} 个字"),
                );
            }
        }
        let mut ids = BTreeSet::new();
        for (i, notice) in self.notices.iter().enumerate() {
            let at = format!("notices[{i}]");
            if !valid_key(&notice.id) {
                out.error(format!("{at}.id"), key_rule(&notice.id));
            }
            if !ids.insert(notice.id.as_str()) {
                out.error(
                    format!("{at}.id"),
                    format!("许可说明 {} 写了两次", notice.id),
                );
            }
            if blank(&notice.title) || blank(&notice.body) {
                out.error(at.clone(), "许可说明要有标题和正文");
            }
            for (j, link) in notice.links.iter().enumerate() {
                if !full_https(link) {
                    out.error(
                        format!("{at}.links[{j}]"),
                        format!("链接要是完整的 https:// 地址（写的是 {link}）"),
                    );
                }
            }
        }
    }

    fn check_declares(&self, out: &mut Out) {
        let Some(declares) = &self.declares else {
            return;
        };
        for (i, host) in declares.network.iter().enumerate() {
            if !domain(host) {
                out.error(
                    format!("declares.network[{i}]"),
                    format!("写域名（例如 \"op.gg\"），不要带 https:// 和路径（写的是 {host}）"),
                );
            }
        }
        for (name, list) in [
            ("files", &declares.files),
            ("spawn", &declares.spawn),
            ("external_writes", &declares.external_writes),
        ] {
            for (i, item) in list.iter().enumerate() {
                if blank(item) {
                    out.error(format!("declares.{name}[{i}]"), "不能是空的");
                }
            }
        }
        match (&declares.cleanup, declares.external_writes.is_empty()) {
            (None, false) => out.error(
                "declares.cleanup",
                "写了 external_writes 就要给 cleanup（卸载时清掉它们的工具）",
            ),
            (Some(tool), _) if self.tool(tool).is_none() => {
                out.error("declares.cleanup", format!("工具 {tool} 不在 [[tools]] 里"))
            }
            (Some(_), true) => out.warn("declares.cleanup", "没写 external_writes，cleanup 用不上"),
            _ => {}
        }
    }

    fn check_i18n(&self, out: &mut Out) {
        if let Some(i18n) = &self.i18n {
            if !naming::valid_language_tag(&i18n.default) {
                out.error(
                    "i18n.default",
                    format!("“{}” 不是语言标签（写成 \"zh-CN\" 这样）", i18n.default),
                );
            }
        }
    }

    fn check_redact(&self, out: &mut Out) {
        let mut seen = BTreeSet::new();
        for (i, name) in self.redact.iter().enumerate() {
            if blank(name) || name.trim() != name || chars(name) > MAX_TITLE {
                out.error(
                    format!("redact[{i}]"),
                    format!("写字段名（前后不能有空格，不超过 {MAX_TITLE} 个字）"),
                );
            }
            if !seen.insert(name.as_str()) {
                out.warn(format!("redact[{i}]"), format!("{name} 写了两次"));
            }
        }
    }

    fn check_watches(&self, out: &mut Out) {
        let mut events = BTreeSet::new();
        for (i, watch) in self.watches.iter().enumerate() {
            let at = format!("watches[{i}]");
            if self.event(&watch.event).is_none() {
                out.error(
                    format!("{at}.event"),
                    format!("事件 {} 不在 [[events]] 里", watch.event),
                );
            }
            if !events.insert(watch.event.as_str()) {
                out.error(
                    format!("{at}.event"),
                    format!(
                        "事件 {} 已经有一个观察项了（每个事件最多一个）",
                        watch.event
                    ),
                );
            }
            match self.tool(&watch.tool) {
                None => out.error(
                    format!("{at}.tool"),
                    format!("工具 {} 不在 [[tools]] 里", watch.tool),
                ),
                Some(tool) if tool.effect != crate::manifest::Effect::Read => out.error(
                    format!("{at}.tool"),
                    format!(
                        "观察项只能调只读的工具（{} 的 effect 是 {}）",
                        watch.tool,
                        tool.effect.as_str()
                    ),
                ),
                Some(_) => {}
            }
            if watch.every_seconds == 0 {
                out.error(format!("{at}.every_seconds"), "至少 1 秒");
            }
            match watch.compare {
                Compare::Changed => {
                    if let Some(event) = self.event(&watch.event) {
                        let props = event.schema.get("properties").and_then(Value::as_object);
                        let missing: Vec<&str> = crate::CHANGED_FIELDS
                            .iter()
                            .copied()
                            .filter(|f| !props.is_some_and(|p| p.contains_key(*f)))
                            .collect();
                        if !missing.is_empty() {
                            out.warn(
                                format!("{at}.event"),
                                format!(
                                    "compare = \"changed\" 发的事件总带 from、to（之前的值、现在的值）：在 {} 的 schema 里写上 {}",
                                    watch.event,
                                    missing.join("、")
                                ),
                            );
                        }
                    }
                    if watch.field.as_deref().is_none_or(blank) {
                        out.error(format!("{at}.field"), "compare = \"changed\" 要写 field");
                    }
                    if watch.list.is_some() || watch.id.is_some() {
                        out.error(at.clone(), "list、id 只给 compare = \"new\"");
                    }
                }
                Compare::New => {
                    if watch.id.as_deref().is_none_or(blank) {
                        out.error(format!("{at}.id"), "compare = \"new\" 要写 id");
                    }
                    if watch.field.is_some() || !watch.to.is_empty() {
                        out.error(at.clone(), "field、to 只给 compare = \"changed\"");
                    }
                }
            }
        }
    }
}

/// 一段按键数据（清单的 `keys`，或者插件写在状态表里的，`keys_in_state`）哪里不对：`at` 是相对这段数据的位置（`open`、
/// `channels[0].id`；整段是空字符串）。宿主读状态表里的按键数据时也照这个查，不对的那个游戏不登记。
pub fn key_sequence_problems(keys: &crate::manifest::KeySequence) -> Vec<Problem> {
    let mut out = Out::default();
    for (field, key) in [("open", &keys.open), ("send", &keys.send)] {
        if chars(key) > MAX_KEY_NAME || key.trim() != key {
            out.error(
                field,
                format!("键名 “{key}” 不对（前后不能有空格，不超过 {MAX_KEY_NAME} 个字）"),
            );
        }
    }
    if keys.open.is_empty() && keys.send.is_empty() {
        out.error("", "open 和 send 不能都空");
    }
    let delays = [keys.pre_open_ms, keys.pre_paste_ms, keys.pre_send_ms];
    if delays.iter().any(|d| *d > MAX_KEY_DELAY_MS) {
        out.error("", format!("每个等待最多 {MAX_KEY_DELAY_MS} 毫秒"));
    }
    if delays.iter().sum::<u32>() >= MAX_KEY_TOTAL_MS {
        out.error(
            "",
            format!("几个等待加起来要少于 {MAX_KEY_TOTAL_MS} 毫秒（入口持锁最多 3 秒）"),
        );
    }
    let mut ids = BTreeSet::new();
    for (j, channel) in keys.channels.iter().enumerate() {
        let cat = format!("channels[{j}]");
        if !valid_key(&channel.id) {
            out.error(format!("{cat}.id"), key_rule(&channel.id));
        }
        if !ids.insert(channel.id.as_str()) {
            out.error(format!("{cat}.id"), format!("频道 {} 写了两次", channel.id));
        }
        if blank(&channel.label) {
            out.error(format!("{cat}.label"), "频道要有名字");
        }
        if let Some(open) = &channel.open {
            if chars(open) > MAX_KEY_NAME || open.trim() != open {
                out.error(format!("{cat}.open"), format!("键名 “{open}” 不对"));
            }
        }
        if let Some(command) = &channel.console {
            if !CONSOLE_COMMANDS.contains(&command.as_str()) {
                out.error(
                    format!("{cat}.console"),
                    "控制台命令只能是 say_team（队伍）或 say（所有人）",
                );
            }
        }
    }
    if keys.channels.iter().filter(|c| c.default).count() > 1 {
        out.error("channels", "只能有一个默认频道");
    }
    if let Some(console) = &keys.console {
        if !console_cfg_dir_ok(&console.cfg_dir) {
            out.error(
                "console.cfg_dir",
                format!(
                    "cfg 目录 “{}” 不对：要相对游戏安装目录、以 cfg 结尾（例如 game/dota/cfg）",
                    console.cfg_dir
                ),
            );
        }
        let trigger = console.trigger_key.trim().to_ascii_lowercase();
        let f_key = trigger
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (13..=23).contains(&n));
        if !f_key || trigger.contains('+') {
            out.error("console.trigger_key", "触发键只能是 F13–F23");
        }
    }
    out.problems
}

/// 控制台通道允许的命令（写进游戏 cfg 的只有聊天）。
pub const CONSOLE_COMMANDS: [&str; 2] = ["say_team", "say"];

/// cfg 目录：相对路径、只有普通段、最后一段是 `cfg`（和 Kotone 写文件前的检查一样）。
fn console_cfg_dir_ok(dir: &str) -> bool {
    let parts: Vec<&str> = dir.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    let normal = |p: &&str| {
        !matches!(*p, "." | "..")
            && !p.contains([':', '\r', '\n', '\0'])
            && p.trim() == *p
            && !p.ends_with('.')
    };
    !parts.is_empty()
        && parts.len() <= 8
        && !dir.starts_with(['/', '\\'])
        && parts.iter().all(normal)
        && parts.last().is_some_and(|p| p.eq_ignore_ascii_case("cfg"))
}

fn key_rule(key: &str) -> String {
    format!(
        "“{key}” 不合规矩：小写字母开头，只用小写字母、数字、- 和 _，不超过 {} 个字",
        naming::MAX_KEY_LEN
    )
}

fn check_needs(needs: &[String], sources: &BTreeSet<&str>, at: &str, out: &mut Out) {
    for need in needs {
        if !sources.contains(need.as_str()) {
            out.error(at, format!("数据开关 {need} 不在 [[sources]] 里"));
        }
    }
}

/// 窗口的进程名（选人阶段方法的 `windows`）：以 `.exe` 结尾、最多 64 个字、不带路径（和旧的 `[[send_to_game]]` 同一条规矩）。
pub fn valid_window(name: &str) -> bool {
    name.trim() == name
        && name.len() > 4
        && name.chars().count() <= 64
        && name.to_ascii_lowercase().ends_with(".exe")
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
}

fn check_games(games: &[String], at: &str, out: &mut Out) {
    let mut seen = BTreeSet::new();
    for game in games {
        if !valid_game_id(game) {
            out.error(
                at,
                format!("“{game}” 不是游戏 id（小写字母、数字、连字符）"),
            );
        }
        if !seen.insert(game.as_str()) {
            out.warn(at, format!("游戏 {game} 写了两次"));
        }
    }
}

fn check_tool(plugin: &str, tool: &Tool, at: &str, out: &mut Out) {
    out.result(
        &format!("{at}.name"),
        naming::check_full_name(plugin, &tool.name, "工具"),
    );
    if blank(&tool.description) {
        out.error(
            format!("{at}.description"),
            "要写说明：做什么、什么时候用（伙伴靠它挑工具）",
        );
    }
    if let Some(title) = &tool.title {
        if blank(title) || chars(title) > MAX_TITLE {
            out.error(
                format!("{at}.title"),
                format!("标题不能空，不超过 {MAX_TITLE} 个字"),
            );
        }
    }
    if let Err(e) = check_object_schema(&tool.input_schema) {
        out.error(
            format!("{at}.input_schema"),
            format!("不是合法的参数 Schema：{e}"),
        );
    }
    let mut seen = BTreeSet::new();
    for audience in &tool.visible_to {
        if !seen.insert(*audience) {
            out.warn(
                format!("{at}.visible_to"),
                format!("{} 写了两次", audience.as_str()),
            );
        }
    }
}

/// 字段名是不是 camelCase（总线事件的 `data` 字段的规矩，ADR 057）。
fn camel_case(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric())
}

fn check_event(plugin: &str, event: &Event, at: &str, out: &mut Out) {
    out.result(
        &format!("{at}.name"),
        naming::check_event_name(plugin, &event.name),
    );
    if event.version == 0 {
        out.error(format!("{at}.version"), "主版本从 1 开始");
    }
    if blank(&event.label) || chars(&event.label) > MAX_LABEL {
        out.error(
            format!("{at}.label"),
            format!("要有一句说明（不超过 {MAX_LABEL} 个字）"),
        );
    }
    if let Err(e) = check_object_schema(&event.schema) {
        out.error(
            format!("{at}.schema"),
            format!("不是合法的 JSON Schema：{e}"),
        );
        return;
    }
    if let Some(Value::Object(props)) = event.schema.get("properties") {
        for (name, prop) in props {
            let pat = format!("{at}.schema.properties.{name}");
            if !camel_case(name) {
                out.warn(&pat, "事件的字段名用 camelCase（小写字母开头，字母、数字）");
            }
            if prop
                .get("description")
                .and_then(Value::as_str)
                .is_none_or(blank)
            {
                out.warn(
                    &pat,
                    "写一句 description，伙伴和自动化作者靠它知道字段是什么",
                );
            }
        }
    }
}

fn check_resource(resource: &Resource, at: &str, out: &mut Out) {
    if blank(&resource.description) {
        out.error(
            format!("{at}.description"),
            "写清楚为什么要用（装插件时给玩家看）",
        );
    }
    let region = resource.kind == ResourceKind::ScreenRegion;
    if region {
        if resource.space.is_none() {
            out.error(
                format!("{at}.space"),
                "屏幕区域要写 space（\"game\" 或 \"screen\"）",
            );
        }
        match resource.rect {
            None => out.error(format!("{at}.rect"), "屏幕区域要写 rect = [左, 上, 右, 下]"),
            Some([l, t, r, b]) => {
                let unit = |v: f64| (0.0..=1.0).contains(&v);
                if !(unit(l) && unit(t) && unit(r) && unit(b)) || l >= r || t >= b {
                    out.error(
                        format!("{at}.rect"),
                        "rect 是 [左, 上, 右, 下]，都在 0 到 1 之间，左 < 右、上 < 下",
                    );
                }
            }
        }
        if let Some(game) = &resource.game {
            if !valid_game_id(game) {
                out.error(format!("{at}.game"), format!("“{game}” 不是游戏 id"));
            }
        }
    } else if resource.game.is_some() || resource.space.is_some() || resource.rect.is_some() {
        out.error(
            at,
            format!(
                "game、space、rect 只给 screen_region（这一项是 {}）",
                resource.kind.as_str()
            ),
        );
    }
    let shown = matches!(
        resource.kind,
        ResourceKind::Hotkey | ResourceKind::ScreenRegion
    );
    if shown && resource.label.as_deref().is_none_or(blank) {
        out.warn(
            format!("{at}.label"),
            "热键和屏幕区域会显示在界面上，写一个 label",
        );
    }
}

/// 检查一组字段：插件的设置（`[[settings.fields]]`）和插件自带自动化的参数（`[[params]]`）共用。`at` 是这组字段在哪
/// （`settings.fields`、`automations/<名字>.luau 的 params`）。
pub fn check_fields(fields: &[FieldSpec], groups: &[FieldGroup], at: &str) -> Vec<Problem> {
    let mut out = Out::default();
    let mut ids = BTreeSet::new();
    let by_id: BTreeMap<&str, &FieldSpec> = fields.iter().map(|f| (f.id.as_str(), f)).collect();
    for (i, field) in fields.iter().enumerate() {
        let fat = format!("{at}[{i}]");
        if !valid_key(&field.id) {
            out.error(format!("{fat}.id"), key_rule(&field.id));
        }
        if !ids.insert(field.id.as_str()) {
            out.error(format!("{fat}.id"), format!("字段 {} 写了两次", field.id));
        }
        if blank(&field.label) {
            out.error(format!("{fat}.label"), "要有给玩家看的短名");
        }
        if blank(&field.description) {
            out.error(
                format!("{fat}.description"),
                "要写说明：管什么、调大调小会怎样（玩家和伙伴都读它）",
            );
        }
        check_field_kind(field, &fat, &mut out);
        check_tags(&field.tags, &format!("{fat}.tags"), &mut out);
        if let Some(show) = &field.show_if {
            match by_id.get(show.field.as_str()) {
                None => out.error(
                    format!("{fat}.show_if.field"),
                    format!("字段 {} 不在这一组里", show.field),
                ),
                Some(_) if show.field == field.id => {
                    out.error(format!("{fat}.show_if.field"), "不能看自己")
                }
                // secret 的值 Kotone 不读出来（表单、配置目录里都没有），按它显示没法算
                Some(target) if target.kind == FieldKind::Secret => out.error(
                    format!("{fat}.show_if.field"),
                    format!("show_if 不能看 secret 字段（{} 是 secret）", show.field),
                ),
                Some(target) => {
                    if let Err(e) = value_fits(target, &show.equals) {
                        out.error(format!("{fat}.show_if.equals"), e);
                    }
                }
            }
        }
        if let Some(group) = &field.group {
            if !groups.iter().any(|g| g.id == *group) {
                out.error(format!("{fat}.group"), format!("分组 {group} 没有声明"));
            }
        }
    }
    out.problems
}

/// 一个字段最多几个关键词、每个最多几个字。
pub const MAX_TAGS: usize = 16;
pub const MAX_TAG_CHARS: usize = 16;

fn check_tags(tags: &[String], at: &str, out: &mut Out) {
    if tags.len() > MAX_TAGS {
        out.error(at, format!("关键词最多 {MAX_TAGS} 个"));
    }
    let mut seen = BTreeSet::new();
    for tag in tags {
        if blank(tag) || chars(tag) > MAX_TAG_CHARS {
            out.error(at, format!("关键词不能是空的，不超过 {MAX_TAG_CHARS} 个字"));
        }
        if !seen.insert(tag.as_str()) {
            out.warn(at, format!("关键词 {tag} 写了两次"));
        }
    }
}

fn check_field_kind(field: &FieldSpec, at: &str, out: &mut Out) {
    match field.kind {
        FieldKind::Enum => {
            if field.options.is_empty() {
                out.error(format!("{at}.options"), "enum 要写 options");
            }
            let mut seen = BTreeSet::new();
            for option in &field.options {
                if blank(option) {
                    out.error(format!("{at}.options"), "选项不能是空的");
                }
                if !seen.insert(option.as_str()) {
                    out.error(format!("{at}.options"), format!("选项 {option} 写了两次"));
                }
            }
        }
        _ if !field.options.is_empty() => {
            out.error(format!("{at}.options"), "options 只给 enum");
        }
        _ => {}
    }
    if field.kind != FieldKind::Number && (field.min.is_some() || field.max.is_some()) {
        out.error(at, "min、max 只给 number");
    }
    if let (Some(min), Some(max)) = (field.min, field.max) {
        if min > max {
            out.error(at, "min 比 max 大");
        }
    }
    if let Some(default) = &field.default {
        if field.kind == FieldKind::Secret {
            out.error(format!("{at}.default"), "secret 不能有默认值");
        } else if let Err(e) = value_fits(field, default) {
            out.error(format!("{at}.default"), e);
        }
    }
}

/// 一组字段现在的值（插件标准 5.2 `kotone/settings.get`）：存着的（短名 → 值，放得进字段的），没存的用 `default`；`secret`
/// 不在里面。假宿主用它；Kotone 那边是同一条规矩（`kotone_core::config::effective_values`，宿主的测试对拍）。
pub fn effective_values(
    fields: &[FieldSpec],
    stored: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for field in fields.iter().filter(|f| f.kind != FieldKind::Secret) {
        let stored = stored
            .get(&field.id)
            .filter(|v| value_fits(field, v).is_ok());
        if let Some(value) = stored.or(field.default.as_ref()) {
            out.insert(field.id.clone(), value.clone());
        }
    }
    out
}

/// 一个值能不能放进这个字段（类型、选项、范围）。
pub(crate) fn value_fits(field: &FieldSpec, value: &Value) -> Result<(), String> {
    let ok = match field.kind {
        FieldKind::String | FieldKind::Directory | FieldKind::File | FieldKind::Secret => {
            value.is_string()
        }
        FieldKind::Boolean => value.is_boolean(),
        FieldKind::Number => value.as_f64().is_some_and(|n| {
            field.min.is_none_or(|min| n >= min) && field.max.is_none_or(|max| n <= max)
        }),
        FieldKind::Enum => value
            .as_str()
            .is_some_and(|v| field.options.iter().any(|o| o == v)),
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "值 {value} 放不进字段 {}（{}{}）",
            field.id,
            field.kind.as_str(),
            match field.kind {
                FieldKind::Enum => format!("，选项：{}", field.options.join(" / ")),
                FieldKind::Number => match (field.min, field.max) {
                    (None, None) => String::new(),
                    (min, max) => format!(
                        "，范围 {} 到 {}",
                        min.map_or("-∞".into(), |m| m.to_string()),
                        max.map_or("+∞".into(), |m| m.to_string())
                    ),
                },
                _ => String::new(),
            }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::valid_window;

    /// 窗口写成程序名（第 4 步 8d-3 从 kotone-core 搬过来：那边旧的 `[[send_to_game]]` 和它的测试删了，规矩只剩这一份）。
    #[test]
    fn windows_are_written_as_exe_names() {
        assert!(valid_window("LeagueClientUx.exe"));
        assert!(valid_window("League of Legends.exe"));
        for bad in [
            "",
            ".exe",
            "LeagueClientUx",
            r"C:\Riot\LeagueClientUx.exe",
            "a/b.exe",
            "*.exe",
            " LeagueClientUx.exe",
        ] {
            assert!(!valid_window(bad), "{bad}");
        }
        assert!(valid_window(&format!("{}.exe", "a".repeat(60))));
        assert!(!valid_window(&format!("{}.exe", "a".repeat(61))));
    }
}
