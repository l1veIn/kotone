//! 语音输入插件（ADR 070 / 阶段 3B）：把玩家说的话处理一下再发，管理各游戏的输入方案、频道切换、热词推送与
//! 识别记录。走插件桥（ADR 065），编进 Kotone、在 Kotone 进程里跑（进程内传输），默认开着。
//!
//! 能力构成：
//! - 文字处理（[`pipeline`]、[`process`]）：屏蔽词在本地；润色、翻译经插件桥用伙伴的模型 `kotone/model.chat`；
//! - 识别记录（[`records`]）：插件数据目录里的 JSONL；
//! - 游戏输入方案与热词（[`profiles`]）：内置通用 `*` 与主流游戏预设，持久化到插件数据目录 `profiles.json`，
//!   并在 `on_start` 启动轻量后台任务监听前台窗口、随前台方案变化向地基 ASR 推送热词；
//! - 频道与发送：`voice-input.channel.next` / `voice-input.channel.current` 维护各方案切到的频道并同步进 `[state]`，
//!   `voice-input.send` 与 `voice-input.resend` 经地基纯净 OS 原语 `kotone/input.send_chat` 执行物理按键与粘贴；
//! - 四页 MCP App：「概览」「识别记录」「文字处理」「游戏方案」，加「没发出去」卡片；
//! - 升级（ADR 072）：[`upgrade`] 与 [`profiles::import_old_profiles`]，外壳启动时调。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use kotone_plugin::bridge::{
    ErrorKind, ForegroundWindowResult, ModelChatParams, ModelMessage, SendChatSequenceParams,
    MAX_CHAT_SEQUENCE_LINES, MAX_CHAT_SEQUENCE_LINE_CHARS,
};
use kotone_plugin::sdk::{Bridge, Context, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

pub mod cancel;
pub mod pipeline;
pub mod process;
pub mod profiles;
pub mod records;
pub mod settings;
pub mod upgrade;
pub mod wav;

use pipeline::{PipelineStepTrace, PostProcessPipeline, ProcessingCancelToken, ProcessingContext};
use process::client::{ChatRequest, Model};
use process::{blocklist, polish};
use profiles::{InputProfile, SaveProfile, GENERIC_ID};
use records::{Outcome, Place, Record};
use settings::{Prefs, Step};

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 技能（`skills/<名字>/SKILL.md`，（名字，文字））：她的上下文里只放名字和一句描述，要用时读全文（锚点原则 5）。
pub const SKILLS: &[(&str, &str)] = &[(
    "voice-input",
    include_str!("../skills/voice-input/SKILL.md"),
)];
/// 给玩家看的字的翻译（`messages/<语言>.json`，（语言，文字））：清单里写的中文就是键（ADR 066“国际化”）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/en.json"))];
/// 「概览」页的地址（清单 `[[pages]]` 第一页）。
pub const HOME_PAGE: &str = "ui://voice-input/home";
/// 「识别记录」页的地址。
pub const RECORDS_PAGE: &str = "ui://voice-input/records";
/// 「文字处理」页的地址。
pub const PROCESSING_PAGE: &str = "ui://voice-input/processing";
/// 「游戏方案」页的地址。
pub const PROFILES_PAGE: &str = "ui://voice-input/profiles";
/// 「概览」页（MCP App）的 HTML，文字还没嵌进去（[`app_html`]）。
pub const HOME_APP: &str = include_str!("../app/home.html");
/// 「识别记录」页（MCP App）的 HTML，文字还没嵌进去（[`app_html`]）。
pub const RECORDS_APP: &str = include_str!("../app/records.html");
/// 「文字处理」页的 HTML。
pub const PROCESSING_APP: &str = include_str!("../app/processing.html");
/// 「游戏方案」页的 HTML。
pub const PROFILES_APP: &str = include_str!("../app/profiles.html");
/// “没发出去”的卡片（清单 `[[cards]]`，ADR 070 第 2 期）：“语音输入”自动化发不出去时放，上面的“重发”调 `voice-input.resend`。
pub const FAILED_CARD: &str = "ui://voice-input/cards/failed";
/// [`FAILED_CARD`] 的页面。
pub const FAILED_APP: &str = include_str!("../app/failed.html");
/// 自带的自动化（`automations/*.luau`，编进来：（文件名，文字））。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    ("talk.luau", include_str!("../automations/talk.luau")),
    (
        "channel-next.luau",
        include_str!("../automations/channel-next.luau"),
    ),
    (
        "resend-last.luau",
        include_str!("../automations/resend-last.luau"),
    ),
    (
        "toggle-processing.luau",
        include_str!("../automations/toggle-processing.luau"),
    ),
    (
        "cycle-processing.luau",
        include_str!("../automations/cycle-processing.luau"),
    ),
];
/// 页面里放文字的那个位置：`const MESSAGES = /*KOTONE_MESSAGES*/{};`。
pub const MESSAGES_SLOT: &str = "/*KOTONE_MESSAGES*/{}";
/// 插件 id。
pub const ID: &str = "voice-input";
/// `voice-input.records` 不给 `limit` 时回几条。
pub const RECORDS_LIMIT: usize = 50;
/// “重发”不知道发回哪个窗口、前台又不可发时的说法。
pub const NO_WINDOW_TO_RESEND: &str =
    "不知道发回哪个窗口（游戏没开着，或者找不到它的窗口）：先打开游戏、切回游戏再点“重发”";

/// 前台监听轮询周期（轻量只读，只在方案/热词变化时推热词和写状态）。
const FOREGROUND_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// 插件运行时共享状态（按 `server()` 实例隔离）。
#[derive(Default)]
struct RuntimeState {
    /// 每个游戏方案当前切到的频道 id（缺省走该方案的默认频道）。
    channel: HashMap<String, String>,
    /// 当前前台匹配到的方案 id。
    active_profile: Option<String>,
    /// 最近一次已推送到地基 ASR 的热词表（去重用）。
    last_hotwords: Option<Vec<String>>,
}

