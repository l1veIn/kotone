//! 地基·事件总线的外壳这一边（ADR 057）：
//!
//! - 给 `kotone_core::bus` 装上合成好的事件目录（本体的 + 内置插件和第三方插件登记的，
//!   [`event_catalog`]；变了才换，[`refresh_catalog`]）；
//! - **界面出口**：每件事转成一个 Tauri 事件 [`UI_EVENT`]（`kotone://bus`，载荷就是总线上的事件），界面按 `type`
//!   自己挑（「游戏列表」看游戏的事刷新、“听”的状态看 `hearing.status`、「自动化」看 `automation.*`）。用总线的直接收
//!   （[`Bus::tap`]，发的那一下交给 `app.emit`，不阻塞、不往总线上发）：**一件都不丢**——`hearing.status` 只在变的
//!   时候发、界面只在启动时拉一次，丢了一份“听”的状态就停在旧值上；总线上也没有高频的流（它们走
//!   `kotone://hearing/*`）；
//! - **流程日志**：订阅白名单里的类型（[`PROCESS_LOG_TYPES`]），只记元数据，写进 `diagnostics/events.jsonl`；
//! - **听的流**（[`HearingEmitter`]）：录音状态、边说边出字、音量这些高频的不进总线，照旧直接画到界面，走
//!   `kotone://hearing/*`（`kotone_stt::hearing::streams`）；流程记录改发总线上的 `kotone.process`。

use std::sync::Arc;

use kotone_core::bus::{self, Bus, Event, Filter, Tap};
use kotone_core::catalog::Caller;
use kotone_stt::hearing::streams;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

use super::voice_timing;
use crate::companion::speech_screen;
use crate::*;

/// 界面出口发的 Tauri 事件：表示“发生了一件事”的都是它（以前的 `kotone://game`、`kotone://hearing`……）。
pub const UI_EVENT: &str = "kotone://bus";

/// 流程日志记哪几种（白名单，只记元数据：本地诊断用，ADR 057）。
pub const PROCESS_LOG_TYPES: &[&str] = &["kotone.process"];

/// 流程日志的接收端最多攒几件（丢了无所谓，ADR 057“风险”）。
const PROCESS_LOG_CAPACITY: usize = 256;

/// 合成一份事件目录装上（[`bus::set_lookup`]）：发的时候只查这一份，不再每件现读设置、现合成。
///
/// 目录里总线要看的（有没有这种事、主版本、字段、能不能触发、给不给外部 Agent）只跟插件表和插件的清单有关；设置只管
/// “现在为什么不会发生”（`off`），总线不看它，所以设置变了不用换。插件表、第三方插件的清单变了（`plugins::host::third_party`
/// 里读 `mcp.json`、服务器给了新清单、换成完整走桥）时调这里。
pub fn refresh_catalog(app: &AppHandle) {
    let settings = app
        .try_state::<crate::SharedState>()
        .map(|state| state.settings.read().unwrap().clone())
        .unwrap_or_default();
    let catalog = Arc::new(event_catalog(&settings));
    bus::set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
}

/// 合并后的事件目录（ADR 036 D4、D5：一处合并）：本体的（`game.*` 0.2.0 起不再发生、标着为什么，ADR 069 第 4 期），加上每个
/// 插件 `[[events]]` 登记的。插件关着、或它要的数据开关关着时，那几种事还在（保存校验认得、旧的自动化不报废），标着现在为什么
/// 不会发生。自动化保存时的校验、总线（[`refresh_catalog`]）都用它；界面照同样的规则从插件清单现算。插件桥的新宿主管的插件
/// （游戏库、第三方插件 0.2 清单的事件、Kotone 带的适配清单的观察项发的事，ADR 065）排在内置插件的后面（插件 id 不会和内置的
/// 撞，名字不会重）。以前在游戏中心（`game_library::games`，ADR 069 第 4 期删了）。
pub fn event_catalog(
    settings: &kotone_core::settings::Settings,
) -> kotone_core::catalog::EventCatalog {
    event_catalog_in(settings, crate::plugins::host::host())
}

