//! 用 MCP 工具的样子登记的工具（ADR 058 能力目录在地基）：插件的工具、本体自己用这种样子登记的工具（例如 `game_chat.send`），
//! 和它们的结果。ADR 068 收尾（第 9d 期）从老插件契约（删掉的那个 crate）搬来，字段、序列化逐字节不变。
//!
//! - **工具** [`ToolSpec`]：照 MCP 的 `tools/list`，加上 MCP Apps 的 `_meta.ui`：`visibility`（`model` 给她、`app` 给页面）和
//!   `resourceUri`（[`ToolSpec::page`]）；
//! - **工具结果** [`ToolResult`]：照 MCP 的 `CallToolResult`：`content` 给她（只有这份进她的上下文），`structured_content` 给页面
//!   （存进对话记录，聊天卡片用它），`ui` 用哪个页面显示；
//! - [`Offer`]：一个开着的插件给她的东西（宿主按开关算好，交给 `kotone-agent` 拼工具清单和系统提示）。
//!
//! 不放进对外发布的 `kotone-plugin`：这里有宿主内部的字段（副作用标记、马上返回、要的数据开关），不是插件标准的一部分。

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::capability::{effect_of, Effect};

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
    /// 结果用哪个页面显示（照 MCP Apps `_meta.ui.resourceUri`）。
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
    pub fn effect(&self) -> Effect {
        let derived = effect_of(&self.side_effects);
        if self.data_egress.as_deref() == Some("connection-dependent") {
            derived.max(Effect::External)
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
    /// 她的工具清单里这个插件的工具归哪一组（`kotone_agent::catalog::GROUPS` 的 id，例如 `game`）：插件那一头给（内置插件的
    /// 宿主表，第 4 步 9e-1 以前本体按插件 id 认）；不给的归“应用”。
    pub group: Option<&'static str>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 第 9d 期从老插件契约的 `service_spec_and_result_follow_mcp_apps` 搬来，断言一条没改。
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

    /// 影响分级照副作用标记算；经玩家的 AI 连接外发的至少算对外（第 9d 期补的，以前在外壳的 `builtin` 测试里间接查）。
    #[test]
    fn effect_follows_side_effects_and_egress() {
        let plain = ToolSpec::new("x.read", "", json!({"type": "object"}));
        assert_eq!(plain.effect(), Effect::Read);
        let egress = plain.clone().data_egress("connection-dependent");
        assert_eq!(egress.effect(), Effect::External);
        let writes = plain.side_effects(&["writes-settings"]);
        assert_eq!(writes.effect(), Effect::Local);
    }
}
