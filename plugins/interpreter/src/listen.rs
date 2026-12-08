//! 听（事件驱动 + 分块滑动窗口）：经地基的“听”（插件桥的 `kotone/listen.start`）听某几个程序的声音、玩家的麦克风，
//! 每听到一句直接发事件 `interpreter.heard`（附带分块滑动窗口双语历史 `history` 和最近原话 `recent`），由自动化翻译、
//! 输出并调 `interpreter.record` 记入双语字幕与滑动窗口。

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use kotone_plugin::bridge::{Heard, ListenEnded, ListenSource, ListenStartParams};
use kotone_plugin::sdk::Bridge;
use serde_json::{json, Map, Value};

use crate::prefs::{split_apps, MAX_APPS};

/// 分块滑动窗口上限（满时截断保留最近 [`HISTORY_KEEP`] 对）。
pub const HISTORY_MAX: usize = 20;
/// 截断后保留的最近双语字幕对数。
pub const HISTORY_KEEP: usize = 5;
/// 首页上显示最近几句。
pub const RECENT: usize = 30;
/// `heard` 事件里附带的最近原话条数上限。
const RECENT_ORIG_MAX: usize = 5;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 一对双语字幕（写入滑动窗口历史）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BilingualPair {
    pub orig: String,
    pub trans: String,
}

/// 最近听到的一句（首页展示，翻好后由 `interpreter.record` 回填 `trans`）。
#[derive(Debug, Clone)]
struct RecentLine {
    orig: String,
    trans: Option<String>,
    source: ListenSource,
    app: Option<String>,
    language: Option<String>,
    at_ms: u64,
}

/// 开着的一路。
struct Session {
    source: ListenSource,
    apps: Vec<String>,
    language: Option<String>,
    recognizer: String,
    online: bool,
    history: Vec<BilingualPair>,
    recent_orig: VecDeque<String>,
}

/// 这个插件开着的几路与最近双语字幕。
pub struct Listening {
    sessions: Mutex<BTreeMap<String, Session>>,
    recent: Mutex<VecDeque<RecentLine>>,
    detected_teammate_language: Mutex<Option<String>>,
}

fn source_name(source: ListenSource) -> &'static str {
    match source {
        ListenSource::Speaker => "speaker",
        ListenSource::Mic => "mic",
    }
}

fn parse_source(s: &str) -> Result<ListenSource, String> {
    match s {
        "speaker" => Ok(ListenSource::Speaker),
        "mic" => Ok(ListenSource::Mic),
        other => Err(format!("source 只能是 speaker 或 mic，收到 {other}")),
    }
}

fn text_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 判断识别到的语种码（如 `en`、`zh-CN`、`ja`）是否与用户设置的目标语言（如 `中文`、`英语`、`日语`）一致。
fn language_matches_target(lang: &str, target: &str) -> bool {
    let lang = lang.trim();
    let target = target.trim();
    if lang.is_empty() || target.is_empty() {
        return false;
    }
    if lang.eq_ignore_ascii_case(target) {
        return true;
    }
    let code = lang
        .split(['-', '_'])
        .next()
        .unwrap_or(lang)
        .to_ascii_lowercase();
    let target_lower = target.to_ascii_lowercase();
    match code.as_str() {
        "zh" | "cmn" | "yue" => {
            matches!(
                target_lower.as_str(),
                "中文" | "汉语" | "国语" | "普通话" | "chinese" | "zh"
            )
        }
        "en" => matches!(target_lower.as_str(), "英语" | "英文" | "english" | "en"),
        "ja" | "jp" => matches!(target_lower.as_str(), "日语" | "日文" | "japanese" | "ja"),
        "ko" | "kr" => matches!(target_lower.as_str(), "韩语" | "韩文" | "korean" | "ko"),
        "ru" => matches!(target_lower.as_str(), "俄语" | "俄文" | "russian" | "ru"),
        "fr" => matches!(target_lower.as_str(), "法语" | "法文" | "french" | "fr"),
        "de" => matches!(target_lower.as_str(), "德语" | "德文" | "german" | "de"),
        "es" => matches!(
            target_lower.as_str(),
            "西班牙语" | "西语" | "spanish" | "es"
        ),
        _ => false,
    }
}

fn game_library_process_names(lib: &Value) -> Vec<String> {
    let game_id = lib
        .get("foreground")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            lib.get("running")
                .and_then(Value::as_array)
                .and_then(|arr| arr.iter().find_map(Value::as_str))
                .filter(|s| !s.is_empty())
        });
    let Some(game_id) = game_id else {
        return Vec::new();
    };
    let Some(known) = lib.get("known").and_then(Value::as_array) else {
        return Vec::new();
    };
    let Some(entry) = known
        .iter()
        .find(|g| g.get("id").and_then(Value::as_str) == Some(game_id))
    else {
        return Vec::new();
    };
    entry
        .get("processNames")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(MAX_APPS)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl Default for Listening {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(BTreeMap::new()),
            recent: Mutex::new(VecDeque::new()),
            detected_teammate_language: Mutex::new(None),
        }
    }
}

