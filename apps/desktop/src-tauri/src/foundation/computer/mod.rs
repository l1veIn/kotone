//! 地基·电脑操作的桌面那一半（ADR 060：看屏幕、按键、鼠标只实现一份）。
//!
//! 纯逻辑（动作清单、上限、缩放、编号、批量规则、`input.*` 原语）在 `kotone_core::computer`，画框编号在
//! `kotone_tools::annotate`；这里接上真实能力：绑定前台游戏窗口（[`session::GameSession`]，全仓库唯一一处调 inject 发按键鼠标）、
//! 截图（地基的 `screen`）、文字识别，再给两个出口用：
//!
//! - 伙伴和外部 Agent 的工具 `game.look` / `game.act`（ADR 019）：[`look`]、[`act`]（`game.act` 的 [`ActOnWindow`] 加上
//!   停止、Esc、点被盖住这些检查），停止（操作时玩家按 Esc——钩子拦下不传给游戏、停止热键、语音“停下”）与气泡里的文字提示。
//!   玩家自己动键盘鼠标不会让她停（2026-11-17 用户的决定，ADR 019 实施记录）；
//! - 自动化 Lua 的按键、鼠标、看屏幕（`key`、`click`、`color_at`……是 `input.*` / `screen.*` 的简写）：[`ProgramHands`]。
//!
//! - 只截游戏窗口客户区，不截桌面；纯色画面（独占全屏）报错；
//! - 编号与坐标只对最近一次 `game.look` 有效；窗口尺寸变了作废，只移动窗口不作废；
//! - 按游戏授权：权限表里按游戏的“允许自动化输入”“让琴音操作”（ADR 059，「设置 → 权限」），哪些游戏能操作由玩家判断；
//! - 与自动化程序互斥：程序在跑时不操作，操作时程序不启动——由输入锁保证（ADR 060 第 2 期，`InputLock::start_program`）；
//! - 整批拿一次输入锁、最多拿到照动作数算的上限：玩家按 Esc 就收回这一批（按着的当场松开、后面的不按、没按出去的不补），
//!   到时也收回（回执 `timed_out`）；自动化程序不被 Esc 打断；
//! - 停止：停止自动化热键、语音“停下”、本轮停止都会取消正在进行的操作，并不再自动重试。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::catalog::Caller;
use kotone_core::computer::actions::{self, Action, Button, ScrollDirection};
use kotone_core::computer::batch::{self, ActHost, Halt, StopReason};
use kotone_core::computer::input::{Input, KeyAction, MouseAction};
use kotone_core::computer::observe::{self, Observation, TextBox};
use kotone_core::computer::screen::{Pixels, Region, TextLine};
use kotone_core::computer::{elements_json, report_json};
use kotone_core::input_lock::{
    InputGuard, InputHolder, InputLock, InputUse, LockError, RevokeReason,
};
use kotone_core::ocr::OcrCancel;
use kotone_core::tools::{WindowIdentity, WindowInfo, WindowObserver};
use kotone_platform_windows::hotkey_ll;
use kotone_platform_windows::window_tools::WindowsWindowObserver;
use kotone_tools::annotate;
use kotone_tools::image::{CropRect, RgbaImage};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

#[cfg(test)]
pub(crate) mod fakes;
pub mod session;
#[cfg(test)]
mod tests;

use session::{ratio_to_screen, GameSession};

/// 截图的 JPEG 质量。
const JPEG_QUALITY: u8 = 80;
/// 游戏不在前台时最多等多久（之后按 `not_foreground` 停下）。
const FOREGROUND_WAIT: Duration = Duration::from_secs(5);
/// 做完以后等游戏重绘一下再看。
const SETTLE_BEFORE_LOOK: Duration = Duration::from_millis(400);

/// 最近一次 look（编号与坐标只对它有效）。
struct Latest {
    observation: Observation,
    target: WindowIdentity,
    /// 截图时窗口客户区的尺寸（物理像素）。
    client: (u32, u32),
}

#[derive(Default)]
struct Inner {
    latest: Option<Latest>,
    next_id: u64,
    /// 正在进行的 `game.act` 的停止标记。
    active: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
pub struct ComputerUse {
    inner: Mutex<Inner>,
}

fn state(app: &AppHandle) -> Result<tauri::State<'_, ComputerUse>, String> {
    app.try_state::<ComputerUse>()
        .ok_or_else(|| "computer use 尚未就绪".to_string())
}

/// 最近一次 look 的那个游戏（权限表的 `game:<游戏配置 id>`，ADR 059）：她调 `game.act` 时照那个游戏的规则判（“让她操作”
/// 一直允许就不问、不许就不做）。认不出是哪个游戏时没有范围，只照她那一行。
pub fn latest_scope(app: &AppHandle) -> Option<kotone_core::permissions::Scope> {
    let target = app
        .try_state::<ComputerUse>()
        .and_then(|s| s.inner.lock().unwrap().latest.as_ref().map(|l| l.target))?;
    let window = WindowsWindowObserver.inspect(&target).ok()?;
    let process = window.process_name.unwrap_or_default();
    // 认游戏：游戏库在跑时照它的状态，没在跑时退回“游戏库关着时的数据退路”（留不留待玩家定；游戏库关着时按游戏的“不许”照样算，ADR 069 第 2 期下半审查）
    kotone_core::known_games::by_process(&kotone_core::known_games::games_or_library(), &process)
        .map(|game| kotone_core::permissions::Scope::game(&game.id))
}

