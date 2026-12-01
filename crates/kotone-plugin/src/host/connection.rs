//! 一条到插件的连接：起插件（进程内 / stdio / HTTP）、握手、调工具（带时限）、关；以及宿主这一侧收插件请求的
//! `BridgeHandler`（宿主服务、`elicitation/create`、`notifications/message`）。

// MCP 的日志在 2026-07-28 被标成过时（SEP-2577）；桥固定在 2025-11-25，照用（见 `crate::sdk`）。
#![allow(deprecated)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use kotone_core::bus::{Event, PublishError};
use kotone_core::catalog::Caller;
use kotone_core::output::args::{
    AskPlayer, DEFAULT_ASK_TIMEOUT_SECS, MAX_ASK_PLAYER_CHARS, MAX_CHOICES, MAX_CHOICE_CHARS,
};
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CancelledNotification, CancelledNotificationParam,
    ClientCapabilities, ClientConfig, ClientRequest, CustomNotification, CustomRequest,
    CustomResult, ElicitRequestParams, ElicitResult, ErrorCode, Implementation, LoggingLevel,
    LoggingMessageNotificationParam, ProtocolVersion, RequestMetaObject, ServerResult,
    SetLevelRequest, SetLevelRequestParams,
};
use rmcp::service::{PeerRequestOptions, RequestContext, RoleClient};
use rmcp::{ClientHandler, ErrorData, Peer, ServiceError, ServiceExt};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::entry::{self, Callback};
use super::{CallError, Launch, Limits, Managed, Shared, SourceState, ToolOutcome};
use crate::bridge::{
    self, method, CompanionAudible, Cookie, Dirs, DownloadParams, DownloadResult, EmitParams,
    EmitResult, ErrorKind, Foreground, HostInfo, InputKeyParams, InputToken, InputTypeParams,
    InputWaitParams, KeyAction, MicrophoneState, ScreenOcrParams, ScreenTexts, SecretName,
    SecretSetParams, SecretValue, SourceStatusParams, StatePatchParams, StatePutParams,
    SynthesizeParams, Synthesized, WebWindowCookies, WebWindowCookiesParams, WebWindowOpenParams,
    WebWindowState,
};
use crate::manifest::ResourceKind;
use kotone_core::computer::input::Input;

/// 一条连上的插件。
pub(crate) struct Connection {
    /// 第几次启动（过时的连接认得出来）。
    pub(crate) generation: u64,
    peer: Peer<RoleClient>,
    ct: CancellationToken,
    /// 是宿主自己关的（不算崩）。
    closing: AtomicBool,
    /// 这条连接还算数：宿主关它、它崩了时先置 false，之后在路上的桥请求（写状态……）一律拒绝。
    live: Arc<AtomicBool>,
    process: tokio::sync::Mutex<Option<kotone_mcp::process::ServerProcess>>,
    /// 进程内插件跑在这个任务里。
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn bridge_error(kind: ErrorKind, message: impl Into<String>) -> ErrorData {
    ErrorData::new(ErrorCode(kind.code()), message.into(), Some(kind.data()))
}

fn params<T: DeserializeOwned>(request: &CustomRequest) -> Result<T, ErrorData> {
    let value = request.params.clone().unwrap_or_else(|| json!({}));
    serde_json::from_value(value)
        .map_err(|e| bridge_error(ErrorKind::InvalidParams, format!("参数不对：{e}")))
}

fn reply(value: impl serde::Serialize) -> Result<CustomResult, ErrorData> {
    serde_json::to_value(value)
        .map(CustomResult::new)
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))
}

fn empty() -> Result<CustomResult, ErrorData> {
    Ok(CustomResult::new(json!({})))
}

/// 宿主这一侧：每个插件连接一个。
pub(crate) struct BridgeHandler {
    shared: Arc<Shared>,
    managed: Arc<Managed>,
    info: ClientConfig,
    /// 第几次启动的连接。
    generation: u64,
    live: Arc<AtomicBool>,
    /// 连接的取消令牌：插件停了、崩了时取消（正在问玩家的、正在下的跟着停）。
    ct: CancellationToken,
}

impl BridgeHandler {
    fn id(&self) -> &str {
        &self.managed.manifest.id
    }

    /// 这条连接还算不算数（没被宿主关掉、没崩、也不是上一次启动的）。
    fn current(&self) -> bool {
        self.live.load(Ordering::SeqCst) && self.managed.life().generation == self.generation
    }

    fn stale() -> ErrorData {
        bridge_error(ErrorKind::Stale, "这条连接已经作废了（插件停了或者崩了）")
    }

    fn not_yours(&self, what: &str) -> ErrorData {
        bridge_error(
            ErrorKind::NotYours,
            format!("{what}只能是自己的（{}）", self.id()),
        )
    }

