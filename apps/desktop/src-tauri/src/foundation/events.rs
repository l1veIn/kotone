//! 核心事件转发到界面（TauriEmitter）：状态、提示音、过程记录。

use super::voice_timing;
use crate::companion::{assistant, speech_screen};
use crate::*;

/// 生产事件出口：转发为 Tauri 事件；联动 Esc 取消键注册、她的气泡。
/// （语音输入的输入条和它的显隐规则跟着语音输入删了，ADR 056 第 2 期。）
pub(crate) struct TauriEmitter {
    pub(crate) app: AppHandle,
}

/// 琴音的录音会话开始 / 判停（ADR 029）：开口时截屏、语音识别费用先扣住等交给对话、计时。
fn on_companion_state(app: &AppHandle, payload: &serde_json::Value) {
    match payload.get("state").and_then(|s| s.as_str()).unwrap_or("") {
        "listening" => {
            kotone_core::usage::hold_asr();
            speech_screen::on_listening(app);
        }
        "transcribing" => voice_timing::speech_ended(),
        _ => {}
    }
}

/// 琴音（角色）的录音会话（ADR 028）：会话都是她的，状态事件带 `purpose: "assistant"`。
fn is_companion_session(payload: &serde_json::Value) -> bool {
    payload.pointer("/payload/purpose").and_then(|v| v.as_str()) == Some("assistant")
}

impl Emitter for TauriEmitter {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        use tauri::Emitter as _;
        let _ = self.app.emit(event, payload.clone());
        // 琴音的语音会话在对话气泡里显示（D10）。
        let companion_session = event == "kotone://state" && is_companion_session(&payload);
        if companion_session {
            on_companion_state(&self.app, &payload);
        }
        match event {
            "kotone://state" => bubble::on_state(&self.app, &payload),
            "kotone://partial" => {
                if let Some(text) = payload.get("text").and_then(|t| t.as_str()) {
                    bubble::on_partial(&self.app, text);
                }
            }
            "kotone://vad-no-speech" => bubble::on_no_speech(&self.app),
            _ => {}
        }
        if event == "kotone://state" {
            let state = payload.get("state").and_then(|s| s.as_str()).unwrap_or("");
            let text_chars = payload
                .pointer("/payload/text")
                .and_then(|v| v.as_str())
                .map(|text| text.chars().count())
                .unwrap_or(0);
            let has_error = payload.pointer("/payload/message").is_some();
            log::log(&format!(
                "state -> {state} text_chars={text_chars} has_error={has_error}"
            ));
            // 会话激活期间临时注册 Esc 全局取消键，回 Idle 即注销。
            if let Some(mgr) = self.app.try_state::<HotkeyManager>() {
                mgr.set_cancel_enabled(&self.app, state != "idle" && !state.is_empty());
            }
        } else if event == "kotone://process" {
            record_process_event(&self.app, &payload);
            maybe_play_feedback_sfx(&self.app, &payload);
        }
    }
}

/// 热键音效反馈：开始监听 → 录制音（soundFeedback.record）；消息注入成功 → 发送音
/// （soundFeedback.send）。两者独立开关/音量/音效选择；solo 逐句续录不重复播录制音。
/// 播放非阻塞、失败只记 stderr，不影响语音链路。
fn maybe_play_feedback_sfx(app: &AppHandle, payload: &serde_json::Value) {
    let Some(activity) = payload.get("activity").and_then(|v| v.as_str()) else {
        return;
    };
    let Some(state) = app.try_state::<SharedState>() else {
        return;
    };
    let sfx = state.settings.read().unwrap().sound_feedback.clone();
    let (item, is_record) = match activity {
        "capture_started" => {
            assistant::silence(app);
            if payload.pointer("/data/resumed").and_then(|v| v.as_bool()) == Some(true) {
                return; // solo 逐句续录：只留发送音
            }
            (sfx.record, true)
        }
        "injection_succeeded" => (sfx.send, false),
        _ => return,
    };
    if !item.enabled || item.volume == 0 {
        return;
    }
    let id = playback::SfxId::from_id(&item.sound_id)
        .unwrap_or_else(|| playback::SfxId::default_for(is_record));
    let gain = (item.volume as f32).clamp(0.0, 100.0) / 100.0;
    playback::play_sfx(id, gain);
}

pub(crate) fn record_process_event(app: &AppHandle, payload: &serde_json::Value) {
    let Some(case_id) = payload.get("caseId").and_then(|v| v.as_str()) else {
        return;
    };
    let Some(activity) = payload.get("activity").and_then(|v| v.as_str()) else {
        return;
    };
    let mut event = process_log::ProcessEvent::new(case_id, activity);
    if let Some(state) = app.try_state::<SharedState>() {
        let settings = state.settings.read().unwrap();
        event.context.engine_id = Some(settings.stt_engine.clone());
        event.context.model_id = Some(model::active_model_from(&settings, &settings.stt_engine));
        event.context.profile_id = settings.active_profile_id.clone();
    }
    event.context.elevated = Some(elevation::is_elevated());
    if let Some(data) = payload.get("data") {
        event.data.outcome = data
            .get("outcome")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        event.data.error_code = data
            .get("errorCode")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        event.data.duration_ms = data.get("durationMs").and_then(|v| v.as_u64());
        event.data.audio_ms = data.get("audioMs").and_then(|v| v.as_u64());
        event.data.text_chars = data.get("textChars").and_then(|v| v.as_u64());
    }
    if let Err(error) = process_log::record(event) {
        log::log(&format!("process event write failed: {error}"));
    }
}
