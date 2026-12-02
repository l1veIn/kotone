//! 输入注入端口与时序编排（core）：`Injector`/`FocusBackend`/`SendOps` trait、
//! `CancelToken`、`InjectError` 与 §6 发送时序（`send_sequence`，面向可注入的
//! `SendOps` 编程，单测用 mock，不真睡、不真发键）。
//!
//! 合规红线：只做系统标准输入合成 + 剪贴板；不读写游戏内存、不 hook 渲染。
//! Windows 真实实现（SendInput / 焦点恢复）在 kotone-platform-windows。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::output::game_chat::ChatTarget;

/// 注入错误
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InjectError {
    pub message: String,
    /// true = 目标进程权限高于 Kotone（UIPI），提示前端引导管理员重启（§10 R-1）
    #[serde(default)]
    pub needs_elevation: bool,
    /// true = 合成输入被系统整体拦截（SendInput 0/N 落地），
    /// 通常是安全软件（电脑管家/360/火绒主动防御）或游戏反作弊在内核层
    /// 拦截注入输入；提示前端弹窗引导排查，而不是当成普通失败
    #[serde(default)]
    pub input_blocked: bool,
}

impl InjectError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            needs_elevation: false,
            input_blocked: false,
        }
    }

    /// 标记「需要提权」的错误（目标游戏以管理员运行，UIPI 会丢弃合成输入）
    pub fn with_needs_elevation(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            needs_elevation: true,
            input_blocked: false,
        }
    }

    /// 标记「输入被系统拦截」的错误（0/N 全部未落地；
    /// 与 needs_elevation 互斥——提权无法解决内核层拦截）
    pub fn with_input_blocked(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            needs_elevation: false,
            input_blocked: true,
        }
    }
}

impl std::fmt::Display for InjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for InjectError {}

/// 发送取消令牌（docs/development.md §4：发送可取消，对齐 LeagueAkari AbortController）。
/// orchestrator 在取消会话时置位；发送时序的每个 sleep 前后检查。
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// 发送编排接口：orchestrator 只面向此 trait 编程（STT 与 inject 完全解耦）。
/// 实现负责 §6 发送时序：openChatKey → 文本 → sendKey（含 delay 与取消检查），
/// 直发当前前台窗口——发送路径无前台守卫（用户拍板：前台是什么窗就往哪发）。
pub trait Injector: Send + Sync {
    fn send(
        &self,
        text: &str,
        profile: &ChatTarget,
        cancel: CancelToken,
    ) -> Result<(), InjectError>;

    /// 照游戏配置按键发一行并说走了哪条路（ADR 041 D6，发到游戏的入口用）。默认 = [`Self::send`]、按键。
    fn send_line(
        &self,
        text: &str,
        profile: &ChatTarget,
        cancel: CancelToken,
    ) -> Result<SendRoute, InjectError> {
        self.send(text, profile, cancel).map(|()| SendRoute::Keys)
    }

    /// Source 2 控制台通道这一行走得通吗（ADR 032 决定 3；ADR 061 第 4 期审查后：入口挑方法时问，走得通 `console` 才算一个
    /// 能用的方法，挑中了就不再换）。走得通交回发这一行的办法（写文件、按触发键），走不通交回原因。默认：没有控制台通道。
    fn console(&self, profile: &ChatTarget) -> Result<ConsoleSend<'_>, &'static str> {
        let _ = profile;
        Err("没有控制台通道")
    }
}

/// 走控制台通道发一行（[`Injector::console`] 交回的）。
pub type ConsoleSend<'a> = Box<dyn Fn(&str) -> Result<(), InjectError> + 'a>;

/// 一行是怎么发出去的（ADR 041 D6）。`as_str` 的值外部 Agent 认（`route`，单向门）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendRoute {
    /// 开聊天框 → 逐字 Unicode（或剪贴板）→ 发送键
    Keys,
    /// Source 2 控制台通道（ADR 032 决定 3）：写 cfg、按触发键，不开聊天框
    Console,
    /// 游戏客户端自己的聊天接口（ADR 041 第 2 期：游戏插件提供的发法，例如英雄联盟选英雄、房间里），不按键
    Client,
    /// 插件桥登记的工具方法（ADR 065 第 3 期，入口回调）：地基拿锁、回调插件，按键由插件经桥借的原语按
    Method,
}

