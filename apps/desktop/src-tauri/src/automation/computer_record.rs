//! 电脑操作的自动化（Lua 按键 / 鼠标 / 看屏幕 / 取消 / 限额）单元测试（ADR 060）。
//! 走真实 [`ProgramWindow`] 与模板匹配 [`template`]，仅窗口、inject、时钟为假实现，不发任何系统输入。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kotone_core::catalog::{Author, Caller};
use kotone_core::input_lock::InputLock;
use kotone_script::{
    Cancel, KeyAction, Limits, MouseAction, Pixels, Region, ScriptHost, TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

use super::program::{template, Clock, ProgramWindow};
use crate::foundation::computer::fakes::{self, FakeInject, FakeWindow, Log};
use crate::foundation::computer::session::GameSession;

/// 假时钟：等待就拨表。`log_naps` 时记下每一小步（审查后追加的条目才开）；`cancel_after` 睡过这么多小步以后停下程序。
struct FakeClock {
    now: AtomicU64,
    log: Option<Arc<Log>>,
    cancel_after: Option<(usize, Cancel)>,
    naps: AtomicUsize,
}

impl Clock for FakeClock {
    fn elapsed(&self) -> Duration {
        Duration::from_micros(self.now.load(Ordering::SeqCst))
    }
    fn nap(&self, duration: Duration) {
        if let Some(log) = &self.log {
            log.push(format!("nap {}", duration.as_millis()));
        }
        self.now
            .fetch_add(duration.as_micros() as u64, Ordering::SeqCst);
        let naps = self.naps.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some((after, cancel)) = &self.cancel_after {
            if naps >= *after {
                cancel.cancel();
            }
        }
    }
}

/// 跑 Lua 的宿主：窗口那一半是真的 [`ProgramWindow`]（和 `DesktopHost` 一样一句话转过去）；说话、聊天、工具不录。
struct LuaHost {
    win: ProgramWindow,
    log: Arc<Log>,
    images: std::path::PathBuf,
}

impl ScriptHost for LuaHost {
    fn now_ms(&self) -> u64 {
        self.win.now_ms()
    }
    fn sleep(&self, ms: u64, cancel: &Cancel) -> bool {
        self.log.push(format!("sleep {ms}"));
        self.win.sleep(ms, cancel)
    }
    fn game_focused(&self) -> bool {
        self.win.focused_now()
    }
    fn key(&self, action: KeyAction, key: &str) -> Result<(), String> {
        self.win.key(action, key)
    }
    fn type_text(&self, text: &str) -> Result<(), String> {
        self.win.type_text(text)
    }
    fn chat(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("录制里不发聊天".into())
    }
    fn brightness(&self, region: Region) -> Result<f64, String> {
        self.win.brightness(region)
    }
    fn color_at(&self, x: f64, y: f64) -> Result<[u8; 3], String> {
        self.win.color_at(x, y)
    }
    fn pixels(&self, region: Region) -> Result<Pixels, String> {
        let pixels = self.win.pixels(region)?;
        self.log.push(format!(
            "pixels {}x{} at {:.4},{:.4},{:.4},{:.4}",
            pixels.width,
            pixels.height,
            pixels.origin.x,
            pixels.origin.y,
            pixels.origin.width,
            pixels.origin.height
        ));
        Ok(pixels)
    }
    fn ocr(&self, region: Region) -> Result<Vec<TextLine>, String> {
        let log = self.log.clone();
        self.win.ocr(region, |crop| {
            log.push(format!("ocr {}x{}", crop.width(), crop.height()));
            Ok(vec![
                ("gg".to_string(), Some([0.25, 0.5, 0.5, 0.25])),
                ("wp".to_string(), None),
            ])
        })
    }
    fn image(&self, id: &str) -> Result<Pixels, String> {
        template(&self.images, id)
    }
    fn mouse(&self, action: MouseAction) -> Result<(), String> {
        self.win.mouse(action)
    }
    fn say(&self, _: &kotone_script::Say, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn card(&self, _: &kotone_script::Card) -> Result<(), String> {
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn require_window(&self) -> Result<(), String> {
        self.win.require_window()
    }
    fn tool(&self, _: &str, _: &Value) -> Result<ToolReply, String> {
        Err("录制里不调工具".into())
    }
}

/// 一次运行的设定（默认就是第 1 期合并之前录的那几条：绑了窗口、一直在前台、inject 不挑键名、不记小步）。
#[derive(Default)]
struct Setup {
    /// 没绑游戏窗口。
    no_window: bool,
    /// 前几次问“谁在前台”时不是游戏（-1 = 一直不是）。
    unfocused_for: i64,
    /// inject 认不出的键名报错（像真的一样）。
    strict: bool,
    /// 记下时钟的每一小步。
    log_naps: bool,
    /// 睡过这么多小步以后停下程序。
    cancel_after: Option<usize>,
    /// 程序的入参。
    args: Map<String, Value>,
    /// 模板图片放在哪（`find_image`）。
    images: Option<std::path::PathBuf>,
}

/// 跑一段程序，结束时像真的运行一样松开按着的（`launch` 里由 `live::RunEnd` 松开）。
fn lua(source: &str, setup: Setup) -> Value {
    let log = Arc::new(Log::default());
    let cancel = Cancel::default();
    let session = (!setup.no_window).then(|| {
        let window = FakeWindow::new(i32::MAX);
        window
            .unfocused_for
            .store(setup.unfocused_for, Ordering::SeqCst);
        let inject = FakeInject {
            strict: setup.strict,
            ..FakeInject::new(&log)
        };
        GameSession::with(fakes::target(), Arc::new(window), Arc::new(inject))
    });
    let lock = InputLock::new();
    let lock_log = log.clone();
    let clock = FakeClock {
        now: AtomicU64::new(0),
        log: setup.log_naps.then(|| log.clone()),
        cancel_after: setup.cancel_after.map(|n| (n, cancel.clone())),
        naps: AtomicUsize::new(0),
    };
    let win = ProgramWindow::new(
        session,
        cancel.clone(),
        Caller::automation("rec", Author::Player),
        Arc::new(move || {
            lock_log.push("lock".into());
            lock.clone()
        }),
        Arc::new(clock),
    );
    let host = Arc::new(LuaHost {
        win,
        log: log.clone(),
        images: setup.images.unwrap_or_default(),
    });
    let report = kotone_script::run_with_args(
        source,
        &setup.args,
        host.clone() as Arc<dyn ScriptHost>,
        Limits::default(),
        cancel,
    );
    host.win.release_all();
    json!({
        "outcome": format!("{:?}", report.outcome),
        "keys": report.keys,
        "log": report.log,
        "events": log.take(),
    })
}

const LUA_KEYS_AND_MOUSE: &str = r#"
key("Q")
key("Q")
key_down("Shift")
click(0.5, 0.5)
key_up("Shift")
type_text("gg wp")
click(0.25, 0.75, { button = "right", count = 2 })
mouse_move(0.1, 0.9)
mouse_down()
mouse_move(0.9, 0.1)
mouse_up()
mouse_down("middle")
scroll(3)
scroll(-2)
key("Ctrl+S")
wait(30)
key("E")
click(1, 1)
click(0, 0, { count = 3 })
key_down("W")
key_down("Alt")
"#;

const LUA_SCREEN: &str = r#"
local r, g, b = color_at(0.5, 0.5)
log(string.format("color_at %d %d %d", r, g, b))
r, g, b = color_at(1, 1)
log(string.format("color_at corner %d %d %d", r, g, b))
log(string.format("brightness %.4f", brightness(region(0, 0, 0.5, 0.5))))
log(string.format("brightness all %.4f", brightness(region(0, 0, 1, 1))))
local x, y, n = find_color(region(0.3, 0.2, 0.5, 0.6), { r = 90, g = 60, b = 100 })
log(string.format("find_color %s %s %s", tostring(x), tostring(y), tostring(n)))
local tx, ty = find_text(region(0.5, 0.5, 0.5, 0.5), "gg")
log(string.format("find_text %.4f %.4f", tx, ty))
local wx, wy = find_text(region(0, 0, 0.3, 0.3), "wp")
log(string.format("find_text wp %s %s", tostring(wx), tostring(wy)))
"#;

const LUA_BAD_CALLS: &str = r#"
local ok, e = pcall(key, "NotAKey")
log("key: " .. tostring(ok))
ok, e = pcall(scroll, 0)
log("scroll 0: " .. tostring(ok))
ok, e = pcall(click, 0.5, 0.5, { count = 4 })
log("click x4: " .. tostring(ok))
ok, e = pcall(type_text, "")
log("type empty: " .. tostring(ok))
key("A")
"#;

const LUA_NO_WINDOW: &str = r#"
log(tostring(game_focused()))
local ok, e = pcall(key, "A")
log(tostring(e))
ok, e = pcall(color_at, 0.5, 0.5)
log(tostring(e))
ok, e = pcall(click, 0.5, 0.5)
log(tostring(e))
log(tostring(now()))
"#;

const LUA_WAIT_FOR_FOCUS: &str = r#"
local r, g, b = color_at(0.5, 0.5)
log(string.format("color_at %d %d %d", r, g, b))
"#;

const LUA_STOPPED_WHILE_WAITING: &str = r#"
local ok, e = pcall(color_at, 0.5, 0.5)
log(tostring(ok) .. " " .. tostring(e))
"#;

const LUA_INJECT_FAILS: &str = r#"
local ok, e = pcall(key_down, "NotAKey")
log(tostring(ok) .. " " .. tostring(e))
ok, e = pcall(key, "Ctrl+Nope")
log(tostring(ok) .. " " .. tostring(e))
ok, e = pcall(key_up, "NotAKey")
log(tostring(ok) .. " " .. tostring(e))
key_down("A")
"#;

const LUA_FIND_IMAGE: &str = r#"
local cx, cy, lx, ly = find_image(region(0, 0, 1, 1), args.tpl)
log(string.format("find_image %s %s %s %s", tostring(cx), tostring(cy), tostring(lx), tostring(ly)))
cx = find_image(region(0, 0, 0.25, 0.25), args.tpl)
log("find_image outside " .. tostring(cx))
local ok, e = pcall(find_image, region(0, 0, 1, 1), args.missing)
log(tostring(ok) .. " " .. tostring(string.find(tostring(e), "找不到模板图片", 1, true) ~= nil))
"#;

const LUA_OCR: &str = r#"
local t = ocr(region(0.5, 0.5, 0.5, 0.5))
log("count " .. tostring(t:count()))
log("has gg " .. tostring(t:has("gg")) .. ", has wp " .. tostring(t:has("wp")) .. ", has zz " .. tostring(t:has("zz")))
local x, y = t:find("gg")
log(string.format("find gg %.4f %.4f", x, y))
local ok, e = pcall(function() return t:find("wp") end)
log(tostring(ok) .. " " .. tostring(e))
"#;

/// `find_image` 的模板：截图里 (3, 1) 起 2×2 那一块（存成 PNG，编号 64 位十六进制）。
fn template_dir() -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let id = "a".repeat(64);
    let missing = "b".repeat(64);
    let full = fakes::image();
    let mut rgba = Vec::new();
    for y in 1..3u32 {
        for x in 3..5u32 {
            let i = ((y * full.width + x) * 4) as usize;
            rgba.extend_from_slice(&full.rgba[i..i + 4]);
        }
    }
    let image = kotone_tools::image::RgbaImage::new(2, 2, rgba).unwrap();
    let png = kotone_tools::image::encode_png(&image).unwrap();
    std::fs::write(dir.path().join(format!("{id}.png")), png).unwrap();
    (dir, id, missing)
}

/// Lua 按键 / 鼠标 / 颜色 / 找图 / OCR 与非法参数校验。
#[test]
fn lua_keys_mouse_and_screen_primitives_work() {
    // 1. 按键与鼠标：按顺序发送事件并在结束时释放仍按住的 W / Alt / middle
    let km = lua(LUA_KEYS_AND_MOUSE, Setup::default());
    assert_eq!(km["outcome"], "Finished", "{km}");
    let events: Vec<&str> = km["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(events.contains(&"key_press Q"));
    assert!(events.contains(&"key_press Ctrl+S"));
    assert!(events.contains(&"type gg wp"));
    assert!(events.contains(&"click right x2"));
    assert!(events.contains(&"wheel 3"));
    assert!(events.contains(&"wheel -2"));
    assert!(events.contains(&"key_up W"), "{events:?}");
    assert!(events.contains(&"key_up Alt"), "{events:?}");
    assert!(events.contains(&"button middle up"), "{events:?}");

    // 2. 屏幕读色、亮度、找色、找字（无坐标的 wp 应报“不提供文字位置”）
    let scr = lua(LUA_SCREEN, Setup::default());
    assert!(
        scr["outcome"]
            .as_str()
            .is_some_and(|s| s.contains("不提供文字位置")),
        "{scr}"
    );
    let logs: Vec<&str> = scr["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(logs.iter().any(|l| l.starts_with("color_at 120 120 100")));
    assert!(logs.iter().any(|l| l.starts_with("brightness all ")));
    assert!(logs.iter().any(|l| l.starts_with("find_color ")));
    assert!(logs.iter().any(|l| l.starts_with("find_text 0.")));

    // 3. 找图：全图命中、区域外返回 nil、缺少模板报错
    let (dir, id, missing) = template_dir();
    let mut args = Map::new();
    args.insert("tpl".into(), json!({"image": id}));
    args.insert("missing".into(), json!({"image": missing}));
    let fi = lua(
        LUA_FIND_IMAGE,
        Setup {
            args,
            images: Some(dir.path().to_path_buf()),
            ..Setup::default()
        },
    );
    assert_eq!(fi["outcome"], "Finished", "{fi}");
    let fi_logs: Vec<&str> = fi["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(fi_logs[0].starts_with("find_image 0."), "{fi_logs:?}");
    assert_eq!(fi_logs[1], "find_image outside nil");
    assert_eq!(fi_logs[2], "false true");

    // 4. OCR 不透明句柄：count / has / find，缺坐标条目报错
    let ocr = lua(LUA_OCR, Setup::default());
    assert_eq!(ocr["outcome"], "Finished", "{ocr}");
    let ocr_logs: Vec<&str> = ocr["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(ocr_logs[0], "count 2");
    assert_eq!(ocr_logs[1], "has gg true, has wp true, has zz false");
    assert!(ocr_logs[2].starts_with("find gg "));
    assert!(ocr_logs[3].starts_with("false "));

    // 5. 非法参数经 pcall 拦下，后续合法按键照常执行
    let bad = lua(
        LUA_BAD_CALLS,
        Setup {
            strict: true,
            ..Setup::default()
        },
    );
    assert_eq!(bad["outcome"], "Finished", "{bad}");
    assert_eq!(
        bad["log"],
        json!([
            "key: false",
            "scroll 0: false",
            "click x4: false",
            "type empty: false"
        ])
    );
    assert!(bad["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e == "key_press A"));
}

/// Lua 没绑窗口、等待前台焦点、等待中被取消与严格键名校验失败均按契约处理。
#[test]
fn lua_window_focus_cancellation_and_inject_errors() {
    // 1. 没绑游戏窗口：game_focused 为 false，键鼠截屏调用报错
    let no_win = lua(
        LUA_NO_WINDOW,
        Setup {
            no_window: true,
            ..Setup::default()
        },
    );
    assert_eq!(no_win["outcome"], "Finished", "{no_win}");
    assert_eq!(no_win["log"][0], "false");

    // 2. 等待切回前台后截屏成功
    let waited = lua(
        LUA_WAIT_FOR_FOCUS,
        Setup {
            unfocused_for: 2,
            log_naps: true,
            ..Setup::default()
        },
    );
    assert_eq!(waited["outcome"], "Finished", "{waited}");
    assert!(waited["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e.as_str().is_some_and(|s| s.starts_with("nap "))));
    assert!(waited["log"][0]
        .as_str()
        .is_some_and(|s| s.starts_with("color_at ")));

    // 3. 等待前台期间被取消
    let cancelled = lua(
        LUA_STOPPED_WHILE_WAITING,
        Setup {
            unfocused_for: -1,
            log_naps: true,
            cancel_after: Some(3),
            ..Setup::default()
        },
    );
    assert_eq!(cancelled["outcome"], "Cancelled", "{cancelled}");

    // 4. 严格模式下未知键名失败，随后按下的 A 结束时被松开
    let strict_err = lua(
        LUA_INJECT_FAILS,
        Setup {
            strict: true,
            ..Setup::default()
        },
    );
    assert_eq!(strict_err["outcome"], "Finished", "{strict_err}");
    let events: Vec<&str> = strict_err["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(events.contains(&"key_down A"));
    assert!(events.contains(&"key_up A"));
}

/// 脚本引擎和目录用同一份 Lua 参数上限（`kotone_core::computer::input`）：目录里 `input.type` / `input.click` /
/// `input.scroll` 的参数 Schema 照它写，超过上限的 Lua 调用被拒。
#[test]
fn the_lua_argument_limits_are_one_set_of_constants() {
    use kotone_core::computer::catalog::{capabilities, INPUT_CLICK, INPUT_SCROLL, INPUT_TYPE};
    let caps = capabilities();
    let input = |name: &str| caps.iter().find(|c| c.name == name).unwrap().input.clone();
    assert_eq!(
        input(INPUT_TYPE)["properties"]["text"]["maxLength"],
        json!(kotone_script::MAX_TYPE_TEXT_CHARS)
    );
    assert_eq!(
        input(INPUT_CLICK)["properties"]["count"]["maximum"],
        json!(kotone_script::MAX_CLICK_COUNT)
    );
    assert_eq!(
        input(INPUT_SCROLL)["properties"]["clicks"]["maximum"],
        json!(kotone_script::MAX_SCROLL_CLICKS)
    );
    let long = "a".repeat(kotone_script::MAX_TYPE_TEXT_CHARS + 1);
    let run = lua(
        &format!(
            "log(tostring(pcall(type_text, \"{long}\")))\nlog(tostring(pcall(click, 0.5, 0.5, {{ count = {} }})))\nlog(tostring(pcall(scroll, {})))",
            kotone_script::MAX_CLICK_COUNT + 1,
            kotone_script::MAX_SCROLL_CLICKS + 1
        ),
        Setup::default(),
    );
    assert_eq!(run["log"], json!(["false", "false", "false"]), "{run}");
}

/// ADR 060 那张表：目录里的 `input.*` / `screen.*` 每个都有 Lua 简写，Lua 里按键、鼠标、看屏幕的函数都是其中一个的简写。
#[test]
fn lua_key_mouse_and_screen_functions_are_shorthands_of_the_primitives() {
    use kotone_core::catalog::Route;
    let catalog = crate::foundation::catalog::catalog();
    let registered: std::collections::BTreeSet<String> = catalog
        .entries()
        .iter()
        .filter(|c| c.route == Route::Computer)
        .flat_map(|c| c.lua.iter().cloned())
        .collect();
    let lua_functions = [
        "key",
        "key_down",
        "key_up",
        "type_text",
        "click",
        "mouse_move",
        "mouse_down",
        "mouse_up",
        "scroll",
        "color_at",
        "brightness",
        "ocr",
        "find_text",
        "find_color",
        "find_image",
    ];
    assert_eq!(
        registered,
        lua_functions.iter().map(|f| f.to_string()).collect()
    );
    let checks: String = lua_functions
        .iter()
        .map(|f| format!("assert(type({f}) == \"function\", \"{f}\")\n"))
        .collect();
    let run = lua(&checks, Setup::default());
    assert_eq!(run["outcome"], "Finished", "{run}");
}

/// 真的会睡的时钟（“停下”那两条测试：程序线程和停下的一方各跑各的）。
struct WallClock(std::time::Instant);

impl Clock for WallClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
    fn nap(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// 一个真的程序窗口：假窗口一直在前台，假 inject 记下每一下和这时谁拿着锁；`pressed` 在按下 `W` 时设上。
fn held_window(
    log: &Arc<Log>,
    lock: &Arc<InputLock>,
    cancel: &Cancel,
    pressed: &Arc<std::sync::atomic::AtomicBool>,
) -> ProgramWindow {
    let inject = FakeInject {
        on_key: vec![("W".to_string(), pressed.clone())],
        lock: Some(lock.clone()),
        ..FakeInject::new(log)
    };
    let session = GameSession::with(
        fakes::target(),
        Arc::new(FakeWindow::new(i32::MAX)),
        Arc::new(inject),
    );
    let lock = lock.clone();
    ProgramWindow::new(
        Some(session),
        cancel.clone(),
        Caller::automation("长按", Author::Player),
        Arc::new(move || lock.clone()),
        Arc::new(WallClock(std::time::Instant::now())),
    )
}

/// ADR 062 第 3 件（060 审查留下的）：程序 `key_down` 以后已经放了输入锁，“停下”第 2 件收回锁时锁上没人、松不到这个键；
/// 第 3 件置位取消、最后收尾时等它结束（[`super::live::Programs::settle`]），结束时（[`super::live::RunEnd`]，和 `launch`
/// 一样）松开按着的键、从运行中拿掉，之后不再按。
#[test]
fn stopping_releases_a_key_a_program_holds_down() {
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use super::live::{Live, Programs, RunEnd};

    let log = Arc::new(Log::default());
    let lock = InputLock::new();
    let cancel = Cancel::default();
    let pressed = Arc::new(AtomicBool::new(false));
    let host = Arc::new(LuaHost {
        win: held_window(&log, &lock, &cancel, &pressed),
        log: log.clone(),
        images: Default::default(),
    });
    let programs = Arc::new(Programs::default());
    let released = Arc::new(AtomicBool::new(false));
    programs
        .start(
            "run".into(),
            Live {
                cancel: cancel.clone(),
                end_reason: None,
                _presence: None,
                session: host.win.session(),
                released: released.clone(),
            },
        )
        .unwrap();
    let end = RunEnd {
        programs: programs.clone(),
        id: "run".into(),
        session: host.win.session(),
        released,
        on_panic: None,
    };
    let program = {
        let (host, cancel) = (host.clone(), cancel.clone());
        std::thread::spawn(move || {
            let end = end;
            let report = kotone_script::run_with_args(
                "key_down(\"W\")\nwhile true do wait(20) end",
                &Map::new(),
                host.clone() as Arc<dyn ScriptHost>,
                Limits::default(),
                cancel,
            );
            end.release();
            report
        })
    };
    let started = Instant::now();
    while !pressed.load(Ordering::SeqCst) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "等不到程序按下 W"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let keys = |lines: Vec<String>| -> Vec<String> {
        lines
            .into_iter()
            .filter(|l| l.starts_with("key_"))
            .collect()
    };
    // 关门、第 2 件收回锁：锁上没人（按完那一下就放了），W 还按着
    let closed = lock.close();
    assert!(!lock.revoke(), "key_down 以后程序已经放了锁");
    assert_eq!(keys(log.lines()), ["key_down W [lock: Keys]"]);
    // 第 3 件置位取消；收尾时等它松开
    assert_eq!(programs.cancel_all("停下热键"), 1);
    assert_eq!(programs.end_reason("run").as_deref(), Some("停下热键"));
    assert_eq!(programs.settle(Instant::now() + Duration::from_secs(5)), 0);
    drop(closed);
    assert_eq!(
        keys(log.lines()),
        ["key_down W [lock: Keys]", "key_up W [lock: free]"],
        "停下以后松开了按着的 W"
    );
    let report = program.join().unwrap();
    assert_eq!(format!("{:?}", report.outcome), "Cancelled");
    assert_eq!(programs.len(), 0, "从运行中拿掉了");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        keys(log.take()),
        ["key_down W [lock: Keys]", "key_up W [lock: free]"],
        "之后没有补按"
    );
}

/// 停下先关输入锁的门、收回锁，再停程序（ADR 062 的先后）：收回以后、程序被停下以前，它再来拿锁马上“被收回”，这一下不按。
#[test]
fn between_the_revoke_and_the_cancel_a_program_presses_nothing() {
    use std::sync::atomic::AtomicBool;

    let log = Arc::new(Log::default());
    let lock = InputLock::new();
    let cancel = Cancel::default();
    let pressed = Arc::new(AtomicBool::new(false));
    let win = held_window(&log, &lock, &cancel, &pressed);
    assert_eq!(win.key(KeyAction::Press, "Q"), Ok(()));
    let closed = lock.close();
    lock.revoke();
    assert_eq!(win.key(KeyAction::Down, "W"), Err("被收回".to_string()));
    cancel.cancel();
    drop(closed);
    assert!(!pressed.load(Ordering::SeqCst));
    assert_eq!(log.take(), ["key_press Q [lock: Keys]"]);
}

/// 门开了以后，被停下但还没结束的程序拿到锁也不按：拿到锁以后看到自己已经被停下。
#[test]
fn a_stopped_program_does_not_press_even_with_the_lock_in_hand() {
    use std::sync::atomic::AtomicBool;

    let log = Arc::new(Log::default());
    let lock = InputLock::new();
    let cancel = Cancel::default();
    let pressed = Arc::new(AtomicBool::new(false));
    let win = held_window(&log, &lock, &cancel, &pressed);
    assert_eq!(win.key(KeyAction::Press, "Q"), Ok(()));
    cancel.cancel();
    assert_eq!(win.key(KeyAction::Down, "W"), Err("已停下".to_string()));
    assert!(!pressed.load(Ordering::SeqCst));
    assert_eq!(lock.holder(), None, "这一下的锁让出来了");
    assert_eq!(log.take(), ["key_press Q [lock: Keys]"]);
}