/// 停止正在进行的操作（停止热键、语音“停下”、本轮停止）。返回是否有操作被停下。
pub fn stop_all(app: &AppHandle, reason: &str) -> bool {
    let Some(s) = app.try_state::<ComputerUse>() else {
        return false;
    };
    let active = s.inner.lock().unwrap().active.clone();
    match active {
        Some(flag) => {
            flag.store(true, Ordering::SeqCst);
            kotone_core::log::log(&format!("computer use: stop ({reason})"));
            true
        }
        None => false,
    }
}

fn foreground_game() -> Result<WindowInfo, String> {
    game_in_front(&session::Windows, std::process::id())
}

/// 前台窗口能不能当游戏用（`game.look`、`game.act`、插件截字、屏幕标注 `space = game` 同一个判断）：有前台窗口、不是 Kotone
/// 自己（`own_pid`）的。
pub(crate) fn game_in_front(
    port: &dyn session::WindowPort,
    own_pid: u32,
) -> Result<WindowInfo, String> {
    let window = port
        .foreground_window()
        .map_err(|e| format!("找不到前台窗口：{e}"))?
        .ok_or("当前没有前台窗口：先用 game-library.focus 切到游戏")?;
    if window.identity.pid == own_pid {
        return Err("前台是 Kotone 自己的窗口：先用 game-library.focus 切到游戏".into());
    }
    Ok(window)
}

/// 前台游戏的取景区域（屏幕物理像素；`game` 坐标空间，ADR 074）：和 `game.look` 截的同一块——同一个判断（[`game_in_front`]）、
/// 同一个 [`GameSession::view_rect`]（客户区和它所在显示器的交集）。
pub(crate) fn game_view(
    port: Arc<dyn session::WindowPort>,
    own_pid: u32,
) -> Result<kotone_core::tools::PhysicalRect, String> {
    let window = game_in_front(port.as_ref(), own_pid)?;
    GameSession::with(window.identity, port, Arc::new(session::WindowsInject)).view_rect()
}

/// [`game_view`]：真的窗口、Kotone 自己这个进程。
pub(crate) fn foreground_game_view() -> Result<kotone_core::tools::PhysicalRect, String> {
    game_view(Arc::new(session::Windows), std::process::id())
}

/// OCR 结果 → 文字框（窗口比例）。识别不可用时返回原因，截图照常给出。
fn recognize(
    app: &AppHandle,
    image: &RgbaImage,
    cancel: &OcrCancel,
) -> (Vec<TextBox>, Option<String>) {
    match super::ocr_engines::ocr_image_with(app, image, cancel) {
        Ok(lines) => (
            lines
                .into_iter()
                .filter_map(|(text, rect)| rect.map(|ratio| TextBox { text, ratio }))
                .collect(),
            None,
        ),
        Err(e) => (Vec::new(), Some(e)),
    }
}

fn crop_ratio(image: &RgbaImage, [x, y, w, h]: [f64; 4]) -> RgbaImage {
    let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
    let x0 = ((x * iw).floor() as u32).min(image.width() - 1);
    let y0 = ((y * ih).floor() as u32).min(image.height() - 1);
    let cw = (((x + w) * iw).ceil() as u32).clamp(x0 + 1, image.width()) - x0;
    let ch = (((y + h) * ih).ceil() as u32).clamp(y0 + 1, image.height()) - y0;
    image.crop(CropRect {
        x: x0,
        y: y0,
        width: cw,
        height: ch,
    })
}

/// 插件用的“截一块、识别文字”（ADR 038 `Host::screen_text`，例如英雄联盟插件找海斗三选一的三张卡片）：
/// 前台窗口（不是 Kotone 自己）客户区的一块（比例 `[x, y, w, h]`）。返回的每行文字的位置是整个客户区的比例。
/// `local_only = false` 用玩家选的文字识别模型；`local_only = true` 固定用本地包、和全局的选择无关（ADR 043 D7，
/// [`super::ocr_engines::pick_local`]），一个都没装时报错、不截图。
/// 盖在游戏上的 Kotone 窗口（悬浮窗、覆盖层的穿透层：弹幕和屏幕标注，ADR 074）建的时候都设了不进截图
/// （`window::exclude_from_capture`），不会把自己画的东西认进去。
/// 截图经地基的短窗帧复用（[`crate::foundation::screen::view`]），识别排地基的本地识别队（[`super::ocr_queue`]）；
/// `cancel`：插件那一次调用被丢下时取消，排着的当场出队（收尾小修 11g）。
pub fn screen_text(
    app: &AppHandle,
    process: &str,
    region: [f64; 4],
    local_only: bool,
    cancel: &OcrCancel,
) -> Result<Vec<kotone_plugin::bridge::ScreenText>, String> {
    if local_only {
        if let kotone_plugin::bridge::LocalOcr::Missing { .. } =
            super::ocr_engines::local_status(app)
        {
            return Err("没有装好的本地文字识别模型".into());
        }
    }
    let window = foreground_game()?;
    if !window
        .process_name
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case(process))
    {
        return Err(format!("前台不是 {process}"));
    }
    let session = GameSession::new(window.identity);
    let (capture, _view, _notes) = session.capture_view()?;
    let [rx, ry, rw, rh] = region;
    let crop = crop_ratio(&capture, region);
    let lines = if local_only {
        super::ocr_engines::ocr_image_local(app, &crop, cancel)?
    } else {
        super::ocr_engines::ocr_image_with(app, &crop, cancel)?
    };
    Ok(lines
        .into_iter()
        .filter_map(|(text, rect)| {
            let [x, y, w, h] = rect?;
            Some(kotone_plugin::bridge::ScreenText {
                text,
                rect: [rx + x * rw, ry + y * rh, w * rw, h * rh],
            })
        })
        .collect())
}

