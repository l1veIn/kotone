//! 调用方只有一套（ADR 057）：谁发的事件、谁在调工具、谁占着键盘、谁发起的一次自动化执行，都用 [`Caller`]。
//!
//! 替掉以前的四种写法：发到游戏的 `Speaker`、插件工具的 `plugins::Caller`、输入锁的 `InputUser`（“谁”归这里，
//! “在做什么”留在输入锁的 `InputUse`）、执行记录里的 `sessionId` 字符串。后面的权限、输入锁、输出、用量都用它
//! （ADR 058–067）。

use serde::{Deserialize, Serialize};

/// 外部 Agent 经工具服务 / MCP 进来、还分不出是哪一个时的名字（ADR 064 接上真正的名字）。
pub const TOOL_SERVICE: &str = "tool-service";

/// 热键直接调工具时记成的自动化 id（玩家设下的，照自动化的规矩；ADR 063 把这类热键改成真正的自动化）。
pub const HOTKEY_AUTOMATION: &str = "hotkey";

/// 谁在调用。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Caller {
    /// 玩家自己（按键、点页面）。
    Player,
    /// 地基自己（例如“停下”、本机状态变化、定时和事件到点启动一条自动化）。
    Kotone,
    /// 伙伴；后台的事 `background = true`。
    Companion { background: bool },
    /// 一条自动化（`id` 是保存的自动化 id；临时程序是执行记录 id），`author` 是谁写的。
    Automation { id: String, author: Author },
    /// 一个插件（它自己的进程、它自己的页面）。
    Plugin { id: String },
    /// 外部 Agent：`name` 是它自己报的名字（MCP `clientInfo.name`、HTTP 头 `X-Kotone-Agent`，没报是“未知外部 Agent”，
    /// ADR 064 细化）；`connection` 是这条连接（工具服务按连接凭证算出来的编号，[`connection_id`]）。权限表里“完全信任”、
    /// “这次连接都允许”认的是连接，不是名字（ADR 059 第 2 期）。不在一条连接上的（旧记录、测试）是 None。
    ExternalAgent {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        connection: Option<String>,
    },
}

/// 外部 Agent 没报名字时的叫法。
pub const UNKNOWN_EXTERNAL_AGENT: &str = "未知外部 Agent";

/// 连接凭证（客户端每条连接自己生成的随机串，HTTP 头 `X-Kotone-Connection`）→ 这条连接的编号：凭证的 SHA-256 前 12 个
/// 十六进制字。只存编号、不存凭证；编号猜不出凭证，冒用同名的另一条连接编号不同。
pub fn connection_id(secret: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(secret.as_bytes());
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("c-{hex}")
}

/// 自动化是谁写的。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Author {
    Player,
    Companion,
    Plugin { id: String },
    ExternalAgent { name: String },
}

impl Caller {
    /// 前台的伙伴（不是后台的事）。
    pub fn companion() -> Self {
        Self::Companion { background: false }
    }

    pub fn plugin(id: impl Into<String>) -> Self {
        Self::Plugin { id: id.into() }
    }

    pub fn external_agent(name: impl Into<String>) -> Self {
        Self::ExternalAgent {
            name: name.into(),
            connection: None,
        }
    }

    /// 一条连接上的外部 Agent（[`connection_id`]）。
    pub fn external_connection(name: impl Into<String>, connection: impl Into<String>) -> Self {
        Self::ExternalAgent {
            name: name.into(),
            connection: Some(connection.into()),
        }
    }

    /// 经工具服务 / MCP 进来的外部 Agent（[`TOOL_SERVICE`]）。
    pub fn tool_service() -> Self {
        Self::external_agent(TOOL_SERVICE)
    }

    pub fn automation(id: impl Into<String>, author: Author) -> Self {
        Self::Automation {
            id: id.into(),
            author,
        }
    }

    /// 玩家设下的热键直接调工具（[`HOTKEY_AUTOMATION`]）：照玩家写的自动化的规矩。
    pub fn hotkey() -> Self {
        Self::automation(HOTKEY_AUTOMATION, Author::Player)
    }

