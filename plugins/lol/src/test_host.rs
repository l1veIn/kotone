//! 测试用的宿主和本机客户端（ADR 068 第 8a 期审查后：开局战绩、这局总结、今天的状态、选英雄的事件走真实流程的测试）：宿主记下
//! 报了什么、先后顺序，数据开关可以一个个关（第 4 步 8b-2 起推送删了，以前关的是推送开关）；`spawn` 真的跑（`tokio::spawn`）。
//! 本机客户端是本机的一个 HTTP 端口，按路径（带查询串）回固定的 JSON，没有的路径回 404。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::host::{BoxFuture, Host};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::client::Lcu;

pub(crate) struct RecordingHost {
    /// 关着的数据开关（清单 `[[sources]]` 的 id，例如 `stats`）。
    off: HashSet<String>,
    pub(crate) events: Mutex<Vec<(String, Map<String, Value>)>>,
    /// 先后：`event:<kind>`。
    pub(crate) order: Mutex<Vec<String>>,
    /// 插件自己的目录（卡片的快照存在这里）：每个宿主一个，用完删掉；[`RecordingHost::sharing`] 的和别的宿主同一个（像重启以后）。
    dir: std::path::PathBuf,
    /// 用完删不删目录（[`RecordingHost::sharing`] 的不删：目录是别人的）。
    owns_dir: bool,
    /// 假的客户端进程：设了时问 `LeagueClientUx.exe` 回这个 pid（走整轮 `tick` 的测试用；命令行不给，连的客户端由测试直接放进
    /// 插件的状态里，不会连到真客户端）。
    pub(crate) client_pid: Mutex<Option<u32>>,
}

/// 测试宿主的目录编号（同一个测试进程里各不相同）。
static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl RecordingHost {
    pub(crate) fn new(off: &[&str]) -> Arc<Self> {
        let n = NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Arc::new(Self {
            off: off.iter().map(|s| s.to_string()).collect(),
            dir: std::env::temp_dir().join(format!(
                "kotone-lol-recording-host-{}-{n}",
                std::process::id()
            )),
            owns_dir: true,
            events: Mutex::default(),
            order: Mutex::default(),
            client_pid: Mutex::default(),
        })
    }

    /// 和 `other` 同一个插件目录的新宿主（重启 Kotone 以后：存下的卡片还在）。
    pub(crate) fn sharing(other: &RecordingHost, off: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            off: off.iter().map(|s| s.to_string()).collect(),
            dir: other.dir.clone(),
            owns_dir: false,
            events: Mutex::default(),
            order: Mutex::default(),
            client_pid: Mutex::default(),
        })
    }

    pub(crate) fn events(&self) -> Vec<(String, Map<String, Value>)> {
        self.events.lock().unwrap().clone()
    }

    pub(crate) fn order(&self) -> Vec<String> {
        self.order.lock().unwrap().clone()
    }
}

impl Host for RecordingHost {
    fn enabled(&self) -> bool {
        true
    }
    fn source_enabled(&self, source: &str) -> bool {
        !self.off.contains(source)
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn data_dir(&self) -> std::path::PathBuf {
        self.dir.clone()
    }
    fn spawn(&self, task: BoxFuture<'static, ()>) {
        tokio::spawn(task);
    }
    fn process_ids(&self, exe: &str) -> Vec<u32> {
        match *self.client_pid.lock().unwrap() {
            Some(pid) if exe == crate::client::CLIENT_PROCESS => vec![pid],
            _ => Vec::new(),
        }
    }
    fn process_command_line(&self, _pid: u32) -> Option<String> {
        None
    }
    fn game_event(
        &self,
        _game: &str,
        kind: &str,
        _source: &str,
        data: Map<String, Value>,
        _game_time: Option<f64>,
    ) {
        self.order.lock().unwrap().push(format!("event:{kind}"));
        self.events.lock().unwrap().push((kind.to_string(), data));
    }
}

impl Drop for RecordingHost {
    fn drop(&mut self) {
        if self.owns_dir {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// 本机客户端：`routes` 是路径（带查询串）→ 回的 JSON。
pub(crate) async fn serve(routes: HashMap<String, Value>) -> Lcu {
    let routes = Arc::new(routes);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let (code, value) = match routes.get(&path) {
                    Some(v) => (200, v.clone()),
                    None => (404, json!({"message": "not found"})),
                };
                let data = value.to_string();
                let head = format!(
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(data.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    Lcu::with_base(&format!("http://127.0.0.1:{port}"), "tok")
}

/// 等到 `done` 成立（最多 5 秒）。
pub(crate) async fn until(done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("5 秒还没等到");
}