/// 看一眼：截图、识别、编号、记下 observation，返回给模型的结果（含 JPEG）。
pub fn look(app: &AppHandle, zoom: Option<[f64; 4]>, cancel: &OcrCancel) -> Result<Value, String> {
    let window = foreground_game()?;
    let session = GameSession::new(window.identity);
    let (capture, view, capture_notes) = session.capture_view()?;
    // 取景区域的物理尺寸（不是图像尺寸：超过 4K 时图像缩小过；跨屏时只是主要那块屏上的部分）。
    // 之后每一步都和当前取景区域比，变了就停；点击也按取景区域换算（GameSession::view_rect）。
    let client = (view.width, view.height);
    let state = state(app)?;
    // zoom 用上一张完整截图的坐标系（同一个窗口、同样大小）。
    let base = if zoom.is_some() {
        let inner = state.inner.lock().unwrap();
        let latest = inner
            .latest
            .as_ref()
            .filter(|l| l.target == window.identity)
            .ok_or("zoom 之前要先完整地 game.look 一次")?;
        if latest.client != client {
            return Err("游戏窗口尺寸变了：先不带 zoom 重新 game.look".into());
        }
        Some((
            latest.observation.image_width,
            latest.observation.image_height,
        ))
    } else {
        None
    };
    let (image, elements, coordinate_size, ocr_note) = match (zoom, base) {
        (Some(zoom), Some((full_w, full_h))) => {
            let region = observe::zoom_region(full_w, full_h, zoom)?;
            let crop = crop_ratio(&capture, region);
            let scale = observe::scale_for(
                crop.width(),
                crop.height(),
                observe::DEFAULT_LONG_EDGE,
                observe::DEFAULT_MAX_PIXELS,
            );
            let shown = annotate::resize(&crop, scale.width, scale.height);
            let (lines, note) = recognize(app, &crop, cancel);
            // 识别框：裁剪图比例 → 整窗比例（元素用整张截图的坐标系）。
            let [rx, ry, rw, rh] = region;
            let full_lines: Vec<TextBox> = lines
                .iter()
                .map(|l| TextBox {
                    text: l.text.clone(),
                    ratio: [
                        rx + l.ratio[0] * rw,
                        ry + l.ratio[1] * rh,
                        l.ratio[2] * rw,
                        l.ratio[3] * rh,
                    ],
                })
                .collect();
            let elements = observe::elements_from_text(&full_lines, full_w, full_h);
            // 画在放大图上：整张截图像素 → 放大图像素。
            let (sx, sy) = (
                f64::from(shown.width()) / (rw * f64::from(full_w)),
                f64::from(shown.height()) / (rh * f64::from(full_h)),
            );
            let (ox, oy) = (rx * f64::from(full_w), ry * f64::from(full_h));
            let boxes: Vec<(u32, [u32; 4])> = elements
                .iter()
                .map(|e| {
                    let map = |v: u32, o: f64, s: f64, max: u32| {
                        (((f64::from(v) - o) * s).max(0.0) as u32).min(max)
                    };
                    (
                        e.id,
                        [
                            map(e.bbox[0], ox, sx, shown.width() - 1),
                            map(e.bbox[1], oy, sy, shown.height() - 1),
                            map(e.bbox[2], ox, sx, shown.width()),
                            map(e.bbox[3], oy, sy, shown.height()),
                        ],
                    )
                })
                .collect();
            (
                annotate::annotate(&shown, &boxes),
                elements,
                (full_w, full_h),
                note,
            )
        }
        _ => {
            let scale = observe::scale_for(
                client.0,
                client.1,
                observe::DEFAULT_LONG_EDGE,
                observe::DEFAULT_MAX_PIXELS,
            );
            let shown = annotate::resize(&capture, scale.width, scale.height);
            let (lines, note) = recognize(app, &capture, cancel);
            let elements = observe::elements_from_text(&lines, scale.width, scale.height);
            let boxes: Vec<(u32, [u32; 4])> = elements.iter().map(|e| (e.id, e.bbox)).collect();
            (
                annotate::annotate(&shown, &boxes),
                elements,
                (scale.width, scale.height),
                note,
            )
        }
    };
    let jpeg = annotate::encode_jpeg(&image, JPEG_QUALITY)?;
    let id = {
        let mut inner = state.inner.lock().unwrap();
        inner.next_id += 1;
        let id = format!("look-{}", inner.next_id);
        inner.latest = Some(Latest {
            observation: Observation {
                id: id.clone(),
                client_width: client.0,
                client_height: client.1,
                image_width: coordinate_size.0,
                image_height: coordinate_size.1,
                elements: elements.clone(),
            },
            target: window.identity,
            client,
        });
        id
    };
    let mut out = json!({
        "observationId": id,
        "screenshot": {"width": coordinate_size.0, "height": coordinate_size.1},
        "window": {
            "title": window.title,
            "process": window.process_name,
            "width": client.0,
            "height": client.1,
        },
        "elements": elements_json(&elements),
        "image": {
            "mimeType": "image/jpeg",
            "base64": kotone_tools::image::encode_base64(&jpeg),
            "width": image.width(),
            "height": image.height(),
        },
    });
    if let Some(zoom) = zoom {
        out["zoom"] = json!(zoom);
    }
    if !capture_notes.is_empty() {
        out["captureNotes"] = json!(capture_notes);
    }
    if let Some(note) = ocr_note {
        out["ocr"] = json!(format!("没有文字编号：{note}"));
    }
    Ok(out)
}

