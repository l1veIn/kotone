//! 一份目录（ADR 057、058）：事件目录（[`events`]，每种事件的类型、主版本、Schema、来源、给不给外部 Agent、能不能
//! 触发自动化）、能力目录（[`capability`]，每个能力的名字、参数、影响分级、给哪几个出口、谁实现）、“现在的状态”
//! （[`state`]，`kotone.state`；ADR 075 起它读共享世界状态表，同一个文件里还有读这张表的 `state.get` / `state.schema`）和调用方
//! （[`caller`]）。用 MCP 工具的样子登记的工具和它们的结果在 [`tool`]（ADR 068 收尾从老插件契约搬来）。

pub mod caller;
pub mod capability;
pub mod events;
pub mod host;
pub mod output;
pub mod state;
pub mod tool;

pub use caller::{
    connection_id, Author, Caller, HOTKEY_AUTOMATION, TOOL_SERVICE, UNKNOWN_EXTERNAL_AGENT,
};
pub use capability::{
    effect_of, program_may_call, program_refusal, Block, Capability, CapabilityCatalog, Effect,
    Exit, Exits, ProgramRefusal, Route, Timeout, EFFECT_OF, GAME_LIBRARY,
};
pub use events::{
    generic_events, kotone_events, CatalogEntry, EventCatalog, EventInfo, EventSpec, FIRST_VERSION,
    GENERIC_ADAPTER, GENERIC_SCOPE, KOTONE_ADAPTER, RETIRED_GAME_EVENTS, UNTRUSTED_NOTE,
};