/// 当 `PluginServer` 关闭、工具闭包被释放时通知后台前台监听任务退出。
struct StopOnDrop(tokio::sync::watch::Sender<bool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

/// 语音输入插件。
pub fn server() -> PluginServer {
    let runtime = Arc::new(Mutex::new(RuntimeState::default()));
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let stop_guard = Arc::new(StopOnDrop(stop_tx));

    let rt_list = runtime.clone();
    let rt_save = runtime.clone();
    let rt_delete = runtime.clone();
    let rt_reset = runtime.clone();
    let rt_next = runtime.clone();
    let rt_current = runtime.clone();
    let rt_send = runtime.clone();
    let rt_resend = runtime.clone();
    let rt_start = runtime.clone();

    let guard_list = stop_guard.clone();
    let guard_send = stop_guard;

    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool("voice-input.filter", filter_tool)
        .tool("voice-input.polish", polish_tool)
        .tool("voice-input.translate", translate_tool)
        .tool("voice-input.process", process_tool)
        .tool("voice-input.mark", mark_tool)
        .tool("voice-input.resend", move |ctx, args| {
            let rt = rt_resend.clone();
            async move { resend_tool(ctx, args, rt).await }
        })
        .tool("voice-input.try", try_tool)
        .tool("voice-input.status", status_tool)
        .tool("voice-input.records", records_tool)
        .tool("voice-input.records.delete", delete_tool)
        .tool("voice-input.records.clear", clear_tool)
        .tool("voice-input.audio", audio_tool)
        .tool("voice-input.blocklist", blocklist_tool)
        .tool("voice-input.profiles.list", move |ctx, args| {
            let rt = rt_list.clone();
            let _guard = guard_list.clone();
            async move { profiles_list_tool(ctx, args, rt).await }
        })
        .tool("voice-input.profiles.save", move |ctx, args| {
            let rt = rt_save.clone();
            async move { profiles_save_tool(ctx, args, rt).await }
        })
        .tool("voice-input.profiles.delete", move |ctx, args| {
            let rt = rt_delete.clone();
            async move { profiles_delete_tool(ctx, args, rt).await }
        })
        .tool("voice-input.profiles.reset", move |ctx, args| {
            let rt = rt_reset.clone();
            async move { profiles_reset_tool(ctx, args, rt).await }
        })
        .tool("voice-input.channel.next", move |ctx, args| {
            let rt = rt_next.clone();
            async move { channel_next_tool(ctx, args, rt).await }
        })
        .tool("voice-input.channel.current", move |ctx, args| {
            let rt = rt_current.clone();
            async move { channel_current_tool(ctx, args, rt).await }
        })
        .tool("voice-input.send", move |ctx, args| {
            let rt = rt_send.clone();
            let _guard = guard_send.clone();
            async move { send_tool(ctx, args, rt).await }
        })
        .on_start(move |bridge| {
            let rt = rt_start.clone();
            let stop_rx = stop_rx.clone();
            async move { foreground_watcher(bridge, rt, stop_rx).await }
        })
        .app(HOME_PAGE, app_html(HOME_APP))
        .app(RECORDS_PAGE, app_html(RECORDS_APP))
        .app(PROCESSING_PAGE, app_html(PROCESSING_APP))
        .app(PROFILES_PAGE, app_html(PROFILES_APP))
        .app(FAILED_CARD, app_html(FAILED_APP))
}

/// 一页的 HTML，`messages/*.json` 嵌进 [`MESSAGES_SLOT`]（`</` 换成 `<\/`，不让文字结束 `<script>`）。
pub fn app_html(app: &str) -> String {
    let messages: serde_json::Map<String, Value> = MESSAGES
        .iter()
        .map(|(lang, text)| {
            let parsed: Value =
                serde_json::from_str(text).expect("messages/*.json 是 JSON（测试锁着）");
            (lang.to_string(), parsed)
        })
        .collect();
    let json = Value::Object(messages).to_string().replace("</", "<\\/");
    app.replacen(MESSAGES_SLOT, &json, 1)
}

/// 伙伴的模型（插件桥 `kotone/model.chat`：玩家给她选的那条 API 连接、同一个 Key）。只有工具调用里能问。
pub struct BridgeModel(pub Bridge);

impl Model for BridgeModel {
    fn chat(
        &self,
        request: ChatRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + '_>>
    {
        Box::pin(async move {
            self.0
                .model_chat(ModelChatParams {
                    messages: request
                        .messages
                        .into_iter()
                        .map(|m| ModelMessage {
                            role: m.role,
                            content: m.content,
                        })
                        .collect(),
                    temperature: Some(f64::from(request.temperature)),
                    max_tokens: Some(request.max_tokens),
                })
                .await
                .map_err(|e| e.message)
        })
    }
}

/// 现在的设置（读不到就是清单的默认值）。
async fn prefs(ctx: &Context) -> Prefs {
    match ctx.bridge().settings().await {
        Ok(values) => Prefs::from_values(&values.values),
        Err(_) => Prefs::default(),
    }
}

/// 伙伴的模型能不能用：（能，不能的原因）。
async fn key_status(ctx: &Context) -> (bool, Option<String>) {
    match ctx.bridge().model_status().await {
        Ok(status) => (status.ready, status.reason),
        Err(e) => (false, Some(e.message)),
    }
}

/// 没有 Key 时润色、翻译那句话。
fn no_key(step: Step, reason: Option<&str>) -> String {
    let why = reason.unwrap_or("她还没有能用的模型");
    format!(
        "{}要 Key（用她的模型）：{why}。在「设置」→「API 连接」给她选一条带 Key 的连接",
        step.name()
    )
}

fn text_arg(args: &Value) -> Result<String, ToolError> {
    args["text"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::new("text 不能是空的"))
}

fn steps_arg(args: &Value) -> Result<Option<Vec<Step>>, ToolError> {
    let Some(list) = args.get("steps").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let mut steps = Vec::new();
    for item in list.as_array().into_iter().flatten() {
        let step = item.as_str().and_then(Step::from_id).ok_or_else(|| {
            ToolError::new(format!("没有 {item} 这一步（filter、polish、translate）"))
        })?;
        if !steps.contains(&step) {
            steps.push(step);
        }
    }
    Ok(Some(steps))
}

/// 跑一步（单独用的 `filter` / `polish` / `translate`）。
async fn one_step(
    ctx: &Context,
    step: Step,
    config: Value,
    text: String,
) -> Result<String, ToolError> {
    let mut prefs = prefs(ctx).await;
    prefs.polish_required = true;
    prefs.translate_required = true;
    let mut step_config = prefs.step_config(step);
    if let (Some(into), Some(from)) = (step_config.config.as_object_mut(), config.as_object()) {
        into.extend(from.clone());
    }
    if step.needs_model() {
        let (ready, reason) = key_status(ctx).await;
        if !ready {
            return Err(ToolError::new(no_key(step, reason.as_deref())));
        }
    }
    let registry = registry(ctx)?;
    let pipeline = PostProcessPipeline::compile(
        &pipeline::PostProcessingConfig::with_pipeline(
            true,
            pipeline::PipelineConfig {
                id: step.id().into(),
                display_name: step.name().into(),
                steps: vec![step_config],
            },
        ),
        &registry,
    )
    .map_err(ToolError::new)?;
    let cancel = cancel_with(ctx);
    let result = pipeline
        .run(text, &ProcessingContext::default(), cancel.token.clone())
        .await;
    result
        .map(|r| r.final_text)
        .map_err(|e| ToolError::new(format!("{}失败：{}", step.name(), e.message)))
}

fn registry(ctx: &Context) -> Result<pipeline::ProcessorRegistry, ToolError> {
    let mut registry = pipeline::ProcessorRegistry::new();
    process::register_with_model(&mut registry, Arc::new(BridgeModel(ctx.bridge().clone())))
        .map_err(ToolError::new)?;
    Ok(registry)
}

/// 工具调用被取消时跟着取消的令牌（丢掉时停下盯着的那个任务）。
struct CancelWith {
    token: ProcessingCancelToken,
    watcher: tokio::task::JoinHandle<()>,
}

impl Drop for CancelWith {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

fn cancel_with(ctx: &Context) -> CancelWith {
    let token = ProcessingCancelToken::default();
    let (ctx2, token2) = (ctx.clone(), token.clone());
    let watcher = tokio::spawn(async move {
        ctx2.cancelled().await;
        token2.cancel();
    });
    CancelWith { token, watcher }
}

async fn filter_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let text = text_arg(&args)?;
    let out = one_step(&ctx, Step::Filter, json!({}), text.clone()).await?;
    Ok(ToolOutput::json(
        json!({ "changed": out != text, "text": out }),
    ))
}

async fn polish_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let text = text_arg(&args)?;
    let mut config = json!({});
    if let Some(style) = args["style"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if polish::style_prompt(style).is_none() {
            return Err(ToolError::new(format!(
                "没有「{style}」这种润色风格（{}）",
                polish::style_names().join("、")
            )));
        }
        config = json!({ "style": style });
    }
    let out = one_step(&ctx, Step::Polish, config, text).await?;
    Ok(ToolOutput::json(json!({ "text": out })))
}

async fn translate_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let text = text_arg(&args)?;
    let config = match args["to"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        Some(to) => json!({ "targetLang": to }),
        None => json!({}),
    };
    let out = one_step(&ctx, Step::Translate, config, text).await?;
    Ok(ToolOutput::json(json!({ "text": out })))
}

