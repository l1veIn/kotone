//! 电脑操作的原语（ADR 060，能力目录里的 `input.*`）：按键、打字、点、移、滚。发给 inject 的每一个事件就是一个 [`Input`]。
//!
//! - 桌面那一半（`apps/desktop/src-tauri/src/foundation/computer/`）只有一处实现 [`Inject`]：调
//!   `kotone_platform_windows::inject`。伙伴和外部 Agent 的 `game.act`、自动化 Lua 里的 `key` / `click`……都经它发出去。
//! - [`Hands`] 记着这一次按下、还没松开的键和鼠标键，收尾时全部松开（[`Hands::release_all`]）。
//! - 测试用假的 [`Inject`] 记下发了什么（录制快照）。

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::inject::InjectError;
use crate::input_lock::Lease;

/// 鼠标键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// 自动化 Lua 里 `type_text` 一次最多几个字（`input.type`）。
pub const MAX_TYPE_TEXT_CHARS: usize = 200;
/// Lua 的 `click` 一次最多点几下（`input.click`）。
pub const MAX_CLICK_COUNT: u8 = 3;
/// Lua 的 `scroll` 一次最多滚几格（正负都算，`input.scroll`）。
pub const MAX_SCROLL_CLICKS: i32 = 20;

/// 按键动作（`input.key` 的按一下 / 按下 / 松开）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Press,
    Down,
    Up,
}

/// 鼠标动作（`input.click` / `input.move` / `input.scroll`）；坐标是窗口客户区比例（0..=1）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MouseAction {
    Move {
        x: f64,
        y: f64,
    },
    /// 移到 (x, y) 再点 `count` 次（1..=[`MAX_CLICK_COUNT`]）。
    Click {
        x: f64,
        y: f64,
        button: Button,
        count: u8,
    },
    /// 在当前位置按下 / 松开（拖动 = 移动、按下、移动、松开）。
    Down(Button),
    Up(Button),
    /// 滚轮格数，正数向上（远离用户）。
    Scroll(i32),
}

/// 发给 inject 的一个事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Input {
    /// 按一下：按下再松开（组合键如 `Ctrl+S`）。
    KeyPress {
        keys: String,
    },
    KeyDown {
        keys: String,
    },
    KeyUp {
        keys: String,
    },
    /// 打字（Unicode）。
    Type {
        text: String,
    },
    /// 鼠标移到屏幕物理像素。
    MoveTo {
        x: i32,
        y: i32,
    },
    /// 相对移动（转视角）。
    MoveBy {
        dx: i32,
        dy: i32,
    },
    /// 鼠标键按下 / 松开。
    Button {
        button: Button,
        down: bool,
    },
    /// 在鼠标当前位置点 `count` 下。
    Click {
        button: Button,
        count: u8,
    },
    /// 滚轮 `clicks` 格：竖着时正数向上；`horizontal` 时正数向右。
    Wheel {
        clicks: i32,
        horizontal: bool,
    },
}

/// 真正把事件发出去的一方（桌面只有一处实现；测试用假的）。
pub trait Inject: Send + Sync {
    fn send(&self, input: &Input) -> Result<(), InjectError>;
    /// 键名（含组合键，如 `Ctrl+S`）认不认识。
    fn key_known(&self, keys: &str) -> bool;
}

/// 发事件，并记着这一次按下、还没松开的键和鼠标键。拿着输入锁时（[`Hands::with_lease`]）每一下都经那一次的
/// [`Lease`]：锁被收回时统一松开按着的，之后再按都失败（没送出去的不补，ADR 060）。
pub struct Hands {
    inner: Arc<Inner>,
}

struct Inner {
    inject: Arc<dyn Inject>,
    held_keys: Mutex<BTreeSet<String>>,
    held_buttons: Mutex<Vec<Button>>,
    /// 现在经哪一次输入锁按（没拿锁时 None：松开键不拿锁）。
    lease: Mutex<Option<Arc<Lease>>>,
}

impl Inner {
    fn raw(&self, input: &Input) -> Result<(), String> {
        self.inject.send(input).map_err(|e| e.message)
    }

    /// 松开所有按住的键（倒着松）与鼠标键，不看锁（收回时、没拿锁时用）。
    fn release_all(&self) {
        let held: Vec<String> = std::mem::take(&mut *self.held_keys.lock().unwrap())
            .into_iter()
            .collect();
        for keys in held.iter().rev() {
            let _ = self.raw(&Input::KeyUp { keys: keys.clone() });
        }
        for button in std::mem::take(&mut *self.held_buttons.lock().unwrap()) {
            let _ = self.raw(&Input::Button {
                button,
                down: false,
            });
        }
    }
}

impl Hands {
    pub fn new(inject: Arc<dyn Inject>) -> Self {
        Self {
            inner: Arc::new(Inner {
                inject,
                held_keys: Mutex::new(BTreeSet::new()),
                held_buttons: Mutex::new(Vec::new()),
                lease: Mutex::new(None),
            }),
        }
    }

    pub fn key_known(&self, keys: &str) -> bool {
        self.inner.inject.key_known(keys)
    }

