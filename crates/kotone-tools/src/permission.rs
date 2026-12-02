//! 外部 Agent 先问（ADR 059 第 2 期）：工具服务在分发外部 Agent 的每一次调用前照权限表判一次（宿主给表，
//! [`crate::host::AppHost::permission`]）——允许就做；禁止返回 `PERMISSION_DENIED`；要问就用伙伴现在那张确认卡片问玩家一次
//! （[`crate::host::AppHost::ask_player`]，卡片上写明哪个外部 Agent、要做什么、参数），玩家可以选“允许 / 拒绝 / 这次连接都允许”，
//! 60 秒没回答算拒绝（`PERMISSION_DENIED`，说明“玩家没回答”）。
//!
//! **连接**：客户端每条连接自己生成一个随机凭证，放在 HTTP 头 [`CONNECTION_HEADER`] 里（`kotone.exe mcp` 一个进程一条）；
//! 工具服务只认它算出来的编号（[`kotone_core::catalog::connection_id`]）。“完全信任”（权限表里那一行，只有玩家能改）和
//! “这次连接都允许”都认连接，不认它自己报的名字（[`AGENT_HEADER`]，MCP `clientInfo.name`）——冒用同一个名字的另一条连接
//! 不继承。没带连接凭证的（一次性的 `kotone-cli tools call`）每次调用算一条新连接。
//!
//! 外部 Agent 自己的收件箱（[`EXTERNAL_OWN`]）不问。只有玩家能改的设置（权限、插件信任）谁调 `settings.update` 都拒，不问
//! （[`kotone_core::config::foundation::player_only_violation`]）。

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 外部 Agent 报自己名字的 HTTP 头（MCP 的 `clientInfo.name`；没有就是“未知外部 Agent”，ADR 064 细化）。
pub const AGENT_HEADER: &str = "x-kotone-agent";

/// 这条连接的凭证（客户端自己生成的随机串，至少 32 个字）。
pub const CONNECTION_HEADER: &str = "x-kotone-connection";

/// 这条连接的凭证是客户端记着、下次还会用的（`KOTONE_AGENT_CONNECTION` 给的）：值是 `1`。玩家给它的完全信任才写盘；
/// 每个进程随机生成的凭证进程没了就没了，给它的完全信任只在这次 Kotone 运行里有效。
pub const KEPT_HEADER: &str = "x-kotone-connection-kept";

/// 一条连接同时最多挂着几张等玩家确认的卡片（再多的直接 `BUSY`）。
pub const MAX_PENDING_ASKS: usize = 2;

/// 连接凭证最短多长（太短的不认，当成没带）。
pub const MIN_CONNECTION_SECRET: usize = 32;

/// 插件没说有什么副作用时记成的标记（不在影响对应表里：按对外算，先问）。
pub const UNKNOWN_PLUGIN_EFFECT: &str = "unknown-plugin-effect";

/// 只给插件页面用的工具（`_meta.ui.visibility` 里没有 `model`）被外部 Agent 调时记成的标记：清单上写的副作用是给页面看的，
/// 不当真，影响按“不知道”算（对外，先问）。
pub const PAGE_ONLY_PLUGIN_TOOL: &str = "page-only-plugin-tool";

/// 外部 Agent 自己的收件箱：领取玩家交给它的请求（`assistant.route = agent`）。只在工具服务里记一笔“这条请求归它了”，
/// 不动本机、不动游戏、不对外，不问（每句话都弹卡片，就没法把呼叫交给它了）。
pub const EXTERNAL_OWN: &[&str] = &[crate::catalog::TOOL_AGENT_REQUEST_CLAIM];

/// 问玩家的一次（伙伴那张确认卡片，写明是哪个外部 Agent）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerAsk {
    /// 它自己报的名字。
    pub agent: String,
    /// 连接编号（没带连接凭证的一次性调用也有一个，只是用一次）。
    pub connection: String,
    pub tool: String,
    /// 一句话说明要做什么（工具说明的第一句）。
    pub title: String,
    /// 为什么要问（权限表的原因）。
    pub reason: String,
    pub arguments: Value,
}

