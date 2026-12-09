//! 伙伴（桌面伙伴）：想、聊、自己决定做什么（见 docs/what-is-kotone.md）。

pub mod agent;
pub mod assistant;
pub mod browser;
pub mod call;
#[allow(clippy::module_inception)]
pub mod companion;
pub mod fillers;
pub mod follow_up;
pub(crate) mod game_notes;
pub mod host_tools;
pub mod key_request;
pub mod match_log;
pub mod roles;
pub mod speech_screen;
pub mod user_question;
pub mod voice_ask;
pub mod voice_reply;
pub mod web_tools;
pub mod workspace_cmd;