/// 停止标记：工具调用被丢弃（本轮停止、超时）时一并停下。
struct ActGuard<'a> {
    desk: &'a dyn ActDesk,
    flag: Arc<AtomicBool>,
}

impl Drop for ActGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(true, Ordering::SeqCst);
        self.desk.arm_esc(false);
        self.desk.finished(&self.flag);
    }
}

/// 检查通过后的操作上下文：observation、目标窗口、客户区尺寸、停止标记。
pub(crate) type Prepared = (Observation, WindowIdentity, (u32, u32), Arc<AtomicBool>);

/// 开始一次操作前的检查：observation 是最新的、游戏允许、没有别的输入在进行。
fn prepare(app: &AppHandle, who: &Caller, observation_id: &str) -> Result<Prepared, String> {
    let state = state(app)?;
    let (observation, target, client) = {
        let inner = state.inner.lock().unwrap();
        let latest = inner
            .latest
            .as_ref()
            .ok_or("还没有看过画面：先 game.look")?;
        if latest.observation.id != observation_id {
            return Err(format!(
                "observationId {observation_id} 不是最近一次 game.look（最近是 {}）：先 game.look 再操作",
                latest.observation.id
            ));
        }
        (latest.observation.clone(), latest.target, latest.client)
    };
    let window = WindowsWindowObserver
        .inspect(&target)
        .map_err(|_| "游戏窗口已经关闭".to_string())?;
    let process = window.process_name.clone().unwrap_or_default();
    // 真按之前，谁调都照权限表再判一次这个游戏的规则（ADR 059：“允许自动化输入”关了、“让她操作”不许，谁调都拒）。认游戏用
    // games_or_library：游戏库关了、崩了也认得出，“不许”不会因此放行
    let games = kotone_core::known_games::games_or_library();
    if let Some(reason) = game_rule_refusal(&games, &process, |request, scope| {
        kotone_core::permissions::decide(who, request, Some(scope))
    }) {
        return Err(reason);
    }
    let flag = Arc::new(AtomicBool::new(false));
    {
        let mut inner = state.inner.lock().unwrap();
        if inner.active.is_some() {
            return Err("上一次操作还没结束".into());
        }
        inner.active = Some(flag.clone());
    }
    Ok((observation, target, client, flag))
}

/// 这个进程是认得的游戏、权限表里这个游戏的规则不许往里按时，说为什么（`decide` 照权限表判这一次）。认不出的游戏没有范围，
/// 只照调用方那一行（在 `game.act` 自己的权限检查里判过）。
pub(crate) fn game_rule_refusal(
    games: &[kotone_core::known_games::KnownGame],
    process: &str,
    decide: impl Fn(
        &kotone_core::permissions::Request,
        &kotone_core::permissions::Scope,
    ) -> kotone_core::permissions::Decision,
) -> Option<String> {
    use kotone_core::permissions::{self, Decision, Request, Scope};
    let game = kotone_core::known_games::by_process(games, process)?;
    let request = Request::named(permissions::GAME_ACT, &["sends-game-input"]);
    match decide(&request, &Scope::game(&game.id)) {
        Decision::Deny { reason } => Some(format!("没有操作：{reason}")),
        _ => None,
    }
}

/// 自动化程序（`program`：这条程序自己）能不能对这个进程按键：照权限表这个游戏的规则（`game:<id>` 的“允许自动化输入”，
/// ADR 059）。认游戏用 `games_or_library`（游戏库关着时的数据退路，待玩家定）：游戏库关了、崩了也认得出，“不许”不会因此放行。
/// 以前在游戏中心的 `game_tools.rs`（ADR 069 第 4 期删了），照旧读的是旧的游戏配置。
pub fn input_allowed(
    program: &kotone_core::catalog::Caller,
    process_name: Option<&str>,
) -> Result<(), String> {
    let Some(name) = process_name else {
        return Ok(());
    };
    check_input_in(
        &kotone_core::permissions::store::table(),
        &kotone_core::known_games::games_or_library(),
        name,
        program,
    )
}

/// 照这张权限表（按游戏的规则以表为准，ADR 059 第 3 期）判自动化程序（`program`：真实的调用方，ADR 060 第 3 期审查后）能不能
/// 对这个进程按键。认不出的进程不管。
pub(crate) fn check_input_in(
    table: &kotone_core::permissions::ScopedTable,
    games: &[kotone_core::known_games::KnownGame],
    process_name: &str,
    program: &kotone_core::catalog::Caller,
) -> Result<(), String> {
    use kotone_core::permissions::{Decision, Request, Scope};
    let Some(game) = kotone_core::known_games::by_process(games, process_name) else {
        return Ok(());
    };
    // 程序自己按键只看游戏范围（不看调用方那一行），谁的程序都一样；调用方照实给（以后按调用方分的规则用得上）
    match table.decide(
        program,
        &Request::program_builtin(),
        Some(&Scope::game(&game.id)),
    ) {
        Decision::Deny { .. } => Err(format!(
            "「{}」设置为不允许自动化输入，自动化没有启动（去「设置 → 权限」里改）",
            game.name
        )),
        _ => Ok(()),
    }
}

