//! 内置 Agent 的工具端口：[`kotone_ai::agent::ToolPort`] 的 Kotone 实现。
//!
//! 一次调用：查清单 → 权限（允许 / 询问 / 禁止）→ 按来源执行（工具服务 / 内置动作 /
//! 已保存的自动化 / `tools.find`）→ 结果文字（屏幕文字类标为不可信）。主会话里执行超过 3 秒的
//! 转到后台接着做（[`crate::background`]，[`KotonePort::with_background`]）。

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kotone_ai::agent::{Attachment, ToolDef, ToolOutcome, ToolPort};
use kotone_core::cancel::CancellationToken;
use kotone_core::output::DeliveryKind;
use kotone_tools::protocol::ToolCallRequest;
use kotone_tools::ToolService;
use serde_json::{json, Value};

use crate::catalog::{
    Catalog, Source, ToolEntry, GROUPS, TOOL_ASK, TOOL_DANMAKU, TOOL_MEMORY, TOOL_REMIND, TOOL_SAY,
    TOOL_SKILL_MANAGE, TOOL_SKILL_VIEW, TOOL_SOUL_WRITE,
};
use crate::permissions::{self, Answer, Asker, Decision, Grants, PermissionRequest, Table};
use crate::workspace::{MemoryOp, MemoryTarget, Workspace};

/// `tools.find` 一次最多列出几个工具。
const MAX_FIND: usize = 12;

/// 内置动作的桌面实现。
pub trait BuiltinHost: Send + Sync {
    /// 对玩家说一句（`say`，ADR 029 第八节）：按回复方式念出来 / 显示在气泡、弹幕，说完（或被打断）才返回。
    /// `call_id`：这次调用（边生成边念时已经开始念的那一路靠它找到）。
    fn say(
        &self,
        call_id: &str,
        text: String,
    ) -> impl Future<Output = Result<Value, String>> + Send;

    /// 在屏幕上显示一句弹幕（`danmaku`，后台用）。
    fn danmaku(&self, text: String) -> impl Future<Output = Result<Value, String>> + Send;

    /// 用语音问玩家一句，再免唤醒收音 `wait_seconds` 秒，返回 `{answered, answer}`。
    fn ask(
        &self,
        question: String,
        wait_seconds: u64,
    ) -> impl Future<Output = Result<Value, String>> + Send;

    /// 延迟播报（进自动化调度器，ADR 013“延迟 + 播报”）。
    fn remind(
        &self,
        delay_seconds: u64,
        text: String,
        delivery: Vec<DeliveryKind>,
    ) -> impl Future<Output = Result<Value, String>> + Send;

    /// 需要知道是哪个会话调用的内置工具（能力目录里登记成 [`kotone_core::catalog::Route::CompanionHost`] 的：交给后台的事、
    /// 耳朵、联网、请玩家粘贴 Key、玩家开口那一刻的屏幕）。
    /// 桌面端按调用它的会话执行；没有桌面（测试、外部宿主）时不可用。
    fn builtin(
        &self,
        tool: &str,
        _arguments: &Value,
    ) -> impl Future<Output = Result<Value, String>> + Send {
        let message = format!("{tool} 在这里不可用");
        async move { Err(message) }
    }

    /// 执行命令、读写文件（ADR 030，[`Source::Exec`]）。桌面端用 kotone-exec 执行：先按它的规则判断
    /// 要不要经主会话问玩家（读过外面的东西、删除类命令、第一次改游戏目录……），再执行，并记下
    /// 这次有没有读到外面的东西。`confirm`：玩家把这个工具设成了“每次询问”，无论规则怎么判都先问。
    /// 只在后台任务里可用；没有桌面（测试、外部宿主）时不可用。
    fn exec(
        &self,
        _call_id: &str,
        tool: &str,
        _arguments: &Value,
        _confirm: bool,
        _cancel: &CancellationToken,
    ) -> impl Future<Output = ToolOutcome> + Send {
        let message = format!("{tool} 在这里不可用");
        async move { ToolOutcome::error(message) }
    }

    /// 插件的工具（ADR 038，[`Source::Plugin`]）：桌面端交给插件执行，只有 `content` 给她，
    /// `structured_content` / `ui` 给聊天卡片。没有桌面（测试、外部宿主）时不可用。
    fn plugin(
        &self,
        tool: &str,
        _arguments: &Value,
    ) -> impl Future<Output = Result<kotone_core::catalog::tool::ToolResult, String>> + Send {
        let message = format!("{tool} 在这里不可用");
        async move { Err(message) }
    }

