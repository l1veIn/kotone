//! kotone-plugin-api：插件契约（ADR 038 D5），宿主和插件之间唯一的缝。
//!
//! 照 MCP 和 MCP Apps（<https://modelcontextprotocol.io/docs/extensions/apps>）：
//! - **清单** [`Manifest`]（`plugins/<id>/plugin.toml`）：我是谁、挂在哪些游戏上、带哪个游戏中心适配器、
//!   数据开关和风险提示、许可和出处（`[[notices]]`）、页面（`ui://kotone/<id>/<页面>`）（给她的两段话 `[agent]`、能绑热键的
//!   命令 `[[commands]]` ADR 068 收尾删了：给她的一句概览由宿主照名字和说明写，见 [`Offer`]）；
//! - **工具** [`ToolSpec`]：照 MCP 的 `tools/list`，加上 MCP Apps 的 `_meta.ui`：`visibility`
//!   （`model` 给她、`app` 给页面）和 `resourceUri`（[`ToolSpec::page`]）。说明和参数（JSON Schema）写在
//!   插件的 Rust 代码里，和工具的实现放在一起；
//! - **工具结果** [`ToolResult`]：照 MCP 的 `CallToolResult`：`content` 给她（只有这份进她的上下文），
//!   `structured_content` 给页面（存进对话记录，聊天卡片用它），`ui` 用哪个页面显示；
//! - [`Plugin`]：插件实现；[`Host`]：宿主交给插件的本体能力（开关、设置、后台任务、标“玩家开的”）；
//! - **MCP App 资源和素材**（[`resource`] 模块，ADR 039 D5、D6）：清单里的页面可以由插件做成独立的 HTML
//!   （[`Plugin::resource`]），Kotone 和外部宿主显示同一份；图片这类素材经 [`Plugin::asset`] 取；
//! - **自带的自动化**（[`Plugin::automations`]，ADR 067 第 5 期）：内置插件把自己的 `automations/<名字>.luau` 编译进来交给宿主，
//!   宿主照插件桥那一套（`kotone_script::bundled`）读、记成实例。契约只交文字，不依赖自动化的 crate。以前清单里的
//!   `[[automations]]` 去掉了（写了读不进来）。
//!
//! 插件 crate 只依赖这个 crate、`kotone-core` 的纯数据类型和自己的第三方库；可以用系统适配层
//! （`kotone-platform-windows`）里没有状态的系统调用（音频设备、重采样、打字注入……），不碰 Tauri、桌面端、
//! 她（`kotone-agent` / `kotone-ai`）；全进程只有一份的东西（Esc 和呼叫键的钩子、停下她、免问）只经 [`Host`]
//! （ADR 038“怎么定的”，2026-11-24）。
//! 一期的插件都是内置的，编译在一起（桌面端 `plugins.rs` 里一张静态表；ADR 068 收尾第 9c 期删了，内置插件都走插件桥）。

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub use kotone_core::catalog::EventSpec;
pub use kotone_core::inject::CancelToken;

mod events;
pub use events::event_catalog;
pub mod resource;
pub use resource::{valid_asset_path, Asset, Csp, Resource, ResourceUi, APP_MIME};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

// ---------- 清单 ----------

/// `plugin.toml`。字段名在文件里是 snake_case；发给界面时是 camelCase。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
pub struct Manifest {
    /// 小写字母、数字和连字符（`lol`、`game-voice`）；设置在 `plugins.<id>`，页面在 `ui://kotone/<id>/…`。
    pub id: String,
    /// 界面上的名字（“英雄联盟”）。
    pub name: String,
    /// 一句话：这个插件能做什么（插件列表里显示）。
    pub description: String,
    /// 挂在哪些游戏配置上（游戏配置 id）；空 = 不针对某个游戏。
    #[serde(default)]
    pub games: Vec<String>,
    /// 带的游戏中心适配器（ADR 036 D4），例如 `lol`。
    #[serde(default)]
    pub adapter: Option<String>,
    /// 工具名的前缀（不写 = 插件 id）。搬进插件以前就有的工具保留原来的名字（例如游戏语音第 4 步 3b 搬上插件桥以前的 `voice_chat.*`），
    /// 玩家设过的权限和她的习惯都不用改。
    #[serde(default)]
    pub tool_prefix: Option<String>,
    #[serde(default = "yes")]
    pub enabled_by_default: bool,
    /// 插件里的数据开关，各带风险提示（ADR 038 D3 第 8 条）。
    #[serde(default)]
    pub sources: Vec<SourceSpec>,
    /// 页面（右侧栏、左侧栏打开的完整页面；聊天里是它的小尺寸快照）。
    #[serde(default)]
    pub pages: Vec<PageSpec>,
    /// 游戏中心的事（ADR 036 D4）：插件登记自己会报的事（`[[events]]`：类型、中文说明、`data` 字段和
    /// 说明、要的数据开关）。类型以 `<适配器>.` 开头（没有适配器的插件以 `<插件 id>.` 开头，ADR 043 D10）；
    /// 只有登记过的才报得出去。见 [`event_catalog`]。
    #[serde(default)]
    pub events: Vec<EventSpec>,
    /// 许可和出处（ADR 043 D8，`[[notices]]`：id、标题、一段话、链接）：数据和图片从哪来、按什么许可用、答应过别人什么。
    /// 和数据开关的 `risk` 一起放进插件的“风险和许可”弹窗（宿主画：风险在前，这些在后），不在设置页上一条条摆出来。
    #[serde(default)]
    pub notices: Vec<NoticeSpec>,
    /// 参考（ADR 049 D7 第 3 条，`[[references]]`：名字、链接）：这个插件照着哪些开源项目写的（改写了代码、照了做法）。
    /// 只在「插件信息」里列出来，旁边链接到仓库的 `THIRD_PARTY_NOTICES.md`；只写那份文件里确实列着、和这个插件有关的。
    /// 可选，没写就不显示（只加不改：发给界面时没写的不带这个字段）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ReferenceSpec>,
}

