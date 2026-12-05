//! 短窗帧复用（收尾小修 11g）：截图后端是数次数的假件，不碰真屏幕；最后一个粗测要真截前台窗口，默认不跑（`--ignored`）。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::tools::{CapturedImage, PhysicalRect, ViewCapture, WindowIdentity, WindowInfo};

use super::{FrameCache, FrameSource, FRAME_REUSE};

fn game() -> WindowIdentity {
    WindowIdentity {
        handle: 0x1234,
        pid: 4321,
        process_started_at: Some(1),
    }
}

fn other() -> WindowIdentity {
    WindowIdentity {
        handle: 0x9999,
        pid: 9999,
        process_started_at: Some(2),
    }
}

const MONITOR: PhysicalRect = PhysicalRect {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
};

/// 假的截图后端：窗口在哪、多大、在不在前台可以改；每截一次记一下（截出来的图第一个像素是第几次）。
struct Fake {
    client: Mutex<PhysicalRect>,
    foreground: AtomicBool,
    captures: AtomicUsize,
    /// 截一次要多久（模拟 GDI）。
    takes: Duration,
    /// 下一次截失败。
    fail_next: AtomicBool,
    /// 拦着：截到一半停住，直到放开（测“截屏正在进行时”）。
    held: AtomicBool,
    /// 正在截。
    in_capture: AtomicBool,
    /// 截的过程中窗口挪到这里（截到的那一帧是挪过以后的）。
    move_during_capture: Mutex<Option<PhysicalRect>>,
}

impl Fake {
    fn new(takes: Duration) -> Arc<Self> {
        Arc::new(Self {
            client: Mutex::new(PhysicalRect {
                x: 100,
                y: 50,
                width: 800,
                height: 600,
            }),
            foreground: AtomicBool::new(true),
            captures: AtomicUsize::new(0),
            takes,
            fail_next: AtomicBool::new(false),
            held: AtomicBool::new(false),
            in_capture: AtomicBool::new(false),
            move_during_capture: Mutex::new(None),
        })
    }

    fn captures(&self) -> usize {
        self.captures.load(Ordering::SeqCst)
    }
}

/// 系统查到的完整身份（调用方传进来的可能缺进程启动时间）。
fn as_seen(identity: &WindowIdentity) -> WindowIdentity {
    [game(), other()]
        .into_iter()
        .find(|known| known.handle == identity.handle)
        .unwrap_or(*identity)
}

impl FrameSource for Fake {
    fn inspect(&self, identity: &WindowIdentity) -> Result<WindowInfo, String> {
        let identity = &as_seen(identity);
        let foreground = self.foreground.load(Ordering::SeqCst) && *identity == game();
        Ok(WindowInfo {
            identity: *identity,
            title: "Demo".into(),
            class_name: "DemoClass".into(),
            process_name: Some("demo.exe".into()),
            visible: true,
            minimized: false,
            cloaked: false,
            foreground: foreground || *identity == other(),
            client_rect: Some(*self.client.lock().unwrap()),
            monitor_rect: Some(MONITOR),
            dpi: Some(96),
        })
    }

    fn capture(&self, _identity: &WindowIdentity) -> Result<ViewCapture, String> {
        self.in_capture.store(true, Ordering::SeqCst);
        if let Some(moved) = self.move_during_capture.lock().unwrap().take() {
            *self.client.lock().unwrap() = moved;
        }
        std::thread::sleep(self.takes);
        while self.held.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.in_capture.store(false, Ordering::SeqCst);
        let n = self.captures.fetch_add(1, Ordering::SeqCst) + 1;
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Err("截图失败：目标窗口不在前台".into());
        }
        let client = *self.client.lock().unwrap();
        Ok(ViewCapture {
            image: CapturedImage {
                width: 2,
                height: 1,
                rgba: vec![n as u8, 0, 0, 255, 0, 0, 0, 255],
                client_rect: client,
                dpi: Some(96),
                warnings: Vec::new(),
            },
            view: client,
        })
    }
}

fn cache(fake: &Arc<Fake>, reuse: Duration) -> FrameCache {
    FrameCache::new(fake.clone(), reuse)
}

fn shot(capture: &ViewCapture) -> u8 {
    capture.image.rgba[0]
}

