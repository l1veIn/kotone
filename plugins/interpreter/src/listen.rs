//! 听（ADR 071 第 1 期“两类工具”）：经地基的“听”（插件桥的 `kotone/listen.start`）听某几个程序的声音、玩家的麦克风，收下一句
//! 一句的原文，攒着等读。
//!
//! - **开始**（`interpreter.speaker.start` / `interpreter.mic.start`）：请宿主开一路（宿主放行：只给 Kotone 自己带的插件、只在工具
//!   调用里、而且是外壳标了这一路副作用的这两个工具里，清单声明了扬声器 / 麦克风、插件开着、权限表“只读”让）。录音、切句、
//!   识别、麦克风让着呼叫和说话键、要听的程序都退出了收掉这一路、悬浮窗上写明谁在听都是地基的事。
//! - **收**（`on_heard`）：每一句进这一路的队列（最多 [`MAX_UNREAD`] 句，再多丢最早的、记着丢了几句），叫醒在等的读，发事件
//!   `interpreter.heard`（原文是别人 / 玩家说的话：清单里标不可信，不给外部 Agent）。
//! - **读**（`*.read`）：长轮询——有没读的马上全给；没有就等（`waitMs`，默认 [`DEFAULT_WAIT_MS`]，最多 [`MAX_WAIT_MS`]），一有新句子
//!   就返回。这一路被宿主停了（本地语音识别停了、识别起不来）读到 `ended`，读完这一路就没了。
//! - **停**（`interpreter.stop`）：请宿主停（录音马上停，不留）；没写 `session` 就停开着的全部（自动化“游戏关了就停同传”用）。
//!   插件停了、崩了、被关了，宿主把开着的全停掉。
//! - **没人用不一直开着**：一路过 [`IDLE_STOP`] 没人读就自己停（她的后台的事结束了、忘了停），每 [`IDLE_CHECK`] 看一次，
//!   没开着的一路都没有时不看。
//! - **状态表**（ADR 075）：在听什么（[`Listening::snapshot`]，`interpreter.status` 回的也是它）开、停、宿主停了时写一次。

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kotone_plugin::bridge::{Heard, ListenEnded, ListenSource, ListenStartParams};
use kotone_plugin::sdk::Bridge;
use serde_json::{json, Map, Value};
use tokio::sync::Notify;

/// 读的时候没有新句子默认等多久。
pub const DEFAULT_WAIT_MS: u64 = 3_000;
/// 最多等多久（清单里 `waitMs` 的上限）。
pub const MAX_WAIT_MS: u64 = 10_000;
/// 一路最多攒几句没读的（再多丢最早的）。
pub const MAX_UNREAD: usize = 50;
/// 一路多久没人读就自己停。
pub const IDLE_STOP: Duration = Duration::from_secs(60);
/// 多久看一次有没有没人读的。
const IDLE_CHECK: Duration = Duration::from_secs(5);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 听到的一句。
#[derive(Debug, Clone)]
struct Line {
    text: String,
    language: Option<String>,
    app: Option<String>,
    at_ms: u64,
}

/// 开着的一路。
struct Session {
    source: ListenSource,
    apps: Vec<String>,
    language: Option<String>,
    recognizer: String,
    online: bool,
    unread: VecDeque<Line>,
    /// 读得太慢丢掉的句数（读的时候交出去、清零）。
    dropped: usize,
    /// 宿主停了这一路（原因）：读到它以后这一路就没了。
    ended: Option<String>,
    /// 最近一次有人读（开始也算）。
    last_read: Instant,
    /// 有新句子、停了时叫醒在等的读。
    wake: Arc<Notify>,
}

/// 这个插件开着的几路。
pub struct Listening {
    sessions: Mutex<BTreeMap<String, Session>>,
    idle: Duration,
    /// 看有没有没人读的那个循环在不在跑（有开着的一路才跑）。
    watching: Mutex<bool>,
}

fn source_name(source: ListenSource) -> &'static str {
    match source {
        ListenSource::Speaker => "speaker",
        ListenSource::Mic => "mic",
    }
}