/// `game.act` 的那一批怎么落到游戏窗口上（[`batch::ActHost`]）：按键鼠标都经同一个 [`GameSession`] 发（和 Lua 的
/// [`ProgramHands`] 同一份），这里只多出 `game.act` 自己的检查——停止 / Esc、游戏在前台（等一会）、取景尺寸没变、点没被盖住。
pub(crate) struct ActOnWindow<'a> {
    pub(crate) session: GameSession,
    pub(crate) client: (u32, u32),
    pub(crate) stop: Arc<AtomicBool>,
    /// 这一批期间玩家按了 Esc 没有（真的是键鼠钩子，测试用模拟的）。
    pub(crate) esc: &'a dyn Fn() -> bool,
    /// 这一批拿着的输入锁（ADR 060）：按 Esc 就收回它；它被收回（到时、“停下”）这一批就停。
    pub(crate) input: Option<&'a InputGuard>,
}

impl ActOnWindow<'_> {
    fn interrupted(&self) -> Option<StopReason> {
        if let Some(input) = self.input {
            if (self.esc)() {
                // 按 Esc：收回这一批（按着的键当场松开，后面的不按），停掉发起方这一轮在 act_on 的结尾
                input.revoke();
            }
            match input.revoked() {
                Some(RevokeReason::TimedOut) => return Some(StopReason::TimedOut),
                Some(RevokeReason::Revoked) => return Some(StopReason::Cancelled),
                None => {}
            }
        }
        (self.stop.load(Ordering::SeqCst) || (self.esc)()).then_some(StopReason::Cancelled)
    }

    fn halt_if_interrupted(&self) -> Result<(), Halt> {
        self.interrupted().map_or(Ok(()), |r| Err(Halt::Stop(r)))
    }

    fn input(&self, input: Input) -> Result<(), Halt> {
        self.session.send(input).map_err(|e| self.failed(e))
    }

    /// 发一下失败了：是因为锁正好在“查完要不要停”和真正发出之间被收回（Esc、到时、“停下”），就照收回停（回执不写
    /// `action_failed`、不再看一眼）；不然才是这一步执行失败。
    fn failed(&self, error: String) -> Halt {
        match self.input.and_then(InputGuard::revoked) {
            Some(RevokeReason::TimedOut) => Halt::Stop(StopReason::TimedOut),
            Some(RevokeReason::Revoked) => Halt::Stop(StopReason::Cancelled),
            None => Halt::Fail(error),
        }
    }
}

impl ActHost for ActOnWindow<'_> {
    fn key_known(&self, keys: &str) -> bool {
        self.session.key_known(keys)
    }

    fn checkpoint(&self) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        if !self.session.check_alive() {
            return Err(Halt::Stop(StopReason::WindowClosed));
        }
        let deadline = Instant::now() + FOREGROUND_WAIT;
        while !self.session.focused_now() {
            if Instant::now() >= deadline {
                return Err(Halt::Stop(StopReason::NotForeground));
            }
            std::thread::sleep(Duration::from_millis(50));
            self.halt_if_interrupted()?;
        }
        // 和 game.look 时的取景区域比（窗口没跨屏时就是整个客户区）。
        let rect = self
            .session
            .view_rect()
            .map_err(|_| Halt::Stop(StopReason::WindowClosed))?;
        if (rect.width, rect.height) != self.client {
            return Err(Halt::Stop(StopReason::WindowChanged));
        }
        Ok(())
    }

    fn move_to(&self, x: f64, y: f64) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        // 编号和坐标是截图里的比例；截图是取景区域，所以按取景区域换回屏幕。
        let rect = self
            .session
            .view_rect()
            .map_err(|_| Halt::Stop(StopReason::WindowClosed))?;
        if (rect.width, rect.height) != self.client {
            return Err(Halt::Stop(StopReason::WindowChanged));
        }
        let (px, py) = ratio_to_screen(&rect, x, y);
        if self
            .session
            .process_at(px, py)
            .is_some_and(|pid| pid != self.session.target.pid)
        {
            return Err(Halt::Stop(StopReason::PointCovered));
        }
        self.input(Input::MoveTo { x: px, y: py })
    }

    fn button(&self, button: Button, down: bool) -> Result<(), Halt> {
        if down {
            self.halt_if_interrupted()?;
            self.session.mouse_down(button).map_err(|e| self.failed(e))
        } else {
            self.session.mouse_up(button).map_err(|e| self.failed(e))
        }
    }

    fn click(&self, button: Button, count: u8) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        self.input(Input::Click { button, count })
    }

    fn wheel(&self, direction: ScrollDirection, amount: u32) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        let n = amount as i32;
        let (clicks, horizontal) = match direction {
            ScrollDirection::Up => (n, false),
            ScrollDirection::Down => (-n, false),
            ScrollDirection::Right => (n, true),
            ScrollDirection::Left => (-n, true),
        };
        self.input(Input::Wheel { clicks, horizontal })
    }

    fn type_text(&self, text: &str) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        self.input(Input::Type {
            text: text.to_string(),
        })
    }

    fn key_press(&self, keys: &str) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        self.input(Input::KeyPress {
            keys: keys.to_string(),
        })
    }

    fn key_down(&self, keys: &str) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        self.session.key_down(keys).map_err(|e| self.failed(e))
    }

    fn key_up(&self, keys: &str) -> Result<(), Halt> {
        self.session.key_up(keys).map_err(|e| self.failed(e))
    }

    fn move_by(&self, dx: i32, dy: i32) -> Result<(), Halt> {
        self.halt_if_interrupted()?;
        self.input(Input::MoveBy { dx, dy })
    }

    fn sleep(&self, ms: u64) -> Result<(), Halt> {
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            self.halt_if_interrupted()?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(10)));
        }
    }
}

