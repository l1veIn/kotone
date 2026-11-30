//! 客户端：通过描述文件直接连接已在运行的桌面实例（不启动 kotone.exe、不启动 ASR）。

use std::path::Path;
use std::time::Duration;

use reqwest::StatusCode;

use kotone_core::tools::ToolHost;

use crate::discovery::{self, Descriptor, DiscoveryError};
use crate::protocol::{
    Envelope, ErrorCode, ToolCallRequest, ToolError, INSTANCE_HEADER, PATH_CAPABILITIES,
    PATH_STATUS, PATH_TOOLS_CALL,
};

/// 客户端接受的最大响应体（服务端 PNG 已受像素上限约束，这里再设一道上限）。
const MAX_RESPONSE_BYTES: usize = 160 * 1024 * 1024;
/// 读取类请求的固定期限。
const GET_TIMEOUT: Duration = Duration::from_secs(10);
/// 工具调用：服务端期限之外留给传输大响应的余量。
const CALL_TRANSPORT_MARGIN: Duration = Duration::from_secs(15);
/// 工具调用：Kotone 问玩家最多等这么久（`ServiceLimits::permission_ask_timeout`）。
const PERMISSION_ASK_MARGIN: Duration = Duration::from_secs(60);

pub struct ToolClient {
    descriptor: Descriptor,
    base_url: String,
    http: reqwest::Client,
    /// 报给 Kotone 的名字和这条连接的凭证（ADR 059 第 2 期，[`crate::permission`]）。
    identity: Option<AgentIdentity>,
}

/// 命令行的连接凭证放在这个环境变量里（[`AgentIdentity::from_env`]）。
pub const CONNECTION_ENV: &str = "KOTONE_AGENT_CONNECTION";
/// 命令行报的名字（[`AgentIdentity::from_env`]）。
pub const NAME_ENV: &str = "KOTONE_AGENT_NAME";

/// 外部 Agent 的一条连接：它的名字（MCP `clientInfo.name`），和这条连接的随机凭证（一个进程生成一次，不写盘）。Kotone 的
/// “完全信任”“这次连接都允许”认的是凭证，不是名字。
#[derive(Clone, PartialEq, Eq)]
pub struct AgentIdentity {
    pub name: Option<String>,
    secret: String,
    /// 凭证是记着、下次还会用的（环境变量给的）：玩家给的完全信任才写盘。
    kept: bool,
}

impl AgentIdentity {
    /// 新的一条连接（随机凭证）。
    pub fn new(name: Option<String>) -> Self {
        Self {
            name,
            secret: crate::ids::SecretToken::generate().expose().to_string(),
            kept: false,
        }
    }

    /// 命令行用：环境变量 [`CONNECTION_ENV`] 里给了连接凭证（至少 32 个字），一次一次的 `tools call` 就算同一条连接
    /// （“这次连接都允许”、玩家设的完全信任跨调用有效）；名字取 [`NAME_ENV`]。没给就是 None（每次调用一条新连接）。
    pub fn from_env() -> Option<Self> {
        let secret = std::env::var(CONNECTION_ENV).ok()?;
        let secret = secret.trim();
        (secret.len() >= crate::permission::MIN_CONNECTION_SECRET).then(|| Self {
            name: std::env::var(NAME_ENV)
                .ok()
                .filter(|n| !n.trim().is_empty()),
            secret: secret.to_string(),
            kept: true,
        })
    }

    /// 这条连接在 Kotone 里的编号（权限页上看到的那个）。
    pub fn connection_id(&self) -> String {
        kotone_core::catalog::connection_id(&self.secret)
    }
}

impl std::fmt::Debug for AgentIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentIdentity")
            .field("name", &self.name)
            .field("connection", &self.connection_id())
            .finish()
    }
}

impl std::fmt::Debug for ToolClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolClient")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

pub fn discovery_error(error: DiscoveryError) -> ToolError {
    let code = match &error {
        DiscoveryError::NotRunning { .. } => ErrorCode::ServiceNotRunning,
        DiscoveryError::Insecure(_) => ErrorCode::DescriptorInsecure,
        DiscoveryError::Invalid(_) | DiscoveryError::Io(_) => ErrorCode::DescriptorInvalid,
        DiscoveryError::ProtocolMismatch { .. } => ErrorCode::UnsupportedProtocolVersion,
        DiscoveryError::Stale(_) | DiscoveryError::AlreadyPublished { .. } => {
            ErrorCode::StaleDescriptor
        }
    };
    ToolError::new(code, error.to_string())
}

impl ToolClient {
    /// 从运行目录发现实例并校验描述文件。
    pub fn discover(dir: &Path, host: &dyn ToolHost) -> Result<Self, ToolError> {
        let descriptor = discovery::load_for_client(dir, host).map_err(discovery_error)?;
        Self::from_descriptor(descriptor)
    }

