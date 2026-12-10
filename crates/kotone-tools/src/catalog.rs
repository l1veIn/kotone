//! 能力目录 → 工具服务的工具列表（ADR 058 第 3 期：这里只剩“从目录生成列表”，手写的定义在各自登记的地方——工具服务自己
//! 实现的在 [`crate::service_tools`]，交给宿主的在地基的目录里 [`kotone_core::catalog::host`]，按 `owner` 分文件）。`system.capabilities` 的 `tools`、能不能调、交不
//! 交给宿主都照目录：[`listed`]、[`service_spec`]、[`hosted`]。每条带 `effect`（影响分级），MCP 照它给 annotations。

use kotone_core::catalog::{Capability, CapabilityCatalog, Exit, Route};
use serde_json::{json, Value};

use crate::limits::ServiceLimits;

pub use crate::service_tools::{
    artifact_schema, capabilities_schema, event_read_description, status_schema, window_schema,
    TOOL_AGENT_REQUESTS, TOOL_AGENT_REQUEST_CLAIM, TOOL_APP_QUIT, TOOL_APP_STATUS,
    TOOL_ARTIFACT_GET, TOOL_ARTIFACT_RELEASE, TOOL_ASSISTANT_SUBMIT, TOOL_CARD,
    TOOL_CHAT_TRACK_INGEST, TOOL_CHAT_TRACK_READ, TOOL_CHAT_TRACK_RESET, TOOL_DANMAKU,
    TOOL_EVENT_READ, TOOL_HEARING_LOAD, TOOL_HEARING_STATUS, TOOL_HEARING_UNLOAD, TOOL_IMAGE_CROP,
    TOOL_IMAGE_PREPROCESS, TOOL_OCR_BACKENDS, TOOL_OCR_RECOGNIZE, TOOL_OVERLAY_CLEAR,
    TOOL_OVERLAY_DRAW, TOOL_OVERLAY_LIST, TOOL_SAY, TOOL_SCREEN_CAPTURE, TOOL_SYSTEM_CAPABILITIES,
    TOOL_SYSTEM_STATUS, TOOL_WINDOW_ACTIVE, TOOL_WINDOW_LIST,
};
pub use kotone_core::catalog::host::*;

/// 工具服务的能力（目录里的这一块，ADR 058）：服务自己实现的在前，交给桌面宿主的在后。
pub fn capabilities(limits: &ServiceLimits) -> Vec<Capability> {
    let mut caps = crate::service_tools::base_capabilities(limits);
    caps.extend(host_capabilities());
    caps
}

/// 没有桌面外壳合成的目录时（独立跑的工具服务、命令行测试、假宿主）用的目录：工具服务的能力，加地基的
/// `kotone.state` 和读共享世界状态表的 `state.get` / `state.schema`（[`kotone_core::catalog::state`]，ADR 075）。
pub fn default_catalog(limits: &ServiceLimits) -> CapabilityCatalog {
    let mut caps = capabilities(limits);
    caps.extend(kotone_core::catalog::state::capabilities());
    CapabilityCatalog::new(caps).expect("工具服务的能力名字不重复")
}

/// 独立跑的工具服务列出的全部工具名（[`default_catalog`] 里给外部 Agent 的；顺序即 capabilities 中的顺序）。
pub fn implemented_tools() -> Vec<String> {
    listed(&default_catalog(&ServiceLimits::default()))
        .map(|c| c.name.clone())
        .collect()
}

/// 目录里给外部 Agent 的，按 capabilities 的顺序：服务自己的和交给宿主的在前，本体用 ToolSpec 登记的在后（插件的
/// 由宿主另外接在最后，[`crate::host::AppHost::plugin_tools`]）。
pub fn listed(catalog: &CapabilityCatalog) -> impl Iterator<Item = &Capability> {
    let served =
        |c: &&Capability| matches!(c.route, Route::ToolService | Route::Host | Route::Output);
    catalog
        .for_exit(Exit::External)
        .filter(served)
        .chain(catalog.for_exit(Exit::External).filter(move |c| !served(c)))
}

/// 经工具服务交给桌面宿主执行（`AppHost::invoke`）：交给宿主的配置类工具、本体用 ToolSpec 登记的。
pub fn hosted(capability: &Capability) -> bool {
    matches!(capability.route, Route::Host | Route::Body)
}

/// 平台/后端就绪情况，决定窗口与捕获工具的 `ready` 字段。
#[derive(Debug, Clone)]
pub struct Readiness {
    pub windows_ready: bool,
    pub capture_ready: bool,
    pub reason: Option<String>,
    /// 最近一次检查中至少一个 OCR 后端就绪。
    pub ocr_ready: bool,
    pub ocr_reason: Option<String>,
    /// 宿主实现配置类工具（目录里交给宿主执行的，[`hosted`]）。
    pub host_tools_ready: bool,
}

/// 这条能力现在就绪没有（窗口、截屏、OCR 看平台和后端；交给宿主的看有没有桌面宿主）。
fn ready(capability: &Capability, readiness: &Readiness) -> (bool, Option<String>) {
    match capability.name.as_str() {
        TOOL_WINDOW_LIST | TOOL_WINDOW_ACTIVE => {
            (readiness.windows_ready, readiness.reason.clone())
        }
        TOOL_SCREEN_CAPTURE => (readiness.capture_ready, readiness.reason.clone()),
        TOOL_OCR_RECOGNIZE => (readiness.ocr_ready, readiness.ocr_reason.clone()),
        _ if capability.route == Route::Host => (
            readiness.host_tools_ready,
            Some("需要 Kotone 桌面宿主（本实例只提供基础工具）".to_string()),
        ),
        _ => (true, None),
    }
}

/// capabilities 里的一条（`tools` 数组的项）。本体用 ToolSpec 登记的（带 `_meta`）另有 `untrustedResult` 和 `_meta`，
/// 和插件的工具一样（`kotone_core::catalog::tool::ToolSpec::body_service_spec`）。
pub fn service_spec(capability: &Capability, readiness: &Readiness) -> Value {
    let (ready, reason) = ready(capability, readiness);
    let mut spec = json!({
        "name": capability.name,
        "version": 1,
        "status": "implemented",
        "description": capability.description,
        "sideEffects": capability.side_effects,
        "dataEgress": capability.data_egress,
        // 影响分级（ADR 058）：只读 / 动本机 / 动游戏 / 对外；MCP 照它给 annotations（readOnlyHint……）
        "effect": capability.effect.as_str(),
        "ready": ready,
        "notReadyReason": if ready { Value::Null } else { json!(reason) },
        "inputSchema": capability.input,
        "outputSchema": capability.output.clone().unwrap_or_else(|| json!({"type": "object"})),
    });
    if let Some(meta) = &capability.meta {
        spec["untrustedResult"] = json!(capability.untrusted);
        spec["_meta"] = meta.clone();
    }
    spec
}

/// 生成 capabilities 中的 `tools` 数组（插件的由服务另外接在后面）：目录里给外部 Agent 的（[`listed`]）。
pub fn tool_specs(catalog: &CapabilityCatalog, readiness: &Readiness) -> Vec<Value> {
    listed(catalog)
        .map(|c| service_spec(c, readiness))
        .collect()
}