/// `game.act` 用到的、和桌面连着的那几样（真的接 [`AppHandle`]，测试用假的）：输入锁、动手前的检查、窗口、Esc、气泡、
/// 停掉她这一轮、结尾再看一眼。
pub(crate) trait ActDesk {
    fn input_lock(&self) -> Arc<InputLock>;
    /// 开始一次操作前的检查（见 [`prepare`]）。
    fn prepare(&self, who: &Caller, observation_id: &str) -> Result<Prepared, String>;
    /// 绑定这次要操作的窗口。
    fn session(&self, target: WindowIdentity) -> GameSession;
    /// 操作期间玩家按 Esc 就停（钩子拦下这个 Esc，不传给游戏）：打开 / 关上。
    fn arm_esc(&self, armed: bool);
    fn esc_pressed(&self) -> bool;
    fn hooks_running(&self) -> bool;
    /// 气泡里的“正在操作：……”和收起。
    fn acting(&self, text: &str);
    fn acting_done(&self);
    /// 这一次操作结束（不论成败）：不再算“正在操作”。
    fn finished(&self, flag: &Arc<AtomicBool>);
    /// 按 Esc = 停止整件事：停掉她这一轮。
    fn stop_turn(&self);
    /// 做完以后等游戏重绘一下，再看一眼。`stop` 是这一次操作的停止标记（调用被丢下、她这一轮被停时置位）：这一眼的识别
    /// 还在地基的识别队里排着时跟着它出队（第三批复审）。
    fn look_again(&self, stop: &Arc<AtomicBool>) -> Result<Value, String>;
}

/// 真的桌面。
struct AppDesk<'a>(&'a AppHandle);

impl ActDesk for AppDesk<'_> {
    fn input_lock(&self) -> Arc<InputLock> {
        super::game_chat::input_lock(self.0)
    }

    fn prepare(&self, who: &Caller, observation_id: &str) -> Result<Prepared, String> {
        prepare(self.0, who, observation_id)
    }

    fn session(&self, target: WindowIdentity) -> GameSession {
        GameSession::new(target)
    }

    fn arm_esc(&self, armed: bool) {
        hotkey_ll::arm_esc_stop(armed);
    }

    fn esc_pressed(&self) -> bool {
        hotkey_ll::esc_stop_pressed()
    }

    fn hooks_running(&self) -> bool {
        hotkey_ll::hooks_running()
    }

    fn acting(&self, text: &str) {
        crate::bubble::acting(self.0, text);
    }

    fn acting_done(&self) {
        crate::bubble::acting_done(self.0);
    }

    fn finished(&self, flag: &Arc<AtomicBool>) {
        if let Some(s) = self.0.try_state::<ComputerUse>() {
            let mut inner = s.inner.lock().unwrap();
            if inner.active.as_ref().is_some_and(|a| Arc::ptr_eq(a, flag)) {
                inner.active = None;
            }
        }
    }

    fn stop_turn(&self) {
        let _ = crate::companion::agent::stop(self.0);
    }

    fn look_again(&self, stop: &Arc<AtomicBool>) -> Result<Value, String> {
        std::thread::sleep(SETTLE_BEFORE_LOOK);
        let stop = stop.clone();
        look(
            self.0,
            None,
            &OcrCancel::linked(move || stop.load(Ordering::SeqCst)),
        )
    }
}

/// 一次操作：校验 → 执行 → 松开 → 再看一眼。阻塞执行，调用方放在阻塞线程里。
pub fn act(
    app: &AppHandle,
    who: Caller,
    observation_id: &str,
    raw_actions: &Value,
    flag_out: &Mutex<Option<Arc<AtomicBool>>>,
) -> Result<Value, String> {
    act_on(&AppDesk(app), who, observation_id, raw_actions, flag_out)
}

