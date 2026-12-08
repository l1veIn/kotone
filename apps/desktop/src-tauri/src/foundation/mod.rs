//! 地基：事件总线、输出（含覆盖层 `overlay`，ADR 074）、听和看、电脑操作、停下、权限（见 docs/what-is-kotone.md）。

pub mod attention;
pub mod bus;
pub mod catalog;
pub mod compatibility;
pub mod computer;
pub mod config_cmd;
pub mod connections_cmd;
pub mod diagnostics;
pub mod diagnostics_cmd;
#[cfg(test)]
mod exits_snapshot;
pub mod game_chat;
pub mod hearing;
pub mod host_tools;
pub mod hotkey;
pub mod hotkey_bind;
pub mod hotkey_gate;
pub mod hotkey_run;
pub mod hotkey_table_cmd;
pub mod llm;
pub mod model_catalog;
pub mod models_cmd;
pub mod ocr_engines;
pub mod ocr_queue;
pub mod output;
pub mod overlay;
pub mod permissions_cmd;
#[cfg(test)]
mod permissions_snapshot;
pub mod radial_menu;
pub mod screen;
pub mod session;
pub mod settings_cmd;
pub mod speech_cmd;
pub mod speech_models;
pub mod stop;
pub mod tts_online;
pub mod usage;
pub mod voice_timing;
