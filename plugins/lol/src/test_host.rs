//! 测试用的宿主和本机客户端（ADR 068 第 8a 期审查后：开局战绩、这局总结、今天的状态、选英雄的事件走真实流程的测试）：宿主记下
//! 报了什么、先后顺序，数据开关可以一个个关（第 4 步 8b-2 起推送删了，以前关的是推送开关）；`spawn` 真的跑（`tokio::spawn`）。
//! 本机客户端是本机的一个 HTTP 端口，按路径（带查询串）回固定的 JSON，没有的路径回 404。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::host::{BoxFuture, Host};
use serde_json::{json, Map, Value};

use crate::client::Lcu;

pub(crate) struct RecordingHost {
    /// 关着的数据开关（清单 `[[sources]]` 的 id，例如 `stats`）。
    off: Mutex<HashSet<String>>,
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
    /// 写过的状态表（什么时候、整份；第 4 步 8d-3）。
    pub(crate) states: Mutex<Vec<(std::time::Instant, Value)>>,
    /// 报过的数据源状态（数据开关、可不可用、原因；每次都记，不去重：去重是插件桥那一份做的）。
    pub(crate) sources: Mutex<Vec<(String, bool, Option<String>)>>,
    /// 关着的自带自动化（文件名；收尾小修 11f：宿主经插件桥告诉插件的）。
    pub(crate) automations_off: Mutex<HashSet<String>>,
}

/// 测试宿主的目录编号（同一个测试进程里各不相同）。
static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl RecordingHost {
    pub(crate) fn new(off: &[&str]) -> Arc<Self> {
        let n = NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Arc::new(Self {
            off: Mutex::new(off.iter().map(|s| s.to_string()).collect()),
            dir: std::env::temp_dir().join(format!(
                "kotone-lol-recording-host-{}-{n}",
                std::process::id()
            )),
            owns_dir: true,
            events: Mutex::default(),
            order: Mutex::default(),
            client_pid: Mutex::default(),
            states: Mutex::default(),
            sources: Mutex::default(),
            automations_off: Mutex::default(),
        })
    }

    /// 和 `other` 同一个插件目录的新宿主（重启 Kotone 以后：存下的卡片还在）。
    pub(crate) fn sharing(other: &RecordingHost, off: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            off: Mutex::new(off.iter().map(|s| s.to_string()).collect()),
            dir: other.dir.clone(),
            owns_dir: false,
            events: Mutex::default(),
            order: Mutex::default(),
            client_pid: Mutex::default(),
            states: Mutex::default(),
            sources: Mutex::default(),
            automations_off: Mutex::default(),
        })
    }

    pub(crate) fn events(&self) -> Vec<(String, Map<String, Value>)> {
        self.events.lock().unwrap().clone()
    }

    pub(crate) fn order(&self) -> Vec<String> {
        self.order.lock().unwrap().clone()
    }

    /// 关掉一个数据开关（测试中途关）。
    pub(crate) fn turn_off(&self, source: &str) {
        self.off.lock().unwrap().insert(source.to_string());
    }

    pub(crate) fn states(&self) -> Vec<(std::time::Instant, Value)> {
        self.states.lock().unwrap().clone()
    }

    /// 报过的“读客户端数据”不可用的原因（按先后）。
    pub(crate) fn client_unavailable(&self) -> Vec<String> {
        self.sources
            .lock()
            .unwrap()
            .iter()
            .filter(|(source, ok, _)| source == crate::SOURCE_CLIENT && !ok)
            .map(|(_, _, reason)| reason.clone().unwrap_or_default())
            .collect()
    }
}

impl Host for RecordingHost {
    fn enabled(&self) -> bool {
        true
    }
    fn source_enabled(&self, source: &str) -> bool {
        !self.off.lock().unwrap().contains(source)
    }
    fn automation_enabled(&self, name: &str) -> bool {
        !self.automations_off.lock().unwrap().contains(name)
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
    fn source_status(&self, source: &str, available: bool, reason: Option<&str>) {
        self.sources.lock().unwrap().push((
            source.to_string(),
            available,
            reason.map(str::to_string),
        ));
    }
    fn state_put(&self, value: Value) {
        self.states
            .lock()
            .unwrap()
            .push((std::time::Instant::now(), value));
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

/// 本机客户端：`routes` 是路径（带查询串）→ 回的 JSON（8d-3 起用 [`crate::testing::serve`]，那边按路径现算）。
pub(crate) async fn serve(routes: HashMap<String, Value>) -> Lcu {
    let base = crate::testing::serve(Arc::new(move |path: &str| routes.get(path).cloned())).await;
    Lcu::with_base(&base, "tok")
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
