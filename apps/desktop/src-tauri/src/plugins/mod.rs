//! 插件：某个游戏或某件事的工具、事件、界面（见 docs/what-is-kotone.md）。

pub mod cs2;
pub mod game_library;
pub mod game_voice;
pub mod gate;
pub mod genshin;
pub mod host;
pub mod interpreter;
pub mod lol;
pub mod music;
pub(crate) mod old_data;
#[allow(clippy::module_inception)]
pub mod plugins;
pub mod plugins_cmd;
pub mod voice_input;