    fn emit(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: EmitParams = params(request)?;
        if !p
            .event
            .strip_prefix(self.id())
            .is_some_and(|rest| rest.starts_with('.'))
        {
            return Err(self.not_yours("事件"));
        }
        let Some(declared) = self.managed.manifest.event(&p.event) else {
            return Err(bridge_error(
                ErrorKind::NotDeclared,
                format!("事件 {} 没在清单 [[events]] 里登记", p.event),
            ));
        };
        if let Some(off) = declared
            .needs
            .iter()
            .find(|s| !self.shared.services.source_enabled(self.id(), s))
        {
            return Err(bridge_error(
                ErrorKind::SourceOff,
                format!("数据开关 {off} 关着，事件 {} 不发", p.event),
            ));
        }
        if let Err(why) = crate::json_schema::validate(&declared.schema, &p.data) {
            return Err(bridge_error(
                ErrorKind::Schema,
                format!("事件 {} 的数据不合清单里的 Schema：{why}", p.event),
            ));
        }
        let mut event = Event::new(p.event.clone(), Caller::plugin(self.id()));
        event.data = p.data;
        event.game = p.game.filter(|g| !g.is_empty());
        event.match_id = p.match_id.filter(|m| !m.is_empty());
        event.game_time = p.game_time;
        match self.shared.bus.publish(event) {
            Ok(sent) => reply(EmitResult {
                id: sent.id,
                seq: sent.seq,
            }),
            Err(PublishError::RateLimited { limit, .. }) => Err(bridge_error(
                ErrorKind::RateLimited,
                format!("每秒最多发 {limit} 件事，这件丢了"),
            )),
            Err(PublishError::Unregistered(kind)) => Err(bridge_error(
                ErrorKind::NotDeclared,
                format!("事件 {kind} 不在 Kotone 的事件目录里（插件刚装上，目录还没更新？）"),
            )),
            Err(PublishError::Schema(why)) => Err(bridge_error(ErrorKind::Schema, why)),
        }
    }

