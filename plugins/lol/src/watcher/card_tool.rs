//! `lol.card`（ADR 068 第 8a 期，审查后改成只给页面）：四张大卡片——开局战绩、这局总结、今天的状态、选英雄——的页面按
//! `{kind, key}` 取自己的数据。第 4 步 8b-2 起插件带的自动化收到 `lol.scouted` / `lol.game_end` / `lol.lobby` / `lol.champ_select`
//! 以后放一张卡片（地址 `ui://lol/cards/<kind>`），卡片上只带 `{kind, key}`（和用事件里的事实拼的摘要），页面打开时调它取数据
//! （页面调本插件的工具 = 玩家，ADR 066）；她的清单里没有。数据和以前推送的卡片一样：开局战绩 [`pages::match_page_in`]（这局
//! 还在时现算；最近几局的留着，[`super::auto_cards::CardState::opening`]），这局总结 [`pages::game_page_for`] 加上卡片头部的
//! `justEnded` 和插件挑的那句预置的话（[`auto_cards::summary_page`]；这次启动以前的局没有那句），今天的状态
//! [`auto_cards::today_card_data`]，选英雄是插件每一轮算好留着的（[`LolPlugin::champ_select_card_data`]）。
//!
//! 第 4 步 8b-2 审查后（ADR 066“聊天里的卡片是那一刻的快照”）：插件报那几件事时把卡片那一刻的数据存进插件目录
//! （[`super::card_store`]），这里**先读存下的**，没有再照上面现算——重启 Kotone、内存里的那几局挤掉了、客户端没开、过了几天，
//! 老对话里的卡片照样是当时的样子；存下的也没有（太早的、存不进去的）时说取不到，页面换成卡片上那一行字。
//!
//! 结果：`structuredContent` 是卡片的数据；给人看的那份只有一句状态。取不到时 `structuredContent` 是 `{status, reason}`。

use std::sync::Arc;

use kotone_plugin_api::{Host, ToolResult};
use serde_json::{json, Value};

use super::{auto_cards, status};
use crate::client::http::paths;
use crate::pages;
use crate::LolPlugin;

/// 取不到：给程序的那份 `{status, reason}`，给人看的一句。
fn missing(reason: &str, text: &str) -> ToolResult {
    ToolResult {
        content: status("not_found", text),
        structured_content: Some(json!({"status": "not_found", "reason": reason})),
        ui: None,
    }
}

fn found(kind: &str, key: &str, card: Value) -> ToolResult {
    ToolResult {
        content: json!({"status": "ok", "kind": kind, "key": key}),
        structured_content: Some(card),
        ui: None,
    }
}

/// `key` 当对局编号读（数字或数字写成的字）；空的、不是数字时 None。
fn game_id_of(key: &Value) -> Option<i64> {
    key.as_i64()
        .or_else(|| key.as_str().and_then(|k| k.trim().parse().ok()))
        .filter(|id| *id > 0)
}

impl LolPlugin {
    pub(crate) async fn card_tool(&self, host: &Arc<dyn Host>, arguments: &Value) -> ToolResult {
        let kind = arguments["kind"].as_str().unwrap_or("");
        let key = &arguments["key"];
        let key_text = match key {
            Value::String(k) => k.trim().to_string(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        // 存下的那一刻（四种都先看这里）
        if matches!(kind, "opening" | "summary" | "today" | "champ_select") {
            if let Some(saved) = self.card_store(host.as_ref()).load(kind, &key_text) {
                return found(kind, &key_text, saved);
            }
        }
        match kind {
            "opening" => {
                let data = self.ensure_data().await;
                let wanted = game_id_of(key);
                let view = self
                    .match_view(data.as_deref())
                    .filter(|v| wanted.map_or(true, |id| id == v.game_id));
                let Some(view) = view else {
                    // 不是现在这局：最近几局留着的
                    let kept = wanted.and_then(|id| self.state().cards.opening(id));
                    return match (wanted, kept) {
                        (Some(id), Some(page)) => found(kind, &id.to_string(), page),
                        (Some(_), None) => {
                            missing("not_kept", "这局的开局战绩没留着（只留最近几局）")
                        }
                        (None, _) => missing("no_match", "现在没有这局的战绩（进了加载才有）"),
                    };
                };
                let page = pages::match_page_in(
                    &view.players,
                    &view.puuids,
                    view.game_id,
                    view.queue_id,
                    &view.mode,
                    view.random,
                    data.as_deref(),
                    &view.stage,
                );
                found(kind, &view.game_id.to_string(), page)
            }
            "summary" => {
                let Some(game_id) = game_id_of(key) else {
                    return missing("no_key", "要写 key（这局的编号，lol.game_end 的 gameId）");
                };
                let lcu = match self.lcu_or_closed(host.as_ref()) {
                    Ok(lcu) => lcu,
                    Err(_) => return missing("client_closed", "英雄联盟客户端没开"),
                };
                let data = self.ensure_data().await;
                let Ok(detail) = lcu.get(&paths::game(game_id)).await else {
                    return missing("not_ready", "这局的详情读不到");
                };
                let me = self.state().client.as_ref().and_then(|c| c.me.clone());
                let cheer = self.state().cards.cheer(game_id);
                match pages::game_page_for(&detail, data.as_deref(), me.as_deref()) {
                    Some(page) => found(
                        kind,
                        &game_id.to_string(),
                        auto_cards::summary_page(page, cheer),
                    ),
                    None => missing("not_ready", "这局的详情是空的"),
                }
            }
            "today" => {
                let lcu = match self.lcu_or_closed(host.as_ref()) {
                    Ok(lcu) => lcu,
                    Err(_) => return missing("client_closed", "英雄联盟客户端没开"),
                };
                let known = self.state().client.as_ref().and_then(|c| c.me.clone());
                let me = match known {
                    Some(me) => me,
                    None => match lcu.get(paths::ME).await {
                        Ok(v) => v["puuid"].as_str().unwrap_or("").to_string(),
                        Err(_) => String::new(),
                    },
                };
                if me.is_empty() {
                    return missing("no_player", "读不到自己是谁");
                }
                let Ok(list) = lcu.get(&paths::matches(&me)).await else {
                    return missing("not_ready", "读不到自己的战绩");
                };
                let date = if key_text.trim().is_empty() {
                    auto_cards::today::local_date(crate::pushes::now_ms())
                } else {
                    key_text.trim().to_string()
                };
                let data = self.ensure_data().await;
                match auto_cards::today_card_data(
                    &list,
                    &date,
                    auto_cards::today::local_date,
                    data.as_deref(),
                ) {
                    Some(card) => found(kind, &date, card),
                    None => missing("no_games", "这一天还没打过"),
                }
            }
            "champ_select" => {
                let lcu = self.lcu_or_closed(host.as_ref()).ok();
                let panel = self
                    .champ_select_card_data(host.as_ref(), lcu.as_ref(), key_text.trim())
                    .await;
                match panel {
                    Some((key, panel)) => found(kind, &key, panel),
                    None => missing(
                        "no_card",
                        "没有这一次选英雄的卡片（不是这一次、还没人选英雄或一项数据都没有）",
                    ),
                }
            }
            _ => missing(
                "bad_kind",
                "kind 要是 opening / summary / today / champ_select",
            ),
        }
    }
}
