//! 本体的按键发法（`game_chat.send` 的方法 `keys` / `console`，ADR 061 第 4 期）：照游戏配置发一行，只用地基的原语——
//!
//! - 按键、打字经电脑操作的 [`Inject`]（ADR 060：桌面那一半只有 `foundation/computer` 的 `WindowsInject` 一处调平台发键，
//!   `game.act`、自动化 Lua 的按键也经它）；
//! - 剪贴板、挡键窗口、等待、Source 2 控制台通道写的那个文件经 [`KeyPorts`]（平台给，`kotone-platform-windows` 的
//!   `WindowsKeyPorts`），它们不发键：控制台通道要按的触发键也交回这里经 [`Inject`] 按。
//!
//! 时序照游戏配置（[`send_sequence`]：开聊天框键 → 等 → 打字或粘贴 → 等 → 发送键）。控制台通道（`console`，写一行再按
//! 触发键，不开聊天框，ADR 032 决定 3）是另一个方法（[`KeysMethod::console`]）：入口每行先问它这一行走不走得通，走得通才
//! 算能用的方法、挑中就走它，走不通（没打开开关、只打字不发送……）就筛掉、挑按键（ADR 061 第 4 期审查后：挑中的方法不再换）。
//! 以前这一段在 `kotone-platform-windows` 的 `WindowsInjector` 里，按键直接调平台（第二处发键）；搬过来行为不变（桌面端
//! `foundation/game_chat/record.rs` 的录制快照锁住）。

use std::any::Any;
use std::sync::Arc;

use crate::computer::input::{Inject, Input};
use crate::inject::{
    send_sequence, CancelToken, ClipboardTransaction, ConsoleSend, InjectError, Injector, SendOps,
    SendRoute,
};
use crate::output::game_chat::ChatTarget;

/// 发一行要的、不是按键的那几样（平台给；测试用假的）。
pub trait KeyPorts: Send + Sync {
    /// 临时占用剪贴板：备份并写入 `text`（不能安全备份就在改之前失败）。
    fn clipboard(&self, text: &str) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError>;
    /// 挡键窗口（ADR 032 决定 1：整段发送期间挡住玩家的按下）：drop 时关上。
    fn send_window(&self) -> Box<dyn Any>;
    /// 声明了控制台通道的游戏，这次走不走（每行都问）；Err = 走键盘的原因。
    fn console_route(
        &self,
        profile: &ChatTarget,
    ) -> Result<Box<dyn ConsoleLine + '_>, &'static str>;
    fn sleep_ms(&self, ms: u64);
}

/// 走控制台通道发一行：写那个文件 → `press`（按触发键，经 [`Inject`]）→ 过一会儿清空。
pub trait ConsoleLine {
    fn send(
        &self,
        text: &str,
        press: &dyn Fn(&str) -> Result<(), InjectError>,
    ) -> Result<(), InjectError>;
}

/// 本体的按键发法。
pub struct KeysMethod {
    inject: Arc<dyn Inject>,
    ports: Arc<dyn KeyPorts>,
}

impl KeysMethod {
    pub fn new(inject: Arc<dyn Inject>, ports: Arc<dyn KeyPorts>) -> Self {
        Self { inject, ports }
    }

    fn press(&self, keys: &str) -> Result<(), InjectError> {
        self.inject.send(&Input::KeyPress {
            keys: keys.to_string(),
        })
    }
}

/// [`send_sequence`] 用的原语：按键、打字经 [`Inject`]，剪贴板、等待经 [`KeyPorts`]。
struct Primitives<'a>(&'a KeysMethod);

impl SendOps for Primitives<'_> {
    fn key_down_up(&self, key: &str) -> Result<(), InjectError> {
        self.0.press(key)
    }
    fn send_unicode(&self, text: &str) -> Result<(), InjectError> {
        self.0.inject.send(&Input::Type {
            text: text.to_string(),
        })
    }
    fn clipboard_transaction(
        &self,
        text: &str,
    ) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError> {
        self.0.ports.clipboard(text)
    }
    fn sleep_ms(&self, ms: u64) {
        self.0.ports.sleep_ms(ms)
    }
}

impl Injector for KeysMethod {
    fn send(
        &self,
        text: &str,
        profile: &ChatTarget,
        cancel: CancelToken,
    ) -> Result<(), InjectError> {
        self.send_line(text, profile, cancel).map(|_| ())
    }

    /// 照游戏配置按键发一行（ADR 041 D6）。控制台通道是另一个方法（[`Self::console`]），入口挑中它才走。
    fn send_line(
        &self,
        text: &str,
        profile: &ChatTarget,
        cancel: CancelToken,
    ) -> Result<SendRoute, InjectError> {
        if cancel.is_cancelled() {
            return Err(InjectError::new("发送已取消"));
        }
        // 整段发送期间挡住玩家的按下（ADR 032 决定 1）；任何出口都在 drop 时关窗。
        let _window = self.ports.send_window();
        send_sequence(text, profile, &cancel, &Primitives(self)).map(|()| SendRoute::Keys)
    }

    /// 方法 `console`：声明了 Source 2 控制台通道、这一行条件都满足（ADR 032 决定 3）就交回“写一行、经地基原语按触发键”；
    /// 条件不满足交回原因，入口照它把 `console` 筛掉、挑按键（ADR 061 第 4 期审查后：不是“控制台失败了换按键”）。
    fn console(&self, profile: &ChatTarget) -> Result<ConsoleSend<'_>, &'static str> {
        if profile.console_chat.is_none() {
            return Err("没有声明控制台通道");
        }
        let line = self.ports.console_route(profile)?;
        Ok(Box::new(move |text: &str| {
            line.send(text, &|key| self.press(key))
        }))
    }
}