impl Listening {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Session>> {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn detected_language(&self) -> Option<String> {
        self.detected_teammate_language
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// 正在听哪几路（不含偏好设置）。
    pub fn snapshot(&self) -> Value {
        let sessions = self.lock();
        let list: Vec<Value> = sessions
            .iter()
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

    /// 完整状态（包含 `prefs` 和 `detectedTeammateLanguage`，与 `[state]` schema 和 `interpreter.status` 一致）。
    pub async fn full_state(&self, bridge: &Bridge) -> Value {
        let mut out = self.snapshot();
        out["prefs"] = crate::prefs(bridge).await.to_json();
        out["detectedTeammateLanguage"] = match self.detected_language() {
            Some(lang) => json!(lang),
            None => Value::Null,
        };
        out
    }

    /// 最近听到的几句（首页用），新的在后：`[{text, orig, trans?, source, app?, language?, atMs}]`。
    pub fn recent(&self) -> Vec<Value> {
        self.recent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|l| {
                let mut line = json!({
                    "text": l.orig,
                    "orig": l.orig,
                    "source": source_name(l.source),
                    "atMs": l.at_ms,
                });
                if let Some(trans) = &l.trans {
                    line["trans"] = json!(trans);
                }
                if let Some(language) = &l.language {
                    line["language"] = json!(language);
                }
                if let Some(app) = &l.app {
                    line["app"] = json!(app);
                }
                line
            })
            .collect()
    }

    /// 写一次状态表（写不进去不影响听）。
    pub async fn publish(&self, bridge: &Bridge) {
        let state = self.full_state(bridge).await;
        let _ = bridge.state_put(state).await;
    }