    /// 拿着输入锁的这一次里做 `f`：期间每一下都经 `lease`；锁被收回时统一松开这双手按着的。
    pub fn with_lease<T>(&self, lease: &Arc<Lease>, f: impl FnOnce() -> T) -> T {
        let inner = self.inner.clone();
        lease.on_revoke(Arc::new(move || inner.release_all()));
        let before = self.inner.lease.lock().unwrap().replace(lease.clone());
        let out = f();
        *self.inner.lease.lock().unwrap() = before;
        out
    }

    /// 一双一直经 `lease` 这一次锁按的手（插件方法在入口回调里借原语，ADR 065：一次回调里桥上来好几次请求，都经这一次）。
    /// 锁被收回时统一松开它按着的；之后再按都失败。
    pub fn leased(inject: Arc<dyn Inject>, lease: &Arc<Lease>) -> Self {
        let hands = Self::new(inject);
        let inner = hands.inner.clone();
        lease.on_revoke(Arc::new(move || inner.release_all()));
        *hands.inner.lease.lock().unwrap() = Some(lease.clone());
        hands
    }

    /// 经现在这一次锁做 `f`（被收回了就失败，说“被收回” / “超时被收回”）；没拿锁时直接做。
    fn guarded(&self, f: impl FnOnce(&Inner) -> Result<(), String>) -> Result<(), String> {
        let lease = self.inner.lease.lock().unwrap().clone();
        match lease {
            Some(lease) => lease
                .run(|| f(&self.inner))
                .map_err(|reason| reason.to_string())?,
            None => f(&self.inner),
        }
    }

    /// 发一个不用记账的事件（按一下、打字、移动、点、滚）。
    pub fn send(&self, input: Input) -> Result<(), String> {
        self.guarded(|inner| inner.raw(&input))
    }

    /// 按下一个键并记账（收尾时由 [`release_all`](Self::release_all) 松开）。
    pub fn key_down(&self, keys: &str) -> Result<(), String> {
        self.guarded(|inner| {
            inner.raw(&Input::KeyDown {
                keys: keys.to_string(),
            })?;
            inner.held_keys.lock().unwrap().insert(keys.to_string());
            Ok(())
        })
    }

    pub fn key_up(&self, keys: &str) -> Result<(), String> {
        self.guarded(|inner| {
            inner.held_keys.lock().unwrap().remove(keys);
            inner.raw(&Input::KeyUp {
                keys: keys.to_string(),
            })
        })
    }

    pub fn mouse_down(&self, button: Button) -> Result<(), String> {
        self.guarded(|inner| {
            inner.raw(&Input::Button { button, down: true })?;
            inner.held_buttons.lock().unwrap().push(button);
            Ok(())
        })
    }

    pub fn mouse_up(&self, button: Button) -> Result<(), String> {
        self.guarded(|inner| {
            inner.held_buttons.lock().unwrap().retain(|b| *b != button);
            inner.raw(&Input::Button {
                button,
                down: false,
            })
        })
    }

    /// 还有按下没松的键或鼠标键（插件方法只在借的那一刻拿锁时，按着的没松完就一直拿着那一次锁，ADR 065）。
    pub fn holding(&self) -> bool {
        !self.inner.held_keys.lock().unwrap().is_empty()
            || !self.inner.held_buttons.lock().unwrap().is_empty()
    }