/// [`act`] 本身（桌面那几样经 [`ActDesk`]）。
pub(crate) fn act_on(
    desk: &dyn ActDesk,
    who: Caller,
    observation_id: &str,
    raw_actions: &Value,
    flag_out: &Mutex<Option<Arc<AtomicBool>>>,
) -> Result<Value, String> {
    let plan = actions::parse_plan(raw_actions)?;
    // 一把输入锁（ADR 041 D4、ADR 019“批内持有输入锁”、ADR 060）：整批拿着，不和发到游戏的字、按键程序的按键交错，
    // 最多拿到照动作数算的上限；结尾再看一眼之前放掉（截图、识别慢，不在锁里）。有绑了窗口的自动化程序在跑时马上失败，
    // 说法和以前一样（以前是拿到锁以后另查一遍，ADR 060 第 2 期改由锁保证）。
    let input = match desk.input_lock().acquire_for(InputHolder::new(
        who.clone(),
        InputUse::GameAct {
            actions: plan.len(),
        },
    )) {
        Ok(input) => input,
        Err(LockError::ProgramRunning) => {
            // 报错的先后和以前一样：observationId、窗口、权限这几项先查（以前是拿到锁以后在 prepare 里查，有程序在跑
            // 排在它们后面），都过了才说有程序在跑。查过的不留“正在操作”。
            let (.., flag) = desk.prepare(&who, observation_id)?;
            desk.finished(&flag);
            return Err(LockError::ProgramRunning.to_string());
        }
        Err(other) => return Err(format!("没有操作：{other}")),
    };
    let (observation, target, client, flag) = desk.prepare(&who, observation_id)?;
    *flag_out.lock().unwrap() = Some(flag.clone());
    let _guard = ActGuard {
        desk,
        flag: flag.clone(),
    };
    let esc = || desk.esc_pressed();
    let host = ActOnWindow {
        session: desk.session(target),
        client,
        stop: flag.clone(),
        esc: &esc,
        input: Some(&input),
    };
    // 操作期间玩家按 Esc 就停（钩子拦下这个 Esc，不传给游戏）。
    desk.arm_esc(true);
    batch::validate(&plan, &observation, &host)?;
    let total = plan.len();
    let on_step = |i: usize, action: &Action| {
        desk.acting(&format!("{}（{}/{total}）", action.describe(), i + 1));
    };
    // 整批经这一次输入锁按：被收回（Esc、到时、“停下”）的那一刻按着的统一松开，之后的不按、没按出去的不补
    let report = host.session.with_lease(input.lease(), || {
        batch::execute(&plan, &observation, &host, &on_step)
    });
    let esc = desk.esc_pressed();
    desk.arm_esc(false);
    host.session
        .with_lease(input.lease(), || host.session.release_all());
    drop(host);
    drop(input);
    desk.acting_done();
    kotone_core::log::log(&format!(
        "computer use: act {}/{} sent, stop={:?}",
        report.sent(),
        total,
        report.stop.map(StopReason::code)
    ));
    let mut out = report_json(&report);
    if !desk.hooks_running() {
        out["warning"] = json!("键鼠钩子没有运行：按 Esc 停不下来，只能说“停下”");
    }
    // 结尾再看一眼（dsh-computer-use-win）；玩家让停了就不看。
    let look_again = !matches!(
        report.stop,
        Some(StopReason::Cancelled | StopReason::WindowClosed)
    );
    drop(_guard);
    if esc {
        // 按 Esc = 停止整件事：她调的，这一轮也结束，琴音不再接着做（与停止热键一致）。外部 Agent 调的只停这一批
        // （ADR 060：“外部 Agent：这次调用失败”），不停她无关的那一轮；回执照旧是 stopReason cancelled（改不改成报错待玩家定）。
        if matches!(who, Caller::Companion { .. }) {
            kotone_core::log::log("computer use: Esc pressed, stopping the turn");
            desk.stop_turn();
        } else {
            kotone_core::log::log("computer use: Esc pressed, stopping this batch");
        }
        return Ok(out);
    }
    if look_again {
        match desk.look_again(&flag) {
            Ok(after) => out["look"] = after,
            Err(e) => out["look"] = json!({"error": e}),
        }
    }
    Ok(out)
}

/// 工具调用被丢弃时（本轮停止、超时）停下进行中的操作。
pub struct CallGuard {
    pub flag: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        if let Some(flag) = self.flag.lock().unwrap().as_ref() {
            flag.store(true, Ordering::SeqCst);
        }
    }
}

// ---------- 自动化 Lua：`input.*` / `screen.*` 的简写 ----------

/// 自动化程序里的按键、鼠标、看屏幕（Lua 的 `key`、`click`、`color_at`……，目录里 `input.*` / `screen.*` 的简写，
/// `kotone_core::computer::catalog`）。收的都是 `kotone_core::computer` 的类型（脚本引擎也用这几个类型）；Lua 的参数检查在脚本引擎里，上限是 `kotone_core::computer::input` 的常量。
pub(crate) struct ProgramHands<'a> {
    pub session: &'a GameSession,
    /// 拿一次输入锁（每一下按键、打字、点击各拿一次；松开不拿）。
    pub lock: &'a dyn Fn() -> Result<InputGuard, String>,
    /// 等一会；程序被停下时返回 false。
    pub pause: &'a dyn Fn(u64) -> bool,
}

