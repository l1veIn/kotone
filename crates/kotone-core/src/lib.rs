//! kotone-core：域模型 + ports + 状态机 + 事件 + 配置/profile/eval/log。
//!
//! 依赖纪律：只允许 serde/serde_json/tokio/dirs 等轻依赖；
//! 不得依赖 cpal / windows / tauri / 任何 STT 引擎 SDK（见 docs/adr/001）。
//!
//! 模块即端口边界：
//! - `bus` / `catalog`：一条事件总线和事件目录、调用方（ADR 057）
//! - `state`：共享世界状态表（ADR 075：按命名空间隔离的内存快照，不上总线；字段说明；`on.when` 只读条件求值器的接口）
//! - `inject`：Injector/FocusBackend/SendOps 端口 + 发送时序编排（send_sequence）
//! - `output`（地基的输出，ADR 061：说话队列、发到游戏聊天的入口 `output::game_chat`、方法登记 `output::method`）/ `input_lock`：一把输入锁（实例由宿主建）
//! - `overlay`：覆盖层（ADR 074：图层、坐标空间、避让区、摆位、TTL 和限流）
//! - `hotkey`：HotkeySource 端口 + 键名解析/匹配状态机（纯逻辑）
//! - `hotkey_bindings`：热键表怎么存（`hotkeys.bindings`）、从旧字段造、旧字段照表写回（ADR 040 D8）
//! - `hotkey_commands`：命令（能绑热键的一件事，本体的和插件 `[[commands]]` 的同一个结构，ADR 040 D1）
//! - `hotkey_table`：全部热键、Esc 和游戏配置里的键列成一张表，冲突只在这里查（ADR 040 D6）
//! - `postprocess`：TextProcessor/ProcessorFactory 端口 + 注册表 + 有序 pipeline runner
//! - `tools`：外部工具服务的窗口观察/捕获/实例发现端口（实现由平台层注入）
//! - `settings`/`profile`/`log`：配置 schema 与存储（唯一写入口）、游戏 profile、文件日志
//! - `config`：配置目录（ADR 073：字段定义、三个命名空间的注册表、地基设置的说明表、只存非默认、变更历史）
//! - `stop`：“停下”的七件事和先后（ADR 062；每一件怎么停由宿主给）
//! - `clock`/`wav`/`stt_ids`：时间和 id、wav 编解码、识别引擎 id 的别名（设置和识别记录也用）
//!
//! 听（麦克风端口、识别端口和注册表、VAD、编排器、评测、本地模型加载）在 `kotone-stt::hearing`（ADR 056）。
//! 自动化（库、调度、执行记录、触发、提醒）在 `kotone-script`（ADR 067 第 1 期搬走；这里不依赖它）。

pub mod agent;
pub mod assistant;
pub mod bus;
pub mod cancel;
pub mod catalog;
pub mod clock;
pub mod computer;
pub mod config;
pub mod connection;
pub mod games;
pub mod history;
pub mod hotkey;
pub mod hotkey_bindings;
pub mod hotkey_commands;
pub mod hotkey_custom;
pub mod hotkey_hold;
pub mod hotkey_options;
pub mod hotkey_table;
pub mod hotwords;
pub mod inject;
pub mod input_lock;
pub mod known_games;
pub mod listen_once;
pub mod log;
pub mod model_catalog;
pub mod model_secrets;
pub mod ocr;
pub mod output;
pub mod overlay;
pub mod permissions;
pub mod postprocess;
pub mod process_log;
pub mod profile;
pub mod settings;
pub mod speech;
pub mod state;
pub mod stop;
pub mod stt_ids;
pub mod tools;
pub mod upgrade;
pub mod usage;
pub mod voice_vendor;
pub mod wav;
