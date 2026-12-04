//! 连 OP.GG 官方 MCP 的客户端（第 4 步 8d-1，ADR 068）：以前经本体的 `kotone-mcp`，插件上插件桥以后不能依赖本体，这里直接用官方
//! rmcp（和 kotone-mcp 锁同一个补丁版本，做法照它的 Streamable HTTP 那一半，只留 OP.GG 用得到的）：
//!
//! - 握手用 `initialize`（协议 2025-11-25，`clientInfo` 写 `kotone` 和 Kotone 的版本），之后的调用复用这个会话（`Mcp-Session-Id`）；
//!   会话过期时 rmcp 自己重新握手一次。
//! - HTTP 是 reqwest 0.13，加密用 ring（不引入 aws-lc），`User-Agent` 写 `kotone`，连上最多等 10 秒；不设总超时，握手和每次调用的
//!   超时在这里管（[`ServerConfig`]）。
//! - 出错时分几种（[`McpError`]），说法由 [`super::opgg::describe`] 换成玩家看得懂的；连不上的原因**不带地址**（地址里可能有 Key）。

use std::error::Error as StdError;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest_mcp as reqwest;
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation, ProtocolVersion,
};
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{Peer, RoleClient, ServiceExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 连上（TCP + TLS）最多等多久。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 连哪个服务器、怎么报自己、等多久。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// `http://` 或 `https://` 的地址。
    pub url: String,
    /// 握手（连上 + `initialize`）最多等多久。
    pub startup_timeout: Duration,
    /// 每次调用最多等多久。
    pub tool_timeout: Duration,
    /// `clientInfo` 的名字（也是 `User-Agent`）和版本。
    pub client_name: String,
    pub client_version: String,
}

impl ServerConfig {
    pub fn http(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            startup_timeout: Duration::from_secs(30),
            tool_timeout: Duration::from_secs(60),
            client_name: "kotone".into(),
            client_version: String::new(),
        }
    }

    pub fn startup_timeout(mut self, timeout: Duration) -> Self {
        self.startup_timeout = timeout;
        self
    }

    pub fn tool_timeout(mut self, timeout: Duration) -> Self {
        self.tool_timeout = timeout;
        self
    }

    pub fn client(mut self, name: impl Into<String>, version: impl Into<String>) -> Self {
        self.client_name = name.into();
        self.client_version = version.into();
        self
    }
}

/// 超时发生在哪一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// 连上 + 握手。
    Startup,
    /// 一次调用。
    Request,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpError {
    /// 配置不对（地址不是 http(s)、参数不是 JSON 对象）。
    Config(String),
    /// 连不上（网络、TLS、对方断开……）。
    Connect(String),
    /// HTTP 服务器回了错误的状态码。
    Http(u16),
    /// 等太久了。
    Timeout { stage: Stage, after: Duration },
    /// 连接已经断了（会话没了）。
    Closed,
    /// 服务器回了 JSON-RPC 错误。
    Server { code: i32, message: String },
    /// 服务器回的东西读不懂。
    Protocol(String),
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            McpError::Config(m) => write!(f, "配置不对：{m}"),
            McpError::Connect(m) => write!(f, "连不上：{m}"),
            McpError::Http(status) => write!(f, "返回 {}", status_text(*status)),
            McpError::Timeout { after, .. } => write!(f, "{} 秒没有回应", after.as_secs()),
            McpError::Closed => write!(f, "连接断了"),
            McpError::Server { message, .. } => write!(f, "报错：{message}"),
            McpError::Protocol(m) => write!(f, "回的东西读不懂：{m}"),
        }
    }
}

impl StdError for McpError {}

/// `404` → `404 Not Found`（和 reqwest 的写法一样）。
pub fn status_text(status: u16) -> String {
    reqwest::StatusCode::from_u16(status)
        .map(|s| s.to_string())
        .unwrap_or_else(|_| status.to_string())
}

/// `tools/call` 的结果（协议原样的字段）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallResult {
    /// 内容块（`{"type": "text", "text": …}`、图片……）。
    #[serde(default)]
    pub content: Vec<Value>,
    /// 工具自己说失败了（不是协议错误）。
    #[serde(default)]
    pub is_error: bool,
}

impl ToolCallResult {
    /// 所有文字块接起来（一块一行）。
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// 握手时服务器说的自己（只在手动跑的真调测试里看）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    /// 谈好的协议版本。
    pub protocol_version: String,
}

/// 一个连上的服务器（一个会话）。丢掉时会话跟着结束。
pub struct McpClient {
    peer: Peer<RoleClient>,
    _running: RunningService<RoleClient, ClientConfig>,
    info: ServerInfo,
    tool_timeout: Duration,
}

