//! `ask_user`：琴音在主会话聊天流里弹出一张结构化选择题卡片（1–4 题，单选 / 多选 / 自定义补充），
//! 等玩家点选提交后把答案原样返回给模型继续同一轮决策。
//!
//! 生命周期对齐 [`super::key_request`]：发 [`REQUEST_EVENT`] → 挂起等待（最多 10 分钟，或玩家跳过 / 本轮停止）
//! → `Drop` 守卫发 [`RESOLVED_EVENT`] 自动收起卡片，且支持页面重载后经 [`agent_pending_questions`] 拉回未答卡片。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

pub const REQUEST_EVENT: &str = "kotone://agent-user-question";
pub const RESOLVED_EVENT: &str = "kotone://agent-user-question-resolved";
const WAIT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestionItem {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub question: String,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default = "default_true")]
    pub allow_other: bool,
    pub options: Vec<QuestionOption>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestionRequest {
    pub request_id: String,
    pub conversation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub questions: Vec<UserQuestionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestionAnswer {
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_text: Option<String>,
}

struct PendingEntry {
    request: UserQuestionRequest,
    tx: oneshot::Sender<Option<Vec<UserQuestionAnswer>>>,
}

#[derive(Default)]
pub struct UserQuestions {
    pending: Mutex<HashMap<String, PendingEntry>>,
    next: Mutex<u64>,
}

struct Guard {
    app: AppHandle,
    id: String,
    conversation_id: String,
    answered: bool,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(state) = self.app.try_state::<UserQuestions>() {
            state.pending.lock().unwrap().remove(&self.id);
        }
        let _ = self.app.emit(
            RESOLVED_EVENT,
            json!({
                "requestId": self.id,
                "conversationId": self.conversation_id,
                "answered": self.answered
            }),
        );
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawArgs {
    #[serde(default)]
    title: Option<String>,
    questions: Vec<RawQuestion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawQuestion {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    header: Option<String>,
    question: String,
    #[serde(default)]
    multi_select: bool,
    #[serde(default = "default_true")]
    allow_other: bool,
    options: Vec<QuestionOption>,
}

fn parse_questions(arguments: &Value) -> Result<(Option<String>, Vec<UserQuestionItem>), String> {
    let raw: RawArgs =
        serde_json::from_value(arguments.clone()).map_err(|e| format!("参数格式不对：{e}"))?;
    if raw.questions.is_empty() || raw.questions.len() > 4 {
        return Err("questions 需要 1 到 4 个问题".into());
    }
    let mut items = Vec::with_capacity(raw.questions.len());
    for (idx, q) in raw.questions.into_iter().enumerate() {
        let question = q.question.trim().to_string();
        if question.is_empty() {
            return Err("问题内容不能为空".into());
        }
        let options: Vec<QuestionOption> = q
            .options
            .into_iter()
            .filter_map(|o| {
                let label = o.label.trim().to_string();
                if label.is_empty() {
                    None
                } else {
                    Some(QuestionOption {
                        label,
                        description: o
                            .description
                            .map(|d| d.trim().to_string())
                            .filter(|d| !d.is_empty()),
                    })
                }
            })
            .collect();
        if options.len() < 2 || options.len() > 6 {
            return Err(format!("问题「{question}」需要 2 到 6 个非空选项"));
        }
        let id =
            q.id.map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("q{}", idx + 1));
        items.push(UserQuestionItem {
            id,
            header: q
                .header
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            question,
            multi_select: q.multi_select,
            allow_other: q.allow_other,
            options,
        });
    }
    let title = raw
        .title
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Ok((title, items))
}

/// 琴音调用：发选择卡片给前端，等待玩家点选提交或跳过。
pub async fn ask(
    app: &AppHandle,
    conversation_id: &str,
    voice: bool,
    arguments: &Value,
) -> Result<Value, String> {
    let (title, questions) = parse_questions(arguments)?;
    let state = app
        .try_state::<UserQuestions>()
        .ok_or("Kotone 还没准备好")?;
    let id = {
        let mut next = state.next.lock().unwrap();
        *next += 1;
        format!("uq-{}", *next)
    };
    let request = UserQuestionRequest {
        request_id: id.clone(),
        conversation_id: conversation_id.to_string(),
        title,
        questions,
    };
    let (tx, rx) = oneshot::channel();
    state.pending.lock().unwrap().insert(
        id.clone(),
        PendingEntry {
            request: request.clone(),
            tx,
        },
    );
    let mut guard = Guard {
        app: app.clone(),
        id: id.clone(),
        conversation_id: conversation_id.to_string(),
        answered: false,
    };
    let _ = app.emit(REQUEST_EVENT, &request);
    if voice {
        crate::bubble::note(app, "请到 Kotone 窗口里点选确认");
    }
    kotone_core::log::log(&format!(
        "agent: asked the player {} structured question(s) ({id})",
        request.questions.len()
    ));
    match tokio::time::timeout(WAIT, rx).await {
        Ok(Ok(Some(answers))) => {
            guard.answered = true;
            Ok(json!({
                "answered": true,
                "answers": answers,
            }))
        }
        Ok(Ok(None)) => Ok(json!({
            "answered": false,
            "note": "玩家选择跳过这次选择",
        })),
        Ok(Err(_)) => Ok(json!({
            "answered": false,
            "note": "问题卡片被关闭或中止",
        })),
        Err(_) => Ok(json!({
            "answered": false,
            "note": "玩家 10 分钟内没有作答",
        })),
    }
}

/// 前端挂载/切页回来时拉取当前还在等待回答的问题卡片。
#[tauri::command]
pub fn agent_pending_questions(app: AppHandle) -> Vec<UserQuestionRequest> {
    let Some(state) = app.try_state::<UserQuestions>() else {
        return Vec::new();
    };
    let mut list: Vec<UserQuestionRequest> = state
        .pending
        .lock()
        .unwrap()
        .values()
        .map(|entry| entry.request.clone())
        .collect();
    list.sort_by_key(|q| {
        q.request_id
            .rsplit('-')
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
    });
    list
}

/// 玩家在聊天窗口提交答案（`answers = None` 表示跳过）。
#[tauri::command]
pub fn agent_answer_question(
    app: AppHandle,
    request_id: String,
    answers: Option<Vec<UserQuestionAnswer>>,
) -> Result<Value, String> {
    let state = app.state::<UserQuestions>();
    let Some(entry) = state.pending.lock().unwrap().remove(&request_id) else {
        return Err("这个问题已经结束了".into());
    };
    let answered = answers.is_some();
    let _ = entry.tx.send(answers);
    Ok(json!({ "answered": answered }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_structured_questions() {
        let (title, qs) = parse_questions(&json!({
            "title": "先了解一下你",
            "questions": [
                {
                    "header": "游玩习惯",
                    "question": "平时怎么玩游戏比较多？",
                    "multiSelect": true,
                    "options": [
                        {"label": "英雄联盟单排/开黑", "description": "局内情报 + 语音打字"},
                        {"label": "经常在 B 站开播", "description": "OBS 切片 + 弹幕副驾"}
                    ]
                }
            ]
        }))
        .unwrap();
        assert_eq!(title.as_deref(), Some("先了解一下你"));
        assert_eq!(qs.len(), 1);
        assert_eq!(qs[0].id, "q1");
        assert!(qs[0].multi_select);
        assert!(qs[0].allow_other);
        assert_eq!(qs[0].options.len(), 2);
    }

    #[test]
    fn rejects_empty_or_single_option_questions() {
        assert!(parse_questions(&json!({"questions": []})).is_err());
        assert!(parse_questions(&json!({
            "questions": [{
                "question": "只有一个选项",
                "options": [{"label": "A"}]
            }]
        }))
        .is_err());
    }
}