    /// `state.put` / `state.patch`：只写自己的命名空间、按 `[state]` 的 Schema 查、不超过大小上限。
    fn write_state(
        &self,
        namespace: Option<&str>,
        next: impl FnOnce(Option<&Value>) -> Value,
    ) -> Result<CustomResult, ErrorData> {
        if namespace.is_some_and(|ns| ns != self.id()) {
            return Err(self.not_yours("状态的命名空间"));
        }
        let Some(declared) = &self.managed.manifest.state else {
            return Err(bridge_error(
                ErrorKind::NotDeclared,
                "清单里没有 [state]，不能写状态",
            ));
        };
        let max = self.shared.config.limits.state_max_bytes;
        // 一把锁里读-合并-写，查“连接还算数”也在锁里：停 / 崩以后在路上的写不会把命名空间写回来
        self.shared.state.update(self.id(), |current| {
            if !self.current() {
                return Err(Self::stale());
            }
            let value = next(current);
            if !value.is_object() {
                return Err(bridge_error(
                    ErrorKind::InvalidParams,
                    "状态要是一个 JSON 对象",
                ));
            }
            let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len());
            if size > max {
                return Err(bridge_error(
                    ErrorKind::TooLarge,
                    format!("状态 {size} 字节，超过了上限 {max} 字节"),
                ));
            }
            if let Err(why) = crate::json_schema::validate(&declared.schema, &value) {
                return Err(bridge_error(
                    ErrorKind::Schema,
                    format!("状态不合清单 [state] 的 Schema：{why}"),
                ));
            }
            Ok(value)
        })?;
        empty()
    }

    fn source_status(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SourceStatusParams = params(request)?;
        if !self
            .managed
            .manifest
            .sources
            .iter()
            .any(|s| s.id == p.source)
        {
            return Err(bridge_error(
                ErrorKind::NotDeclared,
                format!("数据源 {} 没在清单 [[sources]] 里", p.source),
            ));
        }
        if !p.available {
            // 数据源不可用：旧状态不能当真（插件标准 5.1）
            self.shared.state.clear(self.id());
        }
        self.managed
            .sources
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                p.source.clone(),
                SourceState {
                    source: p.source,
                    available: p.available,
                    reason: p.reason.filter(|r| !r.trim().is_empty()),
                },
            );
        self.shared.notify(&self.managed);
        empty()
    }

    /// 凭据的全名 `plugin:<id>:<名字>`（[`super::secret_entry`]）；名字里带别的插件、或者不是短名的拒绝。
    fn secret_key(&self, name: &str) -> Result<String, ErrorData> {
        if name.contains(':') || name.contains('.') {
            return Err(self.not_yours("凭据"));
        }
        if !bridge::valid_secret_name(name) {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "凭据名要是短名（小写字母开头，小写字母、数字、-、_，不超过 32 个字）",
            ));
        }
        Ok(super::secret_entry(self.id(), name))
    }

    fn secret_get(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SecretName = params(request)?;
        let key = self.secret_key(&p.name)?;
        // 凭据永远不进日志：失败也只说哪一条
        let value =
            self.shared.services.secret_get(&key).map_err(|_| {
                bridge_error(ErrorKind::Unavailable, format!("读不了凭据 {}", p.name))
            })?;
        reply(SecretValue { value })
    }

    fn secret_set(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SecretSetParams = params(request)?;
        let key = self.secret_key(&p.name)?;
        self.shared
            .services
            .secret_set(&key, p.value.as_deref())
            .map_err(|_| bridge_error(ErrorKind::Unavailable, format!("存不了凭据 {}", p.name)))?;
        empty()
    }

    async fn download(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: DownloadParams = params(request)?;
        if !p.url.to_ascii_lowercase().starts_with("https://") {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "只下 https:// 的地址",
            ));
        }
        let parts = bridge::split_download_dest(&p.dest).ok_or_else(|| {
            bridge_error(
                ErrorKind::NotYours,
                "dest 要是 data/… 或 cache/…（插件自己的目录），不能有 ..",
            )
        })?;
        let mut dest: PathBuf = self.managed.dir.clone();
        for part in parts {
            dest.push(part);
        }
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        self.shared
            .services
            .download(
                &p.url,
                dest.clone(),
                p.sha256.as_deref(),
                self.ct.child_token(),
            )
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, format!("下载失败：{why}")))?;
        reply(DownloadResult {
            path: dest.to_string_lossy().into_owned(),
        })
    }

    /// 用当前角色的声音合成：**只在入口回调里能用**（ADR 065 / 061）：带着 `game_voice.say` 的方法这一次回调的令牌才放行，
    /// 别的时候（没令牌、令牌作废了、别的入口）一律拒绝，免得插件拿她的声音绕过说话队列。
    async fn synthesize(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SynthesizeParams = params(request)?;
        // 只放行 game_voice.say 这一次要说的那一句、只放行一次（065 第 3 期审查：不能借这一次的令牌合成别的话）
        let allowed = p
            .token
            .as_deref()
            .and_then(|token| entry::callback_of(&self.managed, token))
            .is_some_and(|c| c.take_say(&p.text));
        if !allowed {
            return Err(bridge_error(
                ErrorKind::NotHere,
                "用她的声音合成只在入口回调（game_voice.say 的方法）里能用，只能合成这一次要说的那一句、只能合成一次",
            ));
        }
        let (pcm, sample_rate) = self
            .shared
            .services
            .synthesize(self.id(), &p.text)
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        reply(Synthesized {
            sample_rate,
            pcm: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    /// 读“听和看”（ADR 065 类 1）：插件被关了、权限表不让的拒绝。
    fn may_read(&self, capability: &str) -> Result<(), ErrorData> {
        if !self.shared.services.plugin_enabled(self.id()) {
            return Err(bridge_error(ErrorKind::Denied, "插件被玩家关了"));
        }
        self.shared
            .services
            .permit_read(self.id(), capability)
            .map_err(|why| bridge_error(ErrorKind::Denied, why))
    }

    async fn screen_ocr(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: ScreenOcrParams = params(request)?;
        if p.process.trim().is_empty()
            || p.region.iter().any(|v| !(0.0..=1.0).contains(v))
            || p.region[2] <= 0.0
            || p.region[3] <= 0.0
        {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "要写进程名；region 是 [x, y, w, h]，都在 0 到 1 之间，宽高大于 0",
            ));
        }
        self.may_read("screen.ocr")?;
        let texts = self
            .shared
            .services
            .screen_text(self.id(), &p.process, p.region, p.local_only)
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        reply(ScreenTexts { texts })
    }

    /// 共享资源（ADR 065 类 3）：清单 `[[resources]]` 里声明了这一种才给。
    fn needs_resource(&self, kind: ResourceKind, what: &str) -> Result<(), ErrorData> {
        if entry::declares(&self.managed, kind) {
            return Ok(());
        }
        Err(bridge_error(
            ErrorKind::NotDeclared,
            format!(
                "{what}要在清单 [[resources]] 里声明 kind = \"{}\"，没声明的拿不到",
                kind.as_str()
            ),
        ))
    }

    /// 入口回调这一次（令牌）：是自己正在进行的、还没结束（没调用完、没超时、没被停下）的才算。
    fn callback(&self, token: &str) -> Result<Arc<Callback>, ErrorData> {
        entry::callback_of(&self.managed, token).ok_or_else(|| {
            bridge_error(
                ErrorKind::NotHere,
                "按键、打字这些只在入口回调这一次调用期间能用：令牌不对，或者这一次已经结束、超时（3 秒）、被停下了",
            )
        })
    }

    /// 借给入口回调的按键原语的结果：被收回（超时、停下）以后再按是 `not_here`，发不出去是 `unavailable`。
    fn pressed(callback: &Callback, result: Result<(), String>) -> Result<CustomResult, ErrorData> {
        match result {
            Ok(()) => empty(),
            Err(why) if callback.lease.revoked().is_some() => Err(bridge_error(
                ErrorKind::NotHere,
                format!("这一次入口回调的键盘{why}，没按出去的不补"),
            )),
            Err(why) => Err(bridge_error(ErrorKind::Unavailable, why)),
        }
    }

    fn permit_input(&self, callback: &Callback, capability: &str) -> Result<(), ErrorData> {
        self.shared
            .services
            .permit_input(self.id(), capability, callback.game.as_deref())
            .map_err(|why| bridge_error(ErrorKind::Denied, why))
    }

    fn input_key(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputKeyParams = params(request)?;
        let callback = self.callback(&p.token)?;
        if p.keys.trim().is_empty()
            || p.keys.trim() != p.keys
            || p.keys.chars().count() > bridge::MAX_KEY_NAME_CHARS
            || !callback.hands.key_known(&p.keys)
        {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                format!(
                    "不认识的键 “{}”（写法和游戏配置里的聊天键一样：Enter、Shift+Enter）",
                    p.keys
                ),
            ));
        }
        self.permit_input(&callback, "input.key")?;
        callback.guard_send();
        let hands = &callback.hands;
        let result = match p.action {
            KeyAction::Press => hands.send(Input::KeyPress { keys: p.keys }),
            KeyAction::Down => hands.key_down(&p.keys),
            KeyAction::Up => hands.key_up(&p.keys),
        };
        Self::pressed(&callback, result)
    }

    fn input_type(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputTypeParams = params(request)?;
        let callback = self.callback(&p.token)?;
        if p.text.is_empty() || p.text.chars().count() > bridge::MAX_TYPE_CHARS {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                format!("一次打 1–{} 个字", bridge::MAX_TYPE_CHARS),
            ));
        }
        self.permit_input(&callback, "input.type")?;
        callback.guard_send();
        let result = callback.hands.send(Input::Type { text: p.text });
        Self::pressed(&callback, result)
    }

    async fn input_wait(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputWaitParams = params(request)?;
        let callback = self.callback(&p.token)?;
        if p.ms > bridge::MAX_WAIT_MS {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                format!("一次最多等 {} 毫秒", bridge::MAX_WAIT_MS),
            ));
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(p.ms)) => {}
            _ = callback.done.cancelled() => {}
        }
        if callback.live() {
            empty()
        } else {
            Err(bridge_error(
                ErrorKind::NotHere,
                "等的时候这一次入口回调结束了（超时、被停下）",
            ))
        }
    }

    fn input_foreground(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputToken = params(request)?;
        let callback = self.callback(&p.token)?;
        let front = (callback.foreground)();
        reply(Foreground {
            process: front.as_ref().and_then(|f| f.process.clone()),
            is_kotone: front.is_some_and(|f| f.own_process),
        })
    }

    async fn dispatch(&self, request: CustomRequest) -> Result<CustomResult, ErrorData> {
        let services = &self.shared.services;
        if !self.current() {
            return Err(Self::stale());
        }
        match request.method.as_str() {
            method::EVENT_EMIT => self.emit(&request),
            method::STATE_PUT => {
                let p: StatePutParams = params(&request)?;
                self.write_state(p.namespace.as_deref(), |_| p.value)
            }
            method::STATE_PATCH => {
                let p: StatePatchParams = params(&request)?;
                if !p.patch.is_object() {
                    return Err(bridge_error(
                        ErrorKind::InvalidParams,
                        "patch 要是一个 JSON 对象",
                    ));
                }
                self.write_state(p.namespace.as_deref(), |current| {
                    let mut value = current.cloned().unwrap_or_else(|| json!({}));
                    crate::json::merge_patch(&mut value, &p.patch);
                    value
                })
            }
            method::SOURCE_STATUS => self.source_status(&request),
            method::SECRET_GET => self.secret_get(&request),
            method::SECRET_SET => self.secret_set(&request),
            method::DOWNLOAD => self.download(&request).await,
            method::WEB_WINDOW_OPEN => {
                let p: WebWindowOpenParams = params(&request)?;
                if !p.url.to_ascii_lowercase().starts_with("https://") {
                    return Err(bridge_error(
                        ErrorKind::InvalidParams,
                        "只开 https:// 的地址",
                    ));
                }
                services
                    .web_window_open(self.id(), &p.url, &p.title)
                    .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
                empty()
            }
            method::WEB_WINDOW_STATE => reply(WebWindowState {
                is_open: services.web_window_is_open(self.id()),
            }),
            method::WEB_WINDOW_COOKIES => {
                let p: WebWindowCookiesParams = params(&request)?;
                let cookies = services
                    .web_window_cookies(self.id(), &p.url)
                    .await
                    .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
                reply(WebWindowCookies {
                    cookies: cookies
                        .into_iter()
                        .map(|(name, value)| Cookie { name, value })
                        .collect(),
                })
            }
            method::WEB_WINDOW_CLOSE => {
                services.web_window_close(self.id());
                empty()
            }
            method::VOICE_SYNTHESIZE => self.synthesize(&request).await,
            method::COMPANION_AUDIBLE => {
                self.needs_resource(ResourceKind::Speaker, "伙伴在不在出声（共用扬声器）")?;
                reply(CompanionAudible {
                    audible: services.companion_audible(),
                })
            }
            method::MICROPHONE_STATE => {
                self.needs_resource(ResourceKind::Microphone, "麦克风在不在用")?;
                reply(MicrophoneState {
                    in_use: services.microphone_in_use(),
                })
            }
            method::INPUT_KEY => self.input_key(&request),
            method::INPUT_TYPE => self.input_type(&request),
            method::INPUT_WAIT => self.input_wait(&request).await,
            method::INPUT_FOREGROUND => self.input_foreground(&request),
            method::SCREEN_OCR => self.screen_ocr(&request).await,
            method::OCR_LOCAL => {
                self.may_read("ocr.local")?;
                reply(services.local_ocr(self.id()))
            }
            other => Err(bridge_error(
                ErrorKind::MethodNotFound,
                format!("插件桥没有方法 {other}"),
            )),
        }
    }
}