    /// 本体用 ToolSpec 登记的工具（[`crate::body`]，[`Source::Body`]，例如 `game_chat.send`）：桌面端执行，
    /// 执行记录的发起方是这段对话；外部 Agent 经工具服务调的是同一个实现。结果和插件的工具一样（只有 `content` 给她）。
    /// 没有桌面（测试、外部宿主）时不可用。
    fn body_tool(
        &self,
        tool: &str,
        _arguments: &Value,
    ) -> impl Future<Output = Result<kotone_core::catalog::tool::ToolResult, String>> + Send {
        let message = format!("{tool} 在这里不可用");
        async move { Err(message) }
    }

    /// 实时读取伙伴当前的权限策略（用户在中途切换「完全权限 / 标准 / 只读」时对当前回合与子代理立即生效）。
    /// 返回 `None` 时沿用构造 `KotonePort` 时传入的静态表（用于测试）。
    fn companion_policy(&self) -> Option<permissions::Policy> {
        None
    }

    /// 这次调用落在哪个范围里（权限表的 `game:<id>` / `site:<域名>`，ADR 059）：例如 `game.act` 落在最近一次 `game.look`
    /// 的那个游戏里，那个游戏的规则（“让她操作”一直允许 / 不许）就管它。没有范围时只照她那一行判。
    fn scope(&self, _tool: &str, _arguments: &Value) -> Option<permissions::Scope> {
        None
    }

    /// 带范围的判断用的表：在 `table`（她这一轮的规则）上换上这一刻按游戏、按网站的规则（游戏配置可能刚改过，现查）。
    fn scoped_table(&self, table: &Table) -> permissions::ScopedTable {
        table.clone().with_games(&[])
    }

    /// 主会话里一个工具执行超过 [`crate::background::WINDOW`] 还没回来（ADR 029 §一）：登记成一件后台的事
    /// （和 `agent.start` 派出去的同一套卡片），返回它在这段对话里的名字。语音回合这一步没 `say` 时
    /// 由宿主念“交给我，好了告诉你”。Err = 转不了（没有桌面、登记失败）：照旧等它做完。
    fn move_to_background(&self, moved: &crate::background::Moved) -> Result<String, String> {
        Err(format!("{} 在这里不能转到后台", moved.tool))
    }

    /// 转到后台的那个工具做完了（`name` 是 [`BuiltinHost::move_to_background`] 给的名字）：先存盘，
    /// 再照子代理做完的方式交回主会话。被停下的不会调用。
    fn background_finished(
        &self,
        _name: &str,
        _moved: &crate::background::Moved,
        _outcome: ToolOutcome,
    ) {
    }