/// [`event_catalog`]，插件桥的宿主是给的这一个（测试给自己建的；None = 宿主还没起来）。
pub(crate) fn event_catalog_in(
    settings: &kotone_core::settings::Settings,
    host: Option<&kotone_plugin::host::PluginHost>,
) -> kotone_core::catalog::EventCatalog {
    let mut catalog = kotone_plugin_api::event_catalog(
        crate::plugins::plugins::registry()
            .iter()
            .map(|p| p.manifest()),
        settings,
    );
    if let Some(host) = host {
        for entry in crate::plugins::host::catalog_entries_in(host, settings) {
            let _ = catalog.add(entry);
        }
    }
    catalog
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

/// 启动时：装上事件目录（插件发事件以前），开界面出口和流程日志。
pub fn start(app: &AppHandle) {
    refresh_catalog(app);
    let ui = app.clone();
    let tap = attach_ui(bus::global(), move |event| {
        let _ = ui.emit(UI_EVENT, event);
    });
    // 跟着进程一直挂着
    static UI_TAP: std::sync::OnceLock<Tap> = std::sync::OnceLock::new();
    let _ = UI_TAP.set(tap);
    let process = bus::subscribe(
        "process-log",
        Filter::types(PROCESS_LOG_TYPES.iter().copied()),
        PROCESS_LOG_CAPACITY,
    );
    let log_app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-bus-process-log".into())
        .spawn(move || {
            while let Some(event) = process.recv() {
                record_process_event(&log_app, &event.data);
            }
        });
}

/// 界面出口挂到总线上（[`Bus::tap`]：每件事在发的那一下交给 `emit`，一件不丢）。`emit` 要很快、不阻塞、不往总线上发
/// （`AppHandle::emit` 只是把事件排给窗口）。
fn attach_ui(bus: &Bus, emit: impl Fn(&Event) + Send + Sync + 'static) -> Tap {
    bus.tap(Filter::all(), Box::new(emit))
}

/// 一条流程记录（`{caseId, activity, data}`）：发到总线上的 `kotone.process`，流程日志订阅它写盘（[`start`]）。
pub(crate) fn publish_process(payload: Value) {
    publish_kotone("kotone.process", payload);
}

/// “听”的出口（编排器的 [`Emitter`]）：录音状态、边说边出字、音量这些照旧直接发给界面（`kotone://hearing/*`）；联动
/// Esc 取消键注册、她的气泡。流程记录（`kotone://hearing/process`）不给界面，改发总线上的 `kotone.process`（流程日志
/// 订阅），提示音照旧马上放。（语音输入的输入条和它的显隐规则跟着语音输入删了，ADR 056 第 2 期。）
pub(crate) struct HearingEmitter {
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

impl kotone_stt::hearing::orchestrator::Emitter for HearingEmitter {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if event == streams::PROCESS {
            maybe_play_feedback_sfx(&self.app, &payload);
            publish_process(payload);
            return;
        }
        let _ = self.app.emit(event, payload.clone());
        // 琴音的语音会话在对话气泡里显示（D10）。
        let companion_session = event == streams::STATE && is_companion_session(&payload);
        if companion_session {
            on_companion_state(&self.app, &payload);
        }
        if event == streams::STATE {
            bubble::on_state(&self.app, &payload);
            // 自动化的“听一句”占着 / 放开听（谁在听）：写进状态表的 kotone 命名空间（ADR 075 第 3 期；和现在一样的不写）
            crate::foundation::catalog::live_changed();
        } else if event == streams::PARTIAL {
            if let Some(text) = payload.get("text").and_then(|t| t.as_str()) {
                bubble::on_partial(&self.app, text);
            }
        } else if event == streams::VAD_NO_SPEECH {
            bubble::on_no_speech(&self.app);
        }
        if event == streams::STATE {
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
        }
    }
}

/// 发出去了（地基的游戏聊天入口，谁发的都算：她、外部 Agent、自动化、插件的一键喊话）：「设置 → 声音」的发送音
/// （soundFeedback.send，ADR 070 第 2 期）。关着、音量 0 不放；播放非阻塞。
pub(crate) fn play_send_sound(app: &AppHandle) {
    let Some(state) = app.try_state::<SharedState>() else {
        return;
    };
    let item = state.settings.read().unwrap().sound_feedback.send.clone();
    play_item(&item, false);
}

fn play_item(item: &kotone_core::settings::SoundFeedbackItemConfig, is_record: bool) {
    if !item.enabled || item.volume == 0 {
        return;
    }
    let id = playback::SfxId::from_id(&item.sound_id)
        .unwrap_or_else(|| playback::SfxId::default_for(is_record));
    let gain = (item.volume as f32).clamp(0.0, 100.0) / 100.0;
    playback::play_sfx(id, gain);
}

/// 热键音效反馈：开始监听 → 录制音（soundFeedback.record）。发送音不在这里（[`play_send_sound`]：地基的游戏聊天入口发出去了
/// 就放）。solo 逐句续录不重复播录制音。播放非阻塞、失败只记 stderr，不影响语音链路。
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
            crate::foundation::output::voice::silence(app);
            if payload.pointer("/data/resumed").and_then(|v| v.as_bool()) == Some(true) {
                return; // solo 逐句续录：只留发送音
            }
            (sfx.record, true)
        }
        _ => return,
    };
    play_item(&item, is_record);
}

