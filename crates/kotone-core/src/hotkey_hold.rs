//! 跑自动化的热键“按一下 / 按住”（ADR 063 第 1 期）：热键触发的那一次运行带一个“这个键”的句柄（[`ThisKey`]）。
//!
//! - 热键表里运行自动化的那一条写 `press = "hold"`：钩子报按下和松开（`HookEvent::NamedHold`），按下时开始跑，松开时给
//!   它发“松开”信号；`press = "tap"`（不写就是它）：只报按下，“现在还按着没有”不知道，当没按着。
//! - 程序里（kotone-script）：`wait_release()` 等到松开、`held()` 现在还按着没有、`pressed()` 从这次开始跑以后这个键有没有
//!   被再按过一次。“听一句”的 `listen("release")`（ADR 056 第 4 期；表的写法是 `listen{["until"] = "release"}`，`until` 是
//!   Lua 的关键字）也用这一次的句柄：脚本宿主（`ScriptHost::this_key`）把它交给地基·听，听的那一头每 20ms 看一眼
//!   [`ThisKey::held`]（松开就结束）和 [`ThisKey::presses`]（再按了一次就结束）。
//! - 同一个键同一时间只跑一次（[`KeyRuns`]）：上一次还没跑完（还在安排、正在跑，[`still_running`]）又按下，这一下不跑，
//!   只记成“再按了一次”（`pressed()` 看得到），只写一行日志。带延迟、还在等着开始的不算没跑完（不然最长 7 天里再按都没反应）。
//! - 松开信号发给已经停了 / 跑完的程序（“停下”、权限被拒、程序自己结束）：直接丢掉，不报错。程序跑完了键还按着，什么都不做。

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::automation::RunStatus;

/// 跑自动化的热键是按一下还是按住（热键表那一条的 `press`）。
/// 热键上一次的那条执行算不算“还没跑完”：只有正在跑的算。带延迟、还在等着开始的（`Pending`）不算——不然按一下后整个
/// 等待期（最长 7 天）再按都没反应；结束了的、找不到的也不算。
pub fn still_running(status: Option<RunStatus>) -> bool {
    status == Some(RunStatus::Running)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Press {
    /// 按下时跑一次（不写就是它）。
    #[default]
    Tap,
    /// 按下时开始跑，松开时给它发“松开”信号。
    Hold,
}

impl Press {
    /// `"tap"` / `"hold"`；别的为 None。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "tap" => Some(Self::Tap),
            "hold" => Some(Self::Hold),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tap => "tap",
            Self::Hold => "hold",
        }
    }
}

#[derive(Debug)]
struct KeyState {
    held: bool,
    /// 开始跑以后又按了几次。
    presses: u64,
}

struct Inner {
    press: Press,
    state: Mutex<KeyState>,
    changed: Condvar,
}

/// 热键触发的那一次运行的“这个键”。克隆的是同一个句柄。
#[derive(Clone)]
pub struct ThisKey(Arc<Inner>);

impl ThisKey {
    /// 键刚按下、这一次要开始跑。按住的（`Hold`）这时按着；按一下的（`Tap`）钩子不报松开，当没按着。
    pub fn pressed_now(press: Press) -> Self {
        Self(Arc::new(Inner {
            press,
            state: Mutex::new(KeyState {
                held: press == Press::Hold,
                presses: 0,
            }),
            changed: Condvar::new(),
        }))
    }

    /// 按一下还是按住。
    pub fn press(&self) -> Press {
        self.0.press
    }

    /// 现在还按着没有。
    pub fn held(&self) -> bool {
        self.0.state.lock().unwrap().held
    }

    /// 从这次开始跑以后，这个键有没有被再按过一次。
    pub fn pressed_again(&self) -> bool {
        self.0.state.lock().unwrap().presses > 0
    }

    /// 从这次开始跑以后又按了几次（“听一句”记下开始听时的数，变多了就是“再按了一次”）。
    pub fn presses(&self) -> u64 {
        self.0.state.lock().unwrap().presses
    }

    /// 这一次还没跑完时又按下了（这一下不另跑）。按住的又按着了。
    pub fn press_again(&self) {
        let mut state = self.0.state.lock().unwrap();
        state.presses = state.presses.saturating_add(1);
        if self.0.press == Press::Hold {
            state.held = true;
        }
        self.0.changed.notify_all();
    }

    /// 松开了。
    pub fn release(&self) {
        let mut state = self.0.state.lock().unwrap();
        state.held = false;
        self.0.changed.notify_all();
    }

    /// 等到松开，最多等 `timeout`：松开了（或者本来就没按着）返回 true，还按着 false。
    pub fn wait_release(&self, timeout: Duration) -> bool {
        let deadline = Instant::now().checked_add(timeout);
        let mut state = self.0.state.lock().unwrap();
        while state.held {
            let left = match deadline {
                Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                None => Duration::from_secs(3600),
            };
            if left.is_zero() {
                return false;
            }
            state = self.0.changed.wait_timeout(state, left).unwrap().0;
        }
        true
    }
}

impl std::fmt::Debug for ThisKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.0.state.lock().unwrap();
        f.debug_struct("ThisKey")
            .field("press", &self.0.press)
            .field("held", &state.held)
            .field("presses", &state.presses)
            .finish()
    }
}

/// 同一个句柄才算一样（执行记录里比较用）。
impl PartialEq for ThisKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

