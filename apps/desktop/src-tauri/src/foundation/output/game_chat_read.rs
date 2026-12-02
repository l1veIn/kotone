//! 读游戏聊天（ADR 061 的入口 `game_chat.read`，以前伙伴的工具 `companion.read_chat`）：地基的输出那一块。
//!
//! 方法这一期只有一个（`kotone_core::output::method::SCREEN`，照 `companion.read_chat` 的做法）：截前台窗口（地基的截屏，
//! GDI 前台可见客户区；游戏配置记有聊天框区域时只识别那块）→ 选定的 OCR 模型识别、每行带截图坐标 → 写进聊天跟踪，标出这次
//! 新出现的消息。只读，不调模型。识别出来的是别人写的字：目录里标不可信（伙伴、外部 Agent 当数据对待；自动化程序拿到的
//! 见 `kotone-script` 的 `runs::ChatMessage`：不透明的句柄，拿不到字）。
//!
//! 她语音回合开口时的截图（`companion::speech_screen`）也用这里的 [`capture_frame`] / [`read_frame`]。以后（ADR 065 / 069）
//! 各游戏插件给聊天区位置或工具（英雄联盟选人阶段走客户端接口），方法改由它们登记。

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kotone_core::ocr::{OcrBackendKind, OcrCancel, OcrInput, OcrParams};
use kotone_core::output::method;
use kotone_core::profile::{self, ChatRegion, GameProfile};
use kotone_core::settings::Settings;
use kotone_tools::tracking::{
    IngestInput, IngestLine, OnSourceChange, Region, SourceTag, TrackLimits, Tracker,
};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::foundation::ocr_engines::ready_ocr_backend;
use crate::SharedState;

/// 截图像素上限（4K 客户区以内）。
const OCR_DEADLINE: Duration = Duration::from_secs(20);

/// 读聊天的跟踪（每个窗口一个会话，记住已经见过的消息）。以前叫 `CompanionRuntime`（在伙伴那一块）。
pub struct ChatTracking {
    tracker: Tracker,
}

