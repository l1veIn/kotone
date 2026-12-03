//! 语音输入插件（ADR 070）：把玩家说的话处理一下再发，记下识别过的每一句。走插件桥（ADR 065），编进 Kotone、在 Kotone 进程里
//! 跑（进程内传输），默认开着。
//!
//! 第 1 期（第 4 步 2a）：
//! - 文字处理（以前本体的 `kotone-postprocess` crate 和 `kotone-core` 的 `postprocess.rs`，原样搬来）：[`pipeline`]（按顺序跑、
//!   `required` 失败整次失败、`best-effort` 失败保留上一步继续、每步超时、可取消）、[`process`]（屏蔽词在本地；润色、翻译经插件桥
//!   用伙伴的模型 `kotone/model.chat`，[`BridgeModel`]）；流水线照插件设置拼（[`settings`]：固定的 屏蔽词 → 润色 → 翻译）；
//! - 识别记录（以前本体的 `kotone-core` 的 `history.rs`）：[`records`]，插件数据目录里的 JSONL；
//! - 工具：`filter`、`polish`、`translate`（单独用一步）、`process`（照设置跑一遍、记一条，回 `record`）、`mark`（记下发没
//!   发出去）、`try`（试一试，不记）、`status`（现在怎么处理、有没有 Key）、`records` / `records.delete` / `records.clear`；
//!   只给页面的 `audio`（一条记录的录音）、`blocklist`（导出默认词表）；
//! - 两页 MCP App：「识别记录」`ui://voice-input/records`（`app/records.html`）、「文字处理」`ui://voice-input/processing`
//!   （`app/processing.html`），不用任何库、不连网；给玩家看的字的英文在 `messages/en.json`，送页面时嵌进去（[`app_html`]）；
//! - 升级（ADR 072）：[`upgrade`]（旧设置换成插件设置、旧记录复制过来），外壳启动时调。
//!
//! 第 2 期（2b）：
//! - 自带的自动化（[`AUTOMATIONS`]，`automations/*.luau`）：“语音输入”`talk`（听一句 → `process` → 录音笔先问发不发 → 程序里的
//!   `chat()` → `mark` → 卡片；新装绑 CapsLock）、“切换频道”（地基的 `game_chat.channel_next`）、“重发最近一条”（`records` +
//!   `chat()` + `mark`：程序里调不了替玩家打字的工具）、“开关文字处理”“换一种处理”（`config.set` 改“语音输入”的参数）；
//! - `resend`（重发一条记录）：经插件桥 `kotone/game_chat.send` 交给地基的游戏聊天入口；“没发出去”的卡片（[`FAILED_CARD`]）上的
//!   “重发”调它。`mark` 把回执里发去的窗口记在记录上，重发只发回那个窗口；
//! - 悬浮窗里的进度（听、文字处理、发送）由地基画：`process` 每一步经 `Context::progress_of` 报“润色中”这样的进度。
//!
//! 外壳拿 [`MANIFEST`] 和 [`server`] 登记成内置插件。

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use kotone_plugin::bridge::{ModelChatParams, ModelMessage};
use kotone_plugin::sdk::{Bridge, Context, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

pub mod cancel;
pub mod pipeline;
pub mod process;
pub mod records;
pub mod settings;
pub mod upgrade;
pub mod wav;

use pipeline::{PipelineStepTrace, PostProcessPipeline, ProcessingCancelToken, ProcessingContext};
use process::client::{ChatRequest, Model};
use process::{blocklist, polish};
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
/// 「识别记录」页的地址（清单 `[[pages]]` 第一页）。
pub const RECORDS_PAGE: &str = "ui://voice-input/records";
/// 「文字处理」页的地址。
pub const PROCESSING_PAGE: &str = "ui://voice-input/processing";
/// 「识别记录」页（MCP App）的 HTML，文字还没嵌进去（[`app_html`]）。
pub const RECORDS_APP: &str = include_str!("../app/records.html");
/// 「文字处理」页的 HTML。
pub const PROCESSING_APP: &str = include_str!("../app/processing.html");
/// “没发出去”的卡片（清单 `[[cards]]`，ADR 070 第 2 期）：“语音输入”自动化发不出去时放，上面的“重发”调 `voice-input.resend`。
pub const FAILED_CARD: &str = "ui://voice-input/cards/failed";
/// [`FAILED_CARD`] 的页面。
pub const FAILED_APP: &str = include_str!("../app/failed.html");
/// 自带的自动化（`automations/*.luau`，编进来：（文件名，文字））。编进 Kotone 的插件没有可读的文件夹，外壳启动时交给宿主
/// （`PluginHost::embed_automations`，ADR 067）：“语音输入”（按住说话键说一句、处理、发到游戏聊天，新装绑 CapsLock）和四条附带的
/// （切换频道、重发最近一条、开关文字处理、换一种处理），ADR 070 第 2 期。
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

/// 语音输入插件。
pub fn server() -> PluginServer {
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool("voice-input.filter", filter_tool)
        .tool("voice-input.polish", polish_tool)
        .tool("voice-input.translate", translate_tool)
        .tool("voice-input.process", process_tool)
        .tool("voice-input.mark", mark_tool)
        .tool("voice-input.resend", resend_tool)
        .tool("voice-input.try", try_tool)
        .tool("voice-input.status", status_tool)
        .tool("voice-input.records", records_tool)
        .tool("voice-input.records.delete", delete_tool)
        .tool("voice-input.records.clear", clear_tool)
        .tool("voice-input.audio", audio_tool)
        .tool("voice-input.blocklist", blocklist_tool)
        .app(RECORDS_PAGE, app_html(RECORDS_APP))
        .app(PROCESSING_PAGE, app_html(PROCESSING_APP))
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
    // 单独用一步时失败就是失败（不是“保留上一步”）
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
    // 每一步开始时报个进度（流式进度的口子：宿主照它多等一会儿；悬浮窗里显示是第 2 期的）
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

fn records_dir(ctx: &Context) -> Result<std::path::PathBuf, ToolError> {
    ctx.bridge()
        .dirs()
        .map(|d| records::records_dir(std::path::Path::new(&d.data)))
        .ok_or_else(|| ToolError::new("Kotone 没给这个插件数据目录，识别记录没地方放"))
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
        // 记不下来不挡着发（以前也是：识别记录写失败只记日志）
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
    // 找不到（识别记录关着、被删了、清空了）不算错：记账不挡着发
    Ok(ToolOutput::json(json!({
        "record": id,
        "outcome": if sent { "sent" } else { "error" },
        "found": updated.is_some(),
    })))
}

/// 重发（ADR 070 第 2 期：以前“没发出去”卡片上的“重发”、“重发最近一条”的热键）：一条识别记录（不给是最近一条有字的）的字
/// 经插件桥交给地基的游戏聊天入口（`kotone/game_chat.send`，和程序里的 `chat()` 同一个入口），频道照记录上的；记录记着发去的
/// 窗口就只发回那个窗口（点卡片时前台是 Kotone 自己）。发没发出去写回那条记录。没发出去不算工具出错：照实交回 `ok = false`。
async fn resend_tool(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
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
    let receipt = ctx
        .bridge()
        .game_chat_send(kotone_plugin::bridge::GameChatSendParams {
            text: text.clone(),
            channel: record.channel.as_ref().map(|c| c.id.clone()),
            window: record.window,
        })
        .await
        .map_err(|e| ToolError::new(e.message))?;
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
        // 记下这次发去的窗口（没记着窗口时宿主发回在玩的那个游戏的窗口）：下次重发还发回它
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