    /// 这一轮（例如开黑频道安全档）是否允许执行指定工具；返回 `Err(原因)` 时在权限判断之前拦截。
    fn allow_tool(
        &self,
        _entry: &crate::catalog::ToolEntry,
        _arguments: &Value,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// 工具服务调用的期限（毫秒）：多数用服务的默认值（5s），视觉、插件市场/安装与模型下载等慢操作放宽。
fn service_timeout_ms(tool: &str) -> Option<u64> {
    match tool {
        "game.look" => Some(20_000),
        "game.act" => Some(30_000),
        "plugins.market" => Some(20_000),
        "plugins.install" => Some(120_000),
        "plugins.set_enabled" => Some(15_000),
        "wake.model.download" => Some(60_000),
        _ => None,
    }
}

/// 从工具结果里取出图片（`image: {mimeType, base64}`，`game.act` 的在 `look.image`），
/// 作为图片交给模型，结果文字里只留尺寸。
pub fn take_images(result: &mut Value) -> Vec<Attachment> {
    let mut out = Vec::new();
    let mut take = |holder: Option<&mut Value>, label: &str| {
        let Some(image) = holder.and_then(|h| h.get_mut("image")) else {
            return;
        };
        let mime = image
            .get("mimeType")
            .and_then(Value::as_str)
            .map(String::from);
        let data = image
            .get("base64")
            .and_then(Value::as_str)
            .map(String::from);
        if let (Some(mime), Some(data)) = (mime, data) {
            if let Some(object) = image.as_object_mut() {
                object.remove("base64");
                object.insert("attached".into(), json!(true));
            }
            out.push(Attachment::Image {
                label: label.to_string(),
                mime,
                data,
            });
        }
    };
    take(Some(result), "游戏截图");
    take(result.get_mut("look"), "操作后的游戏截图");
    out
}

/// 一段对话里跨轮保留的状态：“本段对话都允许”的授权，以及会话开始时冻结的东西。
///
/// 照 DeepSeek Harness：系统提示与工具清单在一段对话里**一个字都不变**，会变的信息跟着
/// 每条用户消息走（[`crate::prompt::turn_context`]），这样 DeepSeek 的前缀缓存每次都能命中。
#[derive(Default)]
pub struct Session {
    pub grants: Grants,
    /// 会话开始时冻结的工作区快照（照 Hermes：会话中途写入的记忆下一段会话才生效，前缀不变）。
    pub snapshot: std::sync::OnceLock<crate::workspace::Snapshot>,
    /// 会话开始时冻结的系统提示。
    pub system: std::sync::OnceLock<String>,
    /// 会话开始时冻结的工具清单（全部工具，一开始就给；不再经 `tools.find` 中途启用）。
    pub definitions: std::sync::OnceLock<Vec<ToolDef>>,
    /// 上一轮附注里的游戏（变了才再附上游戏说明）。
    pub last_game: Mutex<Option<String>>,
}

/// 这一轮从哪个入口来（两个入口共用一段对话、同一份工具清单）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scope {
    /// 聊天窗口。
    #[default]
    Full,
    /// 语音入口：`reply.ask`（用语音追问玩家）只在这里能用。
    Game,
}

pub struct KotonePort<H, A> {
    /// 子会话：只能用这些工具（ADR 022）；None = 不限（主会话）。
    tool_filter: Option<Vec<String>>,
    catalog: Catalog,
    /// 权限表（ADR 059）：她这一轮的规则。带范围的判断经宿主换上这一刻的游戏 / 网站规则（[`BuiltinHost::scoped_table`]）。
    table: Table,
    session: Arc<Session>,
    asker: A,
    run: Runner<H>,
    /// 主会话：工具执行超过这么久没回来就转到后台（[`crate::background`]）；None = 一直等（后台、测试）。
    background_after: Option<Duration>,
}

/// 执行工具要用的东西。都能便宜地复制：主会话把慢的工具转到后台时，执行交给一个独立的任务，
/// 这一轮结束了它还接着跑（[`crate::background::Timed`]）。
struct Runner<H> {
    scope: Scope,
    /// 聊天窗口入口（`Scope::Full`）是否允许调用 `say`（例如初次见面引导）：不结束本轮，只后台播报。
    allow_say: bool,
    /// 调工具服务时报的自己（ADR 059 第 1 期：宿主据此分清她和外部 Agent）：主会话是她，子会话是她的后台的事。
    caller: kotone_core::catalog::Caller,
    /// 琴音的工作区（记忆、Skill、人格）；没有时这些工具报不可用。
    workspace: Option<Workspace>,
    service: Arc<ToolService>,
    host: Arc<H>,
}

impl<H> Clone for Runner<H> {
    fn clone(&self) -> Self {
        Self {
            scope: self.scope,
            allow_say: self.allow_say,
            caller: self.caller.clone(),
            workspace: self.workspace.clone(),
            service: self.service.clone(),
            host: self.host.clone(),
        }
    }
}

impl<H: BuiltinHost + 'static, A: Asker> KotonePort<H, A> {
    pub fn new(
        service: Arc<ToolService>,
        catalog: Catalog,
        table: impl Into<Table>,
        session: Arc<Session>,
        host: H,
        asker: A,
    ) -> Self {
        Self {
            tool_filter: None,
            catalog,
            table: table.into(),
            session,
            asker,
            run: Runner {
                scope: Scope::Full,
                allow_say: false,
                caller: kotone_core::catalog::Caller::companion(),
                workspace: None,
                service,
                host: Arc::new(host),
            },
            background_after: None,
        }
    }

    pub fn with_scope(mut self, scope: Scope) -> Self {
        self.run.scope = scope;
        self
    }

    /// 聊天窗口入口下是否允许调用 `say`（仅在明确需要开麦的聊天流程开启，例如初次见面引导）。
    pub fn with_allow_say(mut self, allow: bool) -> Self {
        self.run.allow_say = allow;
        self
    }

    pub fn with_workspace(mut self, workspace: Workspace) -> Self {
        self.run.workspace = Some(workspace);
        self
    }

