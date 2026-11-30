//! “听”的 Tauri 命令（ADR 056）：状态、加载 / 卸下本地模型。
//! 原来是 `runtime_cmd.rs` 的 `get_runtime_status` / `start_runtime` / `stop_runtime`。

use tauri::AppHandle;

use kotone_stt::hearing::HearingStatus;

/// 全量状态（就绪 + 本地模型相位 + restartNeeded + 当前引擎/模型/模式）
#[tauri::command]
pub(crate) fn hearing_status(app: AppHandle) -> Result<HearingStatus, String> {
    super::current_status(&app, None).ok_or_else(|| "“听”的状态未初始化".to_string())
}

/// 加载本地模型（进度经总线上的 hearing.status 推送）；加载着、换了模型或会话设置时重新加载。
/// 在线识别没有这一步：就绪直接返回状态，没 Key 返回原因。
#[tauri::command]
pub(crate) async fn hearing_load(app: AppHandle) -> Result<HearingStatus, String> {
    super::load(&app).await
}

/// 卸下本地模型：取消会话 → 释放模型内存。没加载时幂等。
#[tauri::command]
pub(crate) async fn hearing_unload(app: AppHandle) -> Result<HearingStatus, String> {
    super::unload(&app).await
}