impl SendRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keys => "keys",
            Self::Console => "console",
            Self::Client => "client",
            Self::Method => "method",
        }
    }
}

/// 前台窗口（发到游戏的入口按它挑游戏配置，ADR 041 D5）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundInfo {
    pub window: TargetWindow,
    /// 可执行文件名（拿不到为 None）
    pub process: Option<String>,
    /// 前台是 Kotone 自己的窗口
    pub own_process: bool,
}

// ---------- 目标窗口记忆与焦点恢复（preview 发送不抢焦点的关键，§6） ----------

/// 注入目标窗口：会话开始（进入 Listening）时的前台窗口。
/// Windows 上承载 HWND 值；跨平台不透明封装，只作标识用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetWindow(pub usize);

/// 前台窗口捕获 / 焦点恢复抽象：生产实现直调 Win32，单测注入 mock。
///
/// 背景：overlay 以 SW_SHOWNA 显示不抢焦点，preview 确认（热键或点击）时
/// 键盘焦点可能在 overlay 或目标窗口两侧漂移；进入 Sending 前必须先把
/// 焦点还给 begin 时记录的目标窗口，否则注入会打错目标。
pub trait FocusBackend: Send + Sync {
    /// 当前前台窗口（begin 时记录为注入目标）；无前台窗口返回 None
    fn foreground_window(&self) -> Option<TargetWindow>;
    /// 发送前把焦点还给目标窗口；false = 窗口已关闭/失效（仍直发当前前台，不阻塞）
    fn restore(&self, target: TargetWindow) -> bool;
    /// 当前前台窗口所属进程的可执行文件名（诊断「发送后游戏失焦」用；
    /// 平台无关实现默认 None，Windows 生产实现覆盖返回真实进程名）。
    fn foreground_process_name(&self) -> Option<String> {
        None
    }

    /// Ctrl/Alt/Shift/Win 是否仍物理按下。Alt+F6 这类具名热键在 keydown
    /// 触发时修饰键还按着，立刻 SendInput 会变成 Alt+Enter。默认 false。
    fn modifier_keys_down(&self) -> bool {
        false
    }

    /// 前台窗口、进程名、是不是 Kotone 自己。默认由 [`Self::foreground_window`] 和
    /// [`Self::foreground_process_name`] 拼出来（不知道是不是自己）；Windows 实现覆盖。
    fn foreground_info(&self) -> Option<ForegroundInfo> {
        self.foreground_window().map(|window| ForegroundInfo {
            window,
            process: self.foreground_process_name(),
            own_process: false,
        })
    }

    /// 某个窗口（不一定在前台）的进程名、是不是 Kotone 自己；窗口没了或拿不到时 None。发到游戏的入口用它看
    /// 语音输入开始收音的那个窗口归不归某个插件的发法（ADR 041 第 2 期）。默认 None；Windows 实现覆盖。
    fn window_info(&self, window: TargetWindow) -> Option<ForegroundInfo> {
        let _ = window;
        None
    }
}

/// 占位实现：什么都不做直接成功。非 Windows 平台兜底（Windows 上是本体的按键发法 `output::game_chat::KeysMethod`）。
pub struct StubInjector;

impl Injector for StubInjector {
    fn send(
        &self,
        text: &str,
        profile: &ChatTarget,
        cancel: CancelToken,
    ) -> Result<(), InjectError> {
        let _ = (text, profile);
        if cancel.is_cancelled() {
            return Err(InjectError::new("发送已取消"));
        }
        Ok(())
    }
}

// ---------- 发送时序编排（§6；与平台无关，可单测） ----------

/// 时序原语抽象：真实实现发 Win32 事件；单测注入 mock（不真睡、不真发键）。
/// 临时占用剪贴板的事务。恢复必须保留事务期间其他程序的新复制内容。
pub trait ClipboardTransaction {
    fn restore(&mut self) -> Result<(), InjectError>;
}

pub trait SendOps {
    /// 单键 / 组合键 down+up（如 "Enter"、"Ctrl+V"），实现内部保证按下的键一定补 up
    fn key_down_up(&self, key: &str) -> Result<(), InjectError>;
    /// Unicode 逐字输入（encode_utf16 逐单元 down+up）
    fn send_unicode(&self, text: &str) -> Result<(), InjectError>;
    /// 备份并写入临时文本；无法安全备份时必须在修改前失败。
    fn clipboard_transaction(
        &self,
        text: &str,
    ) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError>;
    /// 阻塞睡眠（毫秒）
    fn sleep_ms(&self, ms: u64);
}

