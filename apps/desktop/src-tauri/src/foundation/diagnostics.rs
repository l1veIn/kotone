//! 脱敏诊断包导出。
//!
//! 用量凭证只含清单与用量。诊断包附加本机快照和日志，勾选对话后还可能包含语音转写。

use std::io::Write;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};
use zip::write::SimpleFileOptions;

use super::hearing::HearingManager;
use super::hotkey::HotkeyManager;
use crate::SharedState;

const PACKAGE_SCHEMA_VERSION: u32 = 5;
const MAX_PROCESS_EVENTS: usize = 20_000;
const MAX_HISTORY_RECORDS: usize = 50;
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
    pub conversation_scope: ConversationScope,
    pub usage_only: bool,
    pub usage_read_errors: bool,
    pub window: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub enum DiagnosticWindow {
    #[serde(rename = "24h")]
    Hours24,
    #[serde(rename = "7d")]
    Days7,
    #[serde(rename = "thisWeek")]
    ThisWeek,
    #[serde(rename = "lastWeek")]
    LastWeek,
    #[serde(rename = "all")]
    All,
}

impl DiagnosticWindow {
    pub fn parse(raw: &str) -> Result<Self, String> {
        Ok(match raw {
            "24h" => Self::Hours24,
            "7d" => Self::Days7,
            "thisWeek" => Self::ThisWeek,
            "lastWeek" => Self::LastWeek,
            "all" => Self::All,
            _ => return Err("无法识别导出时间范围".into()),
        })
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::ThisWeek => "thisWeek",
            Self::LastWeek => "lastWeek",
            Self::All => "all",
        }
    }

    fn range(self, now: u64) -> ExportRange {
        const DAY: u64 = 86_400_000;
        const WEEK: u64 = 7 * DAY;
        // Unix 纪元当天是周四。周界固定为北京时间周一零点，与机器本地时区无关。
        let offset = 3 * DAY + 8 * 3_600_000;
        let monday = now.saturating_sub((now % WEEK + offset) % WEEK);
        let start = match self {
            Self::Hours24 => Some(now.saturating_sub(DAY)),
            Self::Days7 => Some(now.saturating_sub(WEEK)),
            Self::ThisWeek => Some(monday),
            Self::LastWeek => Some(monday.saturating_sub(WEEK)),
            Self::All => None,
        };
        ExportRange {
            start,
            end: if self == Self::LastWeek { monday } else { now },
        }
    }
}

#[derive(Clone, Copy)]
struct ExportRange {
    start: Option<u64>,
    end: u64,
}

/// 会话范围独立于账本与日志。只有显示过“全部历史”说明的界面才传 all_conversations。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConversationScope {
    None,
    Window,
    All,
}

impl ConversationScope {
    fn for_export(include: bool, all: bool, usage_only: bool) -> Self {
        if usage_only || !include {
            Self::None
        } else if all {
            Self::All
        } else {
            Self::Window
        }
    }

    fn range(self, selected: ExportRange, now: u64) -> Option<ExportRange> {
        match self {
            Self::None => None,
            Self::Window => Some(selected),
            Self::All => Some(DiagnosticWindow::All.range(now)),
        }
    }
}