    /// 主会话：工具执行超过 `after`（[`crate::background::WINDOW`]）没回来就转到后台（ADR 029 §一）。
    /// 本来就要等的（`ToolEntry::own_wait`）不计时。
    pub fn with_background(mut self, after: Duration) -> Self {
        self.background_after = Some(after);
        self
    }

    /// 子会话的工具范围：只提供、只允许调用这些工具（ADR 022）。
    pub fn with_tool_filter(mut self, tools: Vec<String>) -> Self {
        self.tool_filter = Some(tools);
        self.run.caller = kotone_core::catalog::Caller::Companion { background: true };
        self
    }

    /// 主会话：全部工具；子会话：只有交给它的那几个。
    fn offered(&self, entry: &ToolEntry) -> bool {
        match &self.tool_filter {
            Some(filter) => filter.iter().any(|t| t == &entry.name),
            None => true,
        }
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// 按关键词或分组查工具（只是查，工具清单一开始就是全的）。
    fn find(&self, arguments: &Value) -> ToolOutcome {
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty());
        let group = arguments.get("group").and_then(Value::as_str);
        if query.is_none() && group.is_none() {
            let groups: Vec<Value> = GROUPS
                .iter()
                .map(|(id, label, _)| {
                    let count = self.catalog.find(None, Some(id)).len();
                    json!({"group": id, "label": label, "tools": count})
                })
                .collect();
            return ToolOutcome::ok(
                json!({"groups": groups, "hint": "用 query 或 group 查找"}).to_string(),
            );
        }
        let found: Vec<&ToolEntry> = self
            .catalog
            .find(query, group)
            .into_iter()
            .filter(|e| self.offered(e))
            .collect();
        let total = found.len();
        let limit = if query.is_none() {
            usize::MAX
        } else {
            MAX_FIND
        };
        let tools: Vec<Value> = found
            .into_iter()
            .take(limit)
            .map(|e| {
                let short: String = e.description.chars().take(160).collect();
                json!({"name": e.name, "group": e.group, "description": short})
            })
            .collect();
        ToolOutcome::ok(
            json!({
                "tools": tools,
                "matched": total,
                "note": if total > limit { "结果太多，只列了前几个；换更具体的关键词" } else { "这些工具都可以直接调用" },
            })
            .to_string(),
        )
    }

    async fn execute(&self, call_id: &str, entry: &ToolEntry, arguments: Value) -> ToolOutcome {
        if entry.source == Source::Meta {
            let mut outcome = self.find(&arguments);
            outcome.untrusted = entry.untrusted;
            return outcome;
        }
        self.run.execute(call_id, entry, arguments).await
    }

    /// 主会话里计时执行：[`crate::background::WINDOW`] 内做完照常返回；没做完就请宿主登记成后台的事，
    /// 返回“转到后台了”（[`ToolOutcome::background`]），工具接着跑，做完交回宿主。登记不了就照旧等。
    async fn execute_timed(
        &self,
        call_id: &str,
        entry: &ToolEntry,
        arguments: Value,
        window: Duration,
    ) -> ToolOutcome {
        let timed = {
            let (run, entry, call_id) = (self.run.clone(), entry.clone(), call_id.to_string());
            let arguments = arguments.clone();
            crate::background::Timed::spawn(async move {
                run.execute(&call_id, &entry, arguments).await
            })
        };
        if let Some(outcome) = timed.wait(Some(window)).await {
            return outcome;
        }
        let moved = crate::background::Moved {
            call_id: call_id.to_string(),
            tool: entry.name.clone(),
            arguments,
            cancel: timed.token(),
        };
        match self.run.host.move_to_background(&moved) {
            Ok(name) => {
                let host = self.run.host.clone();
                let deliver = name.clone();
                timed.moved(move |outcome| host.background_finished(&deliver, &moved, outcome));
                let mut outcome = ToolOutcome::ok(
                    crate::background::moved_result(&name, &entry.name).to_string(),
                );
                outcome.background = true;
                outcome
            }
            Err(_) => timed
                .wait(None)
                .await
                .unwrap_or_else(|| ToolOutcome::error("工具没有结果")),
        }
    }
}