    pub fn from_descriptor(descriptor: Descriptor) -> Result<Self, ToolError> {
        let addr = descriptor.socket_addr().map_err(discovery_error)?;
        let http = reqwest::Client::builder()
            // loopback 请求绝不能经由系统/环境代理转发凭证
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| ToolError::new(ErrorCode::TransportError, e.to_string()))?;
        Ok(Self {
            base_url: format!("http://{addr}"),
            descriptor,
            http,
            identity: None,
        })
    }

    /// 带上外部 Agent 的名字和这条连接的凭证调工具（`kotone.exe mcp` 一个进程一条连接）。
    pub fn with_identity(mut self, identity: AgentIdentity) -> Self {
        self.identity = Some(identity);
        self
    }

    pub fn instance_id(&self) -> &str {
        &self.descriptor.instance_id
    }

    pub fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    pub async fn capabilities(&self) -> Result<Envelope, ToolError> {
        self.send(self.http.get(self.url(PATH_CAPABILITIES)), GET_TIMEOUT)
            .await
    }

    pub async fn status(&self) -> Result<Envelope, ToolError> {
        self.send(self.http.get(self.url(PATH_STATUS)), GET_TIMEOUT)
            .await
    }

    pub async fn call(&self, request: &ToolCallRequest) -> Result<Envelope, ToolError> {
        let server_budget = Duration::from_millis(request.timeout_ms.unwrap_or(30_000));
        let mut builder = self.http.post(self.url(PATH_TOOLS_CALL)).json(request);
        if let Some(identity) = &self.identity {
            builder = builder.header(crate::permission::CONNECTION_HEADER, &identity.secret);
            if identity.kept {
                builder = builder.header(crate::permission::KEPT_HEADER, "1");
            }
            if let Some(name) = &identity.name {
                builder = builder.header(
                    crate::permission::AGENT_HEADER,
                    crate::permission::encode_name(name),
                );
            }
        }
        // 有影响的事 Kotone 会先问玩家（最多等 60 秒，ADR 059），等的时间不算在服务端期限里
        self.send(
            builder,
            server_budget + CALL_TRANSPORT_MARGIN + PERMISSION_ASK_MARGIN,
        )
        .await
    }

    /// `GET /v1/events` 长轮询。`query` 为已编码的查询串（不含 `?`）；`wait_ms` 用于计算客户端超时。
    pub async fn events(&self, query: &str, wait_ms: u64) -> Result<Envelope, ToolError> {
        let url = if query.is_empty() {
            self.url(crate::protocol::PATH_EVENTS)
        } else {
            format!("{}?{query}", self.url(crate::protocol::PATH_EVENTS))
        };
        self.send(
            self.http.get(url),
            Duration::from_millis(wait_ms) + CALL_TRANSPORT_MARGIN,
        )
        .await
    }

    /// `GET /v1/resources/read?uri=…`：读一个 MCP App 资源（结果 `{contents: [...]}`，ADR 039 D5）。
    pub async fn read_resource(&self, uri: &str) -> Result<Envelope, ToolError> {
        let url = format!(
            "{}?uri={}",
            self.url(crate::protocol::PATH_RESOURCES_READ),
            encode_query(uri)
        );
        self.send(self.http.get(url), GET_TIMEOUT).await
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    async fn send(
        &self,
        builder: reqwest::RequestBuilder,
        timeout: Duration,
    ) -> Result<Envelope, ToolError> {
        let response = builder
            .bearer_auth(&self.descriptor.token)
            .timeout(timeout)
            .send()
            .await
            .map_err(transport_error)?;
        let status = response.status();
        let header_instance = response
            .headers()
            .get(INSTANCE_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        if header_instance.as_deref() != Some(self.descriptor.instance_id.as_str()) {
            return Err(ToolError::new(
                ErrorCode::InstanceMismatch,
                "响应来自另一个实例或非 Kotone 进程；描述文件可能已过期",
            ));
        }
        let mut response = response;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(ToolError::new(
                    ErrorCode::ResponseInvalid,
                    "响应体超过客户端上限",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        let envelope: Envelope = serde_json::from_slice(&body).map_err(|e| {
            ToolError::new(
                ErrorCode::ResponseInvalid,
                format!("响应不是有效信封（HTTP {status}）: {e}"),
            )
        })?;
        if envelope.instance_id.as_deref() != Some(self.descriptor.instance_id.as_str()) {
            return Err(ToolError::new(
                ErrorCode::InstanceMismatch,
                "信封 instanceId 与描述文件不一致",
            ));
        }
        if status == StatusCode::UNAUTHORIZED {
            // 同一实例拒绝凭证：描述文件被替换过或已损坏
            return Err(ToolError::new(
                ErrorCode::StaleDescriptor,
                "实例拒绝了描述文件中的会话凭证；请重启桌面端后重试",
            ));
        }
        Ok(envelope)
    }
}

/// 查询串里的一个值：字母数字和 `-_.~` 以外的字节都写成 `%XX`。
fn encode_query(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn transport_error(error: reqwest::Error) -> ToolError {
    if error.is_connect() {
        ToolError::new(
            ErrorCode::ServiceUnreachable,
            "描述文件存在但无法连接服务（桌面端可能已退出或崩溃）",
        )
    } else if error.is_timeout() {
        ToolError::new(ErrorCode::Timeout, "等待工具服务响应超时")
    } else {
        ToolError::new(ErrorCode::TransportError, format!("传输失败: {error}"))
    }
}
