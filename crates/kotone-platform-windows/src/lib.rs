//! kotone-platform-windows：Windows 平台适配器。
//!
//! - `audio`：cpal 生产音频采集（CpalBackend，实现 core 的 AudioBackend 端口）
//! - `virtual_cable`：VB-CABLE 的设备名判断和“收音用哪个录音设备”（跟随系统默认时不收 CABLE Output）
//! - `default_order`：Windows 记的录音设备当默认的先后（找“上一个默认”）；`registry`：只读注册表
//! - `echo_cancel`：通话用的回声消除麦克风（扬声器回采作参考 + sonora AEC3，ADR 033）
//! - `inject`：raw windows crate 直调 Win32 SendInput（按键鼠标原语、WinFocusBackend、发到游戏聊天要的剪贴板 / 挡键窗口 / 控制台通道 `WindowsKeyPorts`），
//!   非 Windows 编译时提供保持可编译的兜底实现（运行时明确报错）
//! - `elevation`：UIPI 提权检测与管理员重启（TokenElevation / ShellExecuteExW runas）
//! - `fullscreen`：独占全屏 Direct3D 状态探测（悬浮窗兼容性提醒）
//! - `fs_publish`：原子不覆盖的文件发布（CLI 导出产物用）
//! - `job`：Job Object（子进程连同它启动的进程一起管，Kotone 退出时一起结束；`kotone-exec`、`kotone-mcp` 共用）
//! - `unelevated`：Kotone 打开的东西一律用普通权限运行（ADR 044 D2）：本体唯一的启动入口
//! - `game_window`：游戏场景的窗口操作（切前台、请求关闭、打开程序）
//! - `window_tools`：工具服务的窗口观察与 GDI 前台可见客户区捕获（实现 core 的 tools 端口）
//! - `tool_host`：工具服务实例发现的会话/进程身份与私有文件 DACL
//! - `app_audio`：只录某一个程序的声音（进程回环录音，ADR 021）
//! - `hotkey_ll`：WH_KEYBOARD_LL + WH_MOUSE_LL 低级键鼠钩子热键源
//!   （实现 core 的 HotkeySource 端口）

pub mod app_audio;
pub mod audio;
pub mod autostart;
#[cfg(windows)]
pub mod console_chat;
pub mod default_order;
pub mod detached;
pub mod echo_cancel;
pub mod elevation;
pub mod fs_publish;
pub mod fullscreen;
pub mod game_icon;
pub mod game_window;
pub mod games;
#[cfg(windows)]
pub mod hotkey_ll;
pub mod inject;
#[cfg(windows)]
pub mod input_gate;
#[cfg(windows)]
pub mod job;
pub mod keyboard;
pub mod output_volume;
pub mod playback;
pub mod process_cmdline;
#[cfg(windows)]
mod registry;
pub mod speech;
pub mod tool_host;
#[cfg(windows)]
pub mod unelevated;
pub mod virtual_cable;
pub mod wav_audio;
pub mod window_tools;