/// 剪贴板粘贴后、恢复原内容前的等待：给目标应用消息循环处理粘贴的时间
const CLIPBOARD_RESTORE_DELAY_MS: u32 = 100;

fn ensure_not_cancelled(cancel: &CancelToken) -> Result<(), InjectError> {
    if cancel.is_cancelled() {
        Err(InjectError::new("发送已取消"))
    } else {
        Ok(())
    }
}

/// sleep 前后各检查一次取消令牌（§6：取消则安全中止）。
/// 注意：本函数被调用时不可能有「按下一半」的键——key_down_up 是原子 down/up。
fn cancellable_sleep(ops: &dyn SendOps, ms: u32, cancel: &CancelToken) -> Result<(), InjectError> {
    ensure_not_cancelled(cancel)?;
    if ms > 0 {
        ops.sleep_ms(u64::from(ms));
    }
    ensure_not_cancelled(cancel)
}

/// §6 发送时序（直发当前前台窗口，无前台守卫）：
/// [key_down_up(openChatKey) → sleep(preOpenDelayMs)]
/// → preferClipboardPaste ? 剪贴板+Ctrl+V : send_unicode
/// → sleep(preSendDelayMs) → [key_down_up(sendKey)]。
/// 空的开聊天框键或发送键表示跳过对应阶段。
/// 每个 sleep 前后检查取消令牌；取消则安全中止（无悬键，剪贴板尽量恢复）。
pub fn send_sequence(
    text: &str,
    profile: &ChatTarget,
    cancel: &CancelToken,
    ops: &dyn SendOps,
) -> Result<(), InjectError> {
    ensure_not_cancelled(cancel)?;
    if !profile.open_chat_key.trim().is_empty() {
        ops.key_down_up(&profile.open_chat_key)?;
        cancellable_sleep(ops, profile.pre_open_delay_ms, cancel)?;
    }
    if profile.prefer_clipboard_paste {
        send_clipboard_path(text, profile, cancel, ops)?;
    } else {
        ops.send_unicode(text)?;
    }
    if !profile.send_key.trim().is_empty() {
        cancellable_sleep(ops, profile.pre_send_delay_ms, cancel)?;
        ops.key_down_up(&profile.send_key)?;
    }
    Ok(())
}

/// 剪贴板备选路径：读旧值 → 写入 → sleep(prePasteDelayMs) → Ctrl+V
/// → 延迟后恢复用户原剪贴板内容。任何一步取消/失败都尽量恢复原内容。
fn send_clipboard_path(
    text: &str,
    profile: &ChatTarget,
    cancel: &CancelToken,
    ops: &dyn SendOps,
) -> Result<(), InjectError> {
    let mut clipboard = ops.clipboard_transaction(text)?;
    let result = (|| {
        cancellable_sleep(ops, profile.pre_paste_delay_ms, cancel)?;
        ops.key_down_up("Ctrl+V")?;
        // 粘贴已经发出，仍给目标消息循环留出读取时间，再恢复内容。
        ops.sleep_ms(u64::from(CLIPBOARD_RESTORE_DELAY_MS));
        ensure_not_cancelled(cancel)
    })();
    if let Err(error) = clipboard.restore() {
        crate::log::log(&format!("剪贴板恢复失败: {error}"));
    }
    result
}