fn yes() -> bool {
    true
}

/// `https://` 开头、后面有东西、不带空白的完整地址（许可说明和参考的链接）。
fn full_https(link: &str) -> bool {
    link.strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty() && !rest.chars().any(char::is_whitespace))
}

/// 插件里的一个数据开关。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
pub struct SourceSpec {
    pub id: String,
    pub name: String,
    /// 开着时用到什么、做什么。
    #[serde(default)]
    pub description: String,
    #[serde(default = "yes")]
    pub enabled_by_default: bool,
    /// 风险提示（为什么可能有风险、出处）。空 = 没有。界面上只在插件的“风险和许可”弹窗里显示（ADR 043 D8）：
    /// 第一次打开这个开关、或者它默认开着而玩家第一次打开插件页时弹一次；文字里的 `github.com/…` 这类地址做成链接。
    #[serde(default)]
    pub risk: String,
}

/// 一条许可或出处（`[[notices]]`，ADR 043 D8）。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
pub struct NoticeSpec {
    /// 小写字母、数字和连字符（`aramhex-data`）；界面文案的键是 `plugin_<插件>_notice_<id>_title / _body`。
    pub id: String,
    /// 标题（“海斗海克斯数据：aramhex-data”）。
    pub title: String,
    /// 一段话：用了什么、按什么许可、我们怎么做的。
    pub body: String,
    /// 链接（`https://…`，界面上点了用系统浏览器打开）：仓库、许可证原文、答应过的 issue。
    #[serde(default)]
    pub links: Vec<String>,
}

/// 一条参考（`[[references]]`，ADR 049 D7）：照着写的开源项目的名字和链接。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
pub struct ReferenceSpec {
    /// 项目的名字（“LeagueAkari”）。
    pub name: String,
    /// 项目的地址（`https://…`，界面上点了用系统浏览器打开）。
    pub url: String,
}

/// 一个页面。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
pub struct PageSpec {
    /// `ui://kotone/<插件 id>/<页面>`。
    pub uri: String,
    pub title: String,
    /// 要哪些数据开关开着才显示。
    #[serde(default)]
    pub needs: Vec<String>,
}

/// 插件 id 的写法。
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

impl Manifest {
    /// 读 `plugin.toml` 并检查：id 的写法、页面地址在自己的 `ui://kotone/<id>/` 下、
    /// `needs` 只写自己有的数据开关、开关和页面不重名、登记的游戏事件（`[[events]]`）写法对。
    pub fn parse(text: &str) -> Result<Self, String> {
        // Windows 上检出的文件是 CRLF（core.autocrlf）：多行字符串里的换行统一成 LF，给她的话两边一样
        let text = text.replace("\r\n", "\n");
        let manifest: Manifest =
            toml::from_str(&text).map_err(|e| format!("plugin.toml 不对：{e}"))?;
        manifest.check()?;
        Ok(manifest)
    }

    fn check(&self) -> Result<(), String> {
        if !valid_id(&self.id) {
            return Err(format!(
                "插件 id “{}” 只能用小写字母、数字和连字符",
                self.id
            ));
        }
        if self.name.trim().is_empty() || self.description.trim().is_empty() {
            return Err(format!("插件 {} 要有名字和说明", self.id));
        }
        let mut seen = std::collections::HashSet::new();
        for source in &self.sources {
            if !valid_id(&source.id) || !seen.insert(source.id.as_str()) {
                return Err(format!(
                    "插件 {} 的数据开关 “{}” 重名或写法不对",
                    self.id, source.id
                ));
            }
        }
        let mut uris = std::collections::HashSet::new();
        for page in &self.pages {
            if !self.owns_uri(&page.uri) || !uris.insert(page.uri.as_str()) {
                return Err(format!(
                    "插件 {} 的页面 {} 要写成 ui://kotone/{}/<页面>，并且不重名",
                    self.id, page.uri, self.id
                ));
            }
            self.check_needs(&page.uri, &page.needs)?;
        }
        self.check_notices()?;
        self.check_references()?;
        self.check_events()
    }

    /// 参考（`[[references]]`）：有名字，地址是 `https://` 开头、不带空白的完整地址。
    fn check_references(&self) -> Result<(), String> {
        for reference in &self.references {
            if reference.name.trim().is_empty() || !full_https(&reference.url) {
                return Err(format!(
                    "插件 {} 的参考 “{}” 要写 name，url 要是 https:// 开头的完整地址",
                    self.id, reference.name
                ));
            }
        }
        Ok(())
    }

