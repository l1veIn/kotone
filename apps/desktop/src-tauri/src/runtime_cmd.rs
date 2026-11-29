//! 语音输入的会话命令：确认发送、取消、试说。
//! “听”的状态、加载 / 卸下在 `foundation/hearing/commands.rs`（ADR 056）；试说、确认发送第 2 期跟着语音输入删掉。

use super::*;

/// Preview 状态下确认发送（ADR-006：预览只读，始终发送预览文本）
#[tauri::command]
pub(crate) async fn confirm_send(state: tauri::State<'_, SharedState>) -> Result<(), String> {
    state.orchestrator.confirm_send().await
}

/// 取消当前会话（悬浮窗取消按钮 / 调试）
#[tauri::command]
pub(crate) async fn cancel_session(state: tauri::State<'_, SharedState>) -> Result<(), String> {
    state.orchestrator.cancel().await;
    Ok(())
}

#[tauri::command]
pub(crate) async fn voice_input_trial_begin(app: AppHandle) -> Result<String, String> {
    if !crate::foundation::hearing::ready(&app) {
        return Err("请先启动语音识别".into());
    }
    app.state::<SharedState>()
        .orchestrator
        .begin_voice_trial()
        .await
}

#[tauri::command]
pub(crate) async fn voice_input_trial_finish(
    state: tauri::State<'_, SharedState>,
    session_id: String,
) -> Result<String, String> {
    state.orchestrator.finish_voice_trial(&session_id).await
}

#[tauri::command]
pub(crate) async fn voice_input_trial_cancel(
    state: tauri::State<'_, SharedState>,
    session_id: String,
) -> Result<(), String> {
    state.orchestrator.cancel_voice_trial(&session_id).await;
    Ok(())
}