/// 问玩家的表单里不许出现的（ADR 065：表单里不许要密码和 Key）。
const SECRET_WORDS: [&str; 10] = [
    "password", "passwd", "secret", "token", "apikey", "api_key", "api key", "密码", "密钥", "口令",
];

/// 拆成小写的英文词（下划线、空格、驼峰都拆开）。
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut prev_lower = false;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && prev_lower && !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            prev_lower = c.is_ascii_lowercase();
            word.push(c.to_ascii_lowercase());
        } else {
            prev_lower = false;
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn asks_for_secret(text: &str) -> bool {
    let lower = text.to_lowercase();
    SECRET_WORDS.iter().any(|w| lower.contains(w)) || words(text).iter().any(|w| w == "key")
}

/// `elicitation/create` 的表单 → 地基的“问玩家”（按钮上的选择题）。能映射的：
/// - 没有字段：缺省“可以 / 不要”，选“可以”算 `accept`（内容是空对象），“不要”算 `decline`；
/// - 一个字段，是 `enum`（最多 4 个、每个不超过 12 个字）：按钮就是这几项，`accept` 的内容是 `{字段: 选的}`；
/// - 一个布尔字段：按钮“是 / 否”。
///
/// 别的（要玩家打字的）这一版不支持，拒绝。字段名、标题、说明里像是要密码、Key 的，一律拒绝。
fn ask_from_elicitation(request: &Value) -> Result<(AskPlayer, Option<(String, bool)>), String> {
    if request.get("mode").and_then(Value::as_str) == Some("url") {
        return Err("插件桥不支持 URL 方式的问玩家".into());
    }
    let message = request
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if message.is_empty() || message.chars().count() > MAX_ASK_PLAYER_CHARS {
        return Err(format!("问玩家的话要 1–{MAX_ASK_PLAYER_CHARS} 个字"));
    }
    let schema = request
        .get("requestedSchema")
        .cloned()
        .unwrap_or(Value::Null);
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (name, prop) in &props {
        let words = format!(
            "{name} {} {} {}",
            prop.get("title")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            prop.get("description")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            prop.get("format")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if asks_for_secret(&words) {
            return Err("表单里不许要密码和 Key（要凭据用清单 [settings] 的 secret 字段）".into());
        }
    }
    let timeout = Duration::from_secs(DEFAULT_ASK_TIMEOUT_SECS);
    let ask = |choices: Vec<String>| AskPlayer {
        text: message.clone(),
        choices,
        timeout,
    };
    match props.len() {
        0 => Ok((
            ask(vec![bridge::YES.to_string(), bridge::NO.to_string()]),
            None,
        )),
        1 => {
            let (name, prop) = props.iter().next().expect("刚数过");
            if prop.get("type").and_then(Value::as_str) == Some("boolean") {
                return Ok((
                    ask(vec!["是".into(), "否".into()]),
                    Some((name.clone(), true)),
                ));
            }
            let options: Vec<String> = prop
                .get("enum")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let ok = !options.is_empty()
                && options.len() <= MAX_CHOICES
                && options
                    .iter()
                    .all(|o| !o.trim().is_empty() && o.chars().count() <= MAX_CHOICE_CHARS);
            if !ok {
                return Err(format!(
                    "问玩家只支持选择题：一个 enum 字段（最多 {MAX_CHOICES} 项、每项不超过 {MAX_CHOICE_CHARS} 个字），或者一个布尔字段"
                ));
            }
            Ok((ask(options), Some((name.clone(), false))))
        }
        _ => Err("问玩家只支持一个字段的选择题".into()),
    }
}

impl ClientHandler for BridgeHandler {
    fn get_info(&self) -> ClientConfig {
        self.info.clone()
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _context: RequestContext<RoleClient>,
    ) -> Result<CustomResult, ErrorData> {
        let method = request.method.clone();
        let outcome = self.dispatch(request).await;
        if let Err(error) = &outcome {
            // 只记方法和原因，不记参数（里面可能有凭据）
            self.managed
                .log
                .line("bridge", &format!("{method} 被拒：{}", error.message));
        }
        outcome
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        // ADR 067 的两档授权做好以前：第三方插件的问玩家一律拒绝（保守）；内置插件按“问玩家属第一档、允许”
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "第三方插件问玩家要等授权（ADR 067）做好以后才开放",
            ));
        }
        if !self.current() {
            return Err(Self::stale());
        }
        let value = serde_json::to_value(&request).unwrap_or_default();
        let (ask, field) =
            ask_from_elicitation(&value).map_err(|why| ErrorData::invalid_params(why, None))?;
        let choices = ask.choices.clone();
        // 每个插件同一时间最多一个待答的问题；连接作废（停 / 崩）或者玩家按“停下”时取消，卡片收掉
        let cancel = {
            let mut asking = self
                .managed
                .asking
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if asking.as_ref().is_some_and(|t| !t.is_cancelled()) {
                return Err(bridge_error(
                    ErrorKind::Denied,
                    "还有一个问题在等玩家回答，同一时间只能问一个",
                ));
            }
            let token = self.ct.child_token();
            *asking = Some(token.clone());
            token
        };
        let answer = self
            .shared
            .services
            .ask_player(self.id(), ask, cancel.clone())
            .await;
        {
            let mut asking = self
                .managed
                .asking
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if asking.as_ref().is_some_and(|t| t == &cancel) {
                *asking = None;
            }
        }
        let answer = if cancel.is_cancelled() { None } else { answer };
        let result: Value = match (answer, field) {
            (None, _) => json!({"action": "cancel"}),
            (Some(choice), None) if choice == bridge::YES => {
                json!({"action": "accept", "content": {}})
            }
            (Some(_), None) => json!({"action": "decline"}),
            (Some(choice), Some((name, true))) => {
                json!({"action": "accept", "content": {name: choice == choices[0]}})
            }
            (Some(choice), Some((name, false))) => {
                json!({"action": "accept", "content": {name: choice}})
            }
        };
        serde_json::from_value(result).map_err(|e| ErrorData::internal_error(e.to_string(), None))
    }

    async fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: rmcp::service::NotificationContext<RoleClient>,
    ) {
        // 默认只记 warning 以上（握手后也让插件只发这些，`logging/setLevel`）
        if matches!(
            params.level,
            LoggingLevel::Debug | LoggingLevel::Info | LoggingLevel::Notice
        ) {
            return;
        }
        let mut data = params.data;
        crate::json::redact(&mut data, &self.managed.manifest.redact);
        let text = match data {
            Value::String(text) => text,
            other => other.to_string(),
        };
        let level = serde_json::to_value(params.level)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "warning".into());
        self.managed.log.line(&format!("mcp:{level}"), &text);
    }
}