/// 照设置（或给的几步）跑一遍的结果。
struct Ran {
    source_text: String,
    text: String,
    duration_ms: u64,
    steps: Vec<PipelineStepTrace>,
    skipped: Vec<Value>,
    /// 整次失败了：（给玩家看的原因，是不是取消了）。
    failed: Option<(String, bool)>,
}

impl Ran {
    fn steps_json(&self) -> Value {
        Value::Array(
            self.steps
                .iter()
                .map(|t| {
                    let mut item = json!({
                        "step": t.step_id,
                        "name": Step::from_id(&t.step_id).map(Step::name).unwrap_or(&t.display_name),
                        "durationMs": t.duration_ms,
                        "outcome": t.outcome,
                    });
                    if let Some(error) = &t.error {
                        item["error"] = json!(error);
                    }
                    item
                })
                .collect(),
        )
    }
}

async fn run(ctx: &Context, text: String, only: Option<Vec<Step>>, prefs: &Prefs) -> Ran {
    let started = Instant::now();
    let mut steps = only.unwrap_or_else(|| prefs.steps_on());
    let mut skipped = Vec::new();
    if steps.iter().any(|s| s.needs_model()) {
        let (ready, reason) = key_status(ctx).await;
        if !ready {
            steps.retain(|step| {
                if step.needs_model() {
                    skipped.push(
                        json!({ "step": step.id(), "reason": no_key(*step, reason.as_deref()) }),
                    );
                    false
                } else {
                    true
                }
            });
        }
    }
    let mut ran = Ran {
        source_text: text.clone(),
        text: text.clone(),
        duration_ms: 0,
        steps: Vec::new(),
        skipped,
        failed: None,
    };
    if steps.is_empty() {
        return ran;
    }
    let compiled = registry(ctx).and_then(|registry| {
        PostProcessPipeline::compile(&prefs.pipeline(&steps), &registry).map_err(ToolError::new)
    });
    let pipeline = match compiled {
        Ok(p) => p,
        Err(e) => {
            ran.failed = Some((e.0, false));
            ran.duration_ms = started.elapsed().as_millis() as u64;
            return ran;
        }
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(usize, usize, String)>();
    let reporter = {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            while let Some((index, total, name)) = rx.recv().await {
                ctx.progress_of(index as f64, Some(total as f64), Some(format!("{name}中")))
                    .await;
            }
        })
    };
    let observer = move |p: pipeline::PipelineStepProgress| {
        let name = Step::from_id(&p.step_id).map(Step::name).unwrap_or("处理");
        let _ = tx.send((p.index, p.total, name.to_string()));
    };
    let cancel = cancel_with(ctx);
    let result = pipeline
        .run_with_progress(
            text,
            &ProcessingContext::default(),
            cancel.token.clone(),
            Some(&observer),
        )
        .await;
    drop(observer);
    let _ = reporter.await;
    ran.duration_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(r) => {
            ran.text = r.final_text;
            ran.steps = r.trace;
        }
        Err(e) => {
            let cancelled = e.kind == pipeline::ProcessErrorKind::Cancelled;
            let name = Step::from_id(&e.step_id).map(Step::name).unwrap_or("处理");
            ran.failed = Some((
                if cancelled {
                    "停下了，这一句不发".to_string()
                } else {
                    format!("{name}失败了，这一句不发：{}", e.message)
                },
                cancelled,
            ));
            ran.steps = e.trace;
        }
    }
    ran
}