/// 同一个窗口 200 毫秒里两个调用方要不同的区域：只截一次，两个拿到的是同一帧（各自裁）。
#[test]
fn two_callers_within_the_window_share_one_capture() {
    let fake = Fake::new(Duration::ZERO);
    let frames = cache(&fake, FRAME_REUSE);
    let a = frames.view(&game()).unwrap();
    let b = frames.view(&game()).unwrap();
    assert_eq!(fake.captures(), 1);
    assert_eq!(frames.captures(), 1);
    assert_eq!(a, b, "同一帧，结果一模一样（各自从这一帧裁）");
}

/// 同时来的两个（一个正在截时另一个到了）：也只截一次。
#[test]
fn simultaneous_callers_capture_once() {
    let fake = Fake::new(Duration::from_millis(50));
    let frames = Arc::new(cache(&fake, FRAME_REUSE));
    let callers: Vec<_> = (0..2)
        .map(|_| {
            let frames = frames.clone();
            std::thread::spawn(move || shot(&frames.view(&game()).unwrap()))
        })
        .collect();
    let got: Vec<u8> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    assert_eq!(fake.captures(), 1);
    assert_eq!(got, [1, 1]);
}

/// 过了时窗、换了窗口、尺寸变了、不在前台了：都重新截。
#[test]
fn stale_or_changed_windows_are_captured_again() {
    let fake = Fake::new(Duration::ZERO);
    let reuse = Duration::from_millis(40);
    let frames = cache(&fake, reuse);
    assert_eq!(shot(&frames.view(&game()).unwrap()), 1);
    // 过了时窗
    std::thread::sleep(reuse + Duration::from_millis(20));
    assert_eq!(shot(&frames.view(&game()).unwrap()), 2);
    // 换了窗口
    assert_eq!(shot(&frames.view(&other()).unwrap()), 3);
    assert_eq!(shot(&frames.view(&game()).unwrap()), 4);
    // 尺寸变了
    fake.client.lock().unwrap().width = 1024;
    assert_eq!(shot(&frames.view(&game()).unwrap()), 5);
    // 只挪了位置也重新截（取景在屏幕上的位置变了）
    fake.client.lock().unwrap().x = 0;
    assert_eq!(shot(&frames.view(&game()).unwrap()), 6);
    // 不在前台了：不复用，照真截（真截会报错，这里的假件照样截）
    fake.foreground.store(false, Ordering::SeqCst);
    assert_eq!(shot(&frames.view(&game()).unwrap()), 7);
    assert_eq!(shot(&frames.view(&game()).unwrap()), 8);
    assert_eq!(fake.captures(), 8);
}

/// Kotone 自己发了按键鼠标：留着的帧作废、马上放掉，下一次重新截。
#[test]
fn own_input_invalidates_the_frame() {
    let fake = Fake::new(Duration::ZERO);
    let frames = cache(&fake, FRAME_REUSE);
    frames.view(&game()).unwrap();
    assert!(frames.holding());
    frames.invalidate();
    assert!(!frames.holding(), "作废的当场放掉");
    assert_eq!(shot(&frames.view(&game()).unwrap()), 2);
}

/// 等到 `done` 成立（最多 10 秒）。
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < until, "等不到：{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// 在别的线程里调 `call`，它要在 2 秒内回来（被锁挡住就回不来）。
fn returns_at_once(call: impl FnOnce() + Send + 'static) {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        call();
        let _ = done.send(());
    });
    wait.recv_timeout(Duration::from_secs(2))
        .expect("被正在进行的截屏挡住了");
}

/// 截屏正在进行时 Kotone 发了按键鼠标（第三批审查）：作废立刻返回，不等截屏；截完的那一帧不留，下一次重新截。
#[test]
fn invalidating_during_a_capture_returns_at_once_and_drops_that_frame() {
    let fake = Fake::new(Duration::ZERO);
    let frames = Arc::new(cache(&fake, FRAME_REUSE));
    fake.held.store(true, Ordering::SeqCst);
    let caller = {
        let frames = frames.clone();
        std::thread::spawn(move || shot(&frames.view(&game()).unwrap()))
    };
    wait_until("开始截", || fake.in_capture.load(Ordering::SeqCst));
    {
        let frames = frames.clone();
        returns_at_once(move || frames.invalidate());
    }
    assert!(
        fake.in_capture.load(Ordering::SeqCst),
        "作废的时候截屏还没完"
    );
    fake.held.store(false, Ordering::SeqCst);
    assert_eq!(caller.join().unwrap(), 1, "正在截的照样把这一帧给它");
    assert!(!frames.holding(), "按键以前开始截的那一帧不留");
    assert_eq!(shot(&frames.view(&game()).unwrap()), 2, "下一次重新截");
}

