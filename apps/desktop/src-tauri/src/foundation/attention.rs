//! 能不能现在打扰玩家（共享资源评估第四节“屏幕”：一个判断，全宿主共用）。前台、全屏、游戏在不在前面，只在这里查。
//!
//! - [`may_take_focus`]：Kotone 的窗口能不能拿前台。只有玩家正看着 Kotone 自己的窗口时才行——那是他在 Kotone 里
//!   点了“登录”“打开”。她、外部 Agent（工具服务 / `kotone.exe mcp`）、自动触发的事都不行：玩家可能在游戏里，
//!   前台被拿走，游戏就收不到他的键了（真机：`scripts/manual-e2e/focus_steal_real.py`）。
//! - [`present`]：想让玩家看到一个窗口时用它：能拿前台就拿到前面；不能就放在最后面、不激活，任务栏按钮闪。
//!   照 Windows 自己的前台锁：后台程序要前台时，系统也只是闪它的任务栏按钮，玩家切出来就看得到。
//! - [`show_for_player`]：玩家自己按了要看 Kotone 窗口的热键（“打开页面”，ADR 040 第 3 期 P1）：是他自己要的，拿到前面；
//!   只有游戏独占全屏时不拿（拿了游戏会被切到后台、可能最小化），照 [`present`] 不能拿时的做法。
//! - [`popup_blocked`]：插件推送时悬浮窗（ADR 043 D6）现在能不能弹出来（一行、小窗）：Kotone 在前台（推送就在聊天里）、
//!   独占全屏、演示模式、别的程序全屏时不弹。原来管的是消息提示（ADR 039 D4），它并进了悬浮窗。
//! - [`floating_hidden`]：悬浮窗现在能不能显示（她在说话也算）：独占全屏、演示模式时不显示。
//! - 悬浮窗不可聚焦照样点得到（2026-11-25 真机 `message_popup_real.py` M4、M6）：点 ×、点卡片里的按钮、拖动时前台都不动。
//!   （原来语音输入的输入条要能点、点完把前台还回去的那一对函数，跟着输入条删了，ADR 056 第 2 期。）
//! - [`exclusive_fullscreen`]：游戏独占全屏时，盖在游戏上的透明置顶窗口（悬浮窗）不出来——在独占全屏的
//!   Direct3D 游戏上面显示，Windows 可能把游戏最小化。[`popup_blocked`]、[`floating_hidden`] 也包括这一条。
//!
//! 盖在游戏上的东西（弹幕、悬浮窗）的显隐由覆盖层调度（`foundation/overlay/`，ADR 074），它问的是这里的 [`floating_hidden`]、
//! [`exclusive_fullscreen`]（弹幕显示不了时要说“请切换为无边框”）。
//! 诊断（`diagnostics.rs`）和全屏提醒（`compatibility.rs`）要“查不到”这第三种结果，直接读
//! `fullscreen::is_exclusive_fullscreen_active`。

/// 前台窗口，和它是不是 Kotone 自己（这个进程）的窗口；没有前台窗口时 None。
/// 只看进程号：不用挨个向 Kotone 的窗口要句柄（那要经过界面线程，界面线程正忙或窗口正在关的时候就得等）。
#[cfg(windows)]
fn foreground() -> Option<(windows::Win32::Foundation::HWND, bool)> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: 只读当前前台窗口的句柄和它的进程号
    let front = unsafe { GetForegroundWindow() };
    if front.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(front, Some(&mut pid)) };
    Some((front, pid == std::process::id()))
}

/// 玩家正看着 Kotone 自己的窗口（主窗口、网页登录窗口……）吗：前台窗口是它、而且看得见、没最小化。
/// 看不见的不算：`--background` 启动时藏着的主窗口会占着“前台”（2026-11-25 真机看到的），那时玩家看的是别的。
pub fn kotone_in_front() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        foreground().is_some_and(|(front, ours)| {
            // SAFETY: 只读前台窗口的状态
            ours && unsafe { IsWindowVisible(front).as_bool() && !IsIconic(front).as_bool() }
        })
    }
    #[cfg(not(windows))]
    false
}

/// Kotone 的窗口现在能不能拿前台（见模块说明）。
pub fn may_take_focus() -> bool {
    kotone_in_front()
}

/// 让玩家看到这个窗口：能拿前台（[`may_take_focus`]）就显示、拿到前面、键盘焦点给页面；
/// 不能就放在最后面、不激活、闪任务栏（[`crate::show_behind`]）。返回拿没拿前台。
pub fn present(window: &tauri::WebviewWindow) -> bool {
    if may_take_focus() {
        crate::show_and_focus(window);
        true
    } else {
        crate::show_behind(window);
        false
    }
}