impl Default for ChatTracking {
    fn default() -> Self {
        Self {
            tracker: Tracker::new(TrackLimits::default()),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn settings(app: &AppHandle) -> Settings {
    app.state::<SharedState>().settings.read().unwrap().clone()
}

/// 当前选中的游戏配置（没选、选的没了 = 通用）。
pub(crate) fn active_profile(settings: &Settings) -> GameProfile {
    settings
        .active_profile_id
        .as_deref()
        .and_then(profile::get)
        .unwrap_or_else(GameProfile::builtin_generic)
}

/// OCR 识别出的一行（截图像素坐标；没有几何时为 None）。
#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub bbox: Option<[f64; 4]>,
    pub confidence: Option<f32>,
}

/// 聊天跟踪里的一条消息。
#[derive(Debug, Clone, PartialEq)]
pub struct TrackedMessage {
    pub id: String,
    pub text: String,
    /// 这次读才第一次看到。
    pub new: bool,
    /// 第一次看到距今多少毫秒。
    pub first_seen_ago_ms: u64,
}

/// 截图 + OCR + 跟踪的结果（入口 `game_chat.read` 的返回，以前的 `companion.read_chat`；她语音回合开口时的截图也用它）。
pub struct ChatSnapshot {
    pub window_title: String,
    pub process_name: Option<String>,
    /// 整张截图尺寸（客户区物理像素）。
    pub image_size: (u32, u32),
    /// 本次实际识别的区域（截图像素）；None = 整张。
    pub ocr_region: Option<[f64; 4]>,
    pub ocr_model: String,
    pub ocr_lines: Vec<OcrLine>,
    pub tracked: Vec<TrackedMessage>,
    pub profile_name: String,
    pub profile_notes: String,
    pub phases: Vec<(&'static str, u64)>,
    pub ocr_backend: String,
    pub data_egress: String,
    pub warnings: Vec<String>,
}

impl ChatSnapshot {
    pub fn to_json(&self) -> Value {
        json!({
            "window": {"title": self.window_title, "process": self.process_name, "width": self.image_size.0, "height": self.image_size.1},
            "ocr": {
                "model": self.ocr_model,
                "backend": self.ocr_backend,
                "dataEgress": self.data_egress,
                "region": self.ocr_region,
                "lines": self.ocr_lines.iter().map(|l| json!({"text": l.text, "box": l.bbox, "confidence": l.confidence})).collect::<Vec<_>>(),
            },
            "chatTracking": self.tracked.iter().map(|m| json!({"messageId": m.id, "text": m.text, "newThisRead": m.new, "firstSeenMsAgo": m.first_seen_ago_ms})).collect::<Vec<_>>(),
            "profile": {"name": self.profile_name, "notes": self.profile_notes},
            "warnings": self.warnings,
            "timing": self.phases.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        })
    }
}

fn region_px(
    region: &ChatRegion,
    width: u32,
    height: u32,
) -> Option<kotone_tools::image::CropRect> {
    region.validate().ok()?;
    let x = (region.x * f64::from(width)).floor().max(0.0) as u32;
    let y = (region.y * f64::from(height)).floor().max(0.0) as u32;
    let w = ((region.width * f64::from(width)).ceil() as u32).min(width.saturating_sub(x));
    let h = ((region.height * f64::from(height)).ceil() as u32).min(height.saturating_sub(y));
    (w >= 16 && h >= 16).then_some(kotone_tools::image::CropRect {
        x,
        y,
        width: w,
        height: h,
    })
}

/// 截下来的前台窗口（还没识别）。语音回合在玩家开口时先截一张（[`super::speech_screen`]），
/// 用到时再识别。
pub struct Frame {
    pub window: kotone_core::tools::WindowInfo,
    pub image: kotone_core::tools::CapturedImage,
    /// 截图的时间（毫秒）与耗时。
    pub captured_at_ms: u64,
    pub capture_ms: u64,
}

/// 截前台窗口（阻塞，放在阻塞线程里调用）。
pub fn capture_frame() -> Result<Frame, String> {
    let started = Instant::now();
    // 地基的截屏（ADR 058：只有一条路）：跨屏只截主要那块屏上的部分、超过上限等比缩小（玩家两块 4K 屏、窗口横跨两屏时
    // 以前直接报“图像像素数超过上限”）；都写进 image.warnings。只用来识别文字，不换算屏幕坐标。
    let (window, image) = crate::foundation::screen::foreground()?;
    Ok(Frame {
        window,
        image,
        captured_at_ms: now_ms(),
        capture_ms: started.elapsed().as_millis() as u64,
    })
}

/// 截前台窗口、识别、写入跟踪。在线识别的费用记给 `by`（ADR 067）。
pub async fn read_chat(
    app: &AppHandle,
    by: &kotone_core::catalog::Caller,
) -> Result<ChatSnapshot, String> {
    let s = settings(app);
    ready_ocr_backend(app, &s)?;
    let frame = tauri::async_runtime::spawn_blocking(capture_frame)
        .await
        .map_err(|e| format!("截图线程异常：{e}"))??;
    read_frame(app, frame, by).await
}

/// 识别一张已经截好的前台窗口、写入聊天跟踪。在线识别的费用记给 `by`（ADR 067）。
pub async fn read_frame(
    app: &AppHandle,
    frame: Frame,
    by: &kotone_core::catalog::Caller,
) -> Result<ChatSnapshot, String> {
    let s = settings(app);
    let (ocr_model, backend) = ready_ocr_backend(app, &s)?;
    let info = backend.info();
    let profile = active_profile(&s);
    let Frame {
        window,
        image,
        captured_at_ms,
        capture_ms,
    } = frame;
    let mut phases = vec![("captureMs", capture_ms)];
    let mut warnings: Vec<String> = Vec::new();
    if image
        .warnings
        .iter()
        .any(|w| w.code == kotone_platform_windows::window_tools::WARNING_UNIFORM_PIXELS)
    {
        return Err(
            "截到的是纯色画面，游戏可能是独占全屏：请在游戏里把显示模式改成无边框窗口后再试".into(),
        );
    }
    // 跨屏只截了一部分、缩小过：告诉模型（识别结果可能不全、小字可能读不准）。
    warnings.extend(
        image
            .warnings
            .iter()
            .filter(|w| {
                matches!(
                    w.code.as_str(),
                    kotone_platform_windows::window_tools::WARNING_PARTIAL_VIEW
                        | kotone_platform_windows::window_tools::WARNING_DOWNSCALED
                )
            })
            .map(|w| w.message.clone()),
    );
    let full = kotone_tools::image::RgbaImage::new(image.width, image.height, image.rgba)
        .map_err(|e| e.to_string())?;
    // 聊天区是游戏库里截到的那个游戏的数据（ADR 069 第 2 期下半；认不出是哪个游戏、游戏库关着时整窗识别）
    let chat_region = window.process_name.as_deref().and_then(|process| {
        kotone_core::known_games::by_process(&kotone_core::known_games::games_or_library(), process)
            .and_then(|game| game.chat_region)
    });
    let crop = chat_region
        .as_ref()
        .and_then(|r| region_px(r, full.width(), full.height()));
    let target = match crop {
        Some(rect) => full.crop(rect),
        None => full.clone(),
    };
    let offset = crop
        .map(|r| (f64::from(r.x), f64::from(r.y)))
        .unwrap_or((0.0, 0.0));
    let online = backend.kind() == OcrBackendKind::Online;
    let ocr_started = Instant::now();
    let language = info.default_language.clone();
    let ocr_backend = backend.clone();
    let by = by.clone();
    let output = tauri::async_runtime::spawn_blocking(move || {
        let png = if online {
            kotone_tools::image::encode_png(&target).map_err(|e| e.to_string())?
        } else {
            Vec::new()
        };
        kotone_core::usage::with_source(&by, || {
            ocr_backend.recognize(
                &OcrInput {
                    width: target.width(),
                    height: target.height(),
                    rgba: target.pixels(),
                    png: &png,
                },
                &OcrParams {
                    language,
                    options: Value::Null,
                },
                &OcrCancel::new(),
                Instant::now() + OCR_DEADLINE,
            )
        })
        .map_err(|e| format!("文字识别失败：{e}"))
    })
    .await
    .map_err(|e| format!("文字识别线程异常：{e}"))??;
    phases.push(("ocrMs", ocr_started.elapsed().as_millis() as u64));
    warnings.extend(output.warnings.iter().map(|w| w.message.clone()));
    let lines: Vec<OcrLine> = output
        .observations
        .iter()
        .map(|o| OcrLine {
            text: o.text.clone(),
            bbox: o
                .bbox
                .map(|b| [b.x + offset.0, b.y + offset.1, b.width, b.height]),
            confidence: o.confidence,
        })
        .collect();
    let ocr_region = crop.map(|r| {
        [
            f64::from(r.x),
            f64::from(r.y),
            f64::from(r.width),
            f64::from(r.height),
        ]
    });
    // 聊天跟踪：每个窗口一个会话，记住已经见过的消息，标出这次新出现的（按截图的时间算）。
    let now = captured_at_ms;
    let frame_id = kotone_tools::ids::new_id("cfrm");
    let session = format!(
        "companion:{}",
        window
            .process_name
            .clone()
            .unwrap_or_else(|| window.title.clone())
    );
    let roi = ocr_region
        .map(|r| Region {
            x: r[0],
            y: r[1],
            width: r[2],
            height: r[3],
        })
        .unwrap_or(Region {
            x: 0.0,
            y: 0.0,
            width: f64::from(full.width()),
            height: f64::from(full.height()),
        });
    let ingest = IngestInput {
        session,
        expected_generation: None,
        frame_id: frame_id.clone(),
        window_id: format!("{}:{}", window.identity.handle, window.identity.pid),
        captured_at_unix_ms: now,
        roi,
        frame_size: (full.width(), full.height()),
        source: SourceTag {
            kind: "ocr".into(),
            producer: backend.id().to_string(),
            ocr_result_id: None,
            artifact_id: frame_id.clone(),
        },
        lines: lines
            .iter()
            .take(TrackLimits::default().max_lines)
            .map(|l| IngestLine {
                text: l
                    .text
                    .chars()
                    .take(TrackLimits::default().max_text_chars)
                    .collect(),
                root_box: l.bbox.map(|b| Region {
                    x: b[0],
                    y: b[1],
                    width: b[2],
                    height: b[3],
                }),
                confidence: l.confidence,
                block_box: None,
            })
            .collect(),
        on_source_change: OnSourceChange::NewGeneration,
    };
    let content_hash = kotone_tools::image::sha256_hex(
        lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .as_bytes(),
    );
    let tracked =
        match app
            .state::<ChatTracking>()
            .tracker
            .ingest(ingest, content_hash, now, || Ok(()))
        {
            Ok(result) => result["visible"]
                .as_array()
                .map(|visible| {
                    visible
                        .iter()
                        .map(|m| TrackedMessage {
                            id: m["messageId"].as_str().unwrap_or("").to_string(),
                            text: m["text"].as_str().unwrap_or("").to_string(),
                            new: m["firstSeenFrameId"].as_str() == Some(frame_id.as_str()),
                            first_seen_ago_ms: now
                                .saturating_sub(m["firstSeenAtUnixMs"].as_u64().unwrap_or(now)),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Err(error) => {
                warnings.push(format!("聊天跟踪未更新：{error:?}"));
                Vec::new()
            }
        };
    Ok(ChatSnapshot {
        window_title: window.title.clone(),
        process_name: window.process_name.clone(),
        image_size: (full.width(), full.height()),
        ocr_region,
        ocr_model,
        ocr_lines: lines,
        tracked,
        profile_name: profile.display_name.clone(),
        profile_notes: notes_of(&profile),
        phases,
        ocr_backend: backend.id().to_string(),
        data_egress: info.data_egress,
        warnings,
    })
}

/// 游戏配置里的陪玩说明给不给（伙伴启动时登记：搬进了她的游戏记忆的游戏不给，一份数据，ADR 072；没登记照给）。地基不引用伙伴。
static NOTES: std::sync::OnceLock<fn(&kotone_core::profile::GameProfile) -> String> =
    std::sync::OnceLock::new();

/// 伙伴登记：读聊天的结果里带哪份陪玩说明。
pub fn notes_from(notes: fn(&kotone_core::profile::GameProfile) -> String) {
    let _ = NOTES.set(notes);
}

fn notes_of(profile: &kotone_core::profile::GameProfile) -> String {
    NOTES
        .get()
        .map_or_else(|| profile.companion_notes.clone(), |notes| notes(profile))
}

/// 入口 `game_chat.read`：照方法登记挑方法（内置的截屏识别；插件桥新宿主里插件登记的工具方法走入口回调，ADR 065 第 3 期），
/// 读一次。挑中的失败只回执，不换下一个。
pub async fn read(
    app: &AppHandle,
    caller: &kotone_core::catalog::Caller,
) -> Result<ChatSnapshot, String> {
    let settings = settings(app);
    let profile = active_profile(&settings);
    let picked = crate::foundation::output::methods::current()
        .pick(
            method::GAME_CHAT_READ,
            Some(&profile.id),
            None,
            &settings.game_methods,
            |_| true,
        )
        .cloned();
    match picked {
        Some(m) if m.id == method::SCREEN => read_chat(app, caller).await,
        Some(m) if m.tool.is_some() && m.plugin_id().is_some_and(crate::plugins::host::hosts) => {
            read_via_plugin(m, &profile, caller).await
        }
        Some(other) => Err(format!("读游戏聊天的方法 {} 这一期还没有", other.id)),
        None => Err("没有能读游戏聊天的方法".into()),
    }
}

/// 插件的工具方法读聊天（入口回调）：插件回 `structuredContent.lines`（字符串数组）。读到的是别人写的字，和截屏识别的一样
/// 当不可信的数据交出去。
async fn read_via_plugin(
    picked: method::Method,
    profile: &GameProfile,
    caller: &kotone_core::catalog::Caller,
) -> Result<ChatSnapshot, String> {
    let started = Instant::now();
    let plugin = picked.plugin_id().unwrap_or_default().to_string();
    let id = picked.id.clone();
    let reply = crate::plugins::host::call_method(method::MethodCall {
        method: picked,
        caller: caller.clone(),
        game: Some(profile.id.clone()),
        args: json!({}),
        wait_until: Instant::now() + kotone_core::input_lock::INPUT_LOCK_WAIT,
        cancel: Default::default(),
    })
    .await
    .map_err(|failure| format!("{plugin}：{failure}"))?;
    let lines = reply
        .structured
        .as_ref()
        .and_then(|s| s.get("lines"))
        .and_then(Value::as_array)
        .map(|lines| {
            lines
                .iter()
                .filter_map(Value::as_str)
                .map(|text| OcrLine {
                    text: text.to_string(),
                    bbox: None,
                    confidence: None,
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ChatSnapshot {
        window_title: String::new(),
        process_name: None,
        image_size: (0, 0),
        ocr_region: None,
        ocr_model: id,
        ocr_lines: lines,
        tracked: Vec::new(),
        profile_name: profile.display_name.clone(),
        profile_notes: notes_of(profile),
        phases: vec![("plugin", started.elapsed().as_millis() as u64)],
        ocr_backend: format!("plugin:{plugin}"),
        data_egress: "插件".into(),
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_region_maps_to_pixels_within_the_image() {
        let rect = region_px(
            &ChatRegion {
                x: 0.0,
                y: 0.7,
                width: 0.3,
                height: 0.3,
            },
            1920,
            1080,
        )
        .unwrap();
        assert_eq!((rect.x, rect.y), (0, 756));
        assert!(rect.x + rect.width <= 1920 && rect.y + rect.height <= 1080);
        assert!(region_px(
            &ChatRegion {
                x: 0.9,
                y: 0.9,
                width: 0.5,
                height: 0.5
            },
            1920,
            1080
        )
        .is_none());
    }
}
