//! 执行记录的测试。`only_a_running_run_holds_the_key` 随 [`super::still_running`] 从 `kotone_core::hotkey_hold` 的测试搬来
//! （ADR 067 第 1 期）。

use kotone_core::hotkey_hold::{KeyRuns, Press};

use super::*;

/// 只有正在跑的算没跑完：带延迟还在等着的、结束了的、找不到的都不挡下一次按下。
#[test]
fn only_a_running_run_holds_the_key() {
    assert!(still_running(Some(RunStatus::Running)));
    for status in [
        RunStatus::Pending,
        RunStatus::Finished,
        RunStatus::Failed,
        RunStatus::Cancelled,
        RunStatus::Missed,
    ] {
        assert!(!still_running(Some(status)), "{status:?}");
    }
    assert!(!still_running(None));
    // 带延迟的那一次还在等：再按就是新的一次
    let runs = KeyRuns::default();
    let pending = |_: &str| still_running(Some(RunStatus::Pending));
    let first = runs.press("custom.t", Press::Tap, pending).unwrap();
    runs.started("custom.t", &first, "run-1");
    let second = runs.press("custom.t", Press::Tap, pending);
    assert!(second.is_some_and(|k| k != first));
    assert!(!first.pressed_again(), "新的一次不算旧那一次又按了");
}