    /// 许可和出处（`[[notices]]`）：id 写法对、不重名，有标题和正文，链接都是 `https://` 开头、不带空白。
    fn check_notices(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for notice in &self.notices {
            if !valid_id(&notice.id) || !seen.insert(notice.id.as_str()) {
                return Err(format!(
                    "插件 {} 的许可说明 “{}” 重名或写法不对（只能用小写字母、数字和连字符）",
                    self.id, notice.id
                ));
            }
            if notice.title.trim().is_empty() || notice.body.trim().is_empty() {
                return Err(format!(
                    "插件 {} 的许可说明 {} 要写 title 和 body",
                    self.id, notice.id
                ));
            }
            if let Some(bad) = notice.links.iter().find(|link| !full_https(link)) {
                return Err(format!(
                    "插件 {} 的许可说明 {} 的链接 “{bad}” 要是 https:// 开头的完整地址",
                    self.id, notice.id
                ));
            }
        }
        Ok(())
    }

    /// 页面地址是不是这个插件的（`ui://kotone/<id>/<页面>`）。
    pub fn owns_uri(&self, uri: &str) -> bool {
        uri.strip_prefix("ui://kotone/")
            .and_then(|rest| rest.strip_prefix(self.id.as_str()))
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|page| {
                !page.is_empty()
                    && page
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            })
    }

    /// `needs` 里写的数据开关都要是自己的。
    pub fn check_needs(&self, what: &str, needs: &[String]) -> Result<(), String> {
        match needs.iter().find(|n| self.source(n).is_none()) {
            Some(unknown) => Err(format!(
                "插件 {} 的 {what} 要的数据开关 {unknown} 不存在",
                self.id
            )),
            None => Ok(()),
        }
    }

    pub fn source(&self, id: &str) -> Option<&SourceSpec> {
        self.sources.iter().find(|s| s.id == id)
    }

    /// 工具名的前缀（`tool_prefix`，不写就是插件 id）。
    pub fn tool_prefix(&self) -> &str {
        self.tool_prefix.as_deref().unwrap_or(&self.id)
    }

    /// 检查插件代码给的工具：名字以 `<前缀>.` 开头（或就是前缀），页面是自己的，`needs` 是自己的开关，不重名。
    pub fn check_tools(&self, tools: &[ToolSpec]) -> Result<(), String> {
        let mut names = std::collections::HashSet::new();
        let prefix = self.tool_prefix();
        for tool in tools {
            let ours = tool.name == prefix || tool.name.starts_with(&format!("{prefix}."));
            if !ours || !names.insert(tool.name.as_str()) {
                return Err(format!(
                    "插件 {} 的工具 {} 要以 “{prefix}.” 开头，并且不重名",
                    self.id, tool.name
                ));
            }
            if tool.visibility.is_empty() {
                return Err(format!("工具 {} 至少要给她或给页面", tool.name));
            }
            if let Some(page) = &tool.page {
                if !self.pages.iter().any(|p| &p.uri == page) {
                    return Err(format!("工具 {} 用的页面 {page} 不在清单里", tool.name));
                }
            }
            self.check_needs(&tool.name, &tool.needs)?;
            if tool.parameters.get("type").and_then(Value::as_str) != Some("object") {
                return Err(format!("工具 {} 的参数顶层要是 object", tool.name));
            }
        }
        Ok(())
    }

    /// 清单里的页面（`pages`）。
    pub fn page(&self, uri: &str) -> Option<&PageSpec> {
        self.pages.iter().find(|p| p.uri == uri)
    }

    /// 检查插件给的 MCP App 资源（[`Plugin::resource`]，对应规则见 [`resource`] 模块）：地址是清单 `pages` 里的、
    /// 类型是 [`APP_MIME`]、有内容、CSP 声明的每一项都是规范的源（[`resource::normalize_csp_source`] 不改它）。
    pub fn check_resource(&self, resource: &Resource) -> Result<(), String> {
        if self.page(&resource.uri).is_none() {
            return Err(format!(
                "插件 {} 的资源 {} 不是清单 pages 里的页面",
                self.id, resource.uri
            ));
        }
        if resource.mime_type != APP_MIME || resource.text.trim().is_empty() {
            return Err(format!(
                "资源 {} 要是非空的 {APP_MIME}（现在是 {}）",
                resource.uri, resource.mime_type
            ));
        }
        if let Some(bad) = resource
            .ui
            .csp
            .all()
            .find(|d| resource::normalize_csp_source(d).as_deref() != Some(d.as_str()))
        {
            return Err(format!(
                "资源 {} 的 CSP 声明 “{bad}” 要写成源（https://example.com）或主机（*.example.com），不能带路径、通配全部或关键字",
                resource.uri
            ));
        }
        Ok(())
    }
}

// ---------- 工具 ----------

/// 谁能看到这个工具（照 MCP Apps `_meta.ui.visibility`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// 进她（和外部 Agent）的工具清单。
    Model,
    /// 插件自己的页面能调。
    App,
}

