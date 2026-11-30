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

/// 发事件，并记着这一次按下、还没松开的键和鼠标键。
pub struct Hands {
    inject: Arc<dyn Inject>,
    held_keys: Mutex<BTreeSet<String>>,
    held_buttons: Mutex<Vec<Button>>,
}

impl Hands {
    pub fn new(inject: Arc<dyn Inject>) -> Self {
        Self {
            inject,
            held_keys: Mutex::new(BTreeSet::new()),
            held_buttons: Mutex::new(Vec::new()),
        }
    }

    pub fn key_known(&self, keys: &str) -> bool {
        self.inject.key_known(keys)
    }

    /// 发一个不用记账的事件（按一下、打字、移动、点、滚）。
    pub fn send(&self, input: Input) -> Result<(), String> {
        self.inject.send(&input).map_err(|e| e.message)
    }

    /// 按下一个键并记账（收尾时由 [`release_all`](Self::release_all) 松开）。
    pub fn key_down(&self, keys: &str) -> Result<(), String> {
        self.send(Input::KeyDown {
            keys: keys.to_string(),
        })?;
        self.held_keys.lock().unwrap().insert(keys.to_string());
        Ok(())
    }

    pub fn key_up(&self, keys: &str) -> Result<(), String> {
        self.held_keys.lock().unwrap().remove(keys);
        self.send(Input::KeyUp {
            keys: keys.to_string(),
        })
    }

    pub fn mouse_down(&self, button: Button) -> Result<(), String> {
        self.send(Input::Button { button, down: true })?;
        self.held_buttons.lock().unwrap().push(button);
        Ok(())
    }

    pub fn mouse_up(&self, button: Button) -> Result<(), String> {
        self.held_buttons.lock().unwrap().retain(|b| *b != button);
        self.send(Input::Button {
            button,
            down: false,
        })
    }

    /// 松开所有按住的键（倒着松）与鼠标键。
    pub fn release_all(&self) {
        let held: Vec<String> = std::mem::take(&mut *self.held_keys.lock().unwrap())
            .into_iter()
            .collect();
        for keys in held.iter().rev() {
            let _ = self.send(Input::KeyUp { keys: keys.clone() });
        }
        for button in std::mem::take(&mut *self.held_buttons.lock().unwrap()) {
            let _ = self.send(Input::Button {
                button,
                down: false,
            });
        }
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
}
