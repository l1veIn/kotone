//! 「停下」（ADR 028 的核心概念之一）：停止琴音正在做的事和正在跑的自动化。
//!
//! 四个入口都走这里：停止热键（`automationStopHotkey`）、托盘「停下」、说“停下”、
//! 琴音操作游戏时按 Esc（Esc 由地基·电脑操作 `foundation/computer` 的 `game.act` 自己拦截，结束后同样停下这一轮）。
//! 语音输入（悬浮窗那条链路）不受影响：它没有“正在做的事”，按 Esc 取消的是录音本身。
//!
//! 自动化（ADR 045 D6）：运行中的全停；等待中的只取消绑了游戏窗口的。等待中的提醒（不用窗口的）留着，单条在
//! 「自动化」页取消——“停下”不只是停止热键，玩家说“停下”打断她、按 Esc 停她操作游戏也走这里，不能顺带悄悄取消
//! “5 分钟后提醒我买眼”。

use tauri::AppHandle;

use crate::companion::{agent, assistant};

/// 停下一切：运行中的自动化（等待中的只取消绑了游戏窗口的）、琴音这一轮（含正在操作游戏）、交给后台的事和
/// 它们的监听、正在念的话和说话队列里排着的。返回是否真的停下了什么（都没在跑时为 false）。
pub fn stop_everything(app: &AppHandle, reason: &str) -> bool {
    let automations = crate::automation::stop(app, None, reason);
    let acting = super::computer::stop_all(app, reason);
    // 交给后台的事（同传等）和它们名下的监听一起停（ADR 029 第二期）。
    let children = agent::stop_all_children(app, reason);
    // 结束这一轮（不再自动重试，ADR 019）。
    let turn = agent::stop(app).unwrap_or(false);
    // 说话队列清空（排着的都不说了，ADR 061 / 062），正在念的回答、弹幕一起收掉。先清队列再停正在念的：
    // 不然停掉那一句时排着的下一句会接上。
    let queued = super::output::clear_speech(app);
    assistant::stop_speech(app.clone());
    // 她、外部 Agent、热键（一键喊话）正在往游戏聊天里发的几行：停在下一行之前（ADR 041 第 3 期）。
    let sends = super::game_chat::stop_sends();
    kotone_core::log::log(&format!(
        "停下（{reason}）：自动化 {automations} 个，操作 {acting}，后台 {children} 件，这一轮 {turn}，发话 {sends} 段，排着的话 {queued} 句"
    ));
    automations > 0 || acting || children > 0 || turn || sends > 0 || queued > 0
}