/// 开始 / 读的参数里的字符串（去掉两头空白；空的当没写）。
fn text_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl Listening {
    pub fn new(idle: Duration) -> Arc<Self> {
        Arc::new(Self {
            sessions: Mutex::new(BTreeMap::new()),
            idle,
            watching: Mutex::new(false),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Session>> {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 在听什么（状态表里的那一份，`interpreter.status` 回的也是它）：还在听的几路（宿主停了、还没读走的不算）。
    pub fn snapshot(&self) -> Value {
        let sessions = self.lock();
        let list: Vec<Value> = sessions
            .iter()
            .filter(|(_, s)| s.ended.is_none())
            .map(|(id, s)| {
                let mut entry = json!({
                    "session": id,
                    "source": source_name(s.source),
                    "apps": s.apps,
                    "recognizer": s.recognizer,
                    "online": s.online,
                });
                if let Some(language) = &s.language {
                    entry["language"] = json!(language);
                }
                entry
            })
            .collect();
        let mic = list.iter().any(|s| s["source"] == "mic");
        json!({"sessions": list, "listeningToMic": mic})
    }

    /// 写一次状态表（写不进去不影响听）。
    async fn publish(&self, bridge: &Bridge) {
        let _ = bridge.state_patch(self.snapshot()).await;
    }

    /// `interpreter.speaker.start` / `interpreter.mic.start`。
    pub async fn start(
        self: &Arc<Self>,
        bridge: &Bridge,
        source: ListenSource,
        args: &Value,
    ) -> Result<Value, String> {
        let apps: Vec<String> = match source {
            ListenSource::Speaker => args
                .get("apps")
                .and_then(Value::as_array)
                .map(|apps| {
                    apps.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            ListenSource::Mic => Vec::new(),
        };
        let language = text_arg(args, "language");
        let started = bridge
            .listen_start(ListenStartParams {
                source,
                apps,
                language: language.clone(),
            })
            .await
            .map_err(|e| format!("开不了：{}", e.message))?;
        self.lock().insert(
            started.session.clone(),
            Session {
                source,
                apps: started.apps.clone(),
                language: language.clone(),
                recognizer: started.recognizer.clone(),
                online: started.online,
                unread: VecDeque::new(),
                dropped: 0,
                ended: None,
                last_read: Instant::now(),
                wake: Arc::new(Notify::new()),
            },
        );
        self.publish(bridge).await;
        self.watch_idle(bridge.clone());
        let mut out = json!({
            "session": started.session,
            "source": source_name(source),
            "recognizer": started.recognizer,
            "online": started.online,
            "idleStopSec": self.idle.as_secs(),
        });
        if source == ListenSource::Speaker {
            out["apps"] = json!(started.apps);
            if !started.not_running.is_empty() {
                out["notRunning"] = json!(started.not_running);
            }
        }
        if started.online {
            out["note"] = json!(match source {
                ListenSource::Speaker => "识别用在线的：听到的每一句会发给它识别，每句计费",
                ListenSource::Mic => "识别用在线的：玩家说的每一句会发给它识别，每句计费",
            });
        }
        Ok(out)
    }

    /// `interpreter.speaker.read` / `interpreter.mic.read`：上次读以后听到的；没有就等（见模块说明）。
    pub async fn read(&self, source: ListenSource, args: &Value) -> Result<Value, String> {
        let id = text_arg(args, "session").ok_or("要写 session（开始时回的那个）")?;
        let wait = Duration::from_millis(
            args.get("waitMs")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_WAIT_MS)
                .min(MAX_WAIT_MS),
        );
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let wake = {
                let mut sessions = self.lock();
                let session = sessions.get_mut(&id).ok_or_else(|| {
                    format!("没有 {id} 这一路（停了、没开过，或者很久没人读自己停了）")
                })?;
                if session.source != source {
                    let (tool, other) = match session.source {
                        ListenSource::Speaker => (crate::TOOL_SPEAKER_READ, "程序的声音"),
                        ListenSource::Mic => (crate::TOOL_MIC_READ, "麦克风"),
                    };
                    return Err(format!("{id} 听的是{other}：用 {tool} 读"));
                }
                session.last_read = Instant::now();
                let due = tokio::time::Instant::now() >= deadline;
                if !session.unread.is_empty() || session.ended.is_some() || due {
                    let lines: Vec<Value> = session
                        .unread
                        .drain(..)
                        .map(|l| {
                            let mut line = json!({"text": l.text, "atMs": l.at_ms});
                            if let Some(language) = l.language {
                                line["language"] = json!(language);
                            }
                            if let Some(app) = l.app {
                                line["app"] = json!(app);
                            }
                            line
                        })
                        .collect();
                    let mut out = json!({"session": id, "lines": lines});
                    if session.dropped > 0 {
                        out["dropped"] = json!(std::mem::take(&mut session.dropped));
                    }
                    if let Some(reason) = session.ended.clone() {
                        out["ended"] = json!(reason);
                        sessions.remove(&id);
                    }
                    return Ok(out);
                }
                session.wake.clone()
            };
            // 没有新句子：等一句（或者停了），最多等到时候
            let _ = tokio::time::timeout_at(deadline, wake.notified()).await;
        }
    }

    /// `interpreter.stop`。
    pub async fn stop(&self, bridge: &Bridge, args: &Value) -> Result<Value, String> {
        let removed: Vec<(String, Session)> = match text_arg(args, "session") {
            Some(id) => {
                let Some(session) = self.lock().remove(&id) else {
                    return Err(format!("没有 {id} 这一路（停了、没开过）"));
                };
                vec![(id, session)]
            }
            // 没写：开着的全停（没有开着的也不算错）
            None => std::mem::take(&mut *self.lock()).into_iter().collect(),
        };
        let mut stopped = Vec::new();
        for (id, session) in removed {
            session.wake.notify_waiters();
            if session.ended.is_none() {
                // 宿主那边已经没有这一路（刚好被宿主停了）也算停了
                let _ = bridge.listen_stop(&id).await;
            }
            stopped.push(id);
        }
        self.publish(bridge).await;
        Ok(match stopped.as_slice() {
            [one] if args.get("session").is_some() => json!({"stopped": one}),
            _ => json!({"stopped": stopped}),
        })
    }

    /// 在听的程序（听程序的几路，去重）：旧的同传页面“正在听”、`interpreter.show` 没写程序时照它补（6a 过渡：她当
    /// 同传的后台任务要是用了新工具，旧页面也不显示错）。
    pub fn speaker_apps(&self) -> Vec<String> {
        let sessions = self.lock();
        let mut apps: Vec<String> = Vec::new();
        for s in sessions
            .values()
            .filter(|s| s.ended.is_none() && s.source == ListenSource::Speaker)
        {
            for app in &s.apps {
                if !apps.iter().any(|a| a.eq_ignore_ascii_case(app)) {
                    apps.push(app.clone());
                }
            }
        }
        apps
    }

    /// 宿主交来的一句（`on_heard`）：进队列、叫醒在等的读、发事件。停了的那一路（插件刚停、宿主还没停下）的不收。
    pub async fn heard(&self, bridge: &Bridge, heard: Heard) {
        let source = {
            let mut sessions = self.lock();
            let Some(session) = sessions.get_mut(&heard.session) else {
                return;
            };
            if session.ended.is_some() {
                return;
            }
            if session.unread.len() >= MAX_UNREAD {
                session.unread.pop_front();
                session.dropped += 1;
            }
            session.unread.push_back(Line {
                text: heard.text.clone(),
                language: heard.language.clone(),
                app: heard.app.clone(),
                at_ms: if heard.at_ms > 0 {
                    heard.at_ms
                } else {
                    now_ms()
                },
            });
            session.wake.notify_one();
            session.source
        };
        let mut data = Map::new();
        data.insert("text".into(), json!(heard.text));
        data.insert("source".into(), json!(source_name(source)));
        data.insert("session".into(), json!(heard.session));
        if let Some(app) = heard.app {
            data.insert("app".into(), json!(app));
        }
        if let Some(language) = heard.language {
            data.insert("language".into(), json!(language));
        }
        let _ = bridge.emit(crate::EVENT_HEARD, Value::Object(data)).await;
    }

    /// 宿主停了一路（`on_listen_ended`）：记下原因（读的时候交出去），叫醒在等的读，写状态表。
    pub async fn ended(&self, bridge: &Bridge, ended: ListenEnded) {
        {
            let mut sessions = self.lock();
            let Some(session) = sessions.get_mut(&ended.session) else {
                return;
            };
            session.ended = Some(ended.reason);
            session.wake.notify_one();
        }
        self.publish(bridge).await;
    }

    /// 有开着的一路时，每 [`IDLE_CHECK`] 看一次有没有过了 `idle` 没人读的：停掉。没有开着的了就不看了。
    fn watch_idle(self: &Arc<Self>, bridge: Bridge) {
        {
            let mut watching = self.watching.lock().unwrap_or_else(|p| p.into_inner());
            if *watching {
                return;
            }
            *watching = true;
        }
        let this = self.clone();
        let every = IDLE_CHECK.min(self.idle);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let (idle, empty) = {
                    let mut sessions = this.lock();
                    let idle: Vec<String> = sessions
                        .iter()
                        .filter(|(_, s)| s.last_read.elapsed() >= this.idle)
                        .map(|(id, _)| id.clone())
                        .collect();
                    let idle: Vec<(String, bool)> = idle
                        .into_iter()
                        .filter_map(|id| sessions.remove(&id).map(|s| (id, s.ended.is_none())))
                        .collect();
                    let empty = sessions.is_empty();
                    if empty {
                        *this.watching.lock().unwrap_or_else(|p| p.into_inner()) = false;
                    }
                    (idle, empty)
                };
                for (id, open) in &idle {
                    if *open {
                        let _ = bridge.listen_stop(id).await;
                    }
                }
                if !idle.is_empty() {
                    this.publish(&bridge).await;
                }
                if empty {
                    return;
                }
            }
        });
    }
}