/// 一个工具（照 MCP `tools/list` 的一项 + MCP Apps 的 `_meta.ui`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    /// `<插件 id>.<名字>`（`lol.scout`）；插件只有一个工具时可以就叫插件 id（`music`）。
    pub name: String,
    /// 给她看的说明：什么时候用、给什么、怎么说。
    pub description: String,
    /// 参数的 JSON Schema（顶层是 object）。
    pub parameters: Value,
    pub visibility: Vec<Visibility>,
    /// 结果用哪个页面显示（`ui://kotone/<id>/<页面>`，照 MCP Apps `_meta.ui.resourceUri`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// 要哪些数据开关开着；有一个关着，这个工具就不出现。
    pub needs: Vec<String>,
    /// 会动什么（`input`、`plays-media`……），权限界面和工具服务用。
    pub side_effects: Vec<String>,
    /// 结果里有别人写的字（玩家名、聊天、网页）：按不可信数据交给她。
    pub untrusted: bool,
    /// 马上返回（约 1–2 秒内）：主会话（和玩家说话的那段对话）也拿这个工具（ADR 029）；
    /// 否则只给后台。
    pub instant: bool,
    /// 会把东西发到哪（工具服务的 `dataEgress`）：None = 不外发（`none`）。`connection-dependent`（经玩家的 AI 连接发给服务商，
    /// 例如语音输入的润色、翻译）影响分级至少算对外（和能力目录的 `Capability::data_egress` 一样），询问规则照旧按副作用标记。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_egress: Option<String>,
}

impl ToolSpec {
    /// 给她也给页面、不马上返回、结果可信、不要求数据开关。用下面几个方法改。
    pub fn new(name: &str, description: &str, parameters: Value) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
            visibility: vec![Visibility::Model, Visibility::App],
            page: None,
            needs: Vec::new(),
            side_effects: Vec::new(),
            untrusted: false,
            instant: false,
            data_egress: None,
        }
    }

    /// 只给页面用（翻页、搜索、详情），不进她的工具清单。
    pub fn app_only(mut self) -> Self {
        self.visibility = vec![Visibility::App];
        self
    }

    pub fn page(mut self, uri: &str) -> Self {
        self.page = Some(uri.into());
        self
    }

    pub fn needs(mut self, sources: &[&str]) -> Self {
        self.needs = sources.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn side_effects(mut self, effects: &[&str]) -> Self {
        self.side_effects = effects.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn untrusted(mut self) -> Self {
        self.untrusted = true;
        self
    }

    pub fn instant(mut self) -> Self {
        self.instant = true;
        self
    }

    /// 会把东西发出去（[`Self::data_egress`]）。
    pub fn data_egress(mut self, egress: &str) -> Self {
        self.data_egress = Some(egress.into());
        self
    }

    /// 影响分级（ADR 058）：照副作用标记算；经玩家的 AI 连接外发的（`connection-dependent`）至少算对外。
    pub fn effect(&self) -> kotone_core::catalog::Effect {
        let derived = kotone_core::catalog::effect_of(&self.side_effects);
        if self.data_egress.as_deref() == Some("connection-dependent") {
            derived.max(kotone_core::catalog::Effect::External)
        } else {
            derived
        }
    }

    pub fn for_model(&self) -> bool {
        self.visibility.contains(&Visibility::Model)
    }

    pub fn for_app(&self) -> bool {
        self.visibility.contains(&Visibility::App)
    }

    /// 工具服务 `system.capabilities` 里的一项（外部 Agent、MCP 看到的样子），`plugin` 写明是哪个插件的。
    pub fn service_spec(&self, plugin: &str) -> Value {
        let mut spec = self.body_service_spec();
        spec["plugin"] = json!(plugin);
        spec
    }

    /// 本体自己用 `ToolSpec` 登记的工具（不属于哪个插件，例如 `game_chat.send`，ADR 039 D2）在工具服务里的样子：
    /// 和插件的一样，只是没有 `plugin`。
    pub fn body_service_spec(&self) -> Value {
        let mut ui = Map::new();
        ui.insert("visibility".into(), json!(self.visibility));
        if let Some(page) = &self.page {
            ui.insert("resourceUri".into(), json!(page));
        }
        json!({
            "name": self.name,
            "version": 1,
            "status": "implemented",
            "description": self.description,
            "sideEffects": self.side_effects,
            "dataEgress": self.data_egress.as_deref().unwrap_or("none"),
            // 影响分级（ADR 058）照副作用标记和外发算（[`Self::effect`]）；MCP 照它给 annotations
            "effect": self.effect().as_str(),
            "ready": true,
            "notReadyReason": null,
            "inputSchema": self.parameters,
            "outputSchema": {"type": "object"},
            "untrustedResult": self.untrusted,
            "_meta": {"ui": Value::Object(ui)},
        })
    }
}

/// 结果用哪个页面显示、带什么参数（照 MCP Apps `_meta.ui.resourceUri`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiRef {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

/// 工具结果（照 MCP 的 `CallToolResult`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    /// 给她的：只有这份进她的上下文（她拿来说话），要短。
    pub content: Value,
    /// 给页面的数据：她那一刻看到的样子，存进对话记录，聊天卡片用它。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
    /// 用哪个页面显示。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui: Option<UiRef>,
}

impl ToolResult {
    /// 只有给她的那份。
    pub fn content(content: Value) -> Self {
        Self {
            content,
            structured_content: None,
            ui: None,
        }
    }

    /// 带页面：`data` 给页面，`uri` 显示它。
    pub fn with_page(mut self, uri: &str, data: Value) -> Self {
        self.structured_content = Some(data);
        self.ui = Some(UiRef {
            uri: uri.into(),
            params: Value::Null,
        });
        self
    }