/// 玩家怎么答的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AskAnswer {
    AllowOnce,
    /// 这条连接上同一个工具不再问（和她的“本段对话都允许”一样按工具算）。
    AllowForConnection,
    Deny,
    /// 现在没法问玩家（桌面还没准备好、没有桌面）：按没回答算。
    NobodyToAsk,
}

pub type AskFuture<'a> = Pin<Box<dyn Future<Output = AskAnswer> + Send + 'a>>;

/// 每条连接上“这次连接都允许”过的工具（只在内存里，连接断了、Kotone 重启就没了）。最多记这么多条连接，旧的先丢。
const MAX_CONNECTIONS: usize = 256;

/// 每条连接允许过的工具，和连接先后（旧的先丢）。
type GrantMap = (HashMap<String, HashSet<String>>, VecDeque<String>);

#[derive(Default)]
pub(crate) struct Grants {
    inner: Mutex<GrantMap>,
    /// 这次 Kotone 运行里连进来过的连接：编号 → （报的名字，最后一次的时间），给权限页列出来（最多 [`MAX_CONNECTIONS`] 条）。
    seen: Mutex<HashMap<String, (String, u64)>>,
    /// 凭证是客户端记着的连接（[`KEPT_HEADER`]）。
    kept: Mutex<HashSet<String>>,
    /// 每条连接正挂着几张卡片。
    pending: std::sync::Arc<Mutex<HashMap<String, usize>>>,
}

/// 一张卡片在等玩家：丢掉时这条连接的计数减一。
pub(crate) struct Asking {
    pending: std::sync::Arc<Mutex<HashMap<String, usize>>>,
    connection: String,
}

impl Drop for Asking {
    fn drop(&mut self) {
        let mut pending = self.pending.lock().unwrap();
        if let Some(n) = pending.get_mut(&self.connection) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                pending.remove(&self.connection);
            }
        }
    }
}

/// 连进来过的一条连接（权限页上一行）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeenConnection {
    pub connection: String,
    pub agent: String,
    pub last_seen_ms: u64,
    /// 凭证是客户端记着的（`KOTONE_AGENT_CONNECTION`）：玩家给的完全信任写盘；不是的只在这次运行里有效。
    pub kept: bool,
}

impl Grants {
    pub(crate) fn mark_kept(&self, connection: &str) {
        let mut kept = self.kept.lock().unwrap();
        if kept.len() < MAX_CONNECTIONS || kept.contains(connection) {
            kept.insert(connection.to_string());
        }
    }

    /// 开始问一次：这条连接已经挂着 [`MAX_PENDING_ASKS`] 张了就是 None。
    pub(crate) fn start_asking(&self, connection: &str) -> Option<Asking> {
        let mut pending = self.pending.lock().unwrap();
        let n = pending.entry(connection.to_string()).or_default();
        if *n >= MAX_PENDING_ASKS {
            return None;
        }
        *n += 1;
        Some(Asking {
            pending: self.pending.clone(),
            connection: connection.to_string(),
        })
    }

    pub(crate) fn saw(&self, connection: &str, agent: &str, now_ms: u64) {
        let mut seen = self.seen.lock().unwrap();
        seen.insert(connection.to_string(), (agent.to_string(), now_ms));
        if seen.len() > MAX_CONNECTIONS {
            if let Some(oldest) = seen
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(id, _)| id.clone())
            {
                seen.remove(&oldest);
            }
        }
    }

    pub(crate) fn seen(&self) -> Vec<SeenConnection> {
        let kept = self.kept.lock().unwrap();
        let mut list: Vec<SeenConnection> = self
            .seen
            .lock()
            .unwrap()
            .iter()
            .map(|(connection, (agent, at))| SeenConnection {
                connection: connection.clone(),
                agent: agent.clone(),
                last_seen_ms: *at,
                kept: kept.contains(connection),
            })
            .collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.last_seen_ms));
        list
    }

    pub(crate) fn has(&self, connection: &str, tool: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .0
            .get(connection)
            .is_some_and(|tools| tools.contains(tool))
    }

    pub(crate) fn add(&self, connection: &str, tool: &str) {
        let mut inner = self.inner.lock().unwrap();
        let (map, order) = &mut *inner;
        if !map.contains_key(connection) {
            order.push_back(connection.to_string());
            while order.len() > MAX_CONNECTIONS {
                if let Some(old) = order.pop_front() {
                    map.remove(&old);
                }
            }
        }
        map.entry(connection.to_string())
            .or_default()
            .insert(tool.to_string());
    }
}

