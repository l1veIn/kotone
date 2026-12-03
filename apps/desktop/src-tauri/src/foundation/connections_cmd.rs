//! 连接命令：预设、增删连接。（以前还有文字处理的 `list_post_processors` / `test_post_processing`：ADR 070 第 1 期文字处理搬进
//! 语音输入插件，换成插件的 `voice-input.status` / `voice-input.try`）

use crate::*;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionPresetInfo {
    id: String,
    display_name: String,
    /// `recommended` / `china` / `global` / `aggregator` / `custom`
    group: String,
    description: String,
    default_base_url: String,
    default_model: String,
    models: Vec<String>,
    api_key_url: Option<String>,
}

#[tauri::command]
pub(crate) fn list_connection_presets() -> Vec<ConnectionPresetInfo> {
    kotone_core::connection::CONNECTION_PRESETS
        .iter()
        .map(|preset| ConnectionPresetInfo {
            id: preset.id.into(),
            display_name: preset.display_name.into(),
            group: preset.group.into(),
            description: preset.description.into(),
            default_base_url: preset.default_base_url.into(),
            default_model: preset.default_model.into(),
            models: preset.models.iter().map(|m| m.to_string()).collect(),
            api_key_url: preset.api_key_url.map(str::to_string),
        })
        .collect()
}

#[tauri::command]
pub(crate) fn list_connections(
    state: tauri::State<SharedState>,
) -> Result<Vec<kotone_ai::connections::ConnectionInfo>, String> {
    let settings = state.settings.read().unwrap();
    kotone_ai::connections::list_connection_info(&settings, state.secrets.as_ref())
}

/// 存一条连接（和 Key）。在线识别有没有 Key 跟着变（ADR 056：有 Key 就就绪），推送“听”的状态。
#[tauri::command]
pub(crate) fn upsert_connection(
    app: AppHandle,
    state: tauri::State<SharedState>,
    connection: Connection,
    api_key: Option<String>,
) -> Result<Settings, String> {
    let saved = kotone_ai::connections::upsert_connection(
        &state.settings_repository,
        state.secrets.as_ref(),
        connection,
        api_key,
    )?;
    super::hearing::snapshot_and_emit(&app, None);
    Ok(saved)
}

/// 删一条连接（和 Key）；同上推送“听”的状态。
#[tauri::command]
pub(crate) fn delete_connection(
    app: AppHandle,
    state: tauri::State<SharedState>,
    id: String,
) -> Result<Settings, String> {
    let saved = kotone_ai::connections::delete_connection(
        &state.settings_repository,
        state.secrets.as_ref(),
        &id,
    )?;
    super::hearing::snapshot_and_emit(&app, None);
    Ok(saved)
}