    /// `interpreter.speaker.start` / `interpreter.mic.start`。
    pub async fn start(
        self: &Arc<Self>,
        bridge: &Bridge,
        source: ListenSource,
        args: &Value,
    ) -> Result<Value, String> {
        let apps: Vec<String> = match source {
            ListenSource::Speaker => {
                let mut list: Vec<String> = args
                    .get("apps")
                    .and_then(Value::as_array)
                    .map(|apps| {
                        apps.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .take(MAX_APPS)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if list.is_empty() {
                    let prefs = crate::prefs(bridge).await;
                    list = split_apps(&prefs.app);
                }
                if list.is_empty() {
                    if let Ok(lib) = bridge.state_get("game-library").await {
                        list = game_library_process_names(&lib);
                    }
                }
                if list.is_empty() {
                    return Err("没有指定要听的程序，当前也没有在运行的游戏".to_string());
                }
                list
            }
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
                history: Vec::new(),
                recent_orig: VecDeque::new(),
            },
        );
        self.publish(bridge).await;
        let mut out = json!({
            "session": started.session,
            "source": source_name(source),
            "recognizer": started.recognizer,
            "online": started.online,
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

    /// `interpreter.record`：自动化翻好一句后写入双语字幕并推进分块滑动窗口。
    pub fn record(&self, _bridge: &Bridge, args: &Value) -> Result<Value, String> {
        let orig = text_arg(args, "orig").ok_or("要写 orig（原话）")?;
        let trans = text_arg(args, "trans").ok_or("要写 trans（译文）")?;
        let source_str = text_arg(args, "source").ok_or("要写 source（speaker 或 mic）")?;
        let source = parse_source(&source_str)?;
        let session_id = text_arg(args, "session");
        let app = text_arg(args, "app");
        let language = text_arg(args, "language");
        let at_ms = args
            .get("atMs")
            .and_then(Value::as_u64)
            .unwrap_or_else(now_ms);

        {
            let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(found) = recent
                .iter_mut()
                .rev()
                .find(|r| r.source == source && r.orig == orig && r.trans.is_none())
            {
                found.trans = Some(trans.clone());
                if found.app.is_none() {
                    found.app = app.clone();
                }
                if found.language.is_none() {
                    found.language = language.clone();
                }
            } else {
                if recent.len() >= RECENT {
                    recent.pop_front();
                }
                recent.push_back(RecentLine {
                    orig: orig.clone(),
                    trans: Some(trans.clone()),
                    source,
                    app,
                    language,
                    at_ms,
                });
            }
        }

        let (history_len, truncated) = {
            let mut sessions = self.lock();
            let target_session = match session_id {
                Some(id) => sessions.get_mut(&id),
                None => sessions.values_mut().rev().find(|s| s.source == source),
            };
            if let Some(session) = target_session {
                session.history.push(BilingualPair { orig, trans });
                let truncated = if session.history.len() >= HISTORY_MAX {
                    let drain_count = session.history.len() - HISTORY_KEEP;
                    session.history.drain(..drain_count);
                    true
                } else {
                    false
                };
                (session.history.len(), truncated)
            } else {
                (0, false)
            }
        };

        Ok(json!({
            "recorded": true,
            "historyLen": history_len,
            "truncated": truncated,
        }))
    }

    /// `interpreter.stop`：立即移除会话、停录音、写状态并发 `interpreter.stopped`。
    pub async fn stop(&self, bridge: &Bridge, args: &Value) -> Result<Value, String> {
        let removed: Vec<(String, ListenSource, Vec<String>)> = {
            let mut sessions = self.lock();
            match text_arg(args, "session") {
                Some(id) => {
                    let Some(session) = sessions.remove(&id) else {
                        return Err(format!("没有 {id} 这一路（停了、没开过）"));
                    };
                    vec![(id, session.source, session.apps)]
                }
                None => std::mem::take(&mut *sessions)
                    .into_iter()
                    .map(|(id, s)| (id, s.source, s.apps))
                    .collect(),
            }
        };
        let mut stopped = Vec::new();
        for (id, source, apps) in &removed {
            let _ = bridge.listen_stop(id).await;
            stopped.push(id.clone());
            emit_stopped(bridge, id, *source, "stopped", apps).await;
        }
        self.publish(bridge).await;
        Ok(match stopped.as_slice() {
            [one] if args.get("session").is_some() => json!({"stopped": one}),
            _ => json!({"stopped": stopped}),
        })
    }

    /// 宿主交来的一句（`on_heard`）：记入最近字幕、抓上下文快照、检测队友语言并发事件 `interpreter.heard`。
    pub async fn heard(&self, bridge: &Bridge, heard: Heard) {
        let at_ms = if heard.at_ms > 0 {
            heard.at_ms
        } else {
            now_ms()
        };
        let (source, history, recent_orig) = {
            let mut sessions = self.lock();
            let Some(session) = sessions.get_mut(&heard.session) else {
                return;
            };
            let history: Vec<Value> = session
                .history
                .iter()
                .flat_map(|pair| {
                    [
                        json!({
                            "role": "user",
                            "content": format!("<src>{}</src>", pair.orig),
                        }),
                        json!({
                            "role": "assistant",
                            "content": json!({"t": pair.trans}).to_string(),
                        }),
                    ]
                })
                .collect();
            let recent_orig: Vec<String> = session.recent_orig.iter().cloned().collect();
            if session.recent_orig.len() >= RECENT_ORIG_MAX {
                session.recent_orig.pop_front();
            }
            session.recent_orig.push_back(heard.text.clone());

            let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
            if recent.len() >= RECENT {
                recent.pop_front();
            }
            recent.push_back(RecentLine {
                orig: heard.text.clone(),
                trans: None,
                source: session.source,
                app: heard.app.clone(),
                language: heard.language.clone(),
                at_ms,
            });
            (session.source, history, recent_orig)
        };

        if source == ListenSource::Speaker {
            if let Some(lang) = heard
                .language
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let prefs = crate::prefs(bridge).await;
                if !language_matches_target(lang, &prefs.target) {
                    let changed = {
                        let mut detected = self
                            .detected_teammate_language
                            .lock()
                            .unwrap_or_else(|p| p.into_inner());
                        if detected.as_deref() != Some(lang) {
                            *detected = Some(lang.to_string());
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        self.publish(bridge).await;
                    }
                }
            }
        }

        let mut data = Map::new();
        data.insert("text".into(), json!(heard.text));
        data.insert("source".into(), json!(source_name(source)));
        data.insert("session".into(), json!(heard.session));
        data.insert("atMs".into(), json!(at_ms));
        data.insert("history".into(), json!(history));
        data.insert("recent".into(), json!(recent_orig));
        if let Some(app) = heard.app {
            data.insert("app".into(), json!(app));
        }
        if let Some(language) = heard.language {
            data.insert("language".into(), json!(language));
        }
        let _ = bridge.emit(crate::EVENT_HEARD, Value::Object(data)).await;
    }

    /// 宿主停了一路（`on_listen_ended`）：移除会话、写状态表并发 `interpreter.stopped`。
    pub async fn ended(&self, bridge: &Bridge, ended: ListenEnded) {
        let session = {
            let mut sessions = self.lock();
            sessions.remove(&ended.session)
        };
        let Some(session) = session else {
            return;
        };
        self.publish(bridge).await;
        emit_stopped(
            bridge,
            &ended.session,
            session.source,
            &ended.reason,
            &session.apps,
        )
        .await;
    }
}

async fn emit_stopped(
    bridge: &Bridge,
    session: &str,
    source: ListenSource,
    reason: &str,
    apps: &[String],
) {
    let mut data = Map::new();
    data.insert("session".into(), json!(session));
    data.insert("source".into(), json!(source_name(source)));
    if !reason.is_empty() {
        data.insert("reason".into(), json!(reason));
    }
    if source == ListenSource::Speaker {
        data.insert("apps".into(), json!(apps));
    }
    let _ = bridge.emit(crate::EVENT_STOPPED, Value::Object(data)).await;
}
