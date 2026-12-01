//! 插件：某个游戏或某件事的工具、事件、界面（见 docs/what-is-kotone.md）。

pub mod app_proxy;
pub mod game_library;
pub mod gate;
pub mod host;
pub mod mcp_servers_cmd;
pub mod plugin_apps;
#[allow(clippy::module_inception)]
pub mod plugins;
pub mod plugins_cmd;
pub mod remote_plugins;
