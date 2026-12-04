//! 插件的日志（第 4 步 8d-1，ADR 068）：插件各处照旧写 `log::log("lol: …")`，写到哪由接上的那一层定——还在旧插件表里时
//! [`crate::legacy`] 接到 Kotone 的日志文件（以前直接调 `kotone_core::log`），上插件桥以后接到桥的 `log`。没接时（插件自己的测试）
//! 写到标准错误。不记玩家说的话、聊天的字（照各处原来的规矩）。

use std::sync::{Arc, RwLock};

type Sink = Arc<dyn Fn(&str) + Send + Sync>;

static SINK: RwLock<Option<Sink>> = RwLock::new(None);

/// 写一行日志。
pub fn log(message: &str) {
    let sink = SINK.read().unwrap_or_else(|e| e.into_inner()).clone();
    match sink {
        Some(sink) => sink(message),
        None => eprintln!("[kotone-plugin-lol] {message}"),
    }
}

/// 日志写到哪（后接上的为准）。插件桥那一层用这个。
pub fn set_sink(sink: impl Fn(&str) + Send + Sync + 'static) {
    *SINK.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(sink));
}

/// 还没接上时才接（已经接上的不覆盖）：旧插件表那一层（[`crate::legacy`]）用这个，免得盖掉插件桥接上的那一份。
/// 接上了返回 true。
pub fn set_sink_if_unset(sink: impl Fn(&str) + Send + Sync + 'static) -> bool {
    let mut slot = SINK.write().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return false;
    }
    *slot = Some(Arc::new(sink));
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    /// 接上以后写到接上的那里；已经接上时“没接才接”不覆盖（桥接上的不会被旧那一层盖掉），后接上的 `set_sink` 为准。
    /// 测试里不长留：最后换回写标准错误的那一份。
    #[test]
    fn lines_go_to_the_sink_and_the_first_one_stays() {
        static BRIDGE: Mutex<Vec<String>> = Mutex::new(Vec::new());
        static LEGACY: Mutex<Vec<String>> = Mutex::new(Vec::new());
        *super::SINK.write().unwrap() = None;
        super::set_sink(|m| BRIDGE.lock().unwrap().push(m.to_string()));
        assert!(!super::set_sink_if_unset(|m| LEGACY
            .lock()
            .unwrap()
            .push(m.to_string())));
        super::log("lol: 测试一行");
        assert!(BRIDGE.lock().unwrap().iter().any(|m| m == "lol: 测试一行"));
        assert!(!LEGACY.lock().unwrap().iter().any(|m| m == "lol: 测试一行"));

        // 没接时“没接才接”接得上
        *super::SINK.write().unwrap() = None;
        assert!(super::set_sink_if_unset(|m| LEGACY
            .lock()
            .unwrap()
            .push(m.to_string())));
        super::log("lol: 第二行");
        assert!(LEGACY.lock().unwrap().iter().any(|m| m == "lol: 第二行"));
        assert!(!BRIDGE.lock().unwrap().iter().any(|m| m == "lol: 第二行"));
        *super::SINK.write().unwrap() = None;
    }
}
