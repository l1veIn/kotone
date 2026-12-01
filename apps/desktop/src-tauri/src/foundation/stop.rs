//! 「停下」（ADR 062）的桌面那一半：七件事和先后在 `kotone_core::stop`，这里把每一件接到真的东西上。
//!
//! 七件事：说话队列清空（和覆盖层的临时内容）、输入锁收回、自动化全停、她这一轮和后台的事、插件方法（入口回调取消、`stop`
//! 钩子）、外部 Agent（正在进行的调用以 `STOPPED_BY_PLAYER` 结束、总线发 `kotone.stopped`）、正在发的游戏聊天；玩家自己开的
//! （音乐在放、同传在听）不停。
//!
//! 三个入口都走这里：停止热键（`automationStopHotkey`）、托盘「停下」、说“停下”。Esc 不是“停下”：它只停正在 `game.act`
//! 的那一批（地基·电脑操作 `foundation/computer` 自己拦，ADR 060）。
//!
//! 自动化（ADR 045 D6）：运行中的全停；等待中的只取消绑了游戏窗口的。等待中的提醒（不用窗口的）留着，单条在
//! 「自动化」页取消——玩家说“停下”打断她也走这里，不能顺带悄悄取消“5 分钟后提醒我买眼”。
//!
//! 接线分两半，好测：不经 `AppHandle` 就拿得到的三样（说话队列、输入锁、运行中的程序）和停下期间的门在 [`Wiring`]；
//! 别的（她这一轮、后台的事、正在操作游戏的那一批、自动化调度、正在发的游戏聊天、停语音、收弹幕）经 [`AppSide`]。

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kotone_core::input_lock::{InputClosed, InputLock};
use kotone_core::stop::Stoppers;
use tauri::AppHandle;

use super::output::speech::{Closed, SpeechRuntime};
use crate::automation::{LaunchesClosed, Programs};
use crate::companion::{agent, voice_reply};

/// 停下等被停的程序松开按着的键最多多久（程序每一小步都看取消，一般几十毫秒就结束；到时还没结束的直接松开）。
const SETTLE_WAIT: Duration = Duration::from_millis(1_000);

/// 停下一切正在碰玩家的事（七件，照 `kotone_core::stop::ORDER`），全部做完才返回。返回是否真的停下了什么（都没在做时为
/// false：说“停下”时就照普通的话交给她）。阻塞（最多等程序松键 1 秒、停语音 2 秒）：在 tokio 的工作线程上调（说“停下”
/// 那一路）时先让出这个线程（`block_in_place`），不占着它。
pub fn stop_everything(app: &AppHandle, reason: &str) -> bool {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| stop_now(app, reason))
        }
        _ => stop_now(app, reason),
    }
}

/// 真机脚本用（只在调试版）：页面经 DevTools 调一次“停下”，和停止热键、托盘「停下」同一条路
/// （`scripts/manual-e2e/overlay_real.py`：不按真实热键、不点托盘）。发行版里不能用。
#[tauri::command]
pub fn debug_stop_everything(app: AppHandle) -> Result<bool, String> {
    if !cfg!(debug_assertions) {
        return Err("只在调试版里能用".into());
    }
    Ok(stop_everything(&app, "调试：页面调“停下”"))
}

fn stop_now(app: &AppHandle, reason: &str) -> bool {
    let wiring = Wiring {
        speech: super::output::speech_runtime(app),
        lock: super::game_chat::input_lock(app),
        programs: crate::automation::programs(app),
        app: &Desktop { app, reason },
        reason,
        settle_wait: SETTLE_WAIT,
        doors: Doors::default(),
    };
    let stopped = kotone_core::stop::stop(&wiring);
    kotone_core::log::log(&format!("停下（{reason}）：{stopped}"));
    stopped.any()
}

