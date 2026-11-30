//! 地基·能力目录的外壳这一边（ADR 058 第 1 期）：启动时把每块的能力合成**一份**目录（[`catalog`]），四个出口都从它读——
//! 伙伴的工具清单（`companion::agent` 的 `her_catalog`）、自动化程序里的 `tool()` 和热键（[`super::hotkey_bind::catalog`]）、
//! 外部 Agent 的工具服务（`exits::tool_service`，MCP 和 `kotone-cli tools list` 照它的 `system.capabilities`）。插件桥出口
//! 还没有（ADR 065），目录里 `exits.plugin` 先标上。插件的工具还照原来那条路（开着的插件按开关算，ADR 065 以后也进目录）。
//!
//! 合成的顺序就是登记的顺序：工具服务的（自己实现的、交给宿主的）、地基的 `kotone.state`、伙伴自己的和本体用 ToolSpec 登记的
//! （`kotone_agent::catalog::capabilities`）。各出口按自己的规矩排（她的清单和工具服务的列表都和以前一样）。
//!
//! 这里也是 `kotone.state` 的宿主实现（[`state`]）：现在在玩什么照地基记着的总线上的游戏事件，“听”的那部分照外壳的现状。

use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};
use tauri::AppHandle;

use kotone_core::catalog::{state as now, CapabilityCatalog};

/// 工具服务用的限制：目录里工具服务的那些照它合成，工具服务也照它跑（`exits::tool_service`；对不上工具服务直接报错）。
pub(crate) fn service_limits() -> kotone_tools::ServiceLimits {
    kotone_tools::ServiceLimits::default()
}

/// 进程里那一份目录（第一次用时合成；各块的能力都是编进来的，不读磁盘）。
pub(crate) fn catalog() -> &'static Arc<CapabilityCatalog> {
    static CATALOG: OnceLock<Arc<CapabilityCatalog>> = OnceLock::new();
    CATALOG.get_or_init(|| Arc::new(assemble(&service_limits())))
}

/// 把每块的能力合成一份（名字重复直接报错：每个能力只定义一次）。工具服务那些的参数上下限照 `limits` 写。
pub(crate) fn assemble(limits: &kotone_tools::ServiceLimits) -> CapabilityCatalog {
    let mut caps = kotone_tools::catalog::capabilities(limits);
    caps.push(now::capability());
    caps.extend(kotone_agent::catalog::capabilities());
    CapabilityCatalog::new(caps).expect("能力目录里的名字不重复")
}

/// 开始记“现在在玩什么”（挂到进程里那一条总线上）：启动时调，免得第一次查的时候才开始记、漏掉已经开着的游戏。
pub(crate) fn start() {
    let _ = now::board();
}

/// `kotone.state` 的结果：在玩什么（地基记着的）、听在不在、谁在听（唤醒词在听、哪段对话在听哪个程序）。
pub(crate) fn state(app: &AppHandle) -> Value {
    let mut listening: Vec<Value> = Vec::new();
    if matches!(
        super::hearing::wake::status(app).state,
        super::hearing::wake::WakeState::Listening
    ) {
        listening.push(json!({"by": "wake"}));
    }
    for (session, program) in super::hearing::app_audio::active(app) {
        listening.push(json!({"by": "companion", "session": session, "app": program}));
    }
    let hearing = json!({
        "ready": super::hearing::ready(app),
        "listening": listening,
    });
    now::state(&now::board().playing(), hearing)
}