/// 名字放进 HTTP 头时的写法：UTF-8 字节里字母数字和 `-_.~` 以外的都写成 `%XX`（头里只能放可见的 ASCII）。
pub fn encode_name(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode_name(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1), bytes.get(i + 2)) {
            (b'%', Some(&h), Some(&l)) if hex(h).is_some() && hex(l).is_some() => {
                out.push((hex(h).unwrap() * 16 + hex(l).unwrap()) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 外部 Agent 报的名字（HTTP 头里是 [`encode_name`] 的写法）：去掉控制字符、首尾空白，最多 64 个字；空的是“未知外部 Agent”。
pub fn agent_name(raw: Option<&str>) -> String {
    let decoded = decode_name(raw.unwrap_or(""));
    let cleaned: String = decoded
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(64)
        .collect();
    if cleaned.is_empty() {
        kotone_core::catalog::UNKNOWN_EXTERNAL_AGENT.to_string()
    } else {
        cleaned
    }
}

/// 这次调用算哪条连接：带了够长的凭证就是它的编号；没带（或太短）就是只用这一次的新编号。
pub fn connection_of(secret: Option<&str>) -> String {
    match secret.map(str::trim) {
        Some(s) if s.len() >= MIN_CONNECTION_SECRET => kotone_core::catalog::connection_id(s),
        _ => kotone_core::catalog::connection_id(crate::ids::SecretToken::generate().expose()),
    }
}

/// 工具说明的第一句（卡片上的一句话），带上工具名。
pub(crate) fn title(tool: &str, description: &str) -> String {
    let first = description
        .split(['。', '\n'])
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("");
    // 英文说明取第一句（到句号或冒号）
    let first = first
        .split(". ")
        .next()
        .unwrap_or(first)
        .split(": ")
        .next()
        .unwrap_or(first)
        .trim_end_matches(['.', ':']);
    if first.is_empty() {
        tool.to_string()
    } else {
        format!("{}（{tool}）", first.chars().take(80).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_connections() {
        assert_eq!(agent_name(None), "未知外部 Agent");
        assert_eq!(agent_name(Some("  \u{7}Claude Code\n ")), "Claude Code");
        assert_eq!(agent_name(Some(&"x".repeat(100))).chars().count(), 64);
        assert_eq!(
            agent_name(Some(&encode_name("琴音的朋友 Codex"))),
            "琴音的朋友 Codex"
        );
        assert!(encode_name("琴音 x").is_ascii());
        assert_eq!(
            title(
                "settings.update",
                "Deep-merge a partial settings patch, exactly like saving: validated. More."
            ),
            "Deep-merge a partial settings patch, exactly like saving（settings.update）"
        );
        assert_eq!(
            title("x.y", "看画面后操作游戏。别的"),
            "看画面后操作游戏（x.y）"
        );
        let secret = "a".repeat(40);
        assert_eq!(connection_of(Some(&secret)), connection_of(Some(&secret)));
        assert_ne!(connection_of(Some("short")), connection_of(Some("short")));
        assert_ne!(connection_of(None), connection_of(None));
        assert!(connection_of(None).starts_with("c-"));
    }

    #[test]
    fn grants_are_per_connection_and_per_tool() {
        let grants = Grants::default();
        grants.add("c-1", "game.act");
        assert!(grants.has("c-1", "game.act"));
        assert!(!grants.has("c-1", "settings.update"));
        assert!(!grants.has("c-2", "game.act"));
        for i in 0..MAX_CONNECTIONS {
            grants.add(&format!("x-{i}"), "t");
        }
        assert!(!grants.has("c-1", "game.act"), "最旧的先丢");
    }
}