impl<H: BuiltinHost> Runner<H> {
    async fn call_service(&self, tool: &str, arguments: Value) -> ToolOutcome {
        let envelope = self
            .service
            .call_as(
                ToolCallRequest {
                    request_id: None,
                    tool: tool.to_string(),
                    arguments,
                    timeout_ms: service_timeout_ms(tool),
                },
                self.caller.clone(),
            )
            .await;
        if envelope.ok {
            let mut result = envelope.result.unwrap_or_else(|| json!({}));
            let images = take_images(&mut result);
            // 这一次读到的是第三方插件写的状态或说明（`state.get` / `state.schema`，ADR 075 第 2 期）：能力不标不可信（自动化
            // 要能读），这一次的结果标
            let reads_state = tool == kotone_core::catalog::state::GET
                || tool == kotone_core::catalog::state::SCHEMA;
            let untrusted = reads_state && result["untrusted"] == true;
            let mut outcome = ToolOutcome::ok(result.to_string());
            outcome.images = images;
            outcome.untrusted = untrusted;
            outcome
        } else {
            let mut error = envelope
                .error
                .map(|e| format!("{}：{}", e.code, e.message))
                .unwrap_or_else(|| "工具执行失败".into());
            if tool == "game.look" && crate::subagents::unavailable_view(&error) {
                error.push_str("\n没有取得画面。核对一次目标窗口，若找不到或仍不可见，立即说明原因，请玩家切到目标窗口或发截图。不要靠搜索或运行命令猜屏幕内容。");
            } else if tool == "automation.run" && error.starts_with("INVALID_ARGUMENTS：") {
                error.push_str("\n本次没有启动。已保存的程序用 automation.get 核对 params 和传参，保留副本需要的事件字段。修正后验证实际输出，再报告结果。");
            }
            ToolOutcome::error(error)
        }
    }

    async fn call_builtin(
        &self,
        call_id: &str,
        entry: &ToolEntry,
        arguments: &Value,
    ) -> ToolOutcome {
        let name = entry.name.as_str();
        let text = arguments
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let delivery = match parse_delivery(arguments) {
            Ok(d) => d,
            Err(e) => return ToolOutcome::error(e),
        };
        let result = match name {
            TOOL_SAY | TOOL_DANMAKU if text.is_empty() || text.chars().count() > 300 => {
                return ToolOutcome::error("text 为空或超过 300 字");
            }
            // 玩家在打字：默认不念（ADR 029 第八节）；仅明确允许开麦的聊天场景（如初次见面引导）放行。
            TOOL_SAY if self.scope != Scope::Game && !self.allow_say => Ok(json!({
                "spoken": false,
                "note": "这一轮是玩家打字的，不念出来；直接写在回复里"
            })),
            TOOL_SAY => self.host.say(call_id, text).await,
            TOOL_DANMAKU => self.host.danmaku(text).await,
            // 屏幕标注（ADR 074 第 2 期，地基的输出）：交给桌面画在覆盖层上（要知道是谁画的：每个调用方各算各的上限）
            // 卡片（第 4 步 6b，ADR 071：她当同传时原地更新“这局的同传”）：交给桌面记进会话（谁放的、哪件后台的事）
            kotone_core::catalog::output::OVERLAY_DRAW
            | kotone_core::catalog::output::OVERLAY_CLEAR
            | kotone_core::catalog::output::OVERLAY_LIST
            | kotone_core::catalog::output::CARD => self.host.builtin(name, arguments).await,
            TOOL_ASK if self.scope != Scope::Game => {
                return ToolOutcome::error("reply.ask 只在通话里用；在聊天窗口里直接在回复里问玩家")
            }
            TOOL_ASK => {
                let question = arguments
                    .get("question")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                if question.is_empty() || question.chars().count() > 120 {
                    return ToolOutcome::error("question 为空或超过 120 字");
                }
                let wait = arguments
                    .get("waitSeconds")
                    .and_then(Value::as_u64)
                    .unwrap_or(8)
                    .clamp(3, 15);
                self.host.ask(question, wait).await
            }
            TOOL_REMIND => {
                let delay = arguments.get("delaySeconds").and_then(Value::as_u64);
                match delay {
                    Some(d) if (1..=604_800).contains(&d) => {}
                    _ => return ToolOutcome::error("delaySeconds 必须在 1 秒到 7 天之间"),
                }
                if text.is_empty() || text.chars().count() > 300 {
                    return ToolOutcome::error("text 为空或超过 300 字");
                }
                self.host.remind(delay.unwrap_or(1), text, delivery).await
            }
            TOOL_MEMORY | TOOL_SKILL_VIEW | TOOL_SKILL_MANAGE | TOOL_SOUL_WRITE => {
                self.call_workspace(name, arguments)
            }
            // 能力目录里登记成交给桌面执行的（ADR 058 第 3 期：照 route 分，不再另写名单）
            name if entry.route == Some(kotone_core::catalog::Route::CompanionHost) => {
                self.host.builtin(name, arguments).await
            }
            _ => return ToolOutcome::error(format!("没有名为 {name} 的内置动作")),
        };
        match result {
            Ok(value) => ToolOutcome::ok(value.to_string()),
            Err(message) => ToolOutcome::error(message),
        }
    }