impl ProgramHands<'_> {
    pub fn key(&self, action: KeyAction, key: &str) -> Result<(), String> {
        let session = self.session;
        match action {
            KeyAction::Press => {
                let input = (self.lock)()?;
                session.with_lease(input.lease(), || {
                    session.send(Input::KeyPress {
                        keys: key.to_string(),
                    })
                })
            }
            KeyAction::Down => {
                let input = (self.lock)()?;
                session.with_lease(input.lease(), || session.key_down(key))
            }
            KeyAction::Up => session.key_up(key),
        }
    }

    pub fn type_text(&self, text: &str) -> Result<(), String> {
        let input = (self.lock)()?;
        self.session.with_lease(input.lease(), || {
            self.session.send(Input::Type {
                text: text.to_string(),
            })
        })
    }

    pub fn mouse(&self, action: MouseAction) -> Result<(), String> {
        let session = self.session;
        let input = match action {
            MouseAction::Up(_) => None,
            _ => Some((self.lock)()?),
        };
        let act = || match action {
            MouseAction::Move { x, y } => {
                let (px, py) = session.screen_point(x, y)?;
                session.send(Input::MoveTo { x: px, y: py })
            }
            MouseAction::Click {
                x,
                y,
                button,
                count,
            } => {
                let (px, py) = session.screen_point(x, y)?;
                session.send(Input::MoveTo { x: px, y: py })?;
                session.send(Input::Click { button, count })
            }
            MouseAction::Down(button) => session.mouse_down(button),
            MouseAction::Up(button) => session.mouse_up(button),
            MouseAction::Scroll(clicks) => session.send(Input::Wheel {
                clicks,
                horizontal: false,
            }),
        };
        // 拿了锁的经这一次按（被收回就不按）；松开不拿锁
        match &input {
            Some(input) => session.with_lease(input.lease(), act),
            None => act(),
        }
    }

    /// 截游戏客户区；游戏不在前台时先等它回来（与按键一样暂停）。
    pub fn capture(&self) -> Result<kotone_tools::image::RgbaImage, String> {
        let session = self.session;
        while !session.focused_now() {
            if !(self.pause)(200) {
                return Err("自动化已停止".into());
            }
        }
        session.capture()
    }

    pub fn brightness(&self, region: Region) -> Result<f64, String> {
        let image = self.capture()?;
        Ok(mean_luma(crop(&image, region).pixels()))
    }

    pub fn color_at(&self, x: f64, y: f64) -> Result<[u8; 3], String> {
        let image = self.capture()?;
        let px = ((x * f64::from(image.width())) as u32).min(image.width() - 1);
        let py = ((y * f64::from(image.height())) as u32).min(image.height() - 1);
        let [r, g, b, _] = image.pixel(px, py).ok_or("坐标超出画面")?;
        Ok([r, g, b])
    }

    pub fn pixels(&self, region: Region) -> Result<Pixels, String> {
        let (crop, origin) = crop_with_origin(&self.capture()?, region);
        Ok(Pixels {
            width: crop.width(),
            height: crop.height(),
            rgba: crop.pixels().to_vec(),
            origin,
        })
    }

    /// 识别一块：`recognize` 给裁剪图里的文字行（位置是裁剪图里的比例），这里换回窗口比例。
    pub fn ocr(
        &self,
        region: Region,
        recognize: impl FnOnce(
            &kotone_tools::image::RgbaImage,
        ) -> Result<Vec<(String, Option<[f64; 4]>)>, String>,
    ) -> Result<Vec<TextLine>, String> {
        let (crop, origin) = crop_with_origin(&self.capture()?, region);
        // 识别框是裁剪图里的比例，换回窗口比例。
        Ok(recognize(&crop)?
            .into_iter()
            .map(|(text, rect)| TextLine {
                rect: rect.map(|[x, y, w, h]| Region {
                    x: origin.x + x * origin.width,
                    y: origin.y + y * origin.height,
                    width: w * origin.width,
                    height: h * origin.height,
                }),
                text,
            })
            .collect())
    }
}

fn crop(image: &kotone_tools::image::RgbaImage, r: Region) -> kotone_tools::image::RgbaImage {
    crop_with_origin(image, r).0
}

/// 按窗口比例裁剪；同时返回实际裁到的区域（按像素取整后，窗口比例）。和 `game.look` / 插件截一块用的 [`crop_ratio`] 取整
/// 不一样（宽高按 `ceil(w·宽)` 算、不按右边界算）：合并时各自照原来的，统一会让裁到的块差一像素（ADR 060 行为不变）。
fn crop_with_origin(
    image: &kotone_tools::image::RgbaImage,
    r: Region,
) -> (kotone_tools::image::RgbaImage, Region) {
    let (w, h) = (image.width(), image.height());
    let x = ((r.x * f64::from(w)).floor() as u32).min(w - 1);
    let y = ((r.y * f64::from(h)).floor() as u32).min(h - 1);
    let cw = ((r.width * f64::from(w)).ceil() as u32).clamp(1, w - x);
    let ch = ((r.height * f64::from(h)).ceil() as u32).clamp(1, h - y);
    let crop = image.crop(kotone_tools::image::CropRect {
        x,
        y,
        width: cw,
        height: ch,
    });
    let origin = Region {
        x: f64::from(x) / f64::from(w),
        y: f64::from(y) / f64::from(h),
        width: f64::from(cw) / f64::from(w),
        height: f64::from(ch) / f64::from(h),
    };
    (crop, origin)
}

/// 平均亮度（Rec.601 luma）。
pub fn mean_luma(pixels: &[u8]) -> f64 {
    let n = pixels.len() / 4;
    if n == 0 {
        return 0.0;
    }
    let sum: f64 = pixels
        .chunks_exact(4)
        .map(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]))
        .sum();
    sum / n as f64
}

#[cfg(test)]
mod luma_tests {
    use super::mean_luma;

    #[test]
    fn luma_of_black_white_and_red() {
        assert_eq!(mean_luma(&[0, 0, 0, 255, 0, 0, 0, 255]), 0.0);
        assert!((mean_luma(&[255, 255, 255, 255]) - 255.0).abs() < 1e-9);
        assert!((mean_luma(&[255, 0, 0, 255]) - 76.245).abs() < 1e-6);
        assert_eq!(mean_luma(&[]), 0.0);
    }
}
