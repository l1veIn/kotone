//! 脱敏诊断包导出。
//!
//! 包内只放白名单环境信息、模型状态、历史元数据、结构化流程事件和脱敏日志。
//! 不复制 config.json / profiles / history 原文 / wav，避免识别文本、热词、音频、
//! 下载代理与本机路径意外外泄。

use std::io::Write;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};
use zip::write::SimpleFileOptions;

use super::hearing::HearingManager;
use super::hotkey::HotkeyManager;
use crate::SharedState;

const PACKAGE_SCHEMA_VERSION: u32 = 4;
const MAX_PROCESS_EVENTS: usize = 20_000;
const MAX_HISTORY_RECORDS: usize = 50;
const MAX_EXPORT_CONVERSATIONS: usize = 100;
const MAX_LOG_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticExportResult {
    pub report_id: String,
    pub path: String,
    pub event_count: usize,
    pub history_count: usize,
    pub usage_count: usize,
    pub conversation_count: usize,
    pub include_conversations: bool,
    pub window: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub enum DiagnosticWindow {
    #[serde(rename = "24h")]
    Hours24,
    #[serde(rename = "7d")]
    Days7,
    #[serde(rename = "all")]
    All,
}

impl DiagnosticWindow {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "24h" => Self::Hours24,
            "7d" => Self::Days7,
            _ => Self::All,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::All => "all",
        }
    }

    fn cutoff_iso(self) -> Option<String> {
        match self {
            Self::Hours24 => Some(kotone_core::clock::utc_iso_millis_ago(24)),
            Self::Days7 => Some(kotone_core::clock::utc_iso_millis_ago(24 * 7)),
            Self::All => None,
        }
    }

    fn cutoff_unix_secs(self) -> Option<u64> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        match self {
            Self::Hours24 => Some(now.saturating_sub(24 * 3600)),
            Self::Days7 => Some(now.saturating_sub(7 * 24 * 3600)),
            Self::All => None,
        }
    }

    fn cutoff_unix_ms(self) -> Option<u64> {
        self.cutoff_unix_secs().map(|s| s.saturating_mul(1000))
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest<'a> {
    schema_version: u32,
    report_id: &'a str,
    generated_at: String,
    app_version: &'a str,
    window: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_start_iso: Option<String>,
    contains_recognition_text: bool,
    contains_audio: bool,
    contains_hotwords: bool,
    contains_usage: bool,
    contains_conversations: bool,
    usage_record_count: usize,
    conversation_count: usize,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Environment {
    os_name: Option<String>,
    os_version: Option<String>,
    kernel_version: Option<String>,
    architecture: &'static str,
    elevated: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeSnapshot {
    /// 本地模型的加载相位（ADR 056）
    phase: String,
    /// “听”就绪没有（在线识别有 Key / 本地模型加载了）
    hearing_ready: bool,
    restart_needed: bool,
    orchestrator_state: String,
    engine_id: Option<String>,
    engine_name: Option<String>,
    model_id: Option<String>,
    hotkey_backend_preference: String,
    hotkey_registered: bool,
    hotkey_active_backend: String,
    /// 真正落在哪个后端（不管“听”就绪没有；`hotkey_active_backend` 是对玩家说的“生效没有”，ADR 056）
    hotkey_registered_backend: String,
    hotkey_error_code: Option<String>,
    audio_device_name: Option<String>,
    /// 现在在玩的游戏（游戏库的状态；ADR 069 第 4 期以前是设置里的“当前游戏配置”）
    current_game: Option<String>,
    elevated: bool,
    run_as_admin_on_start: bool,
    /// 管理员身份的说明用第几版说法问过（ADR 044，0 = 没问过）
    admin_prompt_revision: u32,
    /// 识别记录记几条（ADR 070 第 1 期起是语音输入插件的设置 `plugin.voice-input.records`，值照旧是 capped / keep-all / off）
    history_mode: String,
    /// 识别记录带不带录音（插件这一期还没有这个设置，总是 false；ADR 070 第 2 期补）
    history_include_audio: bool,
    vad_compiled: bool,
    vad_model_ready: bool,
    diagnostics_recording: bool,
    exclusive_fullscreen: Option<bool>,
    foreground_pid: Option<u32>,
    game_pid: Option<u32>,
    named_hotkeys: Vec<NamedHotkeySnapshot>,
    stuck_keys: StuckKeys,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StuckKeys {
    shift: bool,
    ctrl: bool,
    alt: bool,
    win: bool,
    caps_lock_down: bool,
    caps_lock_toggled: bool,
}

impl From<kotone_platform_windows::keyboard::ModifierSnapshot> for StuckKeys {
    fn from(snap: kotone_platform_windows::keyboard::ModifierSnapshot) -> Self {
        Self {
            shift: snap.shift,
            ctrl: snap.ctrl,
            alt: snap.alt,
            win: snap.win,
            caps_lock_down: snap.caps_lock_down,
            caps_lock_toggled: snap.caps_lock_toggled,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct NamedHotkeySnapshot {
    id: String,
    key: Option<String>,
    error_code: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelSnapshot {
    id: String,
    engine_id: String,
    size_bytes: u64,
    downloaded: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryMetadata {
    session_id: String,
    ts: String,
    engine_id: String,
    profile_id: Option<String>,
    audio_ms: u64,
    first_partial_ms: Option<u64>,
    finalize_latency_ms: Option<u64>,
    outcome: String,
    error_code: Option<String>,
    had_text: bool,
    text_chars: usize,
    had_audio: bool,
}

pub fn export(
    app: &AppHandle,
    requested_path: &Path,
    window: DiagnosticWindow,
    include_conversations: bool,
) -> Result<DiagnosticExportResult, String> {
    let path = with_zip_extension(requested_path);
    let app_version = app.package_info().version.to_string();
    let report_id = format!("KT-{}", kotone_core::clock::new_session_id());
    let generated_at = kotone_core::clock::utc_now_iso();

    let shared = app.state::<SharedState>();
    let settings = shared.settings.read().unwrap().clone();
    let runtime = app.state::<HearingManager>().status(&settings, None);
    let hotkey = app.state::<HotkeyManager>().status();
    let audio_device_name = kotone_platform_windows::audio::list_devices()
        .into_iter()
        .find(|device| device.id == settings.audio_device_id)
        .map(|device| device.name);
    let game_pid = super::compatibility::active_game_pid(&shared);
    // 语音输入插件的设置（识别记录记几条；没存过的照清单默认）
    let voice_input = kotone_plugin_voice_input::settings::Prefs::from_values(
        &settings
            .plugins
            .get(kotone_plugin_voice_input::ID)
            .map(|p| p.settings.clone())
            .unwrap_or_default(),
    );
    let named_hotkeys = hotkey
        .named
        .into_iter()
        .map(|item| NamedHotkeySnapshot {
            id: item.id,
            key: item.key,
            error_code: item.error.as_deref().map(classify_error),
        })
        .collect();

    let runtime_snapshot = RuntimeSnapshot {
        phase: runtime.phase,
        hearing_ready: runtime.ready,
        restart_needed: runtime.restart_needed,
        orchestrator_state: serde_label(&shared.orchestrator.state()),
        engine_id: runtime.engine_id,
        engine_name: runtime.engine_name,
        model_id: runtime.model_id,
        hotkey_backend_preference: serde_label(&settings.hotkey_backend),
        hotkey_registered: hotkey.registered,
        hotkey_active_backend: hotkey.backend,
        hotkey_registered_backend: app
            .state::<HotkeyManager>()
            .registered_backend()
            .to_string(),
        hotkey_error_code: hotkey.error.as_deref().map(classify_error),
        audio_device_name,
        current_game: kotone_core::known_games::current(),
        elevated: kotone_platform_windows::elevation::is_elevated(),
        run_as_admin_on_start: settings.run_as_admin_on_start,
        admin_prompt_revision: settings.admin_prompt_revision,
        history_mode: serde_label(&voice_input.records.mode),
        history_include_audio: voice_input.records.include_audio,
        vad_compiled: kotone_stt::vad::compiled(),
        vad_model_ready: kotone_stt::model::vad_model_ready(),
        diagnostics_recording: settings.diagnostics.recording,
        exclusive_fullscreen: kotone_platform_windows::fullscreen::is_exclusive_fullscreen_active(),
        foreground_pid: kotone_platform_windows::inject::foreground_pid(),
        game_pid,
        named_hotkeys,
        stuck_keys: kotone_platform_windows::keyboard::modifier_snapshot().into(),
    };

    let environment = Environment {
        os_name: sysinfo::System::name(),
        os_version: sysinfo::System::os_version(),
        kernel_version: sysinfo::System::kernel_version(),
        architecture: std::env::consts::ARCH,
        elevated: kotone_platform_windows::elevation::is_elevated(),
    };

    let models: Vec<ModelSnapshot> = kotone_stt::model::list()
        .unwrap_or_default()
        .into_iter()
        .map(|model| ModelSnapshot {
            id: model.id,
            engine_id: model.engine_id,
            size_bytes: model.size_bytes,
            downloaded: model.downloaded,
        })
        .collect();

    let cutoff_iso = window.cutoff_iso();
    let cutoff_iso_hist = cutoff_iso.clone();
    // 识别记录（ADR 070 第 1 期搬进语音输入插件，在插件的数据目录里）：照旧只拿元数据
    let history: Vec<HistoryMetadata> = kotone_plugin_voice_input::records::list_in(
        &kotone_plugin_voice_input::records::records_dir(
            &kotone_core::settings::kotone_dir()
                .join("plugins")
                .join(kotone_plugin_voice_input::ID)
                .join("data"),
        ),
    )
    .unwrap_or_default()
    .into_iter()
    .filter(|record| match cutoff_iso_hist.as_deref() {
        Some(cutoff) => {
            kotone_core::process_log::normalize_iso(&record.ts)
                >= kotone_core::process_log::normalize_iso(cutoff)
        }
        None => true,
    })
    .take(MAX_HISTORY_RECORDS)
    .map(|record| HistoryMetadata {
        session_id: record.session_id,
        ts: record.ts,
        engine_id: record.engine_id,
        profile_id: record.profile_id,
        audio_ms: record.audio_ms,
        first_partial_ms: record.first_partial_ms,
        finalize_latency_ms: record.finalize_latency_ms,
        outcome: serde_label(&record.outcome),
        error_code: record.error.as_deref().map(classify_error),
        had_text: !record.final_text.trim().is_empty(),
        text_chars: record.final_text.chars().count(),
        had_audio: record.audio_file.is_some(),
    })
    .collect();

    let process_events =
        kotone_core::process_log::list_since(cutoff_iso.as_deref(), MAX_PROCESS_EVENTS);
    let events_csv = kotone_core::process_log::to_pm4py_csv(&process_events, &app_version);
    let sanitized_log = read_sanitized_log(window.cutoff_unix_secs());

    // 用量账本只含 token / 字数 / 时长 / 估算费用 / 模型与对话 id，不含任何内容，默认随诊断包导出。
    let cutoff_ms = window.cutoff_unix_ms();
    let usage_records =
        kotone_core::usage::UsageLedger::new(kotone_core::usage::UsageLedger::default_path())
            .read_since(cutoff_ms.unwrap_or(0));
    let saved_ids: std::collections::HashSet<String> = crate::automation::saved_list(app)
        .into_iter()
        .map(|a| a.id)
        .collect();
    let usage_summary =
        kotone_core::usage::summarize_window(&usage_records, window.as_str(), cutoff_ms, |id| {
            saved_ids.contains(id)
        });
    let usage_jsonl = serialize_usage_jsonl(&usage_records);

    // 勾选“包含琴音对话记录”时，按时间窗口导出脱敏后的主对话与子代理对话（已去掉截图、掩码本机路径与常见 Key）。
    let (conversation_count, conversation_entries) = if include_conversations {
        let agent_dir = kotone_core::settings::kotone_dir().join("agent");
        match kotone_ai::agent::store::ConversationStore::open(&agent_dir) {
            Ok(store) => collect_conversation_entries(&store, cutoff_ms)?,
            Err(e) => {
                kotone_core::log::log(&format!("diagnostics: open conversation store failed: {e}"));
                (0, Vec::new())
            }
        }
    } else {
        (0, Vec::new())
    };

    let manifest = Manifest {
        schema_version: PACKAGE_SCHEMA_VERSION,
        report_id: &report_id,
        generated_at,
        app_version: &app_version,
        window: window.as_str(),
        window_start_iso: cutoff_iso,
        contains_recognition_text: false,
        contains_audio: false,
        contains_hotwords: false,
        contains_usage: true,
        contains_conversations: include_conversations,
        usage_record_count: usage_records.len(),
        conversation_count,
    };

    // 插件桥管的插件（ADR 065：状态、数据源、状态快照、日志最后几行，清单 redact 的键已换成 ***）；没有插件时不加这个文件
    let plugin_host = crate::plugins::host::diagnostics(window.cutoff_unix_secs())
        .map(|value| pretty_json(&value, "序列化插件状态"))
        .transpose()?;
    let mut entries: Vec<(String, String)> = vec![
        (
            "manifest.json".into(),
            pretty_json(&manifest, "序列化诊断包清单")?,
        ),
        (
            "environment.json".into(),
            pretty_json(&environment, "序列化环境信息")?,
        ),
        (
            "runtime.json".into(),
            pretty_json(&runtime_snapshot, "序列化运行状态")?,
        ),
        (
            "models.json".into(),
            pretty_json(&models, "序列化模型状态")?,
        ),
        (
            "history-metadata.json".into(),
            pretty_json(&history, "序列化历史元数据")?,
        ),
        (
            "usage-summary.json".into(),
            pretty_json(&usage_summary, "序列化用量汇总")?,
        ),
        ("usage.jsonl".into(), usage_jsonl),
        ("events.csv".into(), events_csv),
        ("kotone.log".into(), sanitized_log),
        (
            "README.txt".into(),
            package_readme(&report_id, include_conversations),
        ),
    ];
    if let Some(plugin_host) = plugin_host {
        entries.push(("plugin-host.json".into(), plugin_host));
    }
    entries.extend(conversation_entries);
    write_zip(&path, &entries)?;

    Ok(DiagnosticExportResult {
        report_id,
        path: path.to_string_lossy().into_owned(),
        event_count: process_events.len(),
        history_count: history.len(),
        usage_count: usage_records.len(),
        conversation_count,
        include_conversations,
        window: window.as_str().to_string(),
    })
}

pub fn clear(app: &AppHandle, stop_recording: bool) -> Result<(), String> {
    kotone_core::process_log::clear()?;
    kotone_core::log::clear();
    if stop_recording {
        let shared = app.state::<SharedState>();
        let updated = shared.settings_repository.update(|settings| {
            settings.diagnostics.recording = false;
            Ok(())
        })?;
        kotone_core::process_log::set_recording_enabled(updated.diagnostics.recording);
    }
    Ok(())
}

fn write_zip(path: &Path, entries: &[(String, String)]) -> Result<(), String> {
    let file = std::fs::File::create(path)
        .map_err(|e| format!("创建诊断包 {} 失败：{e}", path.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default();
    for (name, content) in entries {
        zip.start_file(name.as_str(), options)
            .map_err(|e| format!("创建诊断包条目 {name} 失败：{e}"))?;
        zip.write_all(content.as_bytes())
            .map_err(|e| format!("写入诊断包条目 {name} 失败：{e}"))?;
    }
    zip.finish()
        .map_err(|e| format!("完成诊断包 {} 失败：{e}", path.display()))?;
    Ok(())
}

fn serialize_usage_jsonl(records: &[kotone_core::usage::UsageRecord]) -> String {
    let mut out = String::new();
    for r in records {
        if let Ok(line) = serde_json::to_string(r) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedConversationIndex {
    main_count: usize,
    subagent_count: usize,
    conversations: Vec<ExportedConversationSummary>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedConversationSummary {
    id: String,
    title: String,
    created_at_ms: u64,
    updated_at_ms: u64,
    message_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    subagent_count: usize,
}

fn collect_conversation_entries(
    store: &kotone_ai::agent::store::ConversationStore,
    cutoff_ms: Option<u64>,
) -> Result<(usize, Vec<(String, String)>), String> {
    use std::collections::HashSet;

    let summaries = store.list();
    let active_parents: HashSet<String> = summaries
        .iter()
        .filter(|s| cutoff_ms.map_or(true, |c| s.updated_at_ms >= c))
        .filter_map(|s| s.parent.clone())
        .collect();

    let main_ids: Vec<String> = summaries
        .iter()
        .filter(|s| s.parent.is_none())
        .filter(|s| {
            cutoff_ms.map_or(true, |c| s.updated_at_ms >= c) || active_parents.contains(&s.id)
        })
        .take(MAX_EXPORT_CONVERSATIONS)
        .map(|s| s.id.clone())
        .collect();

    let main_id_set: HashSet<&str> = main_ids.iter().map(String::as_str).collect();
    let mut ordered_ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for main_id in &main_ids {
        if seen.insert(main_id.clone()) {
            ordered_ids.push(main_id.clone());
        }
        for sub in store.load_subagents(main_id) {
            if seen.insert(sub.conversation_id.clone()) {
                ordered_ids.push(sub.conversation_id);
            }
        }
    }
    for s in &summaries {
        if let Some(parent) = s.parent.as_deref() {
            if main_id_set.contains(parent) && seen.insert(s.id.clone()) {
                ordered_ids.push(s.id.clone());
            }
        }
    }

    let mut entries: Vec<(String, String)> = Vec::new();
    let mut index_items: Vec<ExportedConversationSummary> = Vec::new();
    let mut main_count = 0usize;
    let mut subagent_count = 0usize;

    for id in ordered_ids {
        let Ok(Some(mut conv)) = store.load(&id) else {
            continue;
        };
        conv.messages
            .iter_mut()
            .for_each(kotone_ai::agent::strip_images);

        let subagents = if conv.parent.is_none() {
            let list = store.load_subagents(&conv.id);
            if !list.is_empty() {
                conv.subagents = list.clone();
                let mut sub_val = serde_json::to_value(&list)
                    .map_err(|e| format!("序列化后台任务记录失败：{e}"))?;
                redact_json_value(&mut sub_val);
                entries.push((
                    format!("conversations/subagents/{}.json", conv.id),
                    pretty_json(&sub_val, "序列化后台任务记录")?,
                ));
            }
            list
        } else {
            Vec::new()
        };

        if conv.parent.is_none() {
            main_count += 1;
        } else {
            subagent_count += 1;
        }
        index_items.push(ExportedConversationSummary {
            id: conv.id.clone(),
            title: redact_text(&conv.title),
            created_at_ms: conv.created_at_ms,
            updated_at_ms: conv.updated_at_ms,
            message_count: conv.messages.len(),
            parent: conv.parent.clone(),
            subagent_count: subagents.len(),
        });

        let mut conv_val =
            serde_json::to_value(&conv).map_err(|e| format!("序列化对话记录失败：{e}"))?;
        redact_json_value(&mut conv_val);
        entries.push((
            format!("conversations/{}.json", conv.id),
            pretty_json(&conv_val, "序列化对话记录")?,
        ));
    }

    let index = ExportedConversationIndex {
        main_count,
        subagent_count,
        conversations: index_items,
    };
    entries.insert(
        0,
        (
            "conversations/index.json".into(),
            pretty_json(&index, "序列化对话索引")?,
        ),
    );
    Ok((main_count, entries))
}

fn pretty_json<T: serde::Serialize>(value: &T, label: &str) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|e| format!("{label}失败：{e}"))
}

fn with_zip_extension(path: &Path) -> PathBuf {
    if path.extension().and_then(|s| s.to_str()) == Some("zip") {
        path.to_path_buf()
    } else {
        path.with_extension("zip")
    }
}

fn package_readme(report_id: &str, include_conversations: bool) -> String {
    let conv_note = if include_conversations {
        "conversations/ 包含时间窗口内脱敏后的琴音对话与后台子代理记录（已移除图片数据并掩码本机路径与常见 Key）。\n"
    } else {
        "本包未勾选导出对话记录（不含 conversations/）。\n"
    };
    format!(
        "Kotone 脱敏诊断包（Schema v{PACKAGE_SCHEMA_VERSION}）\n\
         报告编号：{report_id}\n\n\
         本包不包含录音、语音识别文本或热词内容。\n\
         history-metadata.json 只保留耗时、结果、错误码和文本长度。\n\
         usage-summary.json 与 usage.jsonl 包含所选时间窗口内的 token、字数、时长、估算费用、\n\
         按天 / 按用途 / 按模型 / 按来源 / 按对话汇总（只含统计数字与模型/对话 id，不含文本内容）。\n\
         {conv_note}\
         runtime.json 包含 VAD 编译、模型就绪、独占全屏、前台/游戏 PID、\n\
         具名热键和修饰键/CapsLock 快照。\n\
         events.csv 可由 PM4Py 直接读取；前三列分别为 case id、activity、timestamp。\n\
         末列 detail 只含 VK 名、overlay 原因、SendInput 计数，不含识别文本。\n"
    )
}

fn read_sanitized_log(cutoff_unix_secs: Option<u64>) -> String {
    let path = kotone_core::settings::kotone_dir().join("kotone.log");
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let start = bytes.len().saturating_sub(MAX_LOG_BYTES);
    let raw = String::from_utf8_lossy(&bytes[start..]);
    raw.lines()
        .filter(|line| match cutoff_unix_secs {
            Some(cutoff) => log_epoch_secs(line)
                .map(|secs| secs >= cutoff)
                .unwrap_or(true),
            None => true,
        })
        .map(redact_log_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn log_epoch_secs(line: &str) -> Option<u64> {
    let rest = line.strip_prefix('[')?;
    let ts = rest.split(']').next()?;
    ts.split('.').next()?.parse().ok()
}

pub(crate) fn redact_log_line(line: &str) -> String {
    let mut redacted = redact_home(line);
    for marker in ["VAD 初始化失败", "VAD 推理失败"] {
        let Some(marker_index) = redacted.find(marker) else {
            continue;
        };
        let Some(detail_offset) = redacted[marker_index..].find(": ") else {
            continue;
        };
        redacted.truncate(marker_index + detail_offset);
        redacted.push_str(": [details redacted]");
        break;
    }
    if let Some(index) = redacted.find("state -> ") {
        let prefix = &redacted[..index];
        let state = redacted[index + "state -> ".len()..]
            .split_whitespace()
            .next()
            .unwrap_or("unknown");
        redacted = format!("{prefix}state -> {state} [payload redacted]");
    }
    redacted
}

pub(crate) fn redact_home(input: &str) -> String {
    let Some(home) = dirs::home_dir() else {
        return input.chars().take(2000).collect();
    };
    let home = home.to_string_lossy();
    let normalized_input = input.replace('\\', "/");
    let normalized_home = home.replace('\\', "/");
    normalized_input
        .replace(&normalized_home, "%USERPROFILE%")
        .chars()
        .take(2000)
        .collect()
}

/// 递归脱敏 JSON 中所有字符串（用于导出对话记录：不截断正文，仅掩码本机主目录路径与常见 Key/Token）。
fn redact_json_value(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => {
            *s = redact_text(s);
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_json_value(item);
            }
        }
        serde_json::Value::Object(map) => {
            for val in map.values_mut() {
                redact_json_value(val);
            }
        }
        _ => {}
    }
}

pub(crate) fn redact_text(input: &str) -> String {
    let mut out = input.to_string();
    if let Some(home) = dirs::home_dir() {
        let raw_home = home.to_string_lossy();
        if !raw_home.is_empty() {
            out = replace_home_variants(&out, &raw_home);
        }
    }
    redact_secrets(&out)
}

fn replace_home_variants(input: &str, raw_home: &str) -> String {
    let slash_home = raw_home.replace('\\', "/");
    let mut variants: Vec<String> = vec![raw_home.to_string(), slash_home.clone()];
    // Windows 盘符大小写（C:\Users\... vs c:\Users\...）
    for base in [raw_home, slash_home.as_str()] {
        let mut chars = base.chars();
        if let (Some(first), Some(':')) = (chars.next(), chars.next()) {
            let flipped = if first.is_ascii_uppercase() {
                first.to_ascii_lowercase()
            } else {
                first.to_ascii_uppercase()
            };
            let rest: String = chars.collect();
            let candidate = format!("{flipped}:{rest}");
            if !variants.contains(&candidate) {
                variants.push(candidate);
            }
        }
    }
    let mut out = input.to_string();
    for v in variants {
        if !v.is_empty() {
            out = out.replace(&v, "%USERPROFILE%");
        }
    }
    out
}

fn redact_secrets(input: &str) -> String {
    const PREFIXES: &[(&str, usize)] = &[
        ("github_pat_", 12),
        ("sk-", 12),
        ("ghp_", 12),
        ("gho_", 12),
        ("ghu_", 12),
        ("ghs_", 12),
        ("ghr_", 12),
        ("xoxb-", 12),
        ("xoxp-", 12),
        ("xoxa-", 12),
        ("xoxr-", 12),
        ("AIza", 20),
        ("AKIA", 16),
    ];

    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;

    while i < bytes.len() {
        let at_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';

        // 1. Bearer <token>（大小写不敏感）
        if at_boundary && i + 7 < bytes.len() && bytes[i..i + 7].eq_ignore_ascii_case(b"bearer ") {
            let tok_start = i + 7;
            let mut tok_end = tok_start;
            while tok_end < bytes.len() && is_bearer_token_byte(bytes[tok_end]) {
                tok_end += 1;
            }
            if tok_end - tok_start >= 12 {
                out.push_str(&input[i..tok_start]);
                out.push_str("[REDACTED]");
                i = tok_end;
                continue;
            }
        }

        // 2. 常见前缀 Key（sk-..., ghp_..., github_pat_..., AIza..., AKIA...）
        if at_boundary {
            let mut matched = false;
            for &(prefix, min_rest) in PREFIXES {
                if input[i..].starts_with(prefix) {
                    let rest_start = i + prefix.len();
                    let mut end = rest_start;
                    while end < bytes.len() && is_secret_token_byte(bytes[end]) {
                        end += 1;
                    }
                    if end - rest_start >= min_rest {
                        out.push_str(prefix);
                        out.push_str("[REDACTED]");
                        i = end;
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                continue;
            }
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_secret_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn is_bearer_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=' | b':')
}

fn serde_label<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "\"unknown\"".into())
        .trim_matches('"')
        .to_string()
}

fn classify_error(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    // 「拦截」要最先判：SendInput 被系统拦截的消息里同时可能带「注入」字样，
    // 统一归到 INJECTION_BLOCKED，与 events.csv 的 errorCode 保持一致
    // （0.1.5 诊断包曾出现 events.csv=INJECTION_FAILED 而 history-metadata
    // =UNKNOWN_ERROR 的不一致——旧消息「SendInput 被系统拦截」不含任何关键字）
    if error.contains("拦截") || lower.contains("sendinput") || lower.contains("blocked") {
        "INJECTION_BLOCKED"
    } else if error.contains("管理员") || error.contains("提权") || lower.contains("elevation")
    {
        "ELEVATION_REQUIRED"
    } else if error.contains("热键") || lower.contains("hotkey") {
        "HOTKEY_FAILED"
    } else if error.contains("麦克风") || error.contains("录音") || lower.contains("audio") {
        "AUDIO_FAILED"
    } else if lower.contains("vad") || error.contains("静音检测") {
        "VAD_FAILED"
    } else if error.contains("模型") || error.contains("引擎") || lower.contains("model") {
        "MODEL_OR_ENGINE_FAILED"
    } else if error.contains("发送") || error.contains("注入") || lower.contains("inject") {
        "INJECTION_FAILED"
    } else {
        "UNKNOWN_ERROR"
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_state_payload_is_redacted() {
        let line = r#"[1.000] state -> sending {"payload":{"text":"秘密文本"},"state":"sending"}"#;
        let redacted = redact_log_line(line);
        assert_eq!(redacted, "[1.000] state -> sending [payload redacted]");
        assert!(!redacted.contains("秘密文本"));
    }

    #[test]
    fn vad_native_details_are_redacted_but_failure_stage_remains() {
        let line =
            r#"[1.000] VAD 初始化失败，本次会话降级为热键结束: 模型路径 D:\\Private\\silero.onnx"#;
        let redacted = redact_log_line(line);
        assert_eq!(
            redacted,
            "[1.000] VAD 初始化失败，本次会话降级为热键结束: [details redacted]"
        );
        assert!(!redacted.contains("Private"));
        assert_eq!(classify_error("VAD 初始化失败"), "VAD_FAILED");
    }

    #[test]
    fn classify_error_maps_blocked_sendinput() {
        // 0.1.5 不一致回归：SendInput 拦截消息旧分类落 UNKNOWN_ERROR，
        // 与 events.csv 的 INJECTION_FAILED 矛盾；0.1.6 统一为 INJECTION_BLOCKED
        assert_eq!(
            classify_error("SendInput 被系统拦截（0/10 成功）: 操作成功完成。"),
            "INJECTION_BLOCKED"
        );
        assert_eq!(
            classify_error("发送失败：目标窗口已关闭"),
            "INJECTION_FAILED"
        );
        assert_eq!(classify_error("未知异常"), "UNKNOWN_ERROR");
    }

    #[test]
    fn log_epoch_is_parsed_from_bracket_prefix() {
        assert_eq!(
            log_epoch_secs("[1757230000.123] overlay show"),
            Some(1757230000)
        );
        assert_eq!(log_epoch_secs("not a log line"), None);
    }

    #[test]
    fn extension_is_normalized() {
        assert_eq!(
            with_zip_extension(Path::new("report")),
            PathBuf::from("report.zip")
        );
        assert_eq!(
            with_zip_extension(Path::new("report.zip")),
            PathBuf::from("report.zip")
        );
    }

    #[test]
    fn zip_contains_named_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diagnostics.zip");
        write_zip(
            &path,
            &[
                ("manifest.json".into(), "{}".into()),
                ("events.csv".into(), "a,b\n".into()),
            ],
        )
        .unwrap();
        let file = std::fs::File::open(path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        assert!(archive.by_name("manifest.json").is_ok());
        assert!(archive.by_name("events.csv").is_ok());
    }

    #[test]
    fn redact_text_masks_secrets_and_home_without_truncating() {
        let long_body = "长对话内容".repeat(600);
        let sample = format!(
            "{long_body} key=sk-1234567890abcdef123456 auth=Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig gh=ghp_abcdefghijklmnopqrstuvwxyz123456 word=disk-abcdefghijklmnop"
        );
        let redacted = redact_text(&sample);
        assert!(
            redacted.chars().count() > 2500,
            "should not truncate long conversation text"
        );
        assert!(redacted.contains("sk-[REDACTED]"));
        assert!(!redacted.contains("1234567890abcdef"));
        assert!(redacted.contains("Bearer [REDACTED]"));
        assert!(!redacted.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(redacted.contains("ghp_[REDACTED]"));
        assert!(!redacted.contains("abcdefghijklmnopqrstuvwxyz"));
        // 正常单词 disk-xxx 不应被误伤
        assert!(redacted.contains("word=disk-abcdefghijklmnop"));

        let win_home = replace_home_variants(
            r"读取 C:\Users\Alice\Desktop\kotone 和 c:/Users/Alice/test.txt",
            r"C:\Users\Alice",
        );
        assert_eq!(
            win_home,
            r"读取 %USERPROFILE%\Desktop\kotone 和 %USERPROFILE%/test.txt"
        );
    }

    #[test]
    fn collect_conversations_exports_main_subagents_and_strips_secrets() {
        use kotone_ai::agent::store::{ConversationStore, Subagent, SubagentStatus};
        use kotone_ai::agent::Message;

        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();

        let mut main = store.create();
        main.messages.push(Message::user(
            "老朋友升级测试 key sk-secret1234567890abcdef",
        ));
        store.save(&mut main).unwrap();

        let mut child = store.create();
        child.parent = Some(main.id.clone());
        child.label = Some("配置插件".into());
        child.messages.push(Message::user("后台任务内容"));
        store.save(&mut child).unwrap();

        store
            .save_subagents(
                &main.id,
                &[Subagent {
                    name: "setup-plugins".into(),
                    label: "配置插件".into(),
                    conversation_id: child.id.clone(),
                    status: SubagentStatus::Done,
                    summary: Some("完成".into()),
                    started_at_ms: child.created_at_ms,
                    updated_at_ms: child.updated_at_ms,
                    steps: 3,
                    question: None,
                    reported: true,
                    turn: None,
                    taint: None,
                    taint_approved: false,
                    tool: None,
                }],
            )
            .unwrap();

        let (main_count, entries) = collect_conversation_entries(&store, Some(0)).unwrap();
        assert_eq!(main_count, 1);
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"conversations/index.json"));
        assert!(names.contains(&format!("conversations/{}.json", main.id).as_str()));
        assert!(names.contains(&format!("conversations/{}.json", child.id).as_str()));
        assert!(names.contains(&format!("conversations/subagents/{}.json", main.id).as_str()));

        let main_json = entries
            .iter()
            .find(|(n, _)| n == &format!("conversations/{}.json", main.id))
            .map(|(_, c)| c.as_str())
            .unwrap();
        assert!(main_json.contains("sk-[REDACTED]"));
        assert!(!main_json.contains("secret1234567890abcdef"));
    }
}