fn data_dir(bridge: &Bridge) -> Option<PathBuf> {
    bridge.dirs().map(|d| PathBuf::from(d.data))
}

fn require_data_dir(ctx: &Context) -> Result<PathBuf, ToolError> {
    data_dir(ctx.bridge())
        .ok_or_else(|| ToolError::new("Kotone 没给这个插件数据目录，数据没地方放"))
}

fn records_dir(ctx: &Context) -> Result<PathBuf, ToolError> {
    ctx.bridge()
        .dirs()
        .map(|d| records::records_dir(Path::new(&d.data)))
        .ok_or_else(|| ToolError::new("Kotone 没给这个插件数据目录，识别记录没地方放"))
}

fn load_profiles(bridge: &Bridge) -> Vec<InputProfile> {
    match data_dir(bridge) {
        Some(dir) => profiles::list_in(&dir),
        None => profiles::builtin_profiles(),
    }
}

/// 一条新记录的 id（`vi-<毫秒>-<序号>`）。
fn new_record_id() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "vi-{}-{:x}",
        chrono::Utc::now().timestamp_millis(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

async fn process_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let text = text_arg(&args)?;
    let only = steps_arg(&args)?;
    let dir = records_dir(&ctx)?;
    let prefs = prefs(&ctx).await;
    let ran = run(&ctx, text, only, &prefs).await;
    let id = new_record_id();
    let (outcome, error) = match &ran.failed {
        None => (Outcome::Processed, None),
        Some((why, true)) => (Outcome::Cancelled, Some(why.clone())),
        Some((why, false)) => (Outcome::Error, Some(why.clone())),
    };
    let record = Record {
        session_id: id.clone(),
        ts: now(),
        engine_id: String::new(),
        profile_id: None,
        final_text: if ran.failed.is_some() {
            String::new()
        } else {
            ran.text.clone()
        },
        source_text: Some(ran.source_text.clone()),
        process_duration_ms: Some(ran.duration_ms),
        audio_ms: 0,
        first_partial_ms: None,
        finalize_latency_ms: None,
        outcome,
        error,
        audio_file: None,
        game: None,
        channel: None,
        window: None,
    };
    let kept = records::append_in(&dir, &record, &prefs.records);
    if let Some((why, _)) = ran.failed {
        return Err(ToolError::new(why));
    }
    if let Err(e) = kept {
        ctx.bridge()
            .log(
                kotone_plugin::sdk::LogLevel::Warning,
                &format!("识别记录没写上：{e}"),
            )
            .await;
    }
    Ok(ToolOutput::json(json!({
        "text": ran.text,
        "sourceText": ran.source_text,
        "record": id,
        "steps": ran.steps_json(),
        "skipped": ran.skipped,
    })))
}

async fn try_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let text = text_arg(&args)?;
    let only = steps_arg(&args)?;
    let prefs = prefs(&ctx).await;
    let ran = run(&ctx, text, only, &prefs).await;
    if let Some((why, _)) = &ran.failed {
        return Err(ToolError::new(why.clone()));
    }
    Ok(ToolOutput::json(json!({
        "text": ran.text,
        "sourceText": ran.source_text,
        "durationMs": ran.duration_ms,
        "steps": ran.steps_json(),
        "skipped": ran.skipped,
    })))
}