/// 要 `AppHandle` 的那几样（测试换成假的）。
pub(crate) trait AppSide {
    /// 第 1 件里掐掉正在念的那句时一起做：她边生成边念的回答停下、各语音引擎停播。
    fn silence(&self);
    /// 返回清掉了几样（覆盖层的 `clear_transient`）。
    fn clear_transient(&self) -> usize;
    /// 第 2 件：正在 `game.act` 的那一批停在下一步之前。
    fn stop_acting(&self) -> bool;
    /// 第 3 件：调度器那边全停（还没开始的要操作游戏窗口的取消、还没到点的提醒留着）。返回停了几个。
    fn stop_scheduled(&self) -> usize;
    fn background(&self) -> usize;
    fn companion_turn(&self) -> bool;
    /// 第 5 件：插件方法（取消正在执行的入口回调、调插件的 `stop` 钩子）。返回取消了几个入口回调。
    fn plugin_methods(&self) -> usize;
    /// 第 6 件：外部 Agent 正在进行的工具调用全部以 `STOPPED_BY_PLAYER` 结束，往总线发 `kotone.stopped`。返回停了几个调用。
    fn external_agents(&self, reason: &str) -> usize;
    fn game_chat(&self) -> usize;
}

/// 停下期间关着的门（ADR 062）：说话队列、输入锁、要操作游戏的程序启动。守卫装在这里，[`Wiring`] 丢掉时（停下做完、
/// 或者中途 panic）全部打开。
#[derive(Default)]
struct Doors {
    speech: Mutex<Option<Closed>>,
    input: Mutex<Option<InputClosed>>,
    launches: Mutex<Option<LaunchesClosed>>,
}

fn put<T>(slot: &Mutex<Option<T>>, value: Option<T>) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = value;
}

/// 接线：每一件接到真的东西上。
pub(crate) struct Wiring<'a> {
    speech: Option<Arc<SpeechRuntime>>,
    lock: Arc<InputLock>,
    programs: Option<Arc<Programs>>,
    app: &'a dyn AppSide,
    reason: &'a str,
    settle_wait: Duration,
    doors: Doors,
}

impl<'a> Wiring<'a> {
    /// 测试（别的块里的）：给定的说话队列、输入锁、运行中的程序，要 `AppHandle` 的那几样用 `app`。
    #[cfg(test)]
    pub(crate) fn for_test(
        app: &'a dyn AppSide,
        speech: Arc<SpeechRuntime>,
        lock: Arc<InputLock>,
        programs: Arc<Programs>,
    ) -> Self {
        Self {
            speech: Some(speech),
            lock,
            programs: Some(programs),
            app,
            reason: "停下热键",
            settle_wait: Duration::from_secs(1),
            doors: Doors::default(),
        }
    }
}