    /// 松开所有按住的键（倒着松）与鼠标键。拿着锁时经那一次（已经被收回的话，收回时已经松过了）。
    pub fn release_all(&self) {
        let _ = self.guarded(|inner| {
            inner.release_all();
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake(Mutex<Vec<Input>>);

    impl Inject for Fake {
        fn send(&self, input: &Input) -> Result<(), InjectError> {
            self.0.lock().unwrap().push(input.clone());
            Ok(())
        }
        fn key_known(&self, _: &str) -> bool {
            true
        }
    }

    #[test]
    fn held_keys_and_buttons_are_released_once_at_the_end() {
        let fake = Arc::new(Fake::default());
        let hands = Hands::new(fake.clone());
        hands.key_down("A").unwrap();
        hands.key_down("Shift").unwrap();
        hands.mouse_down(Button::Left).unwrap();
        hands.key_up("A").unwrap();
        hands.release_all();
        hands.release_all();
        let key = |k: &str| k.to_string();
        assert_eq!(
            *fake.0.lock().unwrap(),
            [
                Input::KeyDown { keys: key("A") },
                Input::KeyDown { keys: key("Shift") },
                Input::Button {
                    button: Button::Left,
                    down: true
                },
                Input::KeyUp { keys: key("A") },
                Input::KeyUp { keys: key("Shift") },
                Input::Button {
                    button: Button::Left,
                    down: false
                },
            ]
        );
    }

    /// ADR 060 第 2 期：拿着锁按着键时锁被收回——那一刻统一松开，之后再按都失败、没按出去的不补；松开之后的收尾不重复松。
    #[test]
    fn a_revoked_lease_releases_once_and_refuses_later_presses() {
        use crate::catalog::Caller;
        use crate::input_lock::{InputHolder, InputLock, InputUse};
        let fake = Arc::new(Fake::default());
        let hands = Hands::new(fake.clone());
        let lock = InputLock::new();
        let guard = lock
            .acquire_for(InputHolder::new(
                Caller::companion(),
                InputUse::GameAct { actions: 3 },
            ))
            .unwrap();
        let key = |k: &str| k.to_string();
        let result = hands.with_lease(guard.lease(), || {
            hands.key_down("W").unwrap();
            hands.mouse_down(Button::Left).unwrap();
            lock.revoke();
            let later = hands.send(Input::KeyPress { keys: key("Q") });
            hands.release_all();
            later
        });
        assert_eq!(result, Err("被收回".to_string()));
        assert_eq!(
            *fake.0.lock().unwrap(),
            [
                Input::KeyDown { keys: key("W") },
                Input::Button {
                    button: Button::Left,
                    down: true
                },
                Input::KeyUp { keys: key("W") },
                Input::Button {
                    button: Button::Left,
                    down: false
                },
            ]
        );
        // 锁外（松开键不拿锁）照常
        hands.send(Input::KeyPress { keys: key("E") }).unwrap();
        assert_eq!(fake.0.lock().unwrap().len(), 5);
    }

    /// ADR 065 第 3 期：入口回调借出去的手一直经这一次锁按；这一次做完（`finish`）时松开还按着的、放开锁，之后再按都失败。
    #[test]
    fn leased_hands_release_when_the_call_finishes() {
        use crate::catalog::Caller;
        use crate::input_lock::{InputHolder, InputLock, InputUse};
        let fake = Arc::new(Fake::default());
        let lock = InputLock::new();
        let guard = lock
            .acquire_for(InputHolder::new(
                Caller::plugin("demo"),
                InputUse::PluginMethod,
            ))
            .unwrap();
        let hands = Hands::leased(fake.clone(), guard.lease());
        hands.key_down("Shift").unwrap();
        hands
            .send(Input::KeyPress {
                keys: "Enter".into(),
            })
            .unwrap();
        guard.finish();
        assert_eq!(lock.holder(), None);
        assert_eq!(
            hands.send(Input::KeyPress { keys: "Q".into() }),
            Err("被收回".to_string())
        );
        assert_eq!(
            *fake.0.lock().unwrap(),
            [
                Input::KeyDown {
                    keys: "Shift".into()
                },
                Input::KeyPress {
                    keys: "Enter".into()
                },
                Input::KeyUp {
                    keys: "Shift".into()
                },
            ]
        );
    }

    /// 065 第 3 期审查：看守到点收回（松键很慢）和这一次自己 `finish` 同时发生——`finish` 等收回松完键才放锁，下一位拿到锁
    /// 之前 KeyUp 一定已经发出去了。
    #[test]
    fn finish_racing_the_watcher_releases_before_the_next_holder() {
        use crate::catalog::Caller;
        use crate::input_lock::{InputHolder, InputLock, InputUse};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        /// 松键时先举手、慢慢松（看守正在收回的那一刻）。
        struct Slow {
            log: Arc<Mutex<Vec<String>>>,
            releasing: Arc<AtomicBool>,
        }
        impl Inject for Slow {
            fn send(&self, input: &Input) -> Result<(), InjectError> {
                if let Input::KeyUp { keys } = input {
                    self.releasing.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(300));
                    self.log.lock().unwrap().push(format!("up {keys}"));
                } else {
                    self.log.lock().unwrap().push(format!("{input:?}"));
                }
                Ok(())
            }
            fn key_known(&self, _: &str) -> bool {
                true
            }
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let releasing = Arc::new(AtomicBool::new(false));
        let lock = InputLock::new();
        let guard = lock
            .acquire_limited(
                InputHolder::new(Caller::plugin("demo"), InputUse::PluginMethod),
                Instant::now() + Duration::from_secs(1),
                &|| false,
                Duration::from_millis(50),
            )
            .unwrap();
        let hands = Hands::leased(
            Arc::new(Slow {
                log: log.clone(),
                releasing: releasing.clone(),
            }),
            guard.lease(),
        );
        hands.key_down("W").unwrap();
        // 等看守到点、正在松 W
        let start = Instant::now();
        while !releasing.load(Ordering::SeqCst) {
            assert!(start.elapsed() < Duration::from_secs(5), "看守没到点收回");
            std::thread::sleep(Duration::from_millis(5));
        }
        let next = {
            let lock = lock.clone();
            let log = log.clone();
            std::thread::spawn(move || {
                let _g = lock
                    .acquire_for(InputHolder::new(Caller::companion(), InputUse::Keys))
                    .unwrap();
                log.lock().unwrap().push("next".into());
            })
        };
        guard.finish();
        next.join().unwrap();
        let log = log.lock().unwrap().clone();
        assert_eq!(log.len(), 3, "{log:?}");
        assert!(log[0].contains("KeyDown"), "{log:?}");
        assert_eq!(&log[1..], ["up W", "next"]);
    }
}
