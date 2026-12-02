//! 地基的输出（ADR 061）：纯逻辑的那一半。桌面那一半在 `apps/desktop/src-tauri/src/foundation/output/`。
//!
//! - [`queue`]：全 Kotone 只有一个说话队列 [`SpeechQueue`]——伙伴、自动化、插件、推送、外部 Agent 要说的话都排这一个队。
//! - [`args`]：七个输出的参数（上下限、缺省值、检查），各出口共用（目录里的说明和 Schema 在 `crate::catalog::output`）。
//! - [`game_chat`]：“发到游戏聊天”的入口（以前的 `send_to_game`，ADR 041）和本体的按键发法。
//! - [`method`]：入口和方法（ADR 061）：方法登记成“入口 + 游戏 + 场景”，三个入口（`game_chat.send`、`game_chat.read`、
//!   `game_voice.say`）共用。
//! - [`settings`]：输出的设置 `output.*`（回答方式、弹幕的样子、悬浮窗；ADR 061 第 5 期从 `assistant.*` 挪过来）。
//! - [`recent`]：最近的输出（ADR 073 `output.recent` 的底座）：说一句、弹幕、一行字、卡片，和被合并 / 打断 / 过期丢掉的，
//!   带来源、摘要、时间、结果，内存里的环形缓冲。
//! - [`card`]：卡片落进会话的纯逻辑（同一个 `key` 原地更新、带提醒的挪到最后、她忙时排着；以前在 `kotone-agent/src/push.rs`）。

pub mod args;
pub mod card;
pub mod game_chat;
pub mod method;
pub mod queue;
pub mod recent;
pub mod settings;

/// 回答方式（界面上叫“回答方式”）：语音、弹幕，或两者。地基的输出用它，提醒、她的回答、自动化的提醒程序也用它。
/// 以前在 `reminders`（ADR 067 第 1 期提醒搬进 `kotone-script`，它是输出的东西，留在地基）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryKind {
    Voice,
    Danmaku,
}

pub use queue::{
    merge_texts, Dropped, Event, Finish, Offer, Recent, RecentWhat, Refused, SpeechQueue,
    SpeechQueueConfig, Ticket, Who, DEFAULT_EXPIRES, DEFAULT_URGENCY, MAX_URGENCY,
};
pub use recent::{OutputKind, OutputStatus, RecentOutput, RecentOutputs, SharedOutputs};