impl Stoppers for Wiring<'_> {
    /// 关门：说话队列（第 1 件清空以后，她这一轮、自动化在被停下以前新排的话不接上）、输入锁（收回以后、停下程序和她以前，
    /// 谁都拿不到锁按下一下）、要操作游戏的程序启动。
    fn close_doors(&self) {
        put(&self.doors.speech, self.speech.as_ref().map(|s| s.close()));
        put(&self.doors.input, Some(self.lock.close()));
        put(
            &self.doors.launches,
            self.programs.as_ref().map(|p| p.close_launches()),
        );
    }

    /// 第 1 件：先清队列再停正在念的（不然停掉那一句时排着的下一句会接上）；正在念的掐掉时，她边生成边念的回答一起停、
    /// 各语音引擎停播，停好以前下一句不开口。
    fn speech(&self) -> usize {
        let Some(speech) = &self.speech else {
            self.app.silence();
            return 0;
        };
        let queued = speech.clear();
        let _stopping = speech.stop_current();
        self.app.silence();
        queued
    }

    fn clear_transient(&self) -> usize {
        self.app.clear_transient()
    }

    /// 第 2 件：收回输入锁（按着的松开、等锁的取消、没送出的丢掉；门关着，收回以后谁都拿不到），正在 `game.act` 的那一批
    /// 停在下一步之前。
    fn input_lock(&self) -> bool {
        let held = self.lock.revoke();
        let acting = self.app.stop_acting();
        held || acting
    }

    /// 第 3 件，只发起：运行中的先直接置位取消（不等调度器写完记录），再照调度器全停。等它们松键在 [`Stoppers::settle`]。
    fn automations(&self) -> usize {
        let running = self
            .programs
            .as_ref()
            .map_or(0, |p| p.cancel_all(self.reason));
        self.app.stop_scheduled().max(running)
    }

    /// 第 4 件：交给后台的事和它们名下的监听一起停（ADR 029 第二期）；标了“玩家开的”的（同传在听）不停（062 第 2 期）。
    fn background(&self) -> usize {
        self.app.background()
    }

    /// 第 4 件：结束她这一轮（不再自动重试，ADR 019）。
    fn companion_turn(&self) -> bool {
        self.app.companion_turn()
    }

    /// 第 5 件：插件方法（正在执行的入口回调取消、`stop` 钩子；插件桥 ADR 065 接上以后经桥发取消通知）。
    fn plugin_methods(&self) -> usize {
        self.app.plugin_methods()
    }

    /// 第 6 件：外部 Agent 正在进行的调用全部以 `STOPPED_BY_PLAYER` 结束，往总线发 `kotone.stopped`。
    fn external_agents(&self) -> usize {
        self.app.external_agents(self.reason)
    }

    /// 第 7 件：她、外部 Agent、热键（一键喊话）正在往游戏聊天里发的几行停在下一行之前（ADR 041 第 3 期）。自动化 `chat()`
    /// 用的是程序自己的取消，第 3 件已经停了它。
    fn game_chat(&self) -> usize {
        self.app.game_chat()
    }

    /// 七件都发起了：开说话的门（只关了几毫秒）。
    fn reopen_speech(&self) {
        put(&self.doors.speech, None);
    }

    /// 等被停的、绑了游戏窗口的程序松开按着的键（到时还没结束的直接松开），然后开输入锁和程序启动的门。
    fn settle(&self) {
        if let Some(programs) = &self.programs {
            let forced = programs.settle(Instant::now() + self.settle_wait);
            if forced > 0 {
                kotone_core::log::log(&format!(
                    "停下：{forced} 个程序 {} 毫秒内没结束，直接松开了它们按着的键",
                    self.settle_wait.as_millis()
                ));
            }
        }
        put(&self.doors.input, None);
        put(&self.doors.launches, None);
    }
}

/// 第 6 件（ADR 062）：外部 Agent 正在进行的调用全部以 `STOPPED_BY_PLAYER` 结束（工具服务没开时没有），再往总线发
/// `kotone.stopped`（外部 Agent 订阅得到；事件目录登记了、不能触发自动化）。照 ADR 原文无条件发：没停到东西也发。返回停了
/// 几个调用。
pub(crate) fn stop_external(service: Option<&kotone_tools::ToolService>, reason: &str) -> usize {
    let stopped = service.map_or(0, kotone_tools::ToolService::stop_external_calls);
    super::bus::publish_kotone(
        "kotone.stopped",
        serde_json::json!({"reason": reason, "externalCalls": stopped}),
    );
    stopped
}

/// 桌面上要 `AppHandle` 的那几样。
struct Desktop<'a> {
    app: &'a AppHandle,
    reason: &'a str,
}

impl AppSide for Desktop<'_> {
    fn silence(&self) {
        voice_reply::interrupt();
        super::output::voice::silence(self.app);
    }

    fn clear_transient(&self) -> usize {
        super::overlay::clear_transient(self.app)
    }

    fn stop_acting(&self) -> bool {
        super::computer::stop_all(self.app, self.reason)
    }

    fn stop_scheduled(&self) -> usize {
        crate::automation::stop(self.app, None, self.reason)
    }

    fn background(&self) -> usize {
        agent::stop_all_children(self.app, self.reason)
    }

    /// 只停她这一轮：正在 `game.act` 的那一批第 2 件停过了，插件的 `stop` 钩子在第 5 件（ADR 062 第 3 期从这里挪过去）。
    fn companion_turn(&self) -> bool {
        agent::stop_turn(self.app).unwrap_or(false)
    }

    fn plugin_methods(&self) -> usize {
        crate::plugins::plugins::stop_plugin_methods()
    }

    fn external_agents(&self, reason: &str) -> usize {
        stop_external(
            crate::exits::tool_service::service(self.app).as_deref(),
            reason,
        )
    }

    fn game_chat(&self) -> usize {
        super::game_chat::stop_sends()
    }
}

#[cfg(test)]
mod tests;