impl McpClient {
    /// 连上并握手，超过 `startup_timeout` 算失败。
    pub async fn connect(config: &ServerConfig) -> Result<Self, McpError> {
        let transport = transport(&config.url, &config.client_name)?;
        let info = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new(config.client_name.clone(), config.client_version.clone()),
        )
        .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE);
        let running =
            match tokio::time::timeout(config.startup_timeout, info.serve(transport)).await {
                Ok(Ok(running)) => running,
                Ok(Err(error)) => return Err(from_initialize(error)),
                Err(_) => {
                    return Err(McpError::Timeout {
                        stage: Stage::Startup,
                        after: config.startup_timeout,
                    })
                }
            };
        let info = running
            .peer_info()
            .map(|p| ServerInfo {
                name: p
                    .server_info
                    .as_ref()
                    .map(|s| s.name.clone())
                    .unwrap_or_default(),
                version: p
                    .server_info
                    .as_ref()
                    .map(|s| s.version.clone())
                    .unwrap_or_default(),
                protocol_version: p.protocol_version.to_string(),
            })
            .unwrap_or_default();
        Ok(Self {
            peer: running.peer().clone(),
            _running: running,
            info,
            tool_timeout: config.tool_timeout,
        })
    }

    /// 握手时服务器说的自己。
    pub fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    /// 连接还在。
    pub fn is_connected(&self) -> bool {
        !self.peer.is_transport_closed()
    }

    /// 调一个工具。`arguments` 是 JSON 对象或 `null`。
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> Result<ToolCallResult, McpError> {
        let mut params = CallToolRequestParams::new(name.to_string());
        match arguments {
            Value::Null => {}
            Value::Object(map) => params = params.with_arguments(map),
            _ => return Err(McpError::Config("工具的参数要是一个 JSON 对象".into())),
        }
        if !self.is_connected() {
            return Err(McpError::Closed);
        }
        // 超时的时候丢掉这个请求，rmcp 会给服务器发 notifications/cancelled
        let result =
            match tokio::time::timeout(self.tool_timeout, self.peer.call_tool(params)).await {
                Ok(result) => result.map_err(from_service)?,
                Err(_) => {
                    return Err(McpError::Timeout {
                        stage: Stage::Request,
                        after: self.tool_timeout,
                    })
                }
            };
        serde_json::to_value(&result)
            .and_then(serde_json::from_value)
            .map_err(|e| McpError::Protocol(e.to_string()))
    }
}

// 放进 Arc 跨任务共用。
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Arc<McpClient>>();
};

/// Streamable HTTP 传输（地址要是 http:// 或 https://）。
fn transport(
    url: &str,
    user_agent: &str,
) -> Result<StreamableHttpClientTransport<reqwest::Client>, McpError> {
    let lower = url.trim().to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        // 不带地址本身：里面可能有 Key
        return Err(McpError::Config("地址要以 http:// 或 https:// 开头".into()));
    }
    // reqwest 0.13 用进程默认的 rustls 加密提供者：装上 ring（已经装过别的就沿用）。
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .user_agent(user_agent)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|e| McpError::Connect(chain(&e)))?;
    let config = StreamableHttpClientTransportConfig::with_uri(url.trim().to_string());
    Ok(StreamableHttpClientTransport::with_client(client, config))
}

/// 一串错误（含 source 链）接成一句，**不带地址**：reqwest 的错误会写上 “for url (…)”，去掉；别处还提到这个地址的换成只有
/// 协议、主机和端口的写法。
fn chain(error: &(dyn StdError + 'static)) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut urls: Vec<reqwest::Url> = Vec::new();
    let mut current = Some(error);
    while let Some(e) = current {
        if let Some(url) = e
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::url)
        {
            urls.push(url.clone());
        }
        let text = e.to_string();
        if !parts.iter().any(|p| p.contains(&text)) {
            parts.push(text);
        }
        current = e.source();
    }
    let mut out = parts.join("：");
    for url in urls {
        out = out
            .replace(&format!(" for url ({url})"), "")
            .replace(url.as_str(), &url.origin().ascii_serialization());
    }
    out
}

type HttpError = rmcp::transport::streamable_http_client::StreamableHttpError<reqwest::Error>;