impl Connection {
    /// 调一个工具：默认 [`Limits::tool_timeout`]，插件每报一次进度从那时起重新算，总上限 [`Limits::tool_max`]。
    pub(crate) async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        limits: &Limits,
    ) -> Result<ToolOutcome, CallError> {
        let mut params = CallToolRequestParams::new(name.to_string());
        match arguments {
            Value::Null => {}
            Value::Object(map) => params = params.with_arguments(map),
            _ => return Err(CallError::Failed("工具的参数要是一个 JSON 对象".into())),
        }
        let options = PeerRequestOptions::with_timeout(limits.tool_timeout)
            .reset_timeout_on_progress()
            .with_max_total_timeout(limits.tool_max);
        let handle = self
            .peer
            .send_request_with_option(
                ClientRequest::CallToolRequest(CallToolRequest::new(params)),
                options,
            )
            .await
            .map_err(|e| CallError::Failed(format!("插件断开了：{e}")))?;
        tool_outcome(handle.await_response().await)
    }

    /// 入口回调调插件的工具（[`super::PluginHost::call_method`]）：`_meta` 里带这一次的令牌；`revoked`（锁被收回）、`stop`
    /// （停下）、`max` 任何一个先到，就给插件发 `notifications/cancelled`、返回 None（不等插件）。
    pub(crate) async fn call_tool_until(
        &self,
        name: &str,
        arguments: Value,
        meta: Value,
        revoked: &CancellationToken,
        stop: &CancellationToken,
        max: Duration,
    ) -> Option<Result<ToolOutcome, CallError>> {
        let mut params = CallToolRequestParams::new(name.to_string());
        match arguments {
            Value::Null => {}
            Value::Object(map) => params = params.with_arguments(map),
            _ => {
                return Some(Err(CallError::Failed(
                    "工具的参数要是一个 JSON 对象".into(),
                )))
            }
        }
        let meta: RequestMetaObject = serde_json::from_value(meta).unwrap_or_default();
        let handle = match self
            .peer
            .send_request_with_option(
                ClientRequest::CallToolRequest(CallToolRequest::new(params)),
                PeerRequestOptions::no_options().with_meta(meta),
            )
            .await
        {
            Ok(handle) => handle,
            Err(e) => return Some(Err(CallError::Failed(format!("插件断开了：{e}")))),
        };
        let id = handle.id.clone();
        let reason = tokio::select! {
            result = handle.await_response() => return Some(tool_outcome(result)),
            _ = revoked.cancelled() => "入口回调的输入锁被收回了（超时或者停下）",
            _ = stop.cancelled() => "玩家按了停下",
            _ = tokio::time::sleep(max) => "入口回调超时",
        };
        let note = CancelledNotification::new(CancelledNotificationParam::new(
            Some(id),
            Some(reason.to_string()),
        ));
        let _ = self.peer.send_notification(note.into()).await;
        None
    }
}

