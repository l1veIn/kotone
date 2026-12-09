//! 她看游戏聊天、她用的连接（`companion` 就是她：设置里的 `assistant.companion`、发到游戏时的调用方 `Caller::Companion`）。
//!
//! - 就绪检查：她用的 API 连接（[`connection_ready`]）、文字识别模型（地基的 `ocr_engines::ocr_backend`），设置页和工具
//!   `companion.status` 看 [`status`]；
//! - 读聊天挪进了地基的输出（ADR 061 第 4 期：入口 `game_chat.read`，`foundation/output/game_chat_read.rs`；她语音回合
//!   开口时的截图 [`super::speech_screen`] 也用那里的）；
//! - 快捷指令里的“一句话”（[`say`]）交给她，失败的提示（[`tell`]）用默认方式播出；
//! - 测试连接（[`self_check`] / [`check_connection`]）。
//!
//! 以前这里还有一条旧的单次陪玩流程（截图 + 识别 + 一次大模型调用，从提醒 / 帮忙打字 / 回答里选一种，
//! 工具 `companion.ask` / `companion.type`）；呼叫早就都交给她了，ADR 053 把它退掉。

use kotone_core::assistant::CompanionCheck;
use kotone_core::cancel::CancellationToken;
use kotone_core::settings::Settings;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::foundation::ocr_engines::ocr_backend;
use crate::SharedState;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn settings(app: &AppHandle) -> Settings {
    app.state::<SharedState>().settings.read().unwrap().clone()
}

// ---------- 就绪检查 ----------

/// AI 连接是否可用于陪玩：已选、有密钥就行（不再要求能力自检；“测试连接”只是给用户手动确认）。
pub fn connection_ready(
    app: &AppHandle,
    settings: &Settings,
) -> Result<kotone_core::connection::ResolvedConnection, String> {
    let id = settings.companion_connection_id().trim();
    if id.is_empty() {
        return Err("还没有选 API 连接：请在聊天页输入框旁的「她用的模型」里选一个（还没有连接就先在「设置 → API 连接」里添加）".into());
    }
    let connection = app.state::<SharedState>().connections.resolve(id)?;
    if connection
        .api_key
        .as_deref()
        .unwrap_or("")
        .trim()
        .is_empty()
    {
        return Err("这条 API 连接还没有保存 Key，请在「设置 → API 连接」里填写".into());
    }
    Ok(connection)
}

/// 陪玩整体是否可用（工具 `companion.status` 与设置页展示）。
pub fn status(app: &AppHandle) -> Value {
    let s = settings(app);
    let connection = connection_ready(app, &s);
    let (ocr_model, ocr) = match ocr_backend(app, &s) {
        Ok((model, backend)) => {
            let info = backend.info();
            (
                Some(model),
                json!({"ready": info.ready, "reason": info.reason, "backend": info.id, "dataEgress": info.data_egress}),
            )
        }
        Err(reason) => (None, json!({"ready": false, "reason": reason})),
    };
    let ocr_ready = ocr["ready"].as_bool().unwrap_or(false);
    let playing = crate::foundation::output::game_chat_read::playing();
    let reason = connection.as_ref().err().cloned().or_else(|| {
        (!ocr_ready).then(|| {
            ocr["reason"]
                .as_str()
                .unwrap_or("文字识别模型不可用")
                .to_string()
        })
    });
    json!({
        "ready": reason.is_none(),
        "reason": reason,
        "route": s.assistant.route,
        "connectionId": s.companion_connection_id(),
        "check": s.assistant.companion.check,
        "ocr": {"modelId": ocr_model, "state": ocr},
        "autoSend": s.assistant.companion.auto_send,
        // 快捷指令在热键表里（ADR 040 第 3 期）：全部“说一句 / 运行自动化”，形状和以前一样
        "quickMessages": kotone_core::hotkey_custom::quick_messages(&s.hotkeys),
        // 现在在玩的游戏（游戏库的状态）和游戏库里它的聊天区；陪玩说明在她的游戏记忆里（游戏配置 ADR 069 第 4 期删了）
        // 没在玩游戏时 id 是 null（审查 3：“没对上游戏”的占位不当游戏给她）
        "profile": {"id": playing.as_ref().map(|g| g.id.clone()), "chatRegion": playing.and_then(|g| g.chat_region)},
    })
}

// ---------- 快捷指令、提示 ----------

/// 告诉用户一段话（失败提示）：用默认方式，后台进行，不阻塞调用方。
pub(crate) fn tell(app: &AppHandle, text: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = crate::foundation::output::deliver::deliver(
            &app,
            text,
            Vec::new(),
            crate::foundation::output::deliver::By::kotone(),
        )
        .await
        {
            kotone_core::log::log(&format!("companion: 提示未能播出：{error}"));
        }
    });
}