    pub fn is_player(&self) -> bool {
        matches!(self, Self::Player)
    }

    /// 写日志用的短名字：`player`、`kotone`、`companion`、`automation:<id>`、`plugin:<id>`、`agent:<名字>`。
    pub fn label(&self) -> String {
        match self {
            Self::Player => "player".into(),
            Self::Kotone => "kotone".into(),
            Self::Companion { background: false } => "companion".into(),
            Self::Companion { background: true } => "companion:background".into(),
            Self::Automation { id, .. } => format!("automation:{id}"),
            Self::Plugin { id } => format!("plugin:{id}"),
            Self::ExternalAgent { name, .. } => format!("agent:{name}"),
        }
    }

    /// 旧执行记录里的 `sessionId`（ADR 057 以前）认成谁：`ui` / `hotkey` / `preview` 是玩家，`event` / `schedule` 是
    /// 地基到点或事件来了启动的，`tool` / `tool-service` 是外部 Agent，别的（她的会话 id、旧提醒导入的）是伙伴。
    pub fn from_legacy_session(session: &str) -> Self {
        match session {
            "ui" | "hotkey" | "preview" => Self::Player,
            "event" | "schedule" => Self::Kotone,
            "tool" | TOOL_SERVICE => Self::tool_service(),
            _ => Self::companion(),
        }
    }

    /// 旧事件里的 `source`（`process`、`lol/client`、`third-party/<插件 id>`……）认成谁：进程那一路是游戏库，
    /// 别的取斜杠前（第三方取斜杠后）的插件 id。
    pub fn from_legacy_source(source: &str) -> Self {
        if let Some(id) = source.strip_prefix("third-party/") {
            return Self::plugin(id);
        }
        match source.split('/').next().unwrap_or("") {
            "" | "process" => Self::plugin(super::capability::GAME_LIBRARY),
            id => Self::plugin(id),
        }
    }
}

impl Author {
    /// 临时程序（没保存成自动化的）是谁发起的，就算谁写的。
    pub fn of(caller: &Caller) -> Self {
        match caller {
            Caller::Player | Caller::Kotone => Self::Player,
            Caller::Companion { .. } => Self::Companion,
            Caller::Automation { author, .. } => author.clone(),
            Caller::Plugin { id } => Self::Plugin { id: id.clone() },
            Caller::ExternalAgent { name, .. } => Self::ExternalAgent { name: name.clone() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn callers_serialize_with_a_kind_tag() {
        assert_eq!(
            serde_json::to_value(Caller::companion()).unwrap(),
            json!({"kind": "companion", "background": false})
        );
        assert_eq!(
            serde_json::to_value(Caller::hotkey()).unwrap(),
            json!({"kind": "automation", "id": "hotkey", "author": {"kind": "player"}})
        );
        assert_eq!(
            serde_json::to_value(Caller::tool_service()).unwrap(),
            json!({"kind": "externalAgent", "name": "tool-service"})
        );
        let back: Caller = serde_json::from_value(json!({"kind": "plugin", "id": "lol"})).unwrap();
        assert_eq!(back, Caller::plugin("lol"));
    }

    #[test]
    fn old_session_ids_and_sources_map_to_callers() {
        assert_eq!(Caller::from_legacy_session("ui"), Caller::Player);
        assert_eq!(Caller::from_legacy_session("hotkey"), Caller::Player);
        assert_eq!(Caller::from_legacy_session("event"), Caller::Kotone);
        assert_eq!(Caller::from_legacy_session("tool"), Caller::tool_service());
        assert_eq!(
            Caller::from_legacy_session("assistant-20261130-1"),
            Caller::companion()
        );
        assert_eq!(
            Caller::from_legacy_source("process"),
            Caller::plugin("game-library")
        );
        assert_eq!(
            Caller::from_legacy_source("lol/live-client"),
            Caller::plugin("lol")
        );
        assert_eq!(
            Caller::from_legacy_source("third-party/zzz-od"),
            Caller::plugin("zzz-od")
        );
    }
}