    /// 工作区工具（记忆、Skill、人格）：纯文件操作，照 Hermes 的 memory / skill_view / skill_manage。
    fn call_workspace(&self, name: &str, arguments: &Value) -> Result<Value, String> {
        let ws = self.workspace.as_ref().ok_or("这里没有琴音的工作区")?;
        let s = |key: &str| {
            arguments
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        match name {
            TOOL_MEMORY => {
                let target = match s("target").as_str() {
                    "user" => MemoryTarget::User,
                    "memory" => MemoryTarget::Memory,
                    "game" => MemoryTarget::Game(s("game")),
                    _ => return Err("target 只能是 user、memory 或 game".into()),
                };
                let ops = arguments
                    .get("operations")
                    .and_then(Value::as_array)
                    .ok_or("缺少 operations")?
                    .iter()
                    .map(|op| {
                        let f =
                            |k: &str| op.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                        match op.get("op").and_then(Value::as_str) {
                            Some("add") => Ok(MemoryOp::Add(f("text"))),
                            Some("patch") if !f("old").is_empty() => Ok(MemoryOp::Patch {
                                old: f("old"),
                                new: f("new"),
                            }),
                            Some("remove") if !f("old").is_empty() => {
                                Ok(MemoryOp::Remove(f("old")))
                            }
                            _ => Err(
                                "每个操作要有 op：add {text} / patch {old, new} / remove {old}"
                                    .to_string(),
                            ),
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let (entries, chars) = ws.apply_memory(&target, &ops)?;
                Ok(
                    json!({"saved": true, "entries": entries, "chars": chars, "note": "下一段对话开始时生效"}),
                )
            }
            TOOL_SKILL_VIEW if s("name").is_empty() => Ok(json!({"skills": ws
                .all_skills()
                .into_iter()
                .map(|k| json!({"name": k.name, "description": k.description}))
                .collect::<Vec<_>>()})),
            TOOL_SKILL_VIEW => {
                let path = arguments.get("path").and_then(Value::as_str);
                Ok(json!({"name": s("name"), "content": ws.skill_view_all(&s("name"), path)?}))
            }
            TOOL_SKILL_MANAGE => {
                let skill = s("name");
                match s("action").as_str() {
                    "create" => ws.skill_create(&skill, &s("content"))?,
                    "patch" => ws.skill_patch(&skill, &s("old"), &s("new"))?,
                    "delete" => ws.skill_delete(&skill)?,
                    "write_file" => ws.skill_write_file(&skill, &s("path"), &s("content"))?,
                    "remove_file" => ws.skill_remove_file(&skill, &s("path"))?,
                    _ => {
                        return Err(
                            "action 只能是 create / patch / delete / write_file / remove_file"
                                .into(),
                        )
                    }
                }
                Ok(json!({"saved": true, "skills": ws.skills()}))
            }
            TOOL_SOUL_WRITE => {
                ws.write_file(crate::workspace::SOUL, &s("content"))?;
                Ok(json!({"saved": true, "note": "下一段对话开始时生效；告诉玩家你改了什么"}))
            }
            _ => Err(format!("没有名为 {name} 的工作区工具")),
        }
    }

    /// 这个已保存的自动化会不会叫她（`automation.get` 结果里后端按源码算好的 `asks`，ADR 045 D9）。现查，不用会话开始时
    /// 冻结的清单：玩家可能这段对话中途改了它。查不到（没有这个自动化、没有桌面）就当不会，交给 `automation.run` 照常报错。
    async fn asks_her(&self, id: &str) -> bool {
        let envelope = self
            .service
            .call_as(
                ToolCallRequest {
                    request_id: None,
                    tool: "automation.get".into(),
                    arguments: json!({"id": id}),
                    timeout_ms: None,
                },
                self.caller.clone(),
            )
            .await;
        envelope.ok
            && envelope
                .result
                .as_ref()
                .and_then(|r| r.get("asks"))
                .and_then(Value::as_bool)
                == Some(true)
    }

    async fn call_saved(&self, id: &str, arguments: Value) -> ToolOutcome {
        let mut args = match arguments {
            Value::Object(map) => map,
            _ => Default::default(),
        };
        let delay = args.remove("delaySeconds");
        let mut request = json!({"id": id, "args": Value::Object(args)});
        if let Some(delay) = delay.filter(|d| d.as_u64().is_some_and(|d| d > 0)) {
            request["delaySeconds"] = delay;
        }
        self.call_service("automation.run", request).await
    }

    async fn execute(&self, call_id: &str, entry: &ToolEntry, arguments: Value) -> ToolOutcome {
        let mut outcome = match &entry.source {
            // 由 `KotonePort::execute` 自己查（要用清单），不会走到这里。
            Source::Meta => ToolOutcome::error(format!("{} 在这里不可用", entry.name)),
            Source::Builtin => self.call_builtin(call_id, entry, &arguments).await,
            Source::Saved { id } => self.call_saved(id, arguments).await,
            Source::Service => self.call_service(&entry.name, arguments).await,
            Source::Plugin { .. } => match self.host.plugin(&entry.name, &arguments).await {
                Ok(result) => plugin_outcome(result),
                Err(message) => ToolOutcome::error(message),
            },
            Source::Body => match self.host.body_tool(&entry.name, &arguments).await {
                Ok(result) => plugin_outcome(result),
                Err(message) => ToolOutcome::error(message),
            },
            // 由 `call` 直接交给桌面（要带上调用 id、取消和“每次询问”），不会走到这里。
            Source::Exec => ToolOutcome::error(format!("{} 在这里不可用", entry.name)),
        };
        // 能力标了不可信的一律标；工具服务的结果这一次说是别人写的（`state.get` 读到第三方插件的命名空间）也标
        let this_call = entry.source == Source::Service && outcome.untrusted;
        outcome.untrusted = entry.untrusted || this_call;
        outcome
    }
}

/// 用 ToolSpec 登记的工具（插件的、本体的）的结果（照 MCP Apps）：只有 `content` 进她的上下文；
/// `structuredContent` 和页面地址给界面（存进对话记录，聊天卡片用它）。
pub fn plugin_outcome(result: kotone_core::catalog::tool::ToolResult) -> ToolOutcome {
    let mut outcome = ToolOutcome::ok(match result.content {
        Value::String(text) => text,
        other => other.to_string(),
    });
    if let Some(ui) = result.ui {
        outcome.display = Some(json!({
            "structuredContent": result.structured_content.unwrap_or(Value::Null),
            "ui": ui,
        }));
    }
    outcome
}

/// 她运行会叫她的自动化时的回答（ADR 045）。
pub const ASKS_HER_REFUSAL: &str =
    "这个自动化会叫你（程序里有 ask），由玩家、热键或游戏事件来运行，你自己不运行它";

/// 这次调用要运行的已保存自动化：`saved.<id>`，或 `automation.run` 带 `id`。
fn saved_run_id<'a>(entry: &'a ToolEntry, arguments: &'a Value) -> Option<&'a str> {
    match &entry.source {
        Source::Saved { id } => Some(id),
        Source::Service if entry.name == "automation.run" => {
            arguments.get("id").and_then(Value::as_str)
        }
        _ => None,
    }
}

fn parse_delivery(arguments: &Value) -> Result<Vec<DeliveryKind>, String> {
    let mut out = Vec::new();
    if let Some(items) = arguments.get("delivery").and_then(Value::as_array) {
        for item in items {
            let kind = match item.as_str() {
                Some("voice") => DeliveryKind::Voice,
                Some("danmaku") => DeliveryKind::Danmaku,
                _ => return Err("delivery 只能是 voice / danmaku".into()),
            };
            if !out.contains(&kind) {
                out.push(kind);
            }
        }
    }
    Ok(out)
}

impl<H: BuiltinHost + 'static, A: Asker> ToolPort for KotonePort<H, A> {
    fn definitions(&self) -> Vec<ToolDef> {
        // 一段对话里冻结（照 DeepSeek Harness）：中途改权限、保存新的自动化都不改清单，
        // 禁止的工具调用时再拒绝；新保存的自动化下一段对话才成为工具（这段里用 automation.run）。
        self.session
            .definitions
            .get_or_init(|| {
                self.catalog
                    .entries()
                    .iter()
                    .filter(|e| self.offered(e))
                    .map(|e| ToolDef {
                        name: e.name.clone(),
                        description: e.description.clone(),
                        parameters: e.parameters.clone(),
                    })
                    .collect()
            })
            .clone()
    }

    async fn call(
        &self,
        call_id: &str,
        name: &str,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> ToolOutcome {
        let Some(entry) = self.catalog.get(name).filter(|e| self.offered(e)) else {
            // 玩家在设置里关掉的（例如内置浏览器）：说清是关着，免得她以为是自己写错了名字
            if let Some(reason) = self.catalog.switched_off(name) {
                return ToolOutcome::error(reason);
            }
            return ToolOutcome::error(format!("没有名为 {name} 的可用工具"));
        };
        // 琴音不能改自己的权限：在询问用户之前就拒绝，不受“全部允许”影响。
        if entry.name == "settings.update" {
            if let Some(reason) = arguments
                .get("patch")
                .and_then(kotone_core::config::foundation::agent_protected_violation)
            {
                return ToolOutcome::error(format!("没有执行：{reason}"));
            }
        }
        // 会叫她的自动化（程序里有 ask()）她自己不运行：交给她的那一轮又是她，绕成圈（ADR 045）。也在询问之前拒绝。
        // `saved.*` 里本来就没有它们，这里挡的是 `automation.run` 带 id，以及这段对话中途才改成会叫她的。
        // 外部 Agent、玩家（▶、热键）和游戏事件不经过这里，照常运行。
        if let Some(id) = saved_run_id(entry, &arguments) {
            if self.run.asks_her(id).await {
                return ToolOutcome::error(format!("没有执行：{ASKS_HER_REFUSAL}"));
            }
        }
        if let Err(reason) = self.run.host.allow_tool(entry, &arguments) {
            return ToolOutcome::error(format!("没有执行：{reason}"));
        }
        // 只有一处判断：权限表（ADR 059）。每次调用实时取当前伙伴策略，确保中途切「完全权限 / 标准 / 只读」立刻生效。
        let caller = self.run.caller.clone();
        let live_table = match self.run.host.companion_policy() {
            Some(policy) => {
                let mut t = self.table.clone();
                t.companion = policy;
                t
            }
            None => self.table.clone(),
        };
        let request = permissions::request(entry, &arguments);
        let decision = match self.run.host.scope(&entry.name, &arguments) {
            Some(scope) => {
                self.run
                    .host
                    .scoped_table(&live_table)
                    .decide(&caller, &request, Some(&scope))
            }
            None => live_table.decide(&caller, &request),
        };
        let decision = permissions::granted(decision, &self.session.grants, entry, &arguments);
        // 执行命令、读写文件（ADR 030）：什么时候先问由桌面端按 kotone-exec 的规则定，不走下面的
        // 询问（免得问两遍）；玩家把它设成“每次询问”时让桌面端无论如何先问一句。
        if entry.source == Source::Exec {
            let confirm = match decision {
                Decision::Allow => false,
                Decision::Ask { .. } => true,
                Decision::Deny { reason } => {
                    return ToolOutcome::error(format!("没有执行：{reason}"));
                }
            };
            let mut outcome = self
                .run
                .host
                .exec(call_id, &entry.name, &arguments, confirm, cancel)
                .await;
            outcome.untrusted = entry.untrusted;
            return outcome;
        }
        match decision {
            Decision::Allow => {}
            Decision::Deny { reason } => {
                return ToolOutcome::error(format!("没有执行：{reason}"));
            }
            Decision::Ask { reason } => {
                let request = PermissionRequest {
                    call_id: call_id.to_string(),
                    tool: entry.name.clone(),
                    title: permissions::title(entry),
                    reason,
                    arguments: arguments.clone(),
                };
                match self.asker.ask(request, cancel).await {
                    Answer::AllowOnce => {}
                    Answer::AllowForConversation => {
                        permissions::remember(&self.session.grants, entry, &arguments)
                    }
                    Answer::Deny => {
                        return ToolOutcome::error(
                            "用户拒绝了这次操作；不要换个方式重试，先问用户想怎么做",
                        );
                    }
                }
                if cancel.is_cancelled() {
                    return ToolOutcome::error("已停止，未执行");
                }
            }
        }
        // 主会话：权限过了才开始计时（等玩家确认的时间不算），本来就要等的不计时（ADR 029 §一）。
        match self.background_after {
            Some(window) if !entry.own_wait && entry.source != Source::Meta => {
                self.execute_timed(call_id, entry, arguments, window).await
            }
            _ => self.execute(call_id, entry, arguments).await,
        }
    }
}