/// 流程日志写一条（只记元数据：活动、结果码、时长、字数，不记文字；`kotone.process` 的订阅方调用）。
fn record_process_event(app: &AppHandle, payload: &serde_json::Value) {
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
        // 现在在玩的游戏（游戏库的状态；ADR 069 第 4 期以前记“当前游戏配置”）
        event.context.profile_id = kotone_core::known_games::current();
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 插件重构第 7 步：事件目录 = 本体的 `game.*` + 内置插件 `[[events]]` 登记的；两个插件不登记同一种事；插件关着时它的事
    /// 还认得、只说为什么。以前在游戏中心（`game_library::games`，ADR 069 第 4 期删了），挪来时去掉了“`game.state` 里不列”那半
    /// （`game.state` 随游戏中心删了），目录的摘要（`summary`）照旧查。
    ///
    /// 第 4 步 8d-2b：英雄联盟搬上插件桥，旧插件表空了。登记的事改从走插件桥的内置插件的 0.2 清单读，目录照启动后那样经插件桥的
    /// 宿主合并（[`event_catalog_in`]，宿主里装着所有内置插件、不启动）。关着时的原因以前写“英雄联盟插件关着”，现在是插件桥那一套的
    /// “「英雄联盟」插件关着”（多了书名号）。
    #[test]
    fn the_event_catalog_merges_what_plugins_register() {
        use kotone_core::catalog::EventCatalog;
        use kotone_core::settings::Settings;
        let host = crate::automation::bundled::tests::builtin_host();
        let builtin_ids: Vec<String> = crate::plugins::host::builtin::BUILTINS
            .iter()
            .map(|b| kotone_plugin::Manifest::from_toml(b.manifest).unwrap().id)
            .collect();
        let registered: Vec<(String, String)> = crate::plugins::host::builtin::BUILTINS
            .iter()
            .flat_map(|b| {
                let m = kotone_plugin::Manifest::from_toml(b.manifest).unwrap();
                kotone_plugin::host::catalog_entries(&m, true)
                    .into_iter()
                    .map(|e| (m.id.clone(), e.spec.kind))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(
            registered.iter().any(|(p, _)| p == "lol"),
            "英雄联盟插件登记了自己的事"
        );
        let generic = EventCatalog::generic().entries().len();
        let on = event_catalog_in(&Settings::default(), Some(host));
        // 只数本体和内置插件的（别的测试可能同时往插件表里放了第三方插件）
        let builtin = on
            .entries()
            .iter()
            .filter(|e| {
                e.plugin
                    .as_ref()
                    .map_or(true, |(id, _)| builtin_ids.contains(id))
            })
            .count();
        assert_eq!(builtin, generic + registered.len(), "插件之间重名了");
        for (plugin, kind) in &registered {
            let entry = on.get(kind).unwrap();
            assert_eq!(entry.plugin.as_ref().map(|(id, _)| id), Some(plugin));
        }

        // 英雄联盟插件关着：它的事还在目录里（保存校验认得），标着“英雄联盟插件关着”；摘要里不列
        let (lol, lol_kind) = registered.iter().find(|(p, _)| p == "lol").unwrap();
        let mut off = Settings::default();
        off.plugins.entry(lol.clone()).or_default().enabled = Some(false);
        let closed = event_catalog_in(&off, Some(host));
        assert!(closed.knows(lol_kind));
        let reason = closed.get(lol_kind).unwrap().off.clone().unwrap();
        assert!(reason.contains("「英雄联盟」插件关着"), "{reason}");
        let summary = closed.summary();
        let group = summary
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["adapter"] == "lol")
            .unwrap();
        assert_eq!(group["events"], json!([]));
        assert!(group["off"]
            .as_str()
            .unwrap()
            .contains("「英雄联盟」插件关着"));
        assert!(!summary.to_string().contains(lol_kind.as_str()));
    }

    /// ADR 057 第 3 期：“听”的流都在 `kotone://hearing/*` 下，不和 `kotone://bus` 混；界面出口只有一个名字。
    #[test]
    fn hearing_streams_have_their_own_channel() {
        assert_eq!(UI_EVENT, "kotone://bus");
        for name in streams::ALL {
            assert!(name.starts_with("kotone://hearing/"), "{name}");
        }
    }

    /// 界面出口一件不丢：一下子发上千件（下载进度、游戏的事……），中间夹着的每一份 `hearing.status` 和最后一份都到界面，
    /// 顺序不乱（以前直接 `app.emit` 不会丢，接成总线的订阅方以后也不能丢）。
    #[test]
    fn the_ui_exit_never_drops_hearing_status() {
        let bus = Bus::default();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Event>::new()));
        let sink = seen.clone();
        let _tap = attach_ui(&bus, move |event| sink.lock().unwrap().push(event.clone()));
        for i in 0..2_000u64 {
            let mut progress = Event::new("model.download.progress", Caller::Kotone);
            progress.data = json!({"id": format!("m{i}")});
            bus.publish(progress).unwrap();
            if i % 100 == 99 {
                let mut status = Event::new("hearing.status", Caller::Kotone);
                status.data = json!({"ready": i % 200 == 199, "phase": format!("p{i}")});
                bus.publish(status).unwrap();
            }
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2_000 + 20, "一件都没丢");
        let statuses: Vec<&Event> = seen.iter().filter(|e| e.kind == "hearing.status").collect();
        assert_eq!(statuses.len(), 20);
        assert_eq!(
            statuses.last().unwrap().data["phase"],
            "p1999",
            "最后一份一定到"
        );
        assert!(seen.windows(2).all(|w| w[0].seq < w[1].seq), "顺序不乱");
    }

    /// 流程日志订阅总线上的 `kotone.process`（白名单）；它合目录的 Schema，不给外部 Agent，也不能触发自动化。
    #[test]
    fn process_records_go_through_the_bus_to_the_process_log() {
        let bus = kotone_core::bus::Bus::default().checking_schema(true);
        let log = bus.subscribe(
            "process-log",
            Filter::types(PROCESS_LOG_TYPES.iter().copied()),
            8,
        );
        let external = bus.subscribe("external", Filter::external(), 8);
        let triggers = bus.subscribe("on", Filter::triggerable(), 8);
        let mut event = Event::new("kotone.process", Caller::Kotone);
        event.data =
            json!({"caseId": "c-1", "activity": "capture_started", "data": {"resumed": false}});
        bus.publish(event).unwrap();
        let got = log.try_recv().expect("流程日志收到了");
        assert_eq!(got.data["activity"], "capture_started");
        assert!(external.try_recv().is_none(), "本地诊断不给外部 Agent");
        assert!(triggers.try_recv().is_none(), "不能触发自动化");
        // 别的事不进流程日志
        let mut other = Event::new("hearing.status", Caller::Kotone);
        other.data = json!({"ready": true});
        bus.publish(other).unwrap();
        assert!(log.try_recv().is_none());
    }
}