/// 放帧的那把锁正被别人拿着时作废也不等：代数换了，留着的那一帧不再给出去。
#[test]
fn invalidating_never_waits_for_the_frame_lock() {
    let fake = Fake::new(Duration::ZERO);
    let frames = Arc::new(cache(&fake, FRAME_REUSE));
    frames.view(&game()).unwrap();
    let slot = frames.slot.lock().unwrap();
    {
        let frames = frames.clone();
        returns_at_once(move || frames.invalidate());
    }
    drop(slot);
    assert_eq!(
        shot(&frames.view(&game()).unwrap()),
        2,
        "作废了的那一帧不复用"
    );
}

/// 真入口 `input_sent`（`WindowsInject::send` 调它）：全进程那一份正在截屏（两把锁都被拿着）时照样立刻返回。
/// 不真截：只建全进程那一份、拿住它的锁。
#[test]
fn input_sent_is_not_blocked_by_a_capture_in_progress() {
    let frames = super::frames();
    let capturing = frames.capturing.lock().unwrap();
    let slot = frames.slot.lock().unwrap();
    let before = frames.generation.load(Ordering::SeqCst);
    returns_at_once(super::input_sent);
    assert!(frames.generation.load(Ordering::SeqCst) > before);
    drop(slot);
    drop(capturing);
}

/// 去掉注释行（`//` 开头的，含文档注释）：注释掉的代码不算数。
fn code_only(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 真入口（第三批审查，复审后改严）：全仓库唯一发按键鼠标的 `WindowsInject::send` 先发（`send_now`）、发完再调
/// `input_sent`（留着的帧作废）；注释掉的不算。要真发按键才测得到调用，照源码锁住。
#[test]
fn the_only_input_path_invalidates_frames() {
    let session = code_only(include_str!("computer/session.rs"));
    let start = session
        .find("impl Inject for WindowsInject {")
        .expect("找不到 WindowsInject 的 Inject 实现");
    let send = &session[start..];
    let send = &send[send.find("    fn send(").expect("找不到 send")..];
    let send = &send[..send.find("\n    }\n").expect("send 没收尾")];
    let sent = send.find("Self::send_now(input)").expect("send 不发了");
    let invalidated = send
        .find("crate::foundation::screen::input_sent()")
        .expect("WindowsInject::send 发完不作废留着的帧了");
    assert!(sent < invalidated, "要先发、再作废：{send}");
}

/// 调用方传进来的身份缺进程启动时间（第三批复审）：存帧用的是查到的那一份，照样复用得上。
#[test]
fn a_caller_without_the_start_time_still_shares_the_frame() {
    let fake = Fake::new(Duration::ZERO);
    let frames = cache(&fake, FRAME_REUSE);
    let partial = WindowIdentity {
        process_started_at: None,
        ..game()
    };
    assert_eq!(shot(&frames.view(&partial).unwrap()), 1);
    assert_eq!(shot(&frames.view(&partial).unwrap()), 1, "复用上一帧");
    assert_eq!(
        shot(&frames.view(&game()).unwrap()),
        1,
        "带全了身份的也复用"
    );
    assert_eq!(fake.captures(), 1);
}

/// 截的过程中窗口挪了（第三批复审）：存下的帧照截到的那一帧自己的几何比——窗口在挪过以后的位置上就复用，挪回原处
/// （截之前查到的位置）不会错用这一帧。
#[test]
fn a_window_moved_during_the_capture_is_matched_by_the_frame_itself() {
    let fake = Fake::new(Duration::ZERO);
    let frames = cache(&fake, FRAME_REUSE);
    let before = *fake.client.lock().unwrap();
    let moved = PhysicalRect {
        x: 300,
        y: 200,
        ..before
    };
    *fake.move_during_capture.lock().unwrap() = Some(moved);
    assert_eq!(shot(&frames.view(&game()).unwrap()), 1);
    assert_eq!(*fake.client.lock().unwrap(), moved);
    assert_eq!(
        shot(&frames.view(&game()).unwrap()),
        1,
        "窗口就在截到的位置上：复用"
    );
    *fake.client.lock().unwrap() = before;
    assert_eq!(
        shot(&frames.view(&game()).unwrap()),
        2,
        "挪回截之前的位置：那一帧是挪过以后截的，不能用"
    );
}

/// 截失败的不留：下一次照样真截（错和直接截时一样）。
#[test]
fn failed_captures_are_not_kept() {
    let fake = Fake::new(Duration::ZERO);
    let frames = cache(&fake, FRAME_REUSE);
    fake.fail_next.store(true, Ordering::SeqCst);
    assert_eq!(
        frames.view(&game()).unwrap_err(),
        "截图失败：目标窗口不在前台"
    );
    assert!(!frames.holding());
    assert_eq!(shot(&frames.view(&game()).unwrap()), 2);
}

/// 空闲以后帧放掉（不留大图），放帧的小线程做完就退出。
#[test]
fn idle_frames_are_released() {
    let fake = Fake::new(Duration::ZERO);
    let reuse = Duration::from_millis(30);
    let frames = cache(&fake, reuse);
    frames.view(&game()).unwrap();
    assert!(frames.holding());
    let until = Instant::now() + Duration::from_secs(10);
    while frames.holding() || frames.slot.lock().unwrap().janitor {
        assert!(Instant::now() < until, "过了时窗还留着帧");
        std::thread::sleep(Duration::from_millis(5));
    }
    // 放掉以后再要：重新截，又放一次
    frames.view(&game()).unwrap();
    assert_eq!(fake.captures(), 2);
}

/// 没有调用方：一次都不截、不留帧、不开线程。
#[test]
fn no_callers_means_no_captures() {
    let fake = Fake::new(Duration::ZERO);
    let frames = cache(&fake, Duration::from_millis(10));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fake.captures(), 0);
    assert_eq!(frames.captures(), 0);
    assert!(!frames.holding());
    assert!(!frames.slot.lock().unwrap().janitor);
}

