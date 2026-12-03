//! 插件的日志：经桥写进 Kotone 给这个插件的日志（`kotone_plugin` 的 `notifications/message`）。播放器的解码线程、下载任务不拿着
//! 桥，在这里登记一次（[`install`]，插件连上宿主时），之后哪里都能 [`log`]。没登记（冒烟、单元测试）就写到标准错误。
//! 登录凭据（`MUSIC_U`）永远不写进日志。

use std::sync::{Mutex, OnceLock};

use kotone_plugin::sdk::{Bridge, LogLevel};

type Sink = (tokio::runtime::Handle, Bridge);

fn sink() -> &'static Mutex<Option<Sink>> {
    static SINK: OnceLock<Mutex<Option<Sink>>> = OnceLock::new();
    SINK.get_or_init(|| Mutex::new(None))
}

/// 以后的日志经这座桥写（在 tokio 运行时里调：记下当前运行时，别的线程上的日志也交给它发）。
pub fn install(bridge: &Bridge) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        *sink().lock().unwrap_or_else(|p| p.into_inner()) = Some((handle, bridge.clone()));
    }
}

/// 记一句（`music: …`）。
pub fn log(message: &str) {
    let installed = sink().lock().unwrap_or_else(|p| p.into_inner()).clone();
    match installed {
        Some((handle, bridge)) if !bridge.is_closed() => {
            let message = message.to_string();
            handle.spawn(async move { bridge.log(LogLevel::Info, message).await });
        }
        _ => eprintln!("{message}"),
    }
}