fn place(value: &Value) -> Option<Place> {
    Some(Place {
        id: value.get("id")?.as_str()?.to_string(),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

async fn mark_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let id = args["record"]
        .as_str()
        .ok_or_else(|| ToolError::new("要给 record"))?
        .to_string();
    let sent = match args["result"].as_str() {
        Some("sent") => true,
        Some("failed") => false,
        _ => return Err(ToolError::new("result 是 sent 或 failed")),
    };
    let receipt = args.get("receipt").cloned().unwrap_or(Value::Null);
    let dir = records_dir(&ctx)?;
    let updated = records::update_in(&dir, &id, |r| {
        r.outcome = if sent { Outcome::Sent } else { Outcome::Error };
        r.error = (!sent).then(|| {
            receipt["reason"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("没发出去")
                .to_string()
        });
        if let Some(game) = receipt.get("game").and_then(place) {
            r.game = Some(game);
        }
        if let Some(channel) = receipt.get("channel").and_then(place) {
            r.channel = Some(channel);
        }
        if let Some(window) = receipt.get("window").and_then(Value::as_u64) {
            r.window = Some(window);
        }
    })
    .map_err(ToolError::new)?;
    Ok(ToolOutput::json(json!({
        "record": id,
        "outcome": if sent { "sent" } else { "error" },
        "found": updated.is_some(),
    })))
}

// ---------------------------------------------------------------- 前台监听与热词推送

/// 后台前台监听任务：定期读取当前前台窗口，按进程名匹配方案并推送热词到地基 ASR，同时更新状态表。
async fn foreground_watcher(
    bridge: Bridge,
    runtime: Arc<Mutex<RuntimeState>>,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        if *stop_rx.borrow() {
            break;
        }
        if !sync_foreground_once(&bridge, &runtime, false).await {
            break;
        }
        tokio::select! {
            _ = stop_rx.changed() => break,
            _ = tokio::time::sleep(FOREGROUND_POLL_INTERVAL) => {}
        }
    }
}

/// 执行一次前台窗口检查与热词/状态同步。返回 `false` 表示桥已断开或不允许继续轮询。
async fn sync_foreground_once(
    bridge: &Bridge,
    runtime: &Arc<Mutex<RuntimeState>>,
    force_hotwords: bool,
) -> bool {
    let fg = match bridge.window_foreground().await {
        Ok(fg) => fg,
        Err(err) => {
            return !matches!(
                err.kind,
                Some(ErrorKind::Denied | ErrorKind::MethodNotFound) | None
            );
        }
    };
    let all = load_profiles(bridge);
    let process = (!fg.is_kotone && !fg.is_desktop)
        .then_some(fg.process.as_deref())
        .flatten();
    let (matched, _) = profiles::match_process(&all, process);
    let words = matched.hotwords.clone();
    let profile_id = matched.id.clone();

    let (profile_changed, words_changed, channels_snapshot) = {
        let mut guard = runtime.lock().unwrap_or_else(|p| p.into_inner());
        let profile_changed = guard.active_profile.as_deref() != Some(profile_id.as_str());
        let words_changed = force_hotwords || guard.last_hotwords.as_ref() != Some(&words);
        guard.active_profile = Some(profile_id.clone());
        if words_changed {
            guard.last_hotwords = Some(words.clone());
        }
        // 清理已不存在的方案/频道残留
        let valid_ids: std::collections::HashSet<&str> =
            all.iter().map(|p| p.id.as_str()).collect();
        guard.channel.retain(|pid, cid| {
            valid_ids.contains(pid.as_str())
                && all
                    .iter()
                    .find(|p| &p.id == pid)
                    .is_some_and(|p| p.effective_channels().iter().any(|c| &c.id == cid))
        });
        (profile_changed, words_changed, guard.channel.clone())
    };

    if words_changed {
        let _ = bridge.hearing_set_hotwords(words).await;
    }
    if profile_changed || force_hotwords {
        let _ = bridge
            .state_patch(json!({
                "activeProfile": profile_id,
                "channel": channels_snapshot,
            }))
            .await;
    }
    true
}

// ---------------------------------------------------------------- 游戏方案管理工具（仅页面）

async fn profiles_list_tool(
    ctx: Context,
    _args: Value,
    runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let all = load_profiles(ctx.bridge());
    let active = match ctx.bridge().window_foreground().await {
        Ok(fg) => {
            let proc_name = (!fg.is_kotone && !fg.is_desktop)
                .then_some(fg.process.as_deref())
                .flatten();
            let (p, _) = profiles::match_process(&all, proc_name);
            p.id
        }
        Err(_) => runtime
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active_profile
            .clone()
            .unwrap_or_else(|| GENERIC_ID.to_string()),
    };
    Ok(ToolOutput::json(json!({
        "profiles": all,
        "activeProfile": active,
    })))
}

async fn profiles_save_tool(
    ctx: Context,
    args: Value,
    runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let dir = require_data_dir(&ctx)?;
    let input: SaveProfile =
        serde_json::from_value(args).map_err(|e| ToolError::new(format!("方案参数不对：{e}")))?;
    let saved = profiles::save_in(&dir, input).map_err(ToolError::new)?;
    let _ = sync_foreground_once(ctx.bridge(), &runtime, true).await;
    Ok(ToolOutput::json(json!({ "profile": saved })))
}

async fn profiles_delete_tool(
    ctx: Context,
    args: Value,
    runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let dir = require_data_dir(&ctx)?;
    let id = args["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::new("要给方案 id"))?
        .to_string();
    profiles::delete_in(&dir, &id).map_err(ToolError::new)?;
    {
        let mut guard = runtime.lock().unwrap_or_else(|p| p.into_inner());
        guard.channel.remove(&id);
    }
    let _ = sync_foreground_once(ctx.bridge(), &runtime, true).await;
    Ok(ToolOutput::json(json!({ "deleted": true, "id": id })))
}

async fn profiles_reset_tool(
    ctx: Context,
    args: Value,
    runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let dir = require_data_dir(&ctx)?;
    let id = args["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::new("要给方案 id"))?
        .to_string();
    let restored = profiles::reset_in(&dir, &id).map_err(ToolError::new)?;
    {
        let mut guard = runtime.lock().unwrap_or_else(|p| p.into_inner());
        guard.channel.remove(&id);
    }
    let _ = sync_foreground_once(ctx.bridge(), &runtime, true).await;
    Ok(ToolOutput::json(json!({ "profile": restored })))
}

// ---------------------------------------------------------------- 频道切换与查询

async fn resolve_target_profile(
    ctx: &Context,
    args: &Value,
    runtime: &Arc<Mutex<RuntimeState>>,
) -> Result<InputProfile, ToolError> {
    let all = load_profiles(ctx.bridge());
    if let Some(id) = args["profile"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return all
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| ToolError::new(format!("找不到游戏方案 {id}")));
    }
    match ctx.bridge().window_foreground().await {
        Ok(fg) => {
            let proc_name = (!fg.is_kotone && !fg.is_desktop)
                .then_some(fg.process.as_deref())
                .flatten();
            let (profile, _) = profiles::match_process(&all, proc_name);
            Ok(profile)
        }
        Err(_) => {
            let cached = runtime
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .active_profile
                .clone();
            if let Some(id) = cached {
                if let Some(found) = all.iter().find(|p| p.id == id) {
                    return Ok(found.clone());
                }
            }
            Ok(profiles::match_process(&all, None).0)
        }
    }
}

async fn channel_next_tool(
    ctx: Context,
    args: Value,
    runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let profile = resolve_target_profile(&ctx, &args, &runtime).await?;
    let effective = profile.effective_channels();
    if effective.len() < 2 {
        return Ok(ToolOutput::json(json!({
            "profile": profile.id,
            "switched": false,
            "reason": "这个游戏只有一个频道",
        })));
    }
    let (next, channels_snapshot) = {
        let mut guard = runtime.lock().unwrap_or_else(|p| p.into_inner());
        let cur = guard.channel.get(&profile.id).cloned();
        let next = profile
            .next_channel(cur.as_deref())
            .expect("频道数 >= 2 必有下一个频道");
        guard.channel.insert(profile.id.clone(), next.id.clone());
        guard.active_profile = Some(profile.id.clone());
        (next, guard.channel.clone())
    };
    let _ = ctx
        .bridge()
        .state_patch(json!({
            "activeProfile": profile.id,
            "channel": channels_snapshot,
        }))
        .await;
    Ok(ToolOutput::json(json!({
        "profile": profile.id,
        "switched": true,
        "channel": next.id,
        "label": next.label,
    })))
}

async fn channel_current_tool(
    ctx: Context,
    args: Value,
    runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let profile = resolve_target_profile(&ctx, &args, &runtime).await?;
    let chosen_id = runtime
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .channel
        .get(&profile.id)
        .cloned();
    let ch = chosen_id
        .as_deref()
        .and_then(|id| {
            profile
                .effective_channels()
                .into_iter()
                .find(|c| c.id == id)
        })
        .unwrap_or_else(|| profile.default_channel());
    Ok(ToolOutput::json(json!({
        "profile": profile.id,
        "channel": ch.id,
        "label": ch.label,
    })))
}

// ---------------------------------------------------------------- 发送游戏聊天与重发

fn split_chat_lines(text: &str, send: bool) -> Result<Vec<String>, String> {
    let lines: Vec<String> = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    if lines.is_empty() {
        return Err("要发的话是空的".into());
    }
    if lines.len() > MAX_CHAT_SEQUENCE_LINES {
        return Err(format!(
            "一次最多发 {MAX_CHAT_SEQUENCE_LINES} 行，这次有 {} 行",
            lines.len()
        ));
    }
    if let Some(i) = lines
        .iter()
        .position(|l| l.chars().count() > MAX_CHAT_SEQUENCE_LINE_CHARS)
    {
        return Err(format!(
            "第 {} 行超过 {MAX_CHAT_SEQUENCE_LINE_CHARS} 字",
            i + 1
        ));
    }
    if !send && lines.len() > 1 {
        return Err("只打进聊天框、不发送时只能一行".into());
    }
    Ok(lines)
}

fn failed_receipt(
    profile: &InputProfile,
    channel_id: &str,
    channel_name: &str,
    lines: usize,
    window: Option<u64>,
    reason: impl Into<String>,
) -> Value {
    let mut out = json!({
        "ok": false,
        "game": { "id": profile.id, "name": profile.name },
        "channel": { "id": channel_id, "name": channel_name },
        "route": "keys",
        "lines": lines,
        "sentLines": 0,
        "reason": reason.into(),
    });
    if let Some(w) = window {
        out["window"] = json!(w);
    }
    out
}

fn foreground_is_desktop(fg: &ForegroundWindowResult) -> bool {
    if fg.is_desktop {
        return true;
    }
    let proc_name = fg.process.as_deref().unwrap_or("").trim();
    proc_name.is_empty() || proc_name.eq_ignore_ascii_case("explorer.exe")
}

#[allow(clippy::too_many_arguments)]
async fn execute_send(
    ctx: &Context,
    profile: &InputProfile,
    lines: &[String],
    channel_arg: Option<&str>,
    send: bool,
    window: Option<u64>,
    strict_target: bool,
    deadline_ms: Option<u64>,
) -> Result<Value, ToolError> {
    let ch = match profile.resolve_channel(channel_arg) {
        Ok(ch) => ch,
        Err(reason) => {
            let def = profile.default_channel();
            return Ok(failed_receipt(
                profile,
                &def.id,
                &def.label,
                lines.len(),
                window,
                reason,
            ));
        }
    };

    let mut prefixed_lines = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let full = format!("{}{line}", ch.text_prefix);
        if full.chars().count() > MAX_CHAT_SEQUENCE_LINE_CHARS {
            return Ok(failed_receipt(
                profile,
                &ch.id,
                &ch.label,
                lines.len(),
                window,
                format!(
                    "第 {} 行加上频道前缀后超过 {MAX_CHAT_SEQUENCE_LINE_CHARS} 字",
                    idx + 1
                ),
            ));
        }
        prefixed_lines.push(full);
    }

    let params = SendChatSequenceParams {
        lines: prefixed_lines,
        open_key: ch.open_key.clone(),
        send_key: if send {
            profile.send_key.clone()
        } else {
            String::new()
        },
        pre_open_ms: profile.pre_open_ms,
        pre_paste_ms: profile.pre_paste_ms,
        pre_send_ms: profile.pre_send_ms,
        prefer_clipboard_paste: profile.prefer_clipboard_paste,
        restore_window: window,
        strict_target,
        deadline_ms,
    };

    let res = ctx
        .bridge()
        .input_send_chat(params)
        .await
        .map_err(|e| ToolError::new(e.message))?;

    let mut out = json!({
        "ok": res.ok,
        "game": { "id": profile.id, "name": profile.name },
        "channel": { "id": ch.id, "name": ch.label },
        "route": "keys",
        "lines": lines.len(),
        "sentLines": res.sent_lines,
    });
    if let Some(w) = res.window.or(window) {
        out["window"] = json!(w);
    }
    if let Some(reason) = res.reason {
        out["reason"] = json!(reason);
    }
    Ok(out)
}

async fn send_tool(
    ctx: Context,
    args: Value,
    runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let text = args["text"].as_str().unwrap_or_default();
    let channel = args["channel"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let send = args["send"].as_bool().unwrap_or(true);
    let window = args["window"].as_u64();
    let as_player = args["asPlayer"].as_bool().unwrap_or(false);
    let deadline_ms = args["deadlineMs"].as_u64();

    let all = load_profiles(ctx.bridge());
    let generic = profiles::match_process(&all, None).0;
    let lines = match split_chat_lines(text, send) {
        Ok(lines) => lines,
        Err(reason) => {
            let def = generic.default_channel();
            return Ok(ToolOutput::json(failed_receipt(
                &generic, &def.id, &def.label, 0, window, reason,
            )));
        }
    };

    let fg = ctx.bridge().window_foreground().await.unwrap_or_default();

    let (profile, strict_target) = if as_player {
        let proc_name = (!fg.is_kotone && !fg.is_desktop)
            .then_some(fg.process.as_deref())
            .flatten();
        let (p, _) = profiles::match_process(&all, proc_name);
        (p, false)
    } else {
        // 非玩家发起（伙伴 / 自动化 / 外部 Agent）：严格安全边界
        const SWITCH: &str = "请先切到游戏，再让我替你发言";
        let fg_matches_target = window.is_none() || fg.handle == window;
        if fg_matches_target {
            if fg.handle.is_none() && fg.process.is_none() {
                let def = generic.default_channel();
                return Ok(ToolOutput::json(failed_receipt(
                    &generic,
                    &def.id,
                    &def.label,
                    lines.len(),
                    window,
                    format!("当前没有前台窗口：{SWITCH}"),
                )));
            }
            if fg.is_kotone {
                let def = generic.default_channel();
                return Ok(ToolOutput::json(failed_receipt(
                    &generic,
                    &def.id,
                    &def.label,
                    lines.len(),
                    window,
                    format!("前台是 Kotone 自己的窗口：{SWITCH}"),
                )));
            }
            if foreground_is_desktop(&fg) {
                let def = generic.default_channel();
                return Ok(ToolOutput::json(failed_receipt(
                    &generic,
                    &def.id,
                    &def.label,
                    lines.len(),
                    window,
                    format!("前台是桌面或文件夹，不是游戏：{SWITCH}"),
                )));
            }
            let (matched_profile, is_known) = profiles::match_process(&all, fg.process.as_deref());
            if !is_known {
                let proc_name = fg.process.as_deref().unwrap_or("未知程序");
                let def = generic.default_channel();
                return Ok(ToolOutput::json(failed_receipt(
                    &generic,
                    &def.id,
                    &def.label,
                    lines.len(),
                    window,
                    format!(
                        "前台是 {proc_name}，不在已知游戏方案中：{SWITCH}，或在「语音输入法 → 游戏方案」里添加这个游戏"
                    ),
                )));
            }
            (matched_profile, window.is_some())
        } else {
            // 指定了非当前前台的目标窗口（如绑定窗口）：由底层 strict_target 切回并核验非 Kotone / 桌面
            let cached_id = runtime
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .active_profile
                .clone();
            let chosen = cached_id
                .as_deref()
                .and_then(|id| all.iter().find(|p| p.id == id).cloned())
                .unwrap_or(generic);
            (chosen, true)
        }
    };

    let receipt = execute_send(
        &ctx,
        &profile,
        &lines,
        channel,
        send,
        window,
        strict_target,
        deadline_ms,
    )
    .await?;
    Ok(ToolOutput::json(receipt))
}

/// 重发（ADR 070 第 2 期 / 阶段 3B）：复用 `voice-input` 自己的发送逻辑（经 `kotone/input.send_chat`），
/// 不再走旧 `kotone/game_chat.send`。记录记着窗口就只发回那个窗口，否则使用当前非 Kotone/非桌面的前台窗口。
async fn resend_tool(
    ctx: Context,
    args: Value,
    _runtime: Arc<Mutex<RuntimeState>>,
) -> Result<ToolOutput, ToolError> {
    let dir = records_dir(&ctx)?;
    let wanted = args["record"].as_str().filter(|s| !s.is_empty());
    let list = records::list_in(&dir).map_err(ToolError::new)?;
    let record = match wanted {
        Some(id) => list
            .into_iter()
            .find(|r| r.session_id == id)
            .ok_or_else(|| ToolError::new("找不到这条识别记录（可能删了或者清空了）"))?,
        None => list
            .into_iter()
            .find(|r| !r.final_text.trim().is_empty())
            .ok_or_else(|| ToolError::new("还没有能重发的识别记录"))?,
    };
    let text = record.final_text.trim().to_string();
    if text.is_empty() {
        return Err(ToolError::new("这条识别记录没有字，没什么可发"));
    }

    let fg = ctx.bridge().window_foreground().await.unwrap_or_default();
    let target_window = record.window.or_else(|| {
        (!fg.is_kotone && !foreground_is_desktop(&fg))
            .then_some(fg.handle)
            .flatten()
    });

    let Some(target_window) = target_window else {
        let _ = records::update_in(&dir, &record.session_id, |r| {
            r.outcome = Outcome::Error;
            r.error = Some(NO_WINDOW_TO_RESEND.to_string());
        });
        return Ok(ToolOutput::json(json!({
            "record": record.session_id,
            "text": text,
            "ok": false,
            "reason": NO_WINDOW_TO_RESEND,
        })));
    };

    let all = load_profiles(ctx.bridge());
    let profile = record
        .game
        .as_ref()
        .and_then(|g| all.iter().find(|p| p.id == g.id).cloned())
        .unwrap_or_else(|| {
            let proc_name = (!fg.is_kotone && !fg.is_desktop)
                .then_some(fg.process.as_deref())
                .flatten();
            profiles::match_process(&all, proc_name).0
        });

    let lines = match split_chat_lines(&text, true) {
        Ok(lines) => lines,
        Err(reason) => {
            let _ = records::update_in(&dir, &record.session_id, |r| {
                r.outcome = Outcome::Error;
                r.error = Some(reason.clone());
            });
            return Ok(ToolOutput::json(json!({
                "record": record.session_id,
                "text": text,
                "ok": false,
                "reason": reason,
            })));
        }
    };

    let receipt = execute_send(
        &ctx,
        &profile,
        &lines,
        record.channel.as_ref().map(|c| c.id.as_str()),
        true,
        Some(target_window),
        true,
        None,
    )
    .await?;

    let ok = receipt["ok"].as_bool() == Some(true);
    let _ = records::update_in(&dir, &record.session_id, |r| {
        r.outcome = if ok { Outcome::Sent } else { Outcome::Error };
        r.error = (!ok).then(|| {
            receipt["reason"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("没发出去")
                .to_string()
        });
        if let Some(game) = receipt.get("game").and_then(place) {
            r.game = Some(game);
        }
        if let Some(channel) = receipt.get("channel").and_then(place) {
            r.channel = Some(channel);
        }
        if let Some(window) = receipt.get("window").and_then(Value::as_u64) {
            r.window = Some(window);
        }
    });
    let mut out = json!({ "record": record.session_id, "text": text, "ok": ok });
    for key in ["reason", "game", "channel"] {
        if let Some(value) = receipt.get(key) {
            out[key] = value.clone();
        }
    }
    Ok(ToolOutput::json(out))
}

async fn status_tool(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    let prefs = prefs(&ctx).await;
    let (ready, reason) = key_status(&ctx).await;
    let on_error = |step| {
        if prefs.required(step) {
            "required"
        } else {
            "best-effort"
        }
    };
    let mut filter = json!({
        "step": "filter", "name": Step::Filter.name(), "on": prefs.filter, "onError": on_error(Step::Filter),
        "blocklist": { "custom": prefs.blocklist.is_some(), "path": prefs.blocklist },
    });
    match blocklist::rule_count(prefs.blocklist.as_deref()) {
        Ok(n) => filter["blocklist"]["rules"] = json!(n),
        Err(e) => filter["blocklist"]["error"] = json!(e),
    }
    let mut out = json!({
        "steps": [
            filter,
            { "step": "polish", "name": Step::Polish.name(), "on": prefs.polish, "onError": on_error(Step::Polish),
              "style": prefs.polish_style },
            { "step": "translate", "name": Step::Translate.name(), "on": prefs.translate,
              "onError": on_error(Step::Translate), "to": prefs.translate_to },
        ],
        "keyReady": ready,
        "records": {
            "mode": match prefs.records.mode {
                records::RecordsMode::Capped => settings::RECORDS_CAPPED,
                records::RecordsMode::KeepAll => settings::RECORDS_ALL,
                records::RecordsMode::Off => settings::RECORDS_OFF,
            },
            "max": prefs.records.max_records,
            "audio": prefs.records.include_audio,
        },
    });
    if let Some(reason) = reason.filter(|_| !ready) {
        out["reason"] = json!(reason);
    }
    Ok(ToolOutput::json(out))
}

async fn records_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let limit = args["limit"]
        .as_u64()
        .map(|n| n.clamp(1, 1000) as usize)
        .unwrap_or(RECORDS_LIMIT);
    let dir = records_dir(&ctx)?;
    let mut list = records::list_in(&dir).map_err(ToolError::new)?;
    let total = list.len();
    list.truncate(limit);
    Ok(ToolOutput::json(json!({
        "records": list,
        "total": total,
        "truncated": total > limit,
    })))
}

async fn delete_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let (Some(session), Some(ts)) = (args["sessionId"].as_str(), args["ts"].as_str()) else {
        return Err(ToolError::new("要给 sessionId 和 ts"));
    };
    records::delete_in(&records_dir(&ctx)?, session, ts).map_err(ToolError::new)?;
    Ok(ToolOutput::json(json!({ "deleted": true })))
}

async fn clear_tool(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    records::clear_in(&records_dir(&ctx)?).map_err(ToolError::new)?;
    Ok(ToolOutput::json(json!({ "cleared": true })))
}

async fn audio_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let file = args["file"].as_str().unwrap_or_default();
    let path = records::audio_path(&records_dir(&ctx)?, file)
        .ok_or_else(|| ToolError::new("不是识别记录的录音"))?;
    let data = std::fs::read(path)
        .ok()
        .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes));
    Ok(ToolOutput::json(json!({ "data": data })))
}

async fn blocklist_tool(_ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(json!({
        "csv": blocklist::builtin_csv(),
        "rules": blocklist::builtin_rule_count(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_and_translate_helpers_are_reachable() {
        assert!(process::translate::language("英文") == "English");
        assert_eq!(polish::style_names().len(), 11);
    }

    #[test]
    fn record_ids_are_unique() {
        assert_ne!(new_record_id(), new_record_id());
        assert!(new_record_id().starts_with("vi-"));
    }
}