/// 粗测（收尾小修 11g，不进 CI）：两个调用方同时连续各要 10 次前台窗口的取景，直接截 vs 经帧复用，截了几次、一共多久。
/// 要真截屏：只在前台是一个普通的本机窗口时跑（游戏、最小化的、截不了的都跳过），不发任何按键鼠标、不存图。
/// `cargo test -p kotone-tauri --lib -- foundation::screen::tests::rough_timing --ignored --nocapture`
#[test]
#[ignore = "真截前台窗口：手动粗测用"]
fn rough_timing_on_a_local_window() {
    use kotone_core::tools::WindowObserver;
    use kotone_platform_windows::window_tools::WindowsWindowObserver;

    let Ok(Some(window)) = WindowsWindowObserver.foreground_window() else {
        eprintln!("跳过：没有前台窗口");
        return;
    };
    let process = window.process_name.clone().unwrap_or_default();
    let games = [
        "league of legends.exe",
        "leagueclientux.exe",
        "cs2.exe",
        "yuanshen.exe",
        "genshinimpact.exe",
    ];
    if games.contains(&process.to_ascii_lowercase().as_str()) {
        eprintln!("跳过：前台是游戏 {process}");
        return;
    }
    if kotone_platform_windows::window_tools::view_rect(&window).is_err() {
        eprintln!("跳过：前台窗口 {process} 截不了");
        return;
    }
    let identity = window.identity;
    let run = |frames: Option<Arc<FrameCache>>| {
        let started = Instant::now();
        let callers: Vec<_> = (0..2)
            .map(|_| {
                let frames = frames.clone();
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        match &frames {
                            Some(frames) => frames.view(&identity).map(|_| ()),
                            None => super::Gdi.capture(&identity).map(|_| ()),
                        }
                        .unwrap();
                    }
                })
            })
            .collect();
        for c in callers {
            c.join().unwrap();
        }
        started.elapsed()
    };
    let before = run(None);
    let frames = Arc::new(FrameCache::new(Arc::new(super::Gdi), FRAME_REUSE));
    let after = run(Some(frames.clone()));
    let client = window.client_rect.unwrap();
    eprintln!(
        "前台 {process}（客户区 {}x{}）：直接截 20 次 {:?}（每次约 {:?}）；经帧复用 截了 {} 次 {:?}",
        client.width,
        client.height,
        before,
        before / 20,
        frames.captures(),
        after
    );
}