    /// 工具服务返回给外部 Agent 的样子（照 MCP：`content`、`structuredContent`、`_meta.ui`）。
    pub fn to_service_json(&self) -> Value {
        let mut out = json!({"content": self.content});
        if let Some(data) = &self.structured_content {
            out["structuredContent"] = data.clone();
        }
        if let Some(ui) = &self.ui {
            out["_meta"] = json!({"ui": {"resourceUri": ui.uri, "params": ui.params}});
        }
        out
    }
}

// ---------- 截图识别 ----------

/// 截图识别出来的一行字（[`Host::screen_text`]）：位置是前台窗口客户区的比例 `[x, y, w, h]`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenText {
    pub text: String,
    pub rect: [f64; 4],
}

/// 本地文字识别能不能用（[`Host::local_ocr`]）：`screen_text(.., local_only = true)` 用的是哪个本地模型，或者为什么用不了。
/// 和全局的文字识别选择无关（ADR 043 D7：海斗三选一固定用本地识别）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum LocalOcr {
    /// 能用：用的是这个本地模型（清单 id 和名字）。
    #[serde(rename_all = "camelCase")]
    Ready { model: String, name: String },
    /// 一个能用的本地模型都没装：推荐下载这个（清单 id、名字、一共多少字节）。[`Host::download_local_ocr`] 下的就是它。
    #[serde(rename_all = "camelCase")]
    Missing {
        model: String,
        name: String,
        bytes: u64,
    },
    /// 用不了（原因，玩家看得懂的一句）。
    #[serde(rename_all = "camelCase")]
    Failed { reason: String },
}

// ---------- 插件和宿主 ----------

/// 一个插件。实现放在 `plugins/<id>/src/`，桌面端在 `plugins.rs` 里登记。
pub trait Plugin: Send + Sync + 'static {
    /// 清单（一般是 `include_str!("../plugin.toml")` 读出来的）。
    fn manifest(&self) -> &Manifest;

    /// 全部工具（给她的和只给页面的）。宿主按开关和 `needs` 决定哪些露出来。
    fn tools(&self) -> Vec<ToolSpec>;

    /// 调用一个工具。插件关着时宿主不会调；数据开关在调用时由插件自己再看一次
    /// （一段对话里她的工具清单不变，开关可能中途关了）。
    fn call<'a>(
        &'a self,
        host: Arc<dyn Host>,
        tool: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<ToolResult, String>>;

    /// Kotone 启动时调一次：开后台循环（[`Host::spawn`]）。循环里自己看 [`Host::enabled`] 和数据开关。
    fn start(self: Arc<Self>, host: Arc<dyn Host>) {
        let _ = host;
    }

    /// 玩家让她停下（停下热键、停止按钮、新的一句话打断）：停掉正在替她做的事（例如正在对队友说的话）。
    fn stop(&self) {}

    /// 设置保存了（玩家在界面上改的、她用 settings.update 改的、插件自己改的都算）。
    /// 跟着设置启停的东西（例如游戏语音的转发）在这里对一下。
    fn settings_changed(&self, host: Arc<dyn Host>) {
        let _ = host;
    }

    /// MCP App 资源：清单 `pages` 里某个页面做成的独立 HTML（对应规则见 [`resource`] 模块）。默认没有：
    /// 页面还是宿主里的 Svelte 页面。宿主只拿清单 `pages` 里、插件和数据开关都开着的地址来问，给出的资源
    /// 要过 [`Manifest::check_resource`]。要快（宿主在列资源时也会问）：HTML 一般编进插件里。
    fn resource(&self, uri: &str) -> Option<Resource> {
        let _ = uri;
        None
    }

    /// 素材（英雄头像、图标……）：App 在 Kotone 里经回环代理的 `/assets/<插件 id>/<path>` 取。`path` 已由宿主
    /// 检查过（[`valid_asset_path`]），插件关着时宿主不会问。默认没有（代理回 404）。素材不进安装包（ADR 039 D6）：
    /// 从哪取、磁盘缓存多大由插件自己管。
    fn asset<'a>(&'a self, host: Arc<dyn Host>, path: &'a str) -> BoxFuture<'a, Option<Asset>> {
        let _ = (host, path);
        Box::pin(async { None })
    }

    /// 自带的自动化（ADR 067 第 5 期）：插件文件夹里 `automations/<名字>.luau` 的（文件名不带 `.luau`，文件的文字），编译进来
    /// （`include_str!`）。宿主照插件桥那一套读（开头的 `--[[kotone … ]]` 说明、参数、触发），在玩家库里记成实例：能开关、调参数，
    /// 源码不复制。默认没有。
    fn automations(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
}

