//! 地基·电脑操作（ADR 060）：看屏幕、按键、鼠标只实现一份。伙伴和外部 Agent 的 `game.look` / `game.act`、自动化 Lua 里的
//! `key` / `click` / `color_at`……都是同一个能力。这里是不依赖 Windows 的纯逻辑：
//!
//! - [`input`]：原语 `input.*`（发给 inject 的每一个事件、按着的键和鼠标键记账、收尾松开）；
//! - [`actions`]：`game.act` 的动作清单与参数校验、上限（照抄 Anthropic computer use）——全仓库只有这一处解析动作；
//! - [`observe`]：`game.look` 的截图缩放、编号清单与坐标换算（Anthropic 文档、UFO² / OmniParser）；
//! - [`batch`]：批量执行规则（dsh-computer-use-win `batch`）；
//! - [`screen`]：看屏幕的结果类型（区域、像素、识别出的字）；
//! - [`catalog`]：登记进能力目录的原语（`input.*`、`screen.find` / `screen.ocr` / `screen.color_at`，Lua 函数是它们的简写）。
//!
//! 截图上画框编号、JPEG 编码在 `kotone_tools::annotate`（图像编解码，和 `kotone_tools::image` 放一起）。桌面那一半——绑定
//! 游戏窗口的 `GameSession`、唯一一处调 `kotone_platform_windows::inject` 的 `Inject` 实现、`game.act` 的 [`batch::ActHost`]、
//! 自动化 Lua 的按键鼠标看屏幕——在 `apps/desktop/src-tauri/src/foundation/computer/`。

pub mod actions;
pub mod batch;
pub mod catalog;
pub mod input;
pub mod observe;
pub mod screen;

#[cfg(test)]
mod tests;

use serde_json::{json, Value};

/// 给模型的元素清单 `[{id, text, box}]`。
pub fn elements_json(elements: &[observe::Element]) -> Value {
    Value::Array(
        elements
            .iter()
            .map(|e| json!({"id": e.id, "text": e.text, "box": e.bbox}))
            .collect(),
    )
}

/// `game.act` 的结果正文（不含新截图）。
pub fn report_json(report: &batch::ActReport) -> Value {
    let results: Vec<Value> = report
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut v = json!({"index": i + 1, "action": s.action, "status": s.status.as_str()});
            if let Some(message) = &s.message {
                v["message"] = json!(message);
            }
            v
        })
        .collect();
    let mut out = json!({
        "sent": report.sent(),
        "total": report.steps.len(),
        "results": results,
        "note": "sent 只表示动作已经发出；有没有生效请看新截图判断",
    });
    if let Some(stop) = report.stop {
        out["stopReason"] = json!(stop.code());
        out["hint"] = json!(stop.hint());
    }
    out
}