// ---------- 时序编排单测（mock ops：不真睡、不真发键） ----------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 记录全部操作顺序的 mock；可配置「在第 N 次 sleep 时触发取消」
    struct MockOps {
        log: Mutex<Vec<String>>,
        clipboard: Mutex<Option<String>>,
        cancel: CancelToken,
        /// 第几次 sleep_ms 调用时置位取消令牌（1-based）；None = 不触发
        cancel_on_sleep: Mutex<Option<usize>>,
        sleep_calls: Mutex<usize>,
        copy_on_sleep: Mutex<Option<(usize, String)>>,
    }

    impl MockOps {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                clipboard: Mutex::new(None),
                cancel: CancelToken::default(),
                cancel_on_sleep: Mutex::new(None),
                sleep_calls: Mutex::new(0),
                copy_on_sleep: Mutex::new(None),
            }
        }
        fn cancel_on(self, nth_sleep: usize) -> Self {
            *self.cancel_on_sleep.lock().unwrap() = Some(nth_sleep);
            self
        }
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl SendOps for MockOps {
        fn key_down_up(&self, key: &str) -> Result<(), InjectError> {
            self.log.lock().unwrap().push(format!("key:{key}"));
            Ok(())
        }
        fn send_unicode(&self, text: &str) -> Result<(), InjectError> {
            self.log.lock().unwrap().push(format!("unicode:{text}"));
            Ok(())
        }
        fn clipboard_transaction(
            &self,
            text: &str,
        ) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError> {
            let old = self.clipboard.lock().unwrap().clone();
            *self.clipboard.lock().unwrap() = Some(text.to_string());
            self.log.lock().unwrap().push(format!("clip_write:{text}"));
            Ok(Box::new(MockClipboard {
                ops: self,
                old,
                temporary: text.to_string(),
            }))
        }
        fn sleep_ms(&self, ms: u64) {
            let mut calls = self.sleep_calls.lock().unwrap();
            *calls += 1;
            let nth = *calls;
            drop(calls);
            self.log.lock().unwrap().push(format!("sleep:{ms}"));
            if *self.cancel_on_sleep.lock().unwrap() == Some(nth) {
                self.cancel.cancel();
            }
            if let Some((at, text)) = self.copy_on_sleep.lock().unwrap().as_ref() {
                if *at == nth {
                    *self.clipboard.lock().unwrap() = Some(text.clone());
                }
            }
        }
    }

    struct MockClipboard<'a> {
        ops: &'a MockOps,
        old: Option<String>,
        temporary: String,
    }
    impl ClipboardTransaction for MockClipboard<'_> {
        fn restore(&mut self) -> Result<(), InjectError> {
            let mut current = self.ops.clipboard.lock().unwrap();
            if current.as_deref() == Some(self.temporary.as_str()) {
                *current = self.old.clone();
                if let Some(old) = &self.old {
                    self.ops
                        .log
                        .lock()
                        .unwrap()
                        .push(format!("clip_write:{old}"));
                }
            }
            Ok(())
        }
    }

    fn test_profile() -> ChatTarget {
        sample_generic()
    }

    #[test]
    fn unicode_path_order_and_delays() {
        let ops = MockOps::new();
        let cancel = CancelToken::default();
        send_sequence("对面打野在下路", &test_profile(), &cancel, &ops).unwrap();
        assert_eq!(
            ops.log(),
            vec![
                "key:Enter",
                "sleep:20",
                "unicode:对面打野在下路",
                "sleep:100",
                "key:Enter",
            ]
        );
    }

    #[test]
    fn custom_delays_are_respected() {
        let ops = MockOps::new();
        let cancel = CancelToken::default();
        let mut profile = test_profile();
        profile.pre_open_delay_ms = 55;
        profile.pre_send_delay_ms = 77;
        send_sequence("hi", &profile, &cancel, &ops).unwrap();
        assert_eq!(
            ops.log(),
            vec![
                "key:Enter",
                "sleep:55",
                "unicode:hi",
                "sleep:77",
                "key:Enter"
            ]
        );
    }

    #[test]
    fn clipboard_path_writes_pastes_and_restores() {
        let ops = MockOps::new();
        *ops.clipboard.lock().unwrap() = Some("用户原文".into());
        let cancel = CancelToken::default();
        let mut profile = test_profile();
        profile.prefer_clipboard_paste = true;
        send_sequence("粘贴内容", &profile, &cancel, &ops).unwrap();
        assert_eq!(
            ops.log(),
            vec![
                "key:Enter",
                "sleep:20",
                "clip_write:粘贴内容",
                "sleep:20", // prePasteDelayMs
                "key:Ctrl+V",
                "sleep:100", // 粘贴处理后恢复前的等待
                "clip_write:用户原文",
                "sleep:100",
                "key:Enter",
            ]
        );
        assert_eq!(
            ops.clipboard.lock().unwrap().as_deref(),
            Some("用户原文"),
            "发送后应恢复用户原剪贴板内容"
        );
    }

    #[test]
    fn cancel_before_start_aborts_immediately() {
        let ops = MockOps::new();
        ops.cancel.cancel();
        let cancel = ops.cancel.clone();
        let err = send_sequence("hi", &test_profile(), &cancel, &ops).unwrap_err();
        assert!(err.message.contains("取消"));
        assert!(ops.log().is_empty(), "取消后不应发出任何按键");
    }

    #[test]
    fn clipboard_transaction_preserves_copy_during_paste() {
        let ops = MockOps::new();
        *ops.clipboard.lock().unwrap() = Some("old".into());
        *ops.copy_on_sleep.lock().unwrap() = Some((3, "new copy".into()));
        let mut profile = test_profile();
        profile.prefer_clipboard_paste = true;
        send_sequence("speech", &profile, &ops.cancel, &ops).unwrap();
        assert_eq!(ops.clipboard.lock().unwrap().as_deref(), Some("new copy"));
    }

    #[test]
    fn cancelled_after_paste_restores_and_does_not_send() {
        let ops = MockOps::new().cancel_on(3);
        *ops.clipboard.lock().unwrap() = Some("old".into());
        let mut profile = test_profile();
        profile.prefer_clipboard_paste = true;
        assert!(send_sequence("speech", &profile, &ops.cancel, &ops).is_err());
        assert_eq!(ops.clipboard.lock().unwrap().as_deref(), Some("old"));
        assert_eq!(
            ops.log()
                .iter()
                .filter(|s| s.as_str() == "key:Enter")
                .count(),
            1
        );
    }

    #[test]
    fn cancel_during_pre_open_sleep_stops_before_typing() {
        let ops = MockOps::new().cancel_on(1); // preOpenDelay 期间取消
        let cancel = ops.cancel.clone();
        let err = send_sequence("hi", &test_profile(), &cancel, &ops).unwrap_err();
        assert!(err.message.contains("取消"));
        // 开聊键已完整 down+up（原子，无悬键），但文本未发出
        assert_eq!(ops.log(), vec!["key:Enter", "sleep:20"]);
    }

    #[test]
    fn cancel_during_pre_send_sleep_stops_before_send_key() {
        let ops = MockOps::new().cancel_on(2); // preSendDelay 期间取消
        let cancel = ops.cancel.clone();
        let err = send_sequence("hi", &test_profile(), &cancel, &ops).unwrap_err();
        assert!(err.message.contains("取消"));
        // 文本已上屏但发送键未按 → 游戏聊天框里留着草稿，用户可手动处理
        assert_eq!(
            ops.log(),
            vec!["key:Enter", "sleep:20", "unicode:hi", "sleep:100"]
        );
    }

    #[test]
    fn cancel_during_clipboard_paste_still_restores_clipboard() {
        let ops = MockOps::new().cancel_on(2); // prePasteDelay 期间取消
        *ops.clipboard.lock().unwrap() = Some("用户原文".into());
        let cancel = ops.cancel.clone();
        let mut profile = test_profile();
        profile.prefer_clipboard_paste = true;
        let err = send_sequence("粘贴内容", &profile, &cancel, &ops).unwrap_err();
        assert!(err.message.contains("取消"));
        // Ctrl+V 未发出，且剪贴板已恢复
        assert_eq!(
            ops.log(),
            vec![
                "key:Enter",
                "sleep:20",
                "clip_write:粘贴内容",
                "sleep:20",
                "clip_write:用户原文",
            ]
        );
        assert_eq!(ops.clipboard.lock().unwrap().as_deref(), Some("用户原文"));
    }

    #[test]
    fn zero_delays_still_check_cancel_but_skip_sleep() {
        let ops = MockOps::new();
        let cancel = CancelToken::default();
        let mut profile = test_profile();
        profile.pre_open_delay_ms = 0;
        profile.pre_send_delay_ms = 0;
        send_sequence("hi", &profile, &cancel, &ops).unwrap();
        assert_eq!(ops.log(), vec!["key:Enter", "unicode:hi", "key:Enter"]);
    }

    #[test]
    fn empty_stage_keys_skip_the_corresponding_injection() {
        let ops = MockOps::new();
        let cancel = CancelToken::default();
        let mut profile = test_profile();
        profile.open_chat_key.clear();
        profile.send_key.clear();

        send_sequence("hi", &profile, &cancel, &ops).unwrap();

        assert_eq!(ops.log(), vec!["unicode:hi"]);
    }

    /// 测试样例：以前内置游戏配置里的聊天键（ADR 069 第 4 期删了内置的游戏配置，数据在游戏库插件；这里只当测试数据）。
    fn sample_generic() -> crate::output::game_chat::ChatTarget {
        crate::output::game_chat::ChatTarget::plain("generic", "通用（任意前台窗口）", &[])
    }
}