/// 宿主交给插件的本体能力（ADR 038 D5）。每个插件拿到的是自己那一份（设置按插件 id 分开）。
///
/// ADR 068 收尾（第 9c 期）删了外壳的老宿主和没人用了的方法（说一句、合成、替玩家说、凭据、网页窗口、下载、进程、
/// 游戏事件、发到游戏、截图识别……）：内置插件都走插件桥（`kotone-plugin`），第三方插件走 MCP，这里只剩宿主包旧 [`Plugin`]
/// 时还在用的几样。整个契约 9d 换掉。
pub trait Host: Send + Sync {
    /// 这份宿主属于哪个插件。
    fn plugin(&self) -> &str;
    /// 插件开着没有（`plugins.<id>.enabled`，没写按清单）。
    fn enabled(&self) -> bool;
    /// 插件里的某个数据开关开着没有（插件关着时也是关）。
    fn source_enabled(&self, source: &str) -> bool;
    /// 给自己正在做的一件长时间的事（`key`，例如 `playing`）标“玩家开的”：玩家按“停下”时不停它（ADR 062），要停在插件自己的
    /// 页面上停，或者玩家跟她说。只在两种时机里宿主才认：玩家刚在这个插件的页面上点了的那一次页面调用，和她处理玩家亲口的话
    /// 的那一轮里调插件工具的那一次；插件自己的后台、外部 Agent、自动化、热键调的那一次一律拒绝。这件事停了就
    /// [`Host::clear_player_started`]。
    fn mark_player_started(&self, key: &str) -> Result<(), String> {
        let _ = key;
        Err("这里不能标“玩家开的”".to_string())
    }
    /// 这件事停了（页面上停的、她停的、自己放完的）：去掉“玩家开的”标记。什么时候都能调。
    fn clear_player_started(&self, key: &str) {
        let _ = key;
    }
    /// 插件自己的设置（`plugins.<id>.settings`；没有时是空对象）。
    fn settings(&self) -> Value;
    /// 在 Kotone 的异步运行时里跑一个后台任务。
    fn spawn(&self, task: BoxFuture<'static, ()>);
}

/// 一个开着的插件给她的东西（宿主按开关算好，交给 `kotone-agent` 拼工具清单和系统提示）。
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub plugin: String,
    pub name: String,
    /// 能力概览里的一句（“你能做什么”）：内置插件是“名字：说明”，第三方插件是宿主写的一句（ADR 068 收尾以前在清单的
    /// `[agent] overview`）。
    pub overview: String,
    /// 给她的工具（`visibility` 含 `model`、要的数据开关都开着）。
    pub tools: Vec<ToolSpec>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
id = "lol"
name = "英雄联盟"
description = "这局和任何玩家的战绩"
games = ["lol"]
adapter = "lol"

[[sources]]
id = "client"
name = "读客户端数据"
risk = "国服可能违反用户协议"

[[sources]]
id = "stats"
name = "用网上的统计"
enabled_by_default = false

[[pages]]
uri = "ui://kotone/lol/match"
title = "这局"
needs = ["client"]
"#;