/// 传输层的错误：找出 HTTP 状态码，否则当作连不上。
fn from_transport(error: &(dyn StdError + 'static)) -> McpError {
    let mut current: Option<&(dyn StdError + 'static)> = Some(error);
    while let Some(e) = current {
        if let Some(http) = e.downcast_ref::<HttpError>() {
            match http {
                HttpError::HttpStatus(s) => return McpError::Http(s.status),
                HttpError::SessionExpired | HttpError::TransportChannelClosed => {
                    return McpError::Closed
                }
                // reqwest 的错误没挂在 source 链上：直接从它说起（带上“拒绝连接”这类原因）
                HttpError::Client(r) => {
                    return match r.status() {
                        Some(status) => McpError::Http(status.as_u16()),
                        None => McpError::Connect(chain(r)),
                    }
                }
                _ => {}
            }
        }
        if let Some(status) = e.downcast_ref::<reqwest::Error>().and_then(|r| r.status()) {
            return McpError::Http(status.as_u16());
        }
        current = e.source();
    }
    McpError::Connect(chain(error))
}

fn from_service(error: rmcp::ServiceError) -> McpError {
    use rmcp::ServiceError as E;
    match error {
        E::McpError(e) => McpError::Server {
            code: e.code.0,
            message: e.message.into_owned(),
        },
        E::TransportSend(e) => match from_transport(e.error.as_ref()) {
            McpError::Connect(m) if m.is_empty() => McpError::Closed,
            other => other,
        },
        E::TransportClosed => McpError::Closed,
        E::Timeout { timeout } => McpError::Timeout {
            stage: Stage::Request,
            after: timeout,
        },
        other => McpError::Protocol(other.to_string()),
    }
}

fn from_initialize(error: rmcp::service::ClientInitializeError) -> McpError {
    use rmcp::service::ClientInitializeError as E;
    match error {
        E::JsonRpcError(e) => McpError::Server {
            code: e.code.0,
            message: e.message.into_owned(),
        },
        E::TransportError { error, .. } => from_transport(error.error.as_ref()),
        E::ConnectionClosed(_) | E::Cancelled => McpError::Closed,
        other => McpError::Protocol(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words() {
        assert_eq!(status_text(404), "404 Not Found");
        let empty: ToolCallResult = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!empty.is_error && empty.text().is_empty());
        let result: ToolCallResult = serde_json::from_value(serde_json::json!({
            "content": [{"type": "text", "text": "a"}, {"type": "image", "data": "", "mimeType": "image/png"}, {"type": "text", "text": "b"}],
            "isError": true
        }))
        .unwrap();
        assert!(result.is_error);
        assert_eq!(result.text(), "a\nb");
    }

    /// 地址不是 http(s) 时不连；连不上时的原因不带地址（和里面的 Key）。
    #[tokio::test]
    async fn bad_urls_and_unreachable_servers() {
        assert!(matches!(
            McpClient::connect(&ServerConfig::http("ftp://x")).await,
            Err(McpError::Config(_))
        ));
        // 占着一个端口但不 listen：连过去是“拒绝连接”，测试期间别的测试也绑不上它
        let held = tokio::net::TcpSocket::new_v4().unwrap();
        held.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = held.local_addr().unwrap().port();
        let config = ServerConfig::http(format!("http://127.0.0.1:{port}/mcp?token=sk-secret-123"))
            .startup_timeout(Duration::from_secs(10));
        match McpClient::connect(&config).await {
            Err(McpError::Connect(text)) => {
                assert!(
                    !text.contains("sk-secret-123") && !text.contains("/mcp"),
                    "{text}"
                )
            }
            Err(other) => assert!(!other.to_string().contains("sk-secret-123"), "{other}"),
            Ok(_) => panic!("不该连上"),
        }
        drop(held);
    }

    /// 对拍（8d-1）：旧的 `kotone-mcp` 客户端和这里的客户端各连一个同样的测试服务器（rmcp 的服务端，回复走 SSE，和 OP.GG
    /// 一样），同样的几次调用：握手报的自己、请求头、请求数、每次的结果和出错的种类都一样。8d-2b 删 kotone-mcp 时这条一起删
    /// （新的客户端那时已经是唯一的一份，`stats::tests` 的 OP.GG 测试照旧锁住行为）。
    #[tokio::test]
    async fn same_as_the_old_client() {
        use kotone_mcp::testing::{handler, text_reply, TestServer};
        use serde_json::json;

        async fn server() -> TestServer {
            TestServer::start(
                json!([{"name": "lol_get_champion_analysis", "inputSchema": {"type": "object"}}]),
                json!([]),
                handler(|_, args| async move {
                    match args["champion"].as_str() {
                        Some("NOPE") => Ok(json!({"isError": true,
                            "content": [{"type": "text", "text": "no such champion"}]})),
                        Some("BAD") => Err((-32602, "bad".to_string())),
                        Some("SLOW") => {
                            tokio::time::sleep(Duration::from_millis(800)).await;
                            text_reply("slow")
                        }
                        Some(c) => text_reply(&format!("class {c} {{}}")),
                        None => text_reply(""),
                    }
                }),
            )
            .await
        }
        /// 旧的错误换成这里的（种类和内容）。
        fn old_error(e: kotone_mcp::McpError) -> McpError {
            use kotone_mcp::McpError as O;
            match e {
                O::Config(m) | O::Spawn(m) => McpError::Config(m),
                O::Connect(m) => McpError::Connect(m),
                O::Http(s) => McpError::Http(s),
                O::Timeout { stage, after } => McpError::Timeout {
                    stage: match stage {
                        kotone_mcp::Stage::Startup => Stage::Startup,
                        kotone_mcp::Stage::Request => Stage::Request,
                    },
                    after,
                },
                O::Closed => McpError::Closed,
                O::Server { code, message } => McpError::Server { code, message },
                O::Protocol(m) => McpError::Protocol(m),
            }
        }
        let calls = [
            json!({"champion": "IRELIA", "client_app": "kotone/0.2.0"}),
            json!({"champion": "NOPE"}),
            json!({"champion": "BAD"}),
            json!({}),
            json!(null),
            json!([1]),
            json!({"champion": "SLOW"}),
            json!({"champion": "AHRI"}),
        ];
        let timeout = Duration::from_millis(400);

        let old_server = server().await;
        let old_config = kotone_mcp::ServerConfig::http(old_server.url())
            .client("kotone", "0.2.0")
            .startup_timeout(Duration::from_secs(15))
            .tool_timeout(timeout);
        let old = kotone_mcp::McpClient::connect(&old_config).await.unwrap();
        let mut old_results = Vec::new();
        for args in &calls {
            old_results.push(
                old.call_tool("lol_get_champion_analysis", args.clone())
                    .await
                    .map(|r| (r.text(), r.is_error))
                    .map_err(old_error),
            );
        }

        let new_server = server().await;
        let config = ServerConfig::http(new_server.url())
            .client("kotone", "0.2.0")
            .startup_timeout(Duration::from_secs(15))
            .tool_timeout(timeout);
        let new = McpClient::connect(&config).await.unwrap();
        let mut new_results = Vec::new();
        for args in &calls {
            new_results.push(
                new.call_tool("lol_get_champion_analysis", args.clone())
                    .await
                    .map(|r| (r.text(), r.is_error)),
            );
        }

        assert_eq!(new_results, old_results);
        assert_eq!(new_results[0], Ok(("class IRELIA {}".to_string(), false)));
        assert!(matches!(
            new_results[6],
            Err(McpError::Timeout {
                stage: Stage::Request,
                ..
            })
        ));
        assert_eq!(new.server_info().name, old.server_info().name);
        assert_eq!(
            new.server_info().protocol_version,
            old.server_info().protocol_version
        );
        assert!(new.is_connected() && old.is_connected());

        let (a, b) = (old_server.log(), new_server.log());
        assert_eq!(b.initializes, a.initializes);
        assert_eq!(b.initialize, a.initialize, "握手报的自己一样");
        assert_eq!(b.user_agent, a.user_agent);
        assert_eq!(b.custom_headers, a.custom_headers);
        assert_eq!(b.calls, a.calls);
        assert_eq!(
            (b.posts, b.posts_with_session, b.gets, b.deletes),
            (a.posts, a.posts_with_session, a.gets, a.deletes)
        );

        // 服务器没了：两边都出错，而且都是要重新连的那种（具体是“连不上”还是“超时”看连接池里那条连接还在不在，Windows 上
        // 连一个没人听的端口要重试约 2 秒，会撞上这里 0.4 秒的超时，两边都可能，不比种类）
        drop(old_server);
        drop(new_server);
        let old_gone = old
            .call_tool("lol_get_champion_analysis", json!({"champion": "ZED"}))
            .await
            .map(|r| r.text())
            .map_err(old_error);
        let new_gone = new
            .call_tool("lol_get_champion_analysis", json!({"champion": "ZED"}))
            .await
            .map(|r| r.text());
        let (new_gone, old_gone) = (new_gone.unwrap_err(), old_gone.unwrap_err());
        for gone in [&new_gone, &old_gone] {
            assert!(
                matches!(
                    gone,
                    McpError::Connect(_) | McpError::Timeout { .. } | McpError::Closed
                ),
                "{new_gone:?} / {old_gone:?}"
            );
            assert!(super::super::opgg::should_reconnect(gone));
            // 玩家看到的说法：连不上 OP.GG，不带地址的路径（最多只有协议、主机和端口）
            let said = super::super::opgg::describe(gone);
            assert!(said.starts_with("连不上 OP.GG"), "{said}");
            assert!(!said.contains("/mcp"), "{said}");
        }
    }
}
