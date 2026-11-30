//! 桌面宿主端口：工具服务经此调用应用级能力（运行时启停、退出、交付回复、助手提交），
//! 本 crate 不依赖 Tauri。桌面端注入真实实现；测试使用 [`FakeAppHost`]（test-support）。
//!
//! 方法在工具服务的工作线程中被调用：同步方法必须快速返回；返回 future 的方法由服务
//! 在当前 tokio 运行时上等待，并与调用期限、服务关闭一起竞争（取消即丢弃 future，
//! 实现必须保证丢弃时停止原生工作，例如停止播报）。

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

/// 委托给宿主的配置类工具（[`AppHost::invoke`]）的错误：区分参数错误、忙与执行失败，
/// 服务据此映射为 `INVALID_ARGUMENTS` / `BUSY` / `HOST_ACTION_FAILED`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    InvalidArguments(String),
    Busy(String),
    Failed(String),
    /// 只有玩家能改的（ADR 059：权限表里的规则，例如游戏配置里的两个开关）：服务映射为 `PERMISSION_DENIED`（`player-only`）。
    PlayerOnly(String),
}

impl From<String> for HostError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

pub type HostInvokeFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, HostError>> + Send + 'a>>;

/// 回复交付方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyOutput {
    Speech,
    Danmaku,
}

impl ReplyOutput {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "speech" => Some(Self::Speech),
            "danmaku" => Some(Self::Danmaku),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Speech => "speech",
            Self::Danmaku => "danmaku",
        }
    }
}

pub trait AppHost: Send + Sync {
    /// 应用信息（版本、启动方式、助手请求去向等），不含凭证。
    fn app_info(&self) -> Value;
    /// “听”的完整状态（就绪、本地模型相位、是否要重新加载、引擎/模型；ADR 056）。
    fn hearing_status(&self) -> Value;
    /// 加载本地识别模型（在线识别：就绪返回状态，没就绪返回原因）。
    fn hearing_load(&self) -> HostFuture<'_, Value>;
    /// 卸下本地识别模型（在线识别没有这一步，宿主拒绝）。
    fn hearing_unload(&self) -> HostFuture<'_, Value>;
    /// 安排应用退出（应在本次响应送出后进行）。
    fn request_quit(&self) -> Result<(), String>;
    /// 向用户交付一段文字（播报 / 弹幕），完成后返回回执；future 被丢弃时必须停止交付。
    fn deliver(&self, text: String, outputs: Vec<ReplyOutput>) -> HostFuture<'_, Value>;
    /// 能否交付回复（没有桌面宿主时为 false，`say` 直接报错而不是先受理）。
    fn can_deliver(&self) -> bool {
        true
    }
    /// 等同于用户在助手文字入口提交（按 `assistant.route` 规划提醒或转交 Agent）。
    fn assistant_submit(&self, text: String) -> HostFuture<'_, Value>;
    /// 宿主是否实现配置类工具（目录里交给宿主执行的，[`crate::catalog::hosted`]）；决定这些工具的 `ready`。
    fn supports_invoke(&self) -> bool {
        false
    }
    /// 开着的插件的工具（ADR 038，`kotone_plugin_api::ToolSpec::service_spec` 的样子：带 `plugin`、
    /// `_meta.ui.visibility` / `resourceUri`）。列在 `system.capabilities` 里，调用经 [`Self::invoke`]。
    /// 插件和它要的数据开关都开着时才列。
    fn plugin_tools(&self) -> Vec<Value> {
        Vec::new()
    }
    /// 执行一个配置类工具（设置、模型、连接、profile、热键、系统、历史、诊断……）或插件的工具。
    /// `args` 已保证是 JSON 对象（缺省为空对象），由宿主按工具解析并校验；状态变更与
    /// 设置页走同一实现。长任务（下载）应受理后立即返回，结果经事件发布。
    fn invoke(&self, tool: &str, _args: Value) -> HostInvokeFuture<'_> {
        let message = format!("{NO_HOST}（{tool}）");
        Box::pin(async move { Err(HostError::Failed(message)) })
    }
    /// 同 [`Self::invoke`]，带上这次调用的期限（按 `timeoutMs` 算）：往游戏里按键的工具（发到游戏，ADR 041）
    /// 据此在期限前返回真实的结果，不出现“报超时、其实已经发了”。缺省忽略期限。
    fn invoke_until(
        &self,
        tool: &str,
        args: Value,
        deadline: std::time::Instant,
    ) -> HostInvokeFuture<'_> {
        let _ = deadline;
        self.invoke(tool, args)
    }
    /// 同 [`Self::invoke_until`]，带上谁调的（`caller`：外部 Agent 经 HTTP 来的是 `ExternalAgent`，她、热键、自动化各是自己）：
    /// 给外部 Agent 的那份去掉不给它的（例如 `game.state` 里事件目录标了不给外部 Agent 的事，ADR 057），照调用方判权限
    /// （ADR 059）。缺省不区分。
    fn invoke_from(
        &self,
        tool: &str,
        args: Value,
        deadline: std::time::Instant,
        caller: &kotone_core::catalog::Caller,
    ) -> HostInvokeFuture<'_> {
        let _ = caller;
        self.invoke_until(tool, args, deadline)
    }
    /// 开着的插件做成 MCP App 的页面（ADR 039 D5）：`resources/list` 的项（`uri`、`name`、`mimeType`、
    /// `_meta.ui`，`kotone_plugin_api::Resource::listing` 的样子）。列在 `system.capabilities` 的 `resources` 里。
    fn resources(&self) -> Vec<Value> {
        Vec::new()
    }
    /// 外部 Agent 这一次调用照权限表怎么判（ADR 059 第 2 期，[`crate::permission`]）：宿主带上这一刻的范围（例如 `game.act`
    /// 落在最近看过的那个游戏里）。缺省照存着的权限表、不带范围。
    fn permission(
        &self,
        caller: &kotone_core::catalog::Caller,
        request: &kotone_core::permissions::Request,
    ) -> kotone_core::permissions::Decision {
        kotone_core::permissions::store::table().decide(caller, request, None)
    }
    /// 这次调用碰了只有玩家能改的（ADR 059：例如游戏配置里的两个开关）：返回原因，工具服务在问玩家之前就拒
    /// （`PERMISSION_DENIED`，`player-only`）。宿主执行时还会再查一次。缺省没有。
    fn player_only(
        &self,
        caller: &kotone_core::catalog::Caller,
        tool: &str,
        args: &Value,
    ) -> Option<String> {
        let _ = (caller, tool, args);
        None
    }
    /// 问玩家（伙伴那张确认卡片，写明哪个外部 Agent、要做什么、参数）。工具服务在外面套 60 秒，future 被丢弃时宿主要收起
    /// 卡片。缺省没有人能问（按没回答算）。
    fn ask_player(&self, ask: crate::permission::PlayerAsk) -> crate::permission::AskFuture<'_> {
        let _ = ask;
        Box::pin(async { crate::permission::AskAnswer::NobodyToAsk })
    }
    /// 读一个 MCP App 资源：`resources/read` 结果里 `contents` 的一项（`Resource::content`）。
    /// 没有这个资源（或插件 / 数据开关关着）返回 [`HostError::InvalidArguments`]，服务映射为 `RESOURCE_NOT_FOUND`。
    fn read_resource(&self, uri: &str) -> HostInvokeFuture<'_> {
        let message = format!("没有资源 {uri}");
        Box::pin(async move { Err(HostError::InvalidArguments(message)) })
    }
}