    #[test]
    fn manifest_parses_with_defaults() {
        let m = Manifest::parse(SAMPLE).unwrap();
        assert_eq!(m.id, "lol");
        assert!(m.enabled_by_default);
        assert!(m.source("client").unwrap().enabled_by_default);
        assert!(!m.source("stats").unwrap().enabled_by_default);
        assert_eq!(m.adapter.as_deref(), Some("lol"));
        assert_eq!(m.pages[0].needs, vec!["client"]);
        // 给她的话 `[agent]` ADR 068 收尾删了：写了读不进来（不认得的字段不收）
        assert!(Manifest::parse(&format!(
            "{SAMPLE}\n[agent]\noverview = \"英雄联盟里查战绩\"\nrule = \"- 英雄联盟：……\"\n"
        ))
        .is_err());
        assert!(serde_json::to_value(&m).unwrap().get("agent").is_none());
        // 发给界面是 camelCase
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["enabledByDefault"], true);
        assert_eq!(v["sources"][1]["enabledByDefault"], false);
    }

    /// 命令（ADR 040 D1 的 `[[commands]]`，第 3 期的调工具的命令）ADR 068 收尾（第 9c 期）删了：热键的命令只剩本体的呼叫键和
    /// 停下（ADR 063），英雄联盟的一键喊话第 4 步 8b-3 起是它自带的自动化。清单里再写 `[[commands]]` 读不进来；以前查命令写法、
    /// 调工具的命令只调自己的工具的两条测试（`commands_are_registered_without_keys`、`tool_commands_call_the_plugins_own_tools`）
    /// 查的东西没了，改成这一条。
    #[test]
    fn commands_are_gone_from_the_manifest() {
        let base = "id = \"demo\"
name = \"示例\"
description = \"说明\"
";
        assert!(Manifest::parse(base).is_ok());
        for old in [
            "[[commands]]
id = \"talk\"
name = \"说话\"
description = \"按住说话\"
kind = \"hold\"
listens = true
",
            "[[commands]]
id = \"shout\"
name = \"喊一句\"
description = \"发到队伍聊天\"
tool = \"demo.shout\"
args = { what = \"flash\" }
",
        ] {
            assert!(Manifest::parse(&format!("{base}{old}")).is_err(), "{old}");
        }
        let m = Manifest::parse(base).unwrap();
        assert!(serde_json::to_value(&m).unwrap().get("commands").is_none());
        // 工具照旧查（以前调工具的命令要调给她的工具，那一半跟着删了）：只给页面的工具也过
        let shout = ToolSpec::new("demo.shout", "喊", serde_json::json!({"type": "object"}));
        assert!(m.check_tools(&[shout.app_only()]).is_ok());
    }

    /// 许可和出处（ADR 043 D8，`[[notices]]`）：读得进来、发给界面是 camelCase；写错的读不进来。
    #[test]
    fn notices_are_parsed_and_checked() {
        let notice = |id: &str, title: &str, body: &str, links: &str| {
            format!(
                "{SAMPLE}\n[[notices]]\nid = \"{id}\"\ntitle = \"{title}\"\nbody = \"{body}\"\nlinks = [{links}]\n"
            )
        };
        let ok = notice(
            "aramhex-data",
            "海斗海克斯数据",
            "CC BY-NC 4.0：署名、不商用",
            "\"https://github.com/czgreat/aramhex-data\"",
        );
        let m = Manifest::parse(&ok).unwrap();
        assert_eq!(m.notices.len(), 1);
        assert_eq!(
            m.notices[0].links,
            ["https://github.com/czgreat/aramhex-data"]
        );
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["notices"][0]["id"], "aramhex-data");
        assert_eq!(v["notices"][0]["title"], "海斗海克斯数据");
        // 没写 = 没有；没写链接 = 空
        assert!(Manifest::parse(SAMPLE).unwrap().notices.is_empty());
        let no_links =
            format!("{SAMPLE}\n[[notices]]\nid = \"riot\"\ntitle = \"拳头\"\nbody = \"声明\"\n");
        assert!(Manifest::parse(&no_links).unwrap().notices[0]
            .links
            .is_empty());

        // 写错的：id 写法、重名、空标题 / 正文、不是 https、带空白、不认得的字段
        let bad = [
            notice("Riot", "拳头", "声明", ""),
            format!(
                "{ok}\n[[notices]]\nid = \"aramhex-data\"\ntitle = \"又一条\"\nbody = \"重名\"\n"
            ),
            notice("riot", " ", "声明", ""),
            notice("riot", "拳头", "", ""),
            notice("riot", "拳头", "声明", "\"http://example.com\""),
            notice("riot", "拳头", "声明", "\"https://\""),
            notice("riot", "拳头", "声明", "\"https://exa mple.com\""),
            format!("{ok}color = \"red\"\n"),
        ];
        for text in bad {
            assert!(Manifest::parse(&text).is_err(), "{text}");
        }
    }

    /// 参考（ADR 049 D7，`[[references]]`）：可选；读得进来、发给界面带名字和链接；没写的发给界面时不带这个字段。
    #[test]
    fn references_are_optional_and_checked() {
        let reference = |name: &str, url: &str| {
            format!("{SAMPLE}\n[[references]]\nname = \"{name}\"\nurl = \"{url}\"\n")
        };
        let m = Manifest::parse(&reference(
            "LeagueAkari",
            "https://github.com/LeagueAkari/LeagueAkari",
        ))
        .unwrap();
        assert_eq!(m.references.len(), 1);
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["references"][0]["name"], "LeagueAkari");
        assert_eq!(
            v["references"][0]["url"],
            "https://github.com/LeagueAkari/LeagueAkari"
        );
        let none = Manifest::parse(SAMPLE).unwrap();
        assert!(none.references.is_empty());
        assert!(serde_json::to_value(&none)
            .unwrap()
            .get("references")
            .is_none());
        for text in [
            reference(" ", "https://github.com/x/y"),
            reference("x", "http://github.com/x/y"),
            reference("x", "https://"),
            format!("{SAMPLE}\n[[references]]\nname = \"x\"\nurl = \"https://x.example\"\nlicense = \"MIT\"\n"),
        ] {
            assert!(Manifest::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn tools_are_checked_against_the_manifest() {
        let m = Manifest::parse(SAMPLE).unwrap();
        let ok = ToolSpec::new("lol.scout", "查战绩", json!({"type": "object"}))
            .page("ui://kotone/lol/match")
            .needs(&["client"])
            .instant()
            .untrusted();
        assert!(m.check_tools(std::slice::from_ref(&ok)).is_ok());
        assert!(m.check_tools(&[ok.clone(), ok.clone()]).is_err(), "重名");
        let other = ToolSpec::new("music", "放歌", json!({"type": "object"}));
        assert!(m.check_tools(&[other]).is_err(), "别的插件的名字");
        let page =
            ToolSpec::new("lol.x", "", json!({"type": "object"})).page("ui://kotone/lol/none");
        assert!(m.check_tools(&[page]).is_err());
        let needs = ToolSpec::new("lol.x", "", json!({"type": "object"})).needs(&["memory"]);
        assert!(m.check_tools(&[needs]).is_err());
        let schema = ToolSpec::new("lol.x", "", json!({"type": "array"}));
        assert!(m.check_tools(&[schema]).is_err());
    }

    #[test]
    fn service_spec_and_result_follow_mcp_apps() {
        let spec = ToolSpec::new("lol.player", "某个人的战绩", json!({"type": "object"}))
            .page("ui://kotone/lol/player")
            .untrusted()
            .app_only();
        assert!(!spec.for_model() && spec.for_app());
        let v = spec.service_spec("lol");
        assert_eq!(v["plugin"], "lol");
        assert_eq!(v["untrustedResult"], true);
        assert_eq!(v["_meta"]["ui"]["visibility"], json!(["app"]));
        assert_eq!(v["_meta"]["ui"]["resourceUri"], "ui://kotone/lol/player");
        assert_eq!(v["inputSchema"]["type"], "object");
        // 本体的工具（ADR 039）：一样的样子，只是没有 plugin
        let mut body = spec.body_service_spec();
        assert!(body.get("plugin").is_none());
        body["plugin"] = json!("lol");
        assert_eq!(body, v);

        let plain = ToolResult::content(json!({"status": "ok"}));
        assert_eq!(
            plain.to_service_json(),
            json!({"content": {"status": "ok"}})
        );
        let paged = ToolResult::content(json!("两句话"))
            .with_page("ui://kotone/lol/match", json!({"players": []}));
        let v = paged.to_service_json();
        assert_eq!(v["structuredContent"], json!({"players": []}));
        assert_eq!(v["_meta"]["ui"]["resourceUri"], "ui://kotone/lol/match");
    }

    #[test]
    fn crlf_files_give_the_same_text() {
        let lf = Manifest::parse(SAMPLE).unwrap();
        let crlf = Manifest::parse(&SAMPLE.replace('\n', "\r\n")).unwrap();
        assert_eq!(lf, crlf);
    }

    /// 覆盖层去掉了（ADR 043 D7）：清单里写 `[[overlays]]` 读不进来（不认得的字段不收）；本地文字识别的状态
    /// 是 `{state, ...}`（camelCase）。
    #[test]
    fn overlays_are_gone_and_local_ocr_status_serializes() {
        let old = format!(
            "{SAMPLE}\n[[overlays]]\nuri = \"ui://kotone/lol/augment-scores\"\ntitle = \"海克斯评分\"\n"
        );
        assert!(Manifest::parse(&old).is_err(), "覆盖层不再是清单的字段");
        let m = Manifest::parse(SAMPLE).unwrap();
        assert!(serde_json::to_value(&m).unwrap().get("overlays").is_none());
        let missing = LocalOcr::Missing {
            model: "ppocrv5-ch-mobile".into(),
            name: "PP-OCRv5 mobile".into(),
            bytes: 21_450_882,
        };
        assert_eq!(
            serde_json::to_value(&missing).unwrap(),
            json!({"state": "missing", "model": "ppocrv5-ch-mobile", "name": "PP-OCRv5 mobile", "bytes": 21_450_882})
        );
        let failed: LocalOcr =
            serde_json::from_value(json!({"state": "failed", "reason": "坏了"})).unwrap();
        assert_eq!(
            failed,
            LocalOcr::Failed {
                reason: "坏了".into()
            }
        );
    }

    #[test]
    fn a_tool_prefix_keeps_old_tool_names() {
        let m = Manifest::parse(&SAMPLE.replace(
            "adapter = \"lol\"",
            "adapter = \"lol\"\ntool_prefix = \"voice_chat\"",
        ))
        .unwrap();
        assert_eq!(m.tool_prefix(), "voice_chat");
        let say = ToolSpec::new("voice_chat.say", "", json!({"type": "object"}));
        assert!(m.check_tools(&[say]).is_ok());
        let lol = ToolSpec::new("lol.scout", "", json!({"type": "object"}));
        assert!(m.check_tools(&[lol]).is_err(), "有前缀时只认前缀");
    }

    /// 资源只能是清单 `pages` 里的页面、类型对、CSP 声明写成源。
    #[test]
    fn resources_follow_the_manifest_pages() {
        let m = Manifest::parse(SAMPLE).unwrap();
        assert_eq!(m.page("ui://kotone/lol/match").unwrap().title, "这局");
        assert!(m.page("ui://kotone/lol/augment-scores").is_none());
        let ok = Resource::app("ui://kotone/lol/match", "<!doctype html><html></html>").csp(Csp {
            resource_domains: vec!["https://raw.communitydragon.org".into()],
            connect_domains: vec!["wss://*.example.com".into()],
            ..Csp::default()
        });
        assert!(m.check_resource(&ok).is_ok());
        let not_a_page = Resource::app("ui://kotone/lol/augment-scores", "<html></html>");
        assert!(m.check_resource(&not_a_page).is_err());
        let other = Resource::app("ui://kotone/music/match", "<html></html>");
        assert!(m.check_resource(&other).is_err());
        let mut wrong_type = ok.clone();
        wrong_type.mime_type = "text/html".into();
        assert!(m.check_resource(&wrong_type).is_err());
        let empty = Resource::app("ui://kotone/lol/match", "  ");
        assert!(m.check_resource(&empty).is_err());
        for bad in [
            "*",
            "https://raw.communitydragon.org/latest/",
            "'self'",
            "a.com b.com",
        ] {
            let r = ok.clone().csp(Csp {
                resource_domains: vec![bad.into()],
                ..Csp::default()
            });
            assert!(m.check_resource(&r).is_err(), "{bad}");
        }
    }

    /// 插件不写 `resource` 时：页面都不是 App（还是宿主里的 Svelte 页面）。
    #[test]
    fn plugins_have_no_apps_by_default() {
        struct Bare(Manifest);
        impl Plugin for Bare {
            fn manifest(&self) -> &Manifest {
                &self.0
            }
            fn tools(&self) -> Vec<ToolSpec> {
                Vec::new()
            }
            fn call<'a>(
                &'a self,
                _host: Arc<dyn Host>,
                _tool: &'a str,
                _arguments: &'a Value,
            ) -> BoxFuture<'a, Result<ToolResult, String>> {
                Box::pin(async { Err("没有工具".to_string()) })
            }
        }
        let plugin = Bare(Manifest::parse(SAMPLE).unwrap());
        assert!(plugin.resource("ui://kotone/lol/match").is_none());
    }

    #[test]
    fn ids() {
        assert!(valid_id("game-voice"));
        assert!(!valid_id("Voice"));
        assert!(!valid_id("-a"));
        assert!(!valid_id(""));
    }
}