/// 玩家自己按热键要看这个窗口（见模块说明）：拿到前面；游戏独占全屏时放在最后面、闪任务栏。返回拿没拿前台。
pub fn show_for_player(window: &tauri::WebviewWindow) -> bool {
    if exclusive_fullscreen() {
        crate::show_behind(window);
        false
    } else {
        crate::show_and_focus(window);
        true
    }
}

/// 游戏是不是独占全屏（`SHQueryUserNotificationState` 报 `QUNS_RUNNING_D3D_FULL_SCREEN`；查不到按不是）。
/// 是的话盖在游戏上的透明置顶窗口不出来（见模块说明）。
pub fn exclusive_fullscreen() -> bool {
    kotone_platform_windows::fullscreen::is_exclusive_fullscreen_active() == Some(true)
}

/// 悬浮窗现在不显示的原因（None = 可以显示）：游戏独占全屏（盖上去 Windows 可能把游戏最小化）、演示模式。
/// 她在说话时也照这个：别的程序全屏、Kotone 在前台时她的气泡照样出来（原来说话气泡就是这样）。
pub fn floating_hidden() -> Option<&'static str> {
    match kotone_platform_windows::fullscreen::notification_state() {
        Some(3) => Some("游戏独占全屏"),
        Some(4) => Some("演示模式"),
        _ => None,
    }
}

/// 插件推送时悬浮窗现在不弹的原因（None = 可以弹）。
pub fn popup_blocked() -> Option<&'static str> {
    if kotone_in_front() {
        return Some("Kotone 的窗口在前台");
    }
    // 认得的游戏在前台：游戏库的状态（ADR 069 第 4 期以前读游戏中心）
    let game_in_front = kotone_core::known_games::foreground().is_some();
    match kotone_platform_windows::fullscreen::notification_state() {
        Some(code) if kotone_platform_windows::fullscreen::popup_blocked(code, game_in_front) => {
            Some(match code {
                3 => "游戏独占全屏",
                4 => "演示模式",
                _ => "别的程序全屏",
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// 盖在游戏上面的窗口（悬浮窗、弹幕）建的时候都不要焦点（`focus: false`），显示时走 `SW_SHOWNA`：
    /// 出现的时候前台照样是游戏。只看、不点的（弹幕）不可聚焦。
    /// 悬浮窗（ADR 043 D6）能点、能拖，也不可聚焦：这样点 ×、点卡片里的按钮时前台一直是游戏；它接替的消息提示
    /// 不可聚焦照样收得到点击（2026-11-25 真机 `message_popup_real.py` M4、M6）。主窗口是玩家自己打开的，能拿焦点。
    /// （语音输入的输入条跟着语音输入删了，ADR 056 第 2 期。）
    #[test]
    fn windows_over_the_game_never_take_the_focus() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let windows = config["app"]["windows"].as_array().unwrap();
        let window = |label: &str| {
            windows
                .iter()
                .find(|w| w["label"] == label)
                .unwrap_or_else(|| panic!("tauri.conf.json 里没有 {label}"))
        };
        let over_game: Vec<&serde_json::Value> =
            windows.iter().filter(|w| w["label"] != "main").collect();
        // 弹幕、悬浮窗（语音输入的输入条删了，ADR 056 第 2 期）
        assert!(over_game.len() >= 2, "{windows:?}");
        for w in over_game {
            assert_eq!(
                w["focus"], false,
                "{} 要 focus: false（出现的时候不能把游戏切出去）",
                w["label"]
            );
        }
        // 覆盖层的穿透层（ADR 074：弹幕、屏幕标注同一个窗口，label 从 danmaku 改成 overlay）
        let overlay = window(crate::foundation::overlay::PASSTHROUGH);
        assert_eq!(
            overlay["focusable"], false,
            "穿透层（弹幕、标注）只看不点，要 focusable: false"
        );
        assert_eq!(overlay["url"], "index.html#/overlay");
        assert_eq!(overlay["transparent"], true);
        assert_eq!(
            window("floating")["focusable"],
            false,
            "悬浮窗不可聚焦照样点得到（真机 message_popup_real.py）；可聚焦的话点 × 会把游戏的前台拿走"
        );
        for gone in ["companion", "message-popup"] {
            assert!(
                windows.iter().all(|w| w["label"] != gone),
                "{gone} 并进了悬浮窗（ADR 043 D6）"
            );
        }
        // 语音输入的输入条删了（ADR 056 第 2 期）：现在叫 overlay 的是覆盖层的穿透层（上面查过：不可聚焦、透明、#/overlay），
        // 不是能点能拖的输入条；以前的弹幕窗口并进了它
        assert!(
            windows.iter().all(|w| w["label"] != "danmaku"),
            "弹幕窗口并进了覆盖层的穿透层（ADR 074）"
        );
        let main = window("main");
        assert_ne!(main["focusable"], false, "主窗口要能拿焦点（能打字）");
        // 建的时候也不要焦点：--background 启动时不抢前台（background_focus_real.py）
        assert_eq!(main["focus"], false);
    }
}