/// 工具调用的回应 → [`ToolOutcome`]。
fn tool_outcome(response: Result<ServerResult, ServiceError>) -> Result<ToolOutcome, CallError> {
    let result = response.map_err(|e| match e {
        ServiceError::Timeout { timeout } => CallError::Timeout(timeout),
        ServiceError::McpError(data) => CallError::Failed(data.message.to_string()),
        ServiceError::TransportClosed => CallError::Failed("插件断开了".into()),
        other => CallError::Failed(other.to_string()),
    })?;
    let raw = match result {
        ServerResult::CallToolResult(result) => serde_json::to_value(result).unwrap_or_default(),
        other => {
            return Err(CallError::Failed(format!(
                "插件回的不是工具结果：{}",
                serde_json::to_value(other).unwrap_or_default()
            )))
        }
    };
    let text = raw
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    Ok(ToolOutcome {
        is_error: raw.get("isError").and_then(Value::as_bool).unwrap_or(false),
        text,
        structured: raw.get("structuredContent").cloned(),
        raw,
    })
}

impl Connection {
    /// 发一个通知（“停下”）。
    pub(crate) async fn notify(&self, method: &str, params: Value) {
        let note = CustomNotification::new(method, Some(params));
        let _ = self
            .peer
            .send_notification(rmcp::model::ClientNotification::CustomNotification(note))
            .await;
    }

