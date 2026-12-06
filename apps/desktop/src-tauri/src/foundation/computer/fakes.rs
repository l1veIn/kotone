//! 电脑操作单元测试用的假窗口与假 inject（ADR 060）。不发任何系统输入。自动化那边的测试
//! （`automation/computer_record.rs`）也用这一份。

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use kotone_core::computer::input::{Button, Inject, Input};
use kotone_core::inject::InjectError;
use kotone_core::input_lock::InputLock;
use kotone_core::tools::{
    CapturedImage, PhysicalRect, ViewCapture, WindowIdentity, WindowInfo, WindowToolError,
};

use super::session::{GameSession, WindowPort};

/// 记下发生了什么（按顺序）。
#[derive(Default)]
pub(crate) struct Log(Mutex<Vec<String>>);

impl Log {
    pub(crate) fn push(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }
    pub(crate) fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
    /// 到现在为止的（不拿走）。
    pub(crate) fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

fn button(b: Button) -> &'static str {
    match b {
        Button::Left => "left",
        Button::Right => "right",
        Button::Middle => "middle",
    }
}

pub(crate) fn line(input: &Input) -> String {
    match input {
        Input::KeyPress { keys } => format!("key_press {keys}"),
        Input::KeyDown { keys } => format!("key_down {keys}"),
        Input::KeyUp { keys } => format!("key_up {keys}"),
        Input::Type { text } => format!("type {text}"),
        Input::MoveTo { x, y } => format!("move_to {x},{y}"),
        Input::MoveBy { dx, dy } => format!("move_by {dx},{dy}"),
        Input::Button { button: b, down } => {
            format!(
                "button {} {}",
                button(*b),
                if *down { "down" } else { "up" }
            )
        }
        Input::Click { button: b, count } => format!("click {} x{count}", button(*b)),
        Input::Wheel { clicks, horizontal } => {
            format!("{} {clicks}", if *horizontal { "hwheel" } else { "wheel" })
        }
    }
}

/// 输入锁现在谁拿着（录制里看“先后”）。
/// 只写“在做什么”的种类（`GameAct`、`Keys`……；ADR 060 第 2 期起它带着几行 / 几个动作，录制里照旧只记种类）。
pub(crate) fn holder(lock: &InputLock) -> String {
    lock.holder().map_or_else(
        || "free".to_string(),
        |h| {
            let doing = format!("{:?}", h.doing);
            doing.split([' ', '{']).next().unwrap_or(&doing).to_string()
        },
    )
}

/// 假的 inject：记下来。键名认不认识照真的规则（`key_spec_valid` 只解析字符串，不发输入）。
///
/// - `strict`：认不出的键名像真的 inject 一样报错（第 1 期合并前存的那几条不开）；
/// - `fail_on`：发这个键时报错（模拟被系统拦下）；
/// - `on_key`：按一下（或按下）这个键以后，把那个标记设上（模拟按完这一下窗口关了、玩家按了 Esc……）；
/// - `lock`：每个事件后面带上输入锁这时谁拿着。
#[derive(Default)]
pub(crate) struct FakeInject {
    pub(crate) log: Arc<Log>,
    pub(crate) strict: bool,
    pub(crate) fail_on: Option<String>,
    pub(crate) on_key: Vec<(String, Arc<AtomicBool>)>,
    pub(crate) lock: Option<Arc<InputLock>>,
}

impl FakeInject {
    pub(crate) fn new(log: &Arc<Log>) -> Self {
        Self {
            log: log.clone(),
            ..Self::default()
        }
    }
}

impl Inject for FakeInject {
    fn send(&self, input: &Input) -> Result<(), InjectError> {
        let keys = match input {
            Input::KeyPress { keys } | Input::KeyDown { keys } | Input::KeyUp { keys } => {
                Some(keys.as_str())
            }
            _ => None,
        };
        if let Some(keys) = keys {
            if self.strict && !kotone_platform_windows::inject::key_spec_valid(keys) {
                let main = keys.rsplit('+').next().unwrap_or(keys).trim();
                let message = format!("无法识别的键名「{main}」（完整输入：{keys}）");
                self.log.push(format!("{} -> 失败：{message}", line(input)));
                return Err(InjectError::new(message));
            }
            if self.fail_on.as_deref() == Some(keys) {
                let message = "按键被系统拦下了".to_string();
                self.log.push(format!("{} -> 失败：{message}", line(input)));
                return Err(InjectError::new(message));
            }
        }
        match &self.lock {
            Some(lock) => self
                .log
                .push(format!("{} [lock: {}]", line(input), holder(lock))),
            None => self.log.push(line(input)),
        }
        if let Input::KeyPress { keys } | Input::KeyDown { keys } = input {
            for (key, flag) in &self.on_key {
                if key == keys {
                    flag.store(true, Ordering::SeqCst);
                }
            }
        }
        Ok(())
    }
    fn key_known(&self, keys: &str) -> bool {
        kotone_platform_windows::inject::key_spec_valid(keys)
    }
}