/// 没有桌面宿主时（例如纯 CLI 测试）：应用级工具明确不可用。
pub struct NoAppHost;

pub(crate) const NO_HOST: &str = "本实例没有桌面宿主，应用级工具不可用";

impl AppHost for NoAppHost {
    fn app_info(&self) -> Value {
        serde_json::json!({"host": "none"})
    }
    fn hearing_status(&self) -> Value {
        serde_json::json!({"phase": "unknown"})
    }
    fn hearing_load(&self) -> HostFuture<'_, Value> {
        Box::pin(async { Err(NO_HOST.to_string()) })
    }
    fn hearing_unload(&self) -> HostFuture<'_, Value> {
        Box::pin(async { Err(NO_HOST.to_string()) })
    }
    fn request_quit(&self) -> Result<(), String> {
        Err(NO_HOST.into())
    }
    fn deliver(&self, _text: String, _outputs: Vec<ReplyOutput>) -> HostFuture<'_, Value> {
        Box::pin(async { Err(NO_HOST.to_string()) })
    }
    fn can_deliver(&self) -> bool {
        false
    }
    fn assistant_submit(&self, _text: String) -> HostFuture<'_, Value> {
        Box::pin(async { Err(NO_HOST.to_string()) })
    }
    /// 没有桌面宿主：没有玩家可问，应用级的事本来就做不了（`HOST_ACTION_FAILED`），工具服务自己的只读窗口、截屏、识别照常。
    /// 只在测试和独立的工具服务里用，Kotone 本体总有桌面宿主。
    fn permission(
        &self,
        _caller: &kotone_core::catalog::Caller,
        _request: &kotone_core::permissions::Request,
    ) -> kotone_core::permissions::Decision {
        kotone_core::permissions::Decision::Allow
    }
}