    /// 关：先关输入（结束会话：独立进程的标准输入关了），等它自己退出，`grace` 后强杀（连同它启动的进程）。
    pub(crate) async fn close(&self, grace: Duration) {
        self.closing.store(true, Ordering::SeqCst);
        self.live.store(false, Ordering::SeqCst);
        self.ct.cancel();
        if let Some(process) = self.process.lock().await.take() {
            process.shutdown_within(grace).await;
        }
        let task = self.task.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(mut task) = task {
            if tokio::time::timeout(grace, &mut task).await.is_err() {
                task.abort();
            }
        }
    }
}

fn host_info(shared: &Shared, managed: &Managed) -> (HostInfo, Dirs) {
    let dir = &managed.dir;
    let text = |sub: &str| dir.join(sub).to_string_lossy().into_owned();
    let dirs = Dirs {
        data: text("data"),
        cache: text("cache"),
        logs: text("logs"),
    };
    (
        HostInfo {
            bridge_api: crate::BRIDGE_API,
            kotone: shared.config.kotone_version.clone(),
            plugin: managed.manifest.id.clone(),
            dirs: dirs.clone(),
        },
        dirs,
    )
}

fn client_config(info: &HostInfo) -> ClientConfig {
    // 只声明问玩家（表单）；sampling、roots 不声明（ADR 065）
    let capabilities: ClientCapabilities = serde_json::from_value(json!({
        "elicitation": {"form": {}},
        "experimental": {bridge::CAPABILITY: info},
    }))
    .expect("能力是合法的 JSON");
    ClientConfig::new(
        capabilities,
        Implementation::new("kotone", info.kotone.clone()),
    )
    .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE)
}