pub(crate) const GAME_PID: u32 = 4242;
pub(crate) const OTHER_PID: u32 = 777;

pub(crate) fn target() -> WindowIdentity {
    WindowIdentity {
        handle: 0x1234,
        pid: GAME_PID,
        process_started_at: Some(1),
    }
}

/// 客户区在屏幕 (100, 50)、800×600。
pub(crate) const CLIENT: PhysicalRect = PhysicalRect {
    x: 100,
    y: 50,
    width: 800,
    height: 600,
};

/// 截图：8×4，像素 (x, y) = (x·30, y·60, 100)。
pub(crate) fn image() -> CapturedImage {
    let (w, h) = (8u32, 4u32);
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgba.extend([(x * 30) as u8, (y * 60) as u8, 100, 255]);
        }
    }
    CapturedImage {
        width: w,
        height: h,
        rgba,
        client_rect: CLIENT,
        dpi: Some(96),
        warnings: Vec::new(),
    }
}

/// 假窗口。屏幕 x ≥ `covered_from` 的地方被别的程序的窗口盖住；`unfocused_for`：前几次问“谁在前台”时不是它
/// （-1 = 一直不是）；`closed` 设上以后窗口没了（查不到、不在前台）。
pub(crate) struct FakeWindow {
    pub(crate) covered_from: i32,
    pub(crate) unfocused_for: AtomicI64,
    pub(crate) closed: Arc<AtomicBool>,
}

impl FakeWindow {
    pub(crate) fn new(covered_from: i32) -> Self {
        Self {
            covered_from,
            unfocused_for: AtomicI64::new(0),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn info(&self) -> WindowInfo {
        WindowInfo {
            identity: target(),
            title: "Demo".into(),
            class_name: "DemoClass".into(),
            process_name: Some("demo.exe".into()),
            visible: true,
            minimized: false,
            cloaked: false,
            foreground: true,
            client_rect: Some(CLIENT),
            monitor_rect: Some(PhysicalRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }),
            dpi: Some(96),
        }
    }

    fn other(&self) -> WindowInfo {
        let mut other = self.info();
        other.identity = WindowIdentity {
            handle: 0x9999,
            pid: OTHER_PID,
            process_started_at: Some(2),
        };
        other.process_name = Some("other.exe".into());
        other
    }
}

impl WindowPort for FakeWindow {
    fn foreground_window(&self) -> Result<Option<WindowInfo>, WindowToolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Ok(Some(self.other()));
        }
        let left = self.unfocused_for.load(Ordering::SeqCst);
        if left < 0 {
            return Ok(Some(self.other()));
        }
        if left > 0 {
            self.unfocused_for.store(left - 1, Ordering::SeqCst);
            return Ok(Some(self.other()));
        }
        Ok(Some(self.info()))
    }
    fn inspect(&self, _: &WindowIdentity) -> Result<WindowInfo, WindowToolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(WindowToolError::Gone);
        }
        Ok(self.info())
    }
    fn capture_view(&self, _: &WindowIdentity) -> Result<ViewCapture, String> {
        Ok(ViewCapture {
            image: image(),
            view: CLIENT,
        })
    }
    fn process_at(&self, x: i32, _: i32) -> Option<u32> {
        Some(if x >= self.covered_from {
            OTHER_PID
        } else {
            GAME_PID
        })
    }
}

/// 一直在前台、不关、inject 不挑键名的测试会话。
pub(crate) fn session(log: &Arc<Log>, covered_from: i32) -> GameSession {
    GameSession::with(
        target(),
        Arc::new(FakeWindow::new(covered_from)),
        Arc::new(FakeInject::new(log)),
    )
}
