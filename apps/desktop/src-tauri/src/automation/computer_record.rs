//! 电脑操作录制快照的自动化那一半（ADR 060 第 1 期）：同一串 Lua 按键 / 鼠标 / 看屏幕调用，发给 inject 的事件序列（键名、
//! 按下 / 松开、坐标换算后的屏幕位置、哪一下拿了输入锁、每一次等待的毫秒数）和结果，加上现有的上限。快照和 `game.act` 那一半
//! 共用一份（`foundation/snapshots/060-computer-before.json`，比对规则见 `foundation::computer::fakes::check_snapshot`）。
//!
//! 走真的那一份：宿主里和游戏窗口连着的 [`ProgramWindow`]（`DesktopHost` 也只是转给它）、模板图片 [`template`]；只有窗口、
//! inject、时钟是假的，不发任何系统输入。060 第 1 期审查后追加的条目（名字以 `ADDED` 开头，当第 2 期的基线）：没绑窗口、
//! 看屏幕等游戏回到前台 / 等的时候被停下、inject 失败、`find_image`、直接 `ocr()`、Lua 参数上限。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kotone_core::catalog::{Author, Caller};
use kotone_core::computer::{actions, batch, observe};
use kotone_core::input_lock::InputLock;
use kotone_script::{
    Cancel, KeyAction, Limits, MouseAction, Pixels, Region, ScriptHost, TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

use super::program::{template, Clock, ProgramWindow};
use crate::foundation::computer::fakes::{
    self, check_snapshot, FakeInject, FakeWindow, Log, ADDED,
};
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

/// 跑一段程序，结束时像真的运行一样松开按着的（`DesktopHost::release_all`）。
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

/// 现有的上限（一个不改）。
fn limits() -> Value {
    let l = Limits::default();
    json!({
        "lua": {
            "maxDurationMs": l.max_duration_ms,
            "maxSteps": l.max_steps,
            "maxKeys": l.max_keys,
            "minKeyIntervalMs": l.min_key_interval_ms,
            "minPollMs": l.min_poll_ms,
            "memoryBytes": l.memory_bytes,
            "pauseWhenUnfocused": l.pause_when_unfocused,
        },
        "gameAct": {
            "maxActions": actions::MAX_ACTIONS,
            "maxDurationS": actions::MAX_DURATION_S,
            "maxTypeChars": actions::MAX_TYPE_CHARS,
            "maxRepeat": actions::MAX_REPEAT,
            "maxScroll": actions::MAX_SCROLL,
            "maxPlanWaitMs": actions::MAX_PLAN_WAIT_MS,
            "maxMoveBy": actions::MAX_MOVE_BY,
            "settleMs": batch::SETTLE_MS,
            "typeChunkChars": batch::TYPE_CHUNK_CHARS,
            "typeChunkGapMs": batch::TYPE_CHUNK_GAP_MS,
            "repeatGapMs": batch::REPEAT_GAP_MS,
            "dragSteps": batch::DRAG_STEPS,
            "dragStepMs": batch::DRAG_STEP_MS,
        },
        "look": {
            "defaultLongEdge": observe::DEFAULT_LONG_EDGE,
            "defaultMaxPixels": observe::DEFAULT_MAX_PIXELS,
            "maxElements": observe::MAX_ELEMENTS,
        },
    })
}

// ---------- 060-1 审查后追加 ----------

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

fn record_added() -> Map<String, Value> {
    let mut out = Map::new();
    let mut add = |name: &str, value: Value| {
        out.insert(format!("{ADDED}{name}"), value);
    };
    add(
        "lua.no_window",
        lua(
            LUA_NO_WINDOW,
            Setup {
                no_window: true,
                ..Setup::default()
            },
        ),
    );
    add(
        "lua.capture_waits_for_focus",
        lua(
            LUA_WAIT_FOR_FOCUS,
            Setup {
                unfocused_for: 2,
                log_naps: true,
                ..Setup::default()
            },
        ),
    );
    add(
        "lua.capture_stopped_while_waiting",
        lua(
            LUA_STOPPED_WHILE_WAITING,
            Setup {
                unfocused_for: -1,
                log_naps: true,
                cancel_after: Some(3),
                ..Setup::default()
            },
        ),
    );
    add(
        "lua.inject_fails",
        lua(
            LUA_INJECT_FAILS,
            Setup {
                strict: true,
                ..Setup::default()
            },
        ),
    );
    let (dir, id, missing) = template_dir();
    let mut args = Map::new();
    args.insert("tpl".into(), json!({"image": id}));
    args.insert("missing".into(), json!({"image": missing}));
    add(
        "lua.find_image",
        lua(
            LUA_FIND_IMAGE,
            Setup {
                args,
                images: Some(dir.path().to_path_buf()),
                ..Setup::default()
            },
        ),
    );
    add("lua.ocr", lua(LUA_OCR, Setup::default()));
    add(
        "limits.lua_args",
        json!({
            "maxTypeTextChars": kotone_script::MAX_TYPE_TEXT_CHARS,
            "maxClickCount": kotone_script::MAX_CLICK_COUNT,
            "maxScrollClicks": kotone_script::MAX_SCROLL_CLICKS,
        }),
    );
    out
}

fn record() -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("limits".into(), limits());
    out.insert(
        "lua.keys_and_mouse".into(),
        lua(LUA_KEYS_AND_MOUSE, Setup::default()),
    );
    out.insert("lua.screen".into(), lua(LUA_SCREEN, Setup::default()));
    out.insert("lua.bad_calls".into(), lua(LUA_BAD_CALLS, Setup::default()));
    out.extend(record_added());
    out
}

#[test]
fn lua_sends_the_same_events_as_before() {
    check_snapshot(&record());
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