/// 起插件、握手，挂上“断了就当崩了”的看守。
pub(crate) async fn connect(
    shared: Arc<Shared>,
    managed: Arc<Managed>,
    generation: u64,
) -> Result<Arc<Connection>, String> {
    let (info, dirs) = host_info(&shared, &managed);
    let ct = CancellationToken::new();
    let live = Arc::new(AtomicBool::new(true));
    let handler = BridgeHandler {
        shared: shared.clone(),
        managed: managed.clone(),
        info: client_config(&info),
        generation,
        live: live.clone(),
        ct: ct.clone(),
    };
    let limits = &shared.config.limits;
    let mut process = None;
    let mut task = None;
    let started = match &managed.launch {
        Launch::InProcess(factory) => {
            let server = factory();
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            task = Some(tokio::spawn(async move {
                let (read, write) = tokio::io::split(server_io);
                let _ = server.serve(read, write).await;
            }));
            let (read, write) = tokio::io::split(client_io);
            tokio::time::timeout(
                limits.startup,
                handler.serve_with_ct((read, write), ct.clone()),
            )
            .await
        }
        Launch::Stdio {
            command,
            args,
            env,
            cwd,
        } => {
            let mut env = env.clone();
            env.insert(bridge::env::PLUGIN_ID.into(), info.plugin.clone());
            env.insert(
                bridge::env::BRIDGE_API.into(),
                crate::BRIDGE_API.to_string(),
            );
            env.insert(bridge::env::DATA.into(), dirs.data.clone());
            env.insert(bridge::env::CACHE.into(), dirs.cache.clone());
            env.insert(bridge::env::LOGS.into(), dirs.logs.clone());
            let log = managed.clone();
            let sink: kotone_mcp::process::StderrSink =
                Arc::new(move |bytes| log.log.stderr(bytes));
            let spawned =
                kotone_mcp::process::spawn_server(command, args, &env, cwd.as_deref(), Some(sink))
                    .map_err(|e| e.to_string())?;
            process = Some(spawned.process);
            tokio::time::timeout(
                limits.startup,
                handler.serve_with_ct((spawned.stdout, spawned.stdin), ct.clone()),
            )
            .await
        }
        Launch::Http { url, headers } => {
            let transport =
                kotone_mcp::http_transport(url, headers, "kotone").map_err(|e| e.to_string())?;
            tokio::time::timeout(limits.startup, handler.serve_with_ct(transport, ct.clone())).await
        }
    };
    let running = match started {
        Ok(Ok(running)) => running,
        failed => {
            live.store(false, Ordering::SeqCst);
            ct.cancel();
            let mut why = match failed {
                Ok(Err(e)) => format!("握手失败：{e}"),
                _ => format!("{} 秒内没起来", limits.startup.as_secs_f32()),
            };
            if let Some(mut process) = process {
                let note = process.failure_note().await;
                if !note.is_empty() {
                    why = format!("{why}。{note}");
                }
                process.kill().await;
            }
            if let Some(task) = task {
                task.abort();
            }
            return Err(why);
        }
    };
    let peer = running.peer().clone();
    // 默认只收 warning 以上的日志
    let declares_logging = running
        .peer_info()
        .is_some_and(|info| info.capabilities.logging.is_some());
    if declares_logging {
        let _ = peer
            .send_request(ClientRequest::SetLevelRequest(SetLevelRequest::new(
                SetLevelRequestParams::new(LoggingLevel::Warning),
            )))
            .await;
    }
    let conn = Arc::new(Connection {
        generation,
        peer,
        ct,
        closing: AtomicBool::new(false),
        live: live.clone(),
        process: tokio::sync::Mutex::new(process),
        task: Mutex::new(task),
    });
    let watched = conn.clone();
    tokio::spawn(async move {
        let _ = running.waiting().await;
        // 先作废连接（在路上的桥请求拒绝），再取消问玩家、下载
        watched.live.store(false, Ordering::SeqCst);
        watched.ct.cancel();
        if watched.closing.load(Ordering::SeqCst) {
            return;
        }
        let mut why = "连接断了".to_string();
        if let Some(process) = watched.process.lock().await.as_mut() {
            let note = process.failure_note().await;
            if !note.is_empty() {
                why = note;
            }
            process.kill().await;
        }
        shared.ended(&managed, generation, why);
    });
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elicitation_maps_to_choice_questions_only() {
        let (ask, field) = ask_from_elicitation(&json!({
            "mode": "form", "message": "现在开始吗", "requestedSchema": {"type": "object", "properties": {}}
        }))
        .unwrap();
        assert_eq!(ask.choices, vec!["可以", "不要"]);
        assert!(field.is_none());
        let (ask, field) = ask_from_elicitation(&json!({
            "mode": "form", "message": "选一个", "requestedSchema": {"type": "object", "properties": {
                "lane": {"type": "string", "enum": ["上路", "下路"]}
            }}
        }))
        .unwrap();
        assert_eq!(ask.choices, vec!["上路", "下路"]);
        assert_eq!(field, Some(("lane".into(), false)));
        // 要打字的、太多字段的不支持
        assert!(ask_from_elicitation(&json!({
            "message": "名字？", "requestedSchema": {"type": "object", "properties": {"name": {"type": "string"}}}
        }))
        .is_err());
        assert!(ask_from_elicitation(&json!({"message": "", "requestedSchema": {}})).is_err());
    }

    #[test]
    fn elicitation_never_asks_for_passwords_or_keys() {
        for (name, title) in [
            ("password", ""),
            ("apiKey", ""),
            ("x", "你的 API Key"),
            ("x", "账号密码"),
            ("token", ""),
            ("steam_key", ""),
        ] {
            let request = json!({"message": "填一下", "requestedSchema": {"type": "object", "properties": {
                name: {"type": "string", "title": title, "enum": ["a"]}
            }}});
            let error = ask_from_elicitation(&request).unwrap_err();
            assert!(error.contains("密码和 Key"), "{name} {title}: {error}");
        }
        // 普通的词不误伤
        assert!(ask_from_elicitation(
            &json!({"message": "选", "requestedSchema": {"type": "object", "properties": {
                "monkey": {"type": "string", "enum": ["a"]}
            }}})
        )
        .is_ok());
    }
}