/// 按 key 折叠的瞬时失败提示（例如快捷轮盘连按报错）：取消同 key 尚未播出的前一条待播任务，并带 8s 过期与队列替换键，
/// 避免连按多次把弹幕槽与语音队列堆成几分钟复读机。
pub(crate) fn tell_keyed(app: &AppHandle, key: impl Into<String>, text: String) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static IN_FLIGHT: OnceLock<Mutex<HashMap<String, CancellationToken>>> = OnceLock::new();
    let key = key.into();
    let cancel = CancellationToken::default();
    {
        let mut map = IN_FLIGHT
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = map.insert(key.clone(), cancel.clone()) {
            prev.cancel();
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let res = crate::foundation::output::deliver::deliver_with(
            &app,
            text,
            Vec::new(),
            crate::foundation::output::deliver::By::kotone_keyed(key.clone()),
            cancel.clone(),
        )
        .await;
        if let Err(error) = res {
            if !cancel.is_cancelled() {
                kotone_core::log::log(&format!("companion: 提示未能播出：{error}"));
            }
        }
    });
}

/// 快捷指令（自己加的热键“跟她说一句”，ADR 040 第 3 期）：等于替玩家说了这句话（不经过语音识别），交给她；
/// 按下热键的那一路在 [`crate::foundation::hotkey_run`]。`assistant.route = agent`（转交外部 Agent）时和呼叫一样原文转交。
/// 失败如实播出。
pub fn say(app: &AppHandle, text: String) {
    let route = settings(app).assistant.route;
    if route == kotone_core::assistant::AssistantRoute::Agent {
        if let Err(error) =
            crate::exits::tool_service::submit_user_request(app, &text, "assistant-text")
        {
            tell(app, format!("快捷指令没能转交 Agent：{error}"));
        }
        return;
    }
    // “一句话”交给她（ADR 014 §4）；结果在后台播出。
    if let Err(error) = super::agent::submit_from_assistant(app, text, "quick-command") {
        tell(app, format!("快捷指令没能交出去：{error}"));
        return;
    }
    // 快捷指令 = 替你说一句：选了通话就接通，她答完你可以直接接着说（ADR 033、术语表“通话”）；
    // 说一句就走、录音笔不接通，她答完照常安静（问了一句才再听）
    super::call::start(app);
}

// ---------- 测试连接 ----------

/// 测试琴音当前用的连接能不能连通（一次付费请求），并把结果写进设置（只用于显示）。
pub async fn self_check(app: &AppHandle) -> Result<CompanionCheck, String> {
    let id = settings(app).companion_connection_id().trim().to_string();
    if id.is_empty() {
        return Err("还没有选 API 连接：请在聊天页输入框旁的「她用的模型」里选一个".into());
    }
    check_connection(app, &id).await
}

/// 测试任意一条连接能不能连通（一次付费请求）。只有它正是琴音在用的连接时才写进设置；
/// 其他连接的结果只返回给界面，不改配置。
pub async fn check_connection(app: &AppHandle, id: &str) -> Result<CompanionCheck, String> {
    let id = id.trim().to_string();
    if id.is_empty() {
        return Err("缺少连接 ID".into());
    }
    let connection = app.state::<SharedState>().connections.resolve(&id)?;
    if connection
        .api_key
        .as_deref()
        .unwrap_or("")
        .trim()
        .is_empty()
    {
        return Err("这条连接还没有保存 Key".into());
    }
    let result =
        kotone_ai::connection_check::self_check(&connection, &CancellationToken::default()).await?;
    let check = CompanionCheck {
        connection_id: id,
        base_url: connection.base_url.clone(),
        model: connection.model.clone(),
        passed: result.passed,
        checked_at_ms: now_ms(),
        message: result.message,
    };
    if settings(app).companion_connection_id().trim() != check.connection_id {
        return Ok(check);
    }
    let saved = check.clone();
    app.state::<SharedState>()
        .settings_repository
        .update(move |next| {
            // 自检期间用户可能换了琴音的连接：只在仍是同一条时写入。
            if next.companion_connection_id().trim() == saved.connection_id {
                next.assistant.companion.check = Some(saved);
            }
            Ok(())
        })?;
    crate::foundation::host_tools::notify_settings_changed(app);
    Ok(check)
}

#[tauri::command]
pub async fn companion_self_check(app: AppHandle) -> Result<CompanionCheck, String> {
    self_check(&app).await
}

/// 设置页「API 连接」：单独测某一条连接，不必先设为琴音的连接。
#[tauri::command]
pub async fn connection_self_check(app: AppHandle, id: String) -> Result<CompanionCheck, String> {
    check_connection(&app, &id).await
}

/// 读这条连接在服务商那里的模型列表（不花 token；给模型菜单用）。
/// `supported: false` = 服务商没有列表接口，界面退回预置的模型名。
#[tauri::command]
pub async fn connection_models(app: AppHandle, id: String) -> Result<Value, String> {
    let connection = app.state::<SharedState>().connections.resolve(id.trim())?;
    match kotone_ai::model_listing::list_models(&connection, &CancellationToken::default()).await? {
        kotone_ai::model_listing::Listing::Models(models) => {
            Ok(json!({"supported": true, "models": models}))
        }
        kotone_ai::model_listing::Listing::Unsupported => {
            Ok(json!({"supported": false, "models": []}))
        }
    }
}

#[tauri::command]
pub fn companion_status(app: AppHandle) -> Value {
    status(&app)
}