struct Live {
    key: ThisKey,
    /// 执行记录 id；还在安排（查权限、排进调度器）时为 None，当没跑完。
    run: Option<String>,
}

/// 每个热键（登记 id）正在跑的那一次：同一个键同一时间只跑一次，松开信号交给它。
#[derive(Default)]
pub struct KeyRuns {
    live: Mutex<HashMap<String, Live>>,
}

impl KeyRuns {
    /// 按下了 `row`：上一次还没跑完（还在安排，或者 `open(执行记录 id)` 说正在跑，宿主照 [`still_running`] 判）——记成
    /// “再按了一次”，返回 None（这一下不跑）；否则返回这一次的新句柄。`open` 不能回头调这里。
    pub fn press(&self, row: &str, press: Press, open: impl Fn(&str) -> bool) -> Option<ThisKey> {
        let mut live = self.live.lock().unwrap();
        if let Some(current) = live.get(row) {
            if current.run.as_deref().map_or(true, &open) {
                current.key.press_again();
                return None;
            }
        }
        let key = ThisKey::pressed_now(press);
        live.insert(
            row.to_string(),
            Live {
                key: key.clone(),
                run: None,
            },
        );
        Some(key)
    }

    /// 这一次安排上了：记下执行记录 id（之后按下时照它问跑完没有）。
    pub fn started(&self, row: &str, key: &ThisKey, run: &str) {
        if let Some(current) = self.live.lock().unwrap().get_mut(row) {
            if current.key == *key {
                current.run = Some(run.to_string());
            }
        }
    }

    /// 这一次没跑起来（权限、插件关着、找不到自动化……）：拿掉，下一次按下照常跑。
    pub fn not_started(&self, row: &str, key: &ThisKey) {
        let mut live = self.live.lock().unwrap();
        if live.get(row).is_some_and(|current| current.key == *key) {
            live.remove(row);
        }
    }

    /// 松开了 `row`：给最近那一次发“松开”。程序已经停了、跑完了也一样发（没人等，等于丢掉）；这个键没跑过就什么都不做。
    pub fn release(&self, row: &str) {
        if let Some(current) = self.live.lock().unwrap().get(row) {
            current.key.release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_values() {
        assert_eq!(Press::parse("hold"), Some(Press::Hold));
        assert_eq!(Press::parse("tap"), Some(Press::Tap));
        assert_eq!(Press::parse("Hold"), None);
        assert_eq!(Press::default(), Press::Tap);
        assert_eq!(Press::Hold.as_str(), "hold");
    }

    #[test]
    fn a_held_key_is_released_once() {
        let key = ThisKey::pressed_now(Press::Hold);
        assert!(key.held() && !key.pressed_again());
        assert!(!key.wait_release(Duration::from_millis(20)), "还按着");
        let other = key.clone();
        let waiter = std::thread::spawn(move || other.wait_release(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(50));
        key.release();
        assert!(waiter.join().unwrap());
        assert!(!key.held());
        assert!(key.wait_release(Duration::ZERO), "松开了就马上返回");
    }

    #[test]
    fn a_tapped_key_is_never_held() {
        let key = ThisKey::pressed_now(Press::Tap);
        assert!(!key.held());
        assert!(key.wait_release(Duration::ZERO));
        key.press_again();
        assert!(key.pressed_again() && !key.held(), "按一下的再按也不算按着");
    }

    #[test]
    fn one_run_per_key_at_a_time() {
        let runs = KeyRuns::default();
        let open = std::sync::atomic::AtomicBool::new(true);
        let is_open = |_: &str| open.load(std::sync::atomic::Ordering::SeqCst);
        let first = runs.press("custom.h", Press::Hold, is_open).unwrap();
        // 还在安排：再按也不跑
        assert!(runs.press("custom.h", Press::Hold, is_open).is_none());
        assert!(first.pressed_again());
        runs.release("custom.h");
        assert!(!first.held());
        runs.started("custom.h", &first, "run-1");
        // 在跑：再按不跑，记成再按了一次，又按着了
        assert!(runs.press("custom.h", Press::Hold, is_open).is_none());
        assert!(first.held());
        runs.release("custom.h");
        // 别的键不受影响
        assert!(runs.press("custom.other", Press::Tap, is_open).is_some());
        // 跑完了：再按是新的一次
        open.store(false, std::sync::atomic::Ordering::SeqCst);
        let second = runs.press("custom.h", Press::Hold, is_open).unwrap();
        assert!(second != first && second.held() && !second.pressed_again());
    }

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

    #[test]
    fn a_run_that_did_not_start_frees_the_key() {
        let runs = KeyRuns::default();
        let key = runs.press("custom.h", Press::Tap, |_| true).unwrap();
        runs.not_started("custom.h", &key);
        assert!(runs.press("custom.h", Press::Tap, |_| true).is_some());
        // 旧句柄的“没跑起来”不碰新的那一次
        runs.not_started("custom.h", &key);
        assert!(runs.press("custom.h", Press::Tap, |_| true).is_none());
    }

    /// 按住期间程序被停（停下、权限被拒）：松开信号照发给旧句柄，没人等，不报错；没跑过的键松开什么都不做。
    #[test]
    fn a_release_for_a_stopped_run_is_dropped() {
        let runs = KeyRuns::default();
        runs.release("custom.never");
        let key = runs.press("custom.h", Press::Hold, |_| false).unwrap();
        runs.started("custom.h", &key, "run-1");
        runs.release("custom.h");
        assert!(!key.held());
        runs.release("custom.h");
    }
}
