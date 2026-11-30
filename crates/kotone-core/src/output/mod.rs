//! 地基的输出（ADR 061）：纯逻辑的那一半。桌面那一半在 `apps/desktop/src-tauri/src/foundation/output/`。
//!
//! - [`queue`]：全 Kotone 只有一个说话队列 [`SpeechQueue`]——伙伴、自动化、插件、推送、外部 Agent 要说的话都排这一个队。

pub mod queue;

pub use queue::{
    merge_texts, Dropped, Event, Offer, Recent, RecentWhat, Refused, SpeechQueue,
    SpeechQueueConfig, Ticket, Who, DEFAULT_EXPIRES, DEFAULT_URGENCY, MAX_URGENCY,
};
