//! 一份目录（ADR 057、058）：事件目录（[`events`]，每种事件的类型、主版本、Schema、来源、给不给外部 Agent、能不能
//! 触发自动化）和调用方（[`caller`]）。ADR 058 的能力目录建在它们旁边。

pub mod caller;
pub mod events;

pub use caller::{Author, Caller, HOTKEY_AUTOMATION, TOOL_SERVICE};
pub use events::{
    generic_events, kotone_events, CatalogEntry, EventCatalog, EventInfo, EventSpec, FIRST_VERSION,
    GENERIC_ADAPTER, GENERIC_SCOPE, KOTONE_ADAPTER, UNTRUSTED_NOTE,
};