impl ExportRange {
    fn contains(self, ms: u64) -> bool {
        ms >= self.start.unwrap_or(0) && ms < self.end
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
    window_end_iso: String,
    conversation_scope: ConversationScope,
    usage_only: bool,
    usage_read_errors: bool,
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
    usage_only: bool,
    all_conversations: bool,
) -> Result<DiagnosticExportResult, String> {
    use kotone_core::clock::utc_iso_millis;
    let path = with_zip_extension(requested_path);
    let app_version = app.package_info().version.to_string();
    let report_id = format!("KT-{}", kotone_core::clock::new_session_id());
    let now = kotone_core::clock::now_ms();
    let range = window.range(now);
    let cutoff_iso = range.start.map(utc_iso_millis);
    let end_iso = utc_iso_millis(range.end);
    let conversation_scope =
        ConversationScope::for_export(include_conversations, all_conversations, usage_only);
    let include_conversations = conversation_scope != ConversationScope::None;
    // 和写入共用同一本账的锁，避免在读完旧档、尚未读取主文件时发生轮转。
    let ledger = kotone_core::usage::global().ok_or("用量账本尚未就绪，请稍后再试")?;
    let (usage_records, usage_read_errors) =
        ledger.read_window(range.start.unwrap_or(0), Some(range.end));
    let saved_ids: std::collections::HashSet<String> = crate::automation::saved_list(app)
        .into_iter()
        .map(|a| a.id)
        .collect();
    let usage_summary =
        kotone_core::usage::summarize_window(&usage_records, window.as_str(), range.start, |id| {
            saved_ids.contains(id)
        });
    let mut manifest = Manifest {
        schema_version: PACKAGE_SCHEMA_VERSION,
        report_id: &report_id,
        generated_at: utc_iso_millis(now),
        app_version: &app_version,
        window: window.as_str(),
        window_start_iso: cutoff_iso.clone(),
        window_end_iso: end_iso.clone(),
        conversation_scope,
        usage_only,
        usage_read_errors,
        contains_recognition_text: include_conversations,
        contains_audio: false,
        contains_hotwords: false,
        contains_usage: true,
        contains_conversations: include_conversations,
        usage_record_count: usage_records.len(),
        conversation_count: 0,
    };
    let mut result = DiagnosticExportResult {
        report_id: report_id.clone(),
        path: path.to_string_lossy().into_owned(),
        event_count: 0,
        history_count: 0,
        usage_count: usage_records.len(),
        conversation_count: 0,
        include_conversations,
        conversation_scope,
        usage_only,
        usage_read_errors,
        window: window.as_str().to_string(),
    };
    if usage_only {
        let entries = usage_entries(&manifest, &usage_summary, &usage_records)?;
        write_zip(&path, &entries)?;
        return Ok(result);
    }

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
    .filter(|record| {
        let time = kotone_core::process_log::normalize_iso(&record.ts);
        time < end_iso && cutoff_iso.as_ref().map_or(true, |start| time >= *start)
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

    let mut process_events =
        kotone_core::process_log::list_since(cutoff_iso.as_deref(), usize::MAX);
    process_events
        .retain(|event| kotone_core::process_log::normalize_iso(&event.timestamp) < end_iso);
    process_events.drain(..process_events.len().saturating_sub(MAX_PROCESS_EVENTS));
    let events_csv = kotone_core::process_log::to_pm4py_csv(&process_events, &app_version);
    let sanitized_log = read_sanitized_log(range);

    // 即使账本选择了上个完整周，玩家也可以附上截至导出时的全部历史，包括本周的会话。
    let (conversation_count, conversation_entries) = if let Some(chat_range) =
        conversation_scope.range(range, now)
    {
        let agent_dir = kotone_core::settings::kotone_dir().join("agent");
        match kotone_ai::agent::store::ConversationStore::open(&agent_dir) {
            Ok(store) => collect_conversation_entries(&store, chat_range)?,
            Err(e) => {
                kotone_core::log::log(&format!("diagnostics: open conversation store failed: {e}"));
                (0, Vec::new())
            }
        }
    } else {
        (0, Vec::new())
    };

    manifest.conversation_count = conversation_count;
    manifest.contains_conversations = conversation_count > 0;
    manifest.contains_recognition_text = conversation_count > 0;

    // 插件桥管的插件（ADR 065：状态、数据源、状态快照、日志最后几行，清单 redact 的键已换成 ***）；没有插件时不加这个文件
    // 插件状态只有当前快照，不能把本周的插件日志带进上周的诊断。
    let plugin_host = (window != DiagnosticWindow::LastWeek)
        .then(|| crate::plugins::host::diagnostics(range.start.map(|ms| ms / 1000)))
        .flatten()
        .map(|value| pretty_json(&value, "序列化插件状态"))
        .transpose()?;
    let mut entries = usage_entries(&manifest, &usage_summary, &usage_records)?;
    entries.extend([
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
        ("events.csv".into(), events_csv),
        ("kotone.log".into(), sanitized_log),
        (
            "README.txt".into(),
            package_readme(&report_id, conversation_scope),
        ),
    ]);
    if let Some(plugin_host) = plugin_host {
        entries.push(("plugin-host.json".into(), plugin_host));
    }
    entries.extend(conversation_entries);
    write_zip(&path, &entries)?;

    result.event_count = process_events.len();
    result.history_count = history.len();
    result.conversation_count = conversation_count;
    Ok(result)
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

fn usage_entries(
    manifest: &Manifest<'_>,
    summary: &kotone_core::usage::WindowUsageSummary,
    records: &[kotone_core::usage::UsageRecord],
) -> Result<Vec<(String, String)>, String> {
    let mut out = String::new();
    for r in records {
        out.push_str(&serde_json::to_string(r).map_err(|e| format!("序列化用量记录失败：{e}"))?);
        out.push('\n');
    }
    Ok(vec![
        (
            "manifest.json".into(),
            pretty_json(&manifest, "序列化诊断包清单")?,
        ),
        (
            "usage-summary.json".into(),
            pretty_json(&summary, "序列化用量汇总")?,
        ),
        ("usage.jsonl".into(), out),
    ])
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
    range: ExportRange,
) -> Result<(usize, Vec<(String, String)>), String> {
    use kotone_ai::agent::store::Conversation;
    use std::collections::{HashMap, HashSet};

    let summaries = store.list();
    let mut children = HashMap::<&str, Vec<&str>>::new();
    for s in &summaries {
        if let Some(parent) = s.parent.as_deref() {
            children.entry(parent).or_default().push(&s.id);
        }
    }
    let mut entries = Vec::new();
    let mut index_items = Vec::new();
    let mut main_count = 0;
    let mut subagent_count = 0;
    // 本机保留的主对话和后台记录已经由 ConversationStore 限量，此处不再单独截断。
    for summary in summaries.iter().filter(|s| s.parent.is_none()) {
        // 更新于窗口之后的对话也可能有窗口内的消息。
        if summary.created_at_ms >= range.end {
            continue;
        }
        let Ok(Some(mut main)) = store.load(&summary.id) else {
            continue;
        };
        let tasks = store.load_subagents(&main.id);
        let mut seen = HashSet::new();
        let mut threads: Vec<Conversation> = Vec::new();
        for id in tasks.iter().map(|s| s.conversation_id.as_str()).chain(
            children
                .get(main.id.as_str())
                .into_iter()
                .flatten()
                .copied(),
        ) {
            if !seen.insert(id) {
                continue;
            }
            if let Ok(Some(mut child)) = store.load(id) {
                if child.parent.as_deref() == Some(main.id.as_str())
                    && trim_thread(&mut child, range)
                {
                    threads.push(child);
                }
            }
        }
        if !trim_thread(&mut main, range) && threads.is_empty() {
            continue;
        }
        if main.messages.is_empty() {
            // 仅后台任务有活动时，保留不含原文的父索引，保证归属可核对。
            main.created_at_ms = threads.iter().map(|c| c.created_at_ms).min().unwrap();
            main.updated_at_ms = threads.iter().map(|c| c.updated_at_ms).max().unwrap();
        }
        let kept: HashSet<_> = threads.iter().map(|c| &c.id).collect();
        main.subagents = tasks
            .into_iter()
            .filter(|s| {
                kept.contains(&s.conversation_id)
                    && range.contains(s.started_at_ms)
                    && range.contains(s.updated_at_ms)
            })
            .map(|mut s| {
                s.summary = None;
                s.question = None;
                s.taint = None;
                s.turn = s.turn.filter(|t| range.contains(*t));
                s
            })
            .collect();
        if !main.subagents.is_empty() {
            let mut value = serde_json::to_value(&main.subagents)
                .map_err(|e| format!("序列化后台任务记录失败：{e}"))?;
            redact_json_value(&mut value);
            entries.push((
                format!("conversations/subagents/{}.json", main.id),
                pretty_json(&value, "序列化后台任务记录")?,
            ));
        }
        main_count += 1;
        subagent_count += threads.len();
        let child_count = threads.len();
        for conv in std::iter::once(main).chain(threads) {
            index_items.push(ExportedConversationSummary {
                id: conv.id.clone(),
                title: redact_text(&conv.title),
                created_at_ms: conv.created_at_ms,
                updated_at_ms: conv.updated_at_ms,
                message_count: conv.messages.len(),
                parent: conv.parent.clone(),
                subagent_count: if conv.parent.is_none() {
                    child_count
                } else {
                    0
                },
            });
            let mut value =
                serde_json::to_value(&conv).map_err(|e| format!("序列化对话记录失败：{e}"))?;
            redact_json_value(&mut value);
            entries.push((
                format!("conversations/{}.json", conv.id),
                pretty_json(&value, "序列化对话记录")?,
            ));
        }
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

/// 仅保留玩家可见的文本、计费数字和调用结果标记。标题、摘要和工具内容可能来自别的时段。
fn trim_thread(c: &mut kotone_ai::agent::store::Conversation, range: ExportRange) -> bool {
    use kotone_ai::agent::Message;
    c.auto_title = None;
    c.label = None;
    c.title.clear();
    c.subagents.clear();
    let mut first = u64::MAX;
    let mut last = 0;
    c.messages.retain_mut(|m| {
        let at = match m {
            Message::User { at_ms, .. }
            | Message::Assistant { at_ms, .. }
            | Message::Tool { at_ms, .. }
            | Message::Notice { at_ms, .. } => *at_ms,
        };
        if !range.contains(at) {
            return false;
        }
        first = first.min(at);
        last = last.max(at);
        match m {
            Message::User {
                attachments,
                context,
                text,
                source,
                ..
            } => {
                attachments.clear();
                context.clear();
                if c.parent.is_some()
                    || !matches!(
                        source.as_str(),
                        "chat" | "wake-voice" | "voice" | "assistant-text" | ""
                    )
                {
                    text.clear();
                }
            }
            Message::Assistant {
                reasoning,
                tool_calls,
                text,
                ..
            } => {
                reasoning.clear();
                for call in tool_calls {
                    if call.name == "say" && text.is_empty() {
                        if let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.arguments)
                        {
                            if let Some(spoken) = args.get("text").and_then(|v| v.as_str()) {
                                *text = spoken.to_owned();
                            }
                        }
                    }
                    call.arguments.clear();
                }
            }
            Message::Tool {
                content,
                images,
                display,
                ..
            } => {
                content.clear();
                images.clear();
                *display = None;
            }
            Message::Notice {
                compaction,
                recap,
                card,
                push,
                text,
                ..
            } => {
                *compaction = compaction.take().map(|_| String::new());
                *recap = None;
                *card = None;
                text.clear();
                if let Some(record) = push {
                    // 卡片可被原位更新；不把窗口之后的内容带到历史导出。
                    let current = record
                        .get("updatedAtMs")
                        .and_then(|v| v.as_u64())
                        .map_or(true, |t| range.contains(t));
                    let mut safe = serde_json::Map::new();
                    for key in ["plugin", "trigger"] {
                        if let Some(value) = record.get(key).and_then(|v| v.as_str()) {
                            safe.insert(key.into(), value.into());
                        }
                    }
                    if current {
                        if let Some(cells) =
                            record.pointer("/line/cells").and_then(|v| v.as_array())
                        {
                            let line: Vec<_> = cells
                                .iter()
                                .filter_map(|cell| cell.get("text")?.as_str())
                                .map(|s| serde_json::json!({"text":s}))
                                .collect();
                            safe.insert("line".into(), serde_json::json!({"cells":line}));
                        }
                    }
                    *record = serde_json::Value::Object(safe);
                }
            }
        }
        true
    });
    if c.messages.is_empty() {
        return false;
    }
    c.created_at_ms = first;
    c.updated_at_ms = last;
    true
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

fn package_readme(report_id: &str, scope: ConversationScope) -> String {
    let conv_note = match scope {
        ConversationScope::None => "本包不含对话记录。\n".to_string(),
        ConversationScope::Window | ConversationScope::All => {
            let range = if scope == ConversationScope::All {
                "截至导出时本机保留的全部历史会话，包括所选时段之外的会话"
            } else {
                "仅所选时段内的会话"
            };
            format!("conversations/ 的导出范围为{range}。可能包含语音识别出的文字和后台任务记录。已移除附件、工具参数与返回正文、推理和跨段摘要。分享前请检查。\n")
        }
    };
    format!(
        "Kotone 脱敏诊断包（Schema v{PACKAGE_SCHEMA_VERSION}）\n\
         报告编号：{report_id}\n\n\
         本包不含录音和热词表。用量与日志从 windowStartIso 起，到 windowEndIso 之前。设备与运行状态是导出时的快照。\n\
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

fn read_sanitized_log(range: ExportRange) -> String {
    let path = kotone_core::settings::kotone_dir().join("kotone.log");
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    // 先过滤再限长，避免本周日志把上周的记录挤出窗口。
    let raw = String::from_utf8_lossy(&bytes);
    let mut budget = MAX_LOG_BYTES;
    let mut lines: Vec<_> = raw
        .lines()
        .rev()
        .filter(|line| log_epoch_ms(line).is_some_and(|ms| range.contains(ms)))
        .map(redact_log_line)
        .take_while(|line| {
            let Some(left) = budget.checked_sub(line.len() + 1) else {
                return false;
            };
            budget = left;
            true
        })
        .collect();
    lines.reverse();
    lines.join("\n")
}

fn log_epoch_ms(line: &str) -> Option<u64> {
    let (ts, _) = line.strip_prefix('[')?.split_once(']')?;
    let (secs, millis) = ts.split_once('.')?;
    if millis.len() != 3 || !millis.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms = millis.parse::<u64>().ok()?;
    secs.parse::<u64>().ok()?.checked_mul(1000)?.checked_add(ms)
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
    redact_secrets(&redacted)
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
            log_epoch_ms("[1757230000.123] overlay show"),
            Some(1757230000123)
        );
        assert_eq!(log_epoch_ms("not a log line"), None);
        assert_eq!(log_epoch_ms("[1.123"), None);
        assert_eq!(log_epoch_ms("[1.1234] wrong format"), None);
        assert_eq!(
            redact_log_line("[1.000] auth=Bearer abcdefghijklm"),
            "[1.000] auth=Bearer [REDACTED]"
        );
    }

    #[test]
    fn beijing_weeks_are_half_open_and_independent_of_local_timezone() {
        let monday = 1_797_177_600_000;
        assert_eq!(
            kotone_core::clock::utc_iso_millis(monday),
            "2026-12-13T16:00:00.000Z"
        );
        let current = DiagnosticWindow::ThisWeek.range(monday + 12345);
        let previous = DiagnosticWindow::LastWeek.range(monday + 12345);
        assert_eq!(current.start, Some(monday));
        assert_eq!(previous.start, Some(monday - 604_800_000));
        assert_eq!(previous.end, monday);
        assert!(!previous.contains(monday));
        assert!(previous.contains(monday - 1));
        assert!(current.contains(monday));
        assert!(!current.contains(monday + 12345));
        assert!(DiagnosticWindow::parse("mistyped").is_err());
    }

    #[test]
    fn usage_receipt_only_has_manifest_summary_and_matching_ledger() {
        use kotone_core::usage::{summarize_window, UsageLedger};
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("usage.jsonl");
        std::fs::write(
            file.with_extension("1.jsonl"),
            "{\"atMs\":9}\n{\"atMs\":10}\n",
        )
        .unwrap();
        std::fs::write(&file, "{\"atMs\":11}\ninvalid\n{\"atMs\":12}\n").unwrap();
        let (rows, errors) = UsageLedger::new(file).read_window(10, Some(12));
        assert!(errors);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].at_ms, 10);
        assert_eq!(rows[1].at_ms, 11);
        let summary = summarize_window(&rows, "lastWeek", Some(10), |_| false);
        let manifest = Manifest {
            schema_version: PACKAGE_SCHEMA_VERSION,
            report_id: "test",
            generated_at: kotone_core::clock::utc_iso_millis(20),
            app_version: "test",
            window: "lastWeek",
            window_start_iso: Some(kotone_core::clock::utc_iso_millis(10)),
            window_end_iso: kotone_core::clock::utc_iso_millis(12),
            conversation_scope: ConversationScope::None,
            usage_only: true,
            usage_read_errors: errors,
            contains_recognition_text: false,
            contains_audio: false,
            contains_hotwords: false,
            contains_usage: true,
            contains_conversations: false,
            usage_record_count: rows.len(),
            conversation_count: 0,
        };
        let entries = usage_entries(&manifest, &summary, &rows).unwrap();
        assert_eq!(
            entries.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            ["manifest.json", "usage-summary.json", "usage.jsonl"]
        );
        assert!(entries[0].1.contains("\"usageReadErrors\": true"));
        assert!(entries[0].1.contains("\"conversationScope\": \"none\""));
        assert!(entries[1].1.contains("\"recordCount\": 2"));
        assert_eq!(entries[2].1.lines().count(), 2);
    }

    #[test]
    fn feedback_clips_messages_and_removes_hidden_payloads() {
        use kotone_ai::agent::store::Conversation;
        let mut c: Conversation = serde_json::from_value(serde_json::json!({
            "version":1,"id":"c-1-1","title":"PRIVATE","autoTitle":"PRIVATE","createdAtMs":1,"updatedAtMs":99,
            "messages":[
                {"role":"user","atMs":9,"text":"PRIVATE"},
                {"role":"user","atMs":10,"text":"question","source":"chat","context":"PRIVATE"},
                {"role":"assistant","atMs":11,"text":"","reasoning":"PRIVATE","toolCalls":[
                    {"name":"say","id":"tool","arguments":"{\"text\":\"answer\",\"other\":\"PRIVATE\"}"}]},
                {"role":"tool","atMs":12,"content":"PRIVATE","callId":"tool","name":"say","isError":true,"display":{"body":"PRIVATE"}},
                {"role":"notice","atMs":13,"text":"PRIVATE","compaction":"PRIVATE","push":{"trigger":"abc","card":"PRIVATE","updatedAtMs":20,"line":{"cells":[{"text":"PRIVATE"}]}}},
                {"role":"user","atMs":20,"text":"PRIVATE"}
            ]
        })).unwrap();
        assert!(trim_thread(
            &mut c,
            ExportRange {
                start: Some(10),
                end: 20
            }
        ));
        let value = serde_json::to_value(&c).unwrap();
        assert_eq!(c.messages.len(), 4);
        assert_eq!((c.created_at_ms, c.updated_at_ms), (10, 13));
        assert_eq!(value["messages"][1]["text"], "answer");
        assert_eq!(value["messages"][2]["isError"], true);
        assert!(!value.to_string().contains("PRIVATE"));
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
    fn conversation_scope_requires_opt_in_and_never_affects_receipts() {
        let selected = DiagnosticWindow::LastWeek.range(1_797_177_600_123);
        for (include, all, usage_only, expected) in [
            (false, true, false, ConversationScope::None),
            (true, true, true, ConversationScope::None),
            (true, false, true, ConversationScope::None),
            (true, false, false, ConversationScope::Window),
            (true, true, false, ConversationScope::All),
        ] {
            let scope = ConversationScope::for_export(include, all, usage_only);
            assert_eq!(scope, expected);
            let messages = scope.range(selected, 1_797_177_600_123);
            assert_eq!(messages.is_none(), expected == ConversationScope::None);
        }
        assert_eq!(serde_json::to_value(ConversationScope::All).unwrap(), "all");
        assert_eq!(
            serde_json::to_value(ConversationScope::Window).unwrap(),
            "window"
        );
        assert!(package_readme("id", ConversationScope::All).contains("全部历史会话"));
        assert!(package_readme("id", ConversationScope::Window).contains("仅所选时段"));
    }

    #[test]
    fn last_weeks_ledger_can_accompany_older_and_newer_conversations() {
        use kotone_ai::agent::store::ConversationStore;
        use kotone_core::usage::{UsageLedger, UsageRecord};
        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();
        let ledger = UsageLedger::new(dir.path().join("usage.jsonl"));
        let now = 1_797_177_601_000;
        let week = DiagnosticWindow::LastWeek.range(now);
        let start = week.start.unwrap();
        for (at, text) in [
            (start - 1, "older"),
            (start, "selected"),
            (week.end, "newer"),
            (now + 1, "future"),
        ] {
            ledger
                .append(&UsageRecord {
                    at_ms: at,
                    ..Default::default()
                })
                .unwrap();
            let mut c = store.create();
            c.created_at_ms = at;
            c.messages.push(
                serde_json::from_value(serde_json::json!({
                    "role":"user","atMs":at,"text":text,"source":"chat","context":"hidden"
                }))
                .unwrap(),
            );
            store.save(&mut c).unwrap();
        }
        let collect = |scope: ConversationScope| {
            let (count, entries) =
                collect_conversation_entries(&store, scope.range(week, now).unwrap()).unwrap();
            (
                count,
                entries
                    .into_iter()
                    .map(|(_, body)| body)
                    .collect::<String>(),
            )
        };
        let (count, all) = collect(ConversationScope::All);
        assert_eq!(count, 3);
        assert!(all.contains("older") && all.contains("selected") && all.contains("newer"));
        assert!(!all.contains("hidden") && !all.contains("future"));
        let (count, window) = collect(ConversationScope::Window);
        assert_eq!(count, 1);
        assert!(
            window.contains("selected") && !window.contains("older") && !window.contains("newer")
        );
        let (charges, errors) = ledger.read_window(start, Some(week.end));
        assert!(!errors);
        assert_eq!(charges.len(), 1);
        assert_eq!(charges[0].at_ms, start);
    }

    #[test]
    fn only_in_window_background_messages_keep_an_empty_parent() {
        use kotone_ai::agent::store::ConversationStore;
        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();
        let message = |at, body| {
            serde_json::from_value(serde_json::json!({
                "role":"assistant", "atMs":at, "text":body
            }))
            .unwrap()
        };
        let mut main = store.create();
        main.created_at_ms = 1;
        main.messages.push(message(5, "outside-before"));
        main.messages.push(message(20, "outside-after"));
        store.save(&mut main).unwrap();
        let mut child = store.create();
        child.created_at_ms = 8;
        child.parent = Some(main.id.clone());
        child.messages.push(message(9, "outside-previous"));
        child.messages.push(message(10, "inside"));
        store.save(&mut child).unwrap();
        let mut other = store.create();
        other.created_at_ms = 20;
        other.parent = Some(main.id.clone());
        other.messages.push(message(20, "outside-later"));
        store.save(&mut other).unwrap();

        let (count, entries) = collect_conversation_entries(
            &store,
            ExportRange {
                start: Some(10),
                end: 20,
            },
        )
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(entries.len(), 3); // index + parent + child
        assert!(!entries
            .iter()
            .any(|(_, json)| json.contains("outside") || json.contains(&other.id)));
        let thread = |id: &str| {
            let (_, json) = entries
                .iter()
                .find(|(k, _)| k == &format!("conversations/{id}.json"))
                .unwrap();
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        };
        assert_eq!(thread(&main.id)["messages"], serde_json::json!([]));
        assert_eq!(thread(&child.id)["messages"][0]["text"], "inside");
        let (count, all) =
            collect_conversation_entries(&store, DiagnosticWindow::All.range(21)).unwrap();
        assert_eq!(count, 1);
        assert_eq!(all.len(), 4);
        assert!(all
            .iter()
            .any(|(_, json)| json.contains("outside-previous")));
        assert!(all.iter().any(|(_, json)| json.contains("outside-later")));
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

        let (main_count, entries) = collect_conversation_entries(
            &store,
            ExportRange {
                start: Some(0),
                end: u64::MAX,
            },
        )
        .unwrap();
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
