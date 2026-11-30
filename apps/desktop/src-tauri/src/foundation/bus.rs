//! 地基·事件总线的外壳这一边（ADR 057）：给 `kotone_core::bus` 装上合成好的事件目录（本体的 + 内置插件和第三方插件
//! 登记的，`game_library::games::event_catalog`；变了才换，[`refresh_catalog`]），以及界面出口（订阅全部，转成 Tauri
//! 事件）。
//!
//! 第 1 期界面出口还发原来的 `kotone://game`（「游戏列表」页收到就刷新）；第 3 期改成一个 `kotone://bus`，听的高频
//! 流（`foundation/events.rs` 的 `TauriEmitter`）也搬到这里。

use std::sync::Arc;

use kotone_core::bus::{self, Event, Filter};
use kotone_core::catalog::Caller;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

/// 界面出口的接收端最多攒几件（跟不上就丢，界面只是刷新）。
const UI_CAPACITY: usize = 256;

/// 界面出口发的 Tauri 事件（第 3 期换成 `kotone://bus`）。
pub const UI_EVENT: &str = "kotone://game";

/// 合成一份事件目录装上（[`bus::set_lookup`]）：发的时候只查这一份，不再每件现读设置、现合成。
///
/// 目录里总线要看的（有没有这种事、主版本、字段、能不能触发、给不给外部 Agent）只跟插件表和插件的清单有关；设置只管
/// “现在为什么不会发生”（`off`），总线不看它，所以设置变了不用换。插件表、第三方插件的清单变了（`remote_plugins` 里
/// 读 `mcp.json`、服务器给了新清单、玩家加 / 删了自己的观察项）时调这里。
pub fn refresh_catalog(app: &AppHandle) {
    let settings = app
        .try_state::<crate::SharedState>()
        .map(|state| state.settings.read().unwrap().clone())
        .unwrap_or_default();
    let catalog = Arc::new(crate::plugins::game_library::games::event_catalog(
        &settings,
    ));
    bus::set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
}

/// 地基和外壳替外部 Agent 报的一件事（`hearing.status`、`automation.finished`、模型下载……，ADR 057 第 2 期以前是直接
/// 发进工具服务的对外事件流）：发到总线上，来源是 Kotone；工具服务的对外事件流从总线上筛（工具服务没开也照发）。
pub fn publish_kotone(kind: &str, data: Value) {
    let mut event = Event::new(kind, Caller::Kotone);
    event.data = data;
    if let Err(e) = bus::publish(event) {
        kotone_core::log::log(&format!("bus: {kind} 没发出去：{e}"));
    }
}

/// 启动时：装上事件目录（插件发事件以前），开界面出口。
pub fn start(app: &AppHandle) {
    refresh_catalog(app);
    let events = bus::subscribe("ui", Filter::all(), UI_CAPACITY);
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-bus-ui".into())
        .spawn(move || {
            while let Some(event) = events.recv() {
                // 第 1 期发给界面的只有游戏中心和插件的事；Kotone 自己报的（工具服务、听、下载……）界面另有各自的
                // `kotone://…`，这里不转（第 3 期整理成 `kotone://bus`）
                if event.source == Caller::Kotone {
                    continue;
                }
                let _ = app.emit(UI_EVENT, &event);
            }
        });
}
