//! 结果卡片的一句摘要（第 4 步 8e，插件标准 3.9“结果的字第一行写一句摘要”、ADR 066 卡片 `summary`）：带结果卡片的工具
//! （清单 `result_card`：`lol.scout` → 这局，`lol.player` → 战绩，`lol.game` → 单局详情，`lol.champion`、`lol.tier`，
//! `lol.augment_ocr`）这一次带了卡片的数据时，给她的字第一行是一句不超过 40 字的事实，后面照旧是以前那份 JSON。
//! 悬浮窗和游戏里只显示卡片名和这一句；聊天里卡片页面拿不到（插件关着时看旧对话……）也退回这一句。
//! 只写事实，不写玩家名（名字是别人起的，开局战绩的规矩一样），不评价人。

use serde_json::Value;

use crate::tools::{
    TOOL_AUGMENT_OCR, TOOL_AUGMENT_SCAN, TOOL_CHAMPION, TOOL_GAME, TOOL_PLAYER, TOOL_SCOUT,
    TOOL_TIER,
};

/// 摘要最多几个字（卡片 `summary` 的上限）。
pub const MAX_CHARS: usize = 40;

/// 带结果卡片的工具。
pub const WITH_CARDS: &[&str] = &[
    TOOL_SCOUT,
    TOOL_PLAYER,
    TOOL_GAME,
    TOOL_CHAMPION,
    TOOL_TIER,
    TOOL_AUGMENT_OCR,
    TOOL_AUGMENT_SCAN,
];

/// 这个工具这一次的摘要：`content` 是给她的那份（`{status, text, …}`），`page` 是卡片的数据。没成的（`status` 不是 ok）
/// 用它说的原因；认不出的照 `text` 的第一行。不带卡片的工具是 None。
pub fn summary(tool: &str, content: &Value, page: &Value) -> Option<String> {
    if !WITH_CARDS.contains(&tool) {
        return None;
    }
    let ok = content
        .get("status")
        .and_then(Value::as_str)
        .is_none_or(|s| s == "ok");
    let built = if ok {
        match tool {
            TOOL_SCOUT => scout(page),
            TOOL_PLAYER => player(page),
            TOOL_GAME => game(page),
            TOOL_CHAMPION => champion(page),
            TOOL_TIER => tier(page),
            _ => None,
        }
    } else {
        None
    };
    let line = built.or_else(|| first_line(content))?;
    Some(clip(&line))
}

/// 截到 [`MAX_CHARS`] 个字（超了最后一个字换成“…”）。
pub fn clip(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_CHARS - 1).collect();
    out.push('…');
    out
}

/// `text`（没有就 `reason`）的第一行。
fn first_line(content: &Value) -> Option<String> {
    let text = content
        .get("text")
        .or_else(|| content.get("reason"))
        .and_then(Value::as_str)?;
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.trim_end_matches(['：', ':']).to_string())
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn len_of(value: &Value, key: &str) -> usize {
    value.get(key).and_then(Value::as_array).map_or(0, Vec::len)
}

fn pct(value: Option<f64>) -> Option<String> {
    value.map(|x| format!("{:.1}%", x * 100.0))
}

/// 这局：哪个模式、双方几个人（选人时只有我方）。
fn scout(page: &Value) -> Option<String> {
    let allies = len_of(page, "allies");
    let enemies = len_of(page, "enemies");
    if allies + enemies == 0 {
        return None;
    }
    let mode = str_of(page, "mode");
    let who = if enemies == 0 {
        format!("我方 {allies} 人的近况")
    } else {
        format!("我方 {allies} 人、对面 {enemies} 人的近况")
    };
    Some(if mode.is_empty() {
        format!("这局{who}")
    } else {
        format!("{mode}：{who}")
    })
}

/// 战绩：近几局几胜几负、单双排段位（不写名字）。
fn player(page: &Value) -> Option<String> {
    let rank = str_of(page, "rank");
    let rank = if rank.is_empty() {
        String::new()
    } else {
        format!("（单双排 {rank}）")
    };
    let summary = page.get("summary").filter(|s| s.is_object());
    // 一局都没有、又带了查不到的原因：先说查不到（和给她的字 `pages::player_text` 一样，8e 审查），不说“最近没有对局”
    let error = str_of(page, "error");
    if summary.is_none() && len_of(page, "games") == 0 && !error.is_empty() {
        return Some(format!("战绩查不到（{error}）"));
    }
    match summary {
        Some(s) => {
            let games = s.get("games").and_then(Value::as_u64).unwrap_or(0);
            let wins = s.get("wins").and_then(Value::as_u64).unwrap_or(0);
            let losses = s
                .get("losses")
                .and_then(Value::as_u64)
                .unwrap_or(games.saturating_sub(wins));
            Some(format!("近 {games} 局 {wins} 胜 {losses} 负{rank}"))
        }
        None if page.get("hidden").and_then(Value::as_bool) == Some(true) => {
            Some(format!("隐藏了战绩{rank}"))
        }
        None if len_of(page, "games") == 0 && page.get("puuid").is_some() => {
            Some(format!("最近没有对局{rank}"))
        }
        None => None,
    }
}

/// 单局详情：模式、我用的英雄和 KDA、输赢；看别人的对局时写模式和时长。
fn game(page: &Value) -> Option<String> {
    let teams = page.get("teams").and_then(Value::as_array)?;
    let queue = str_of(page, "queue");
    let queue = if queue.is_empty() { "这局" } else { queue };
    let mine = teams.iter().find_map(|team| {
        team.get("players")
            .and_then(Value::as_array)?
            .iter()
            .find(|p| p.get("me").and_then(Value::as_bool) == Some(true))
            .map(|p| (team, p))
    });
    if let Some((team, me)) = mine {
        let champion = me
            .pointer("/champion/short")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let n = |k: &str| me.get(k).and_then(Value::as_i64).unwrap_or(0);
        let result = if team.get("win").and_then(Value::as_bool) == Some(true) {
            "赢了"
        } else {
            "输了"
        };
        return Some(format!(
            "{queue} · {champion} {}/{}/{} · {result}",
            n("kills"),
            n("deaths"),
            n("assists")
        ));
    }
    let minutes = page.get("durationS").and_then(Value::as_i64).unwrap_or(0) / 60;
    Some(format!("{queue} · {minutes} 分钟"))
}

/// 英雄：哪个英雄、哪条路（海斗），有强度时写级别和胜率。
fn champion(page: &Value) -> Option<String> {
    let name = page.pointer("/champion/short").and_then(Value::as_str)?;
    match str_of(page, "mode") {
        "mayhem" => {
            let rank = page.get("rank").and_then(Value::as_i64);
            let win = pct(page.get("winRate").and_then(Value::as_f64));
            Some(match (rank, win) {
                (Some(rank), Some(win)) => format!("{name} · 海斗：第 {rank} 名，胜率 {win}"),
                (Some(rank), None) => format!("{name} · 海斗：第 {rank} 名"),
                _ => format!("{name} · 海斗"),
            })
        }
        _ => {
            let lane = str_of(page, "laneName");
            let head = if lane.is_empty() {
                name.to_string()
            } else {
                format!("{name} · {lane}")
            };
            let tier = page.get("tier").filter(|t| t.is_object());
            Some(match tier {
                Some(t) => {
                    let level = str_of(t, "tier");
                    match pct(t.get("winRate").and_then(Value::as_f64)) {
                        Some(win) => format!("{head}：{level}，胜率 {win}"),
                        None => format!("{head}：{level}"),
                    }
                }
                None => head,
            })
        }
    }
}

/// 强度榜：哪个榜、哪天的（只看一条路时写路）。
fn tier(page: &Value) -> Option<String> {
    let date = str_of(page, "date");
    let when = if date.is_empty() {
        String::new()
    } else {
        format!("（{date}）")
    };
    match str_of(page, "mode") {
        "mayhem" => Some(format!("海斗英雄榜{when}")),
        "rift" => {
            let lanes = page.get("laneNames").and_then(Value::as_array);
            let one = lanes
                .filter(|l| l.len() == 1)
                .and_then(|l| l[0].get("name"))
                .and_then(Value::as_str);
            Some(match one {
                Some(lane) => format!("峡谷强度榜 · {lane}{when}"),
                None => format!("峡谷强度榜{when}"),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok() -> Value {
        json!({"status": "ok", "text": "每人最近 20 局（全部模式）：\n我方：\n- 亚索 …"})
    }

    #[test]
    fn every_result_card_tool_in_the_manifest_has_a_summary() {
        let manifest = crate::plugin::manifest();
        let with_cards: Vec<&str> = manifest
            .tools
            .iter()
            .filter(|t| t.result_card.is_some())
            .map(|t| t.name.as_str())
            .collect();
        let mut expected = WITH_CARDS.to_vec();
        let mut with_cards = with_cards;
        expected.sort_unstable();
        with_cards.sort_unstable();
        assert_eq!(with_cards, expected);
        // 认不出卡片数据时照给她的字的第一行（“：”收尾的去掉）
        for tool in WITH_CARDS {
            assert_eq!(
                summary(tool, &ok(), &json!({})).as_deref(),
                Some("每人最近 20 局（全部模式）"),
                "{tool}"
            );
        }
        assert_eq!(summary("lol.match", &ok(), &json!({})), None);
    }

    #[test]
    fn summaries_state_facts_without_names() {
        let scout = json!({"mode": "单双排", "allies": [{"name": "玩家甲"}, {}, {}, {}, {}], "enemies": [{}, {}, {}, {}, {}]});
        assert_eq!(
            summary(TOOL_SCOUT, &ok(), &scout).unwrap(),
            "单双排：我方 5 人、对面 5 人的近况"
        );
        let picking = json!({"mode": "大乱斗", "allies": [{}, {}], "enemies": []});
        assert_eq!(
            summary(TOOL_SCOUT, &ok(), &picking).unwrap(),
            "大乱斗：我方 2 人的近况"
        );

        let player = json!({"puuid": "p", "riotId": "玩家甲#1001", "rank": "钻石 II", "hidden": false,
            "summary": {"games": 20, "wins": 12, "losses": 8}, "games": []});
        let line = summary(TOOL_PLAYER, &ok(), &player).unwrap();
        assert_eq!(line, "近 20 局 12 胜 8 负（单双排 钻石 II）");
        assert!(!line.contains("玩家甲"));
        let hidden = json!({"puuid": "p", "riotId": "玩家乙#1", "rank": null, "hidden": true, "summary": null, "games": []});
        assert_eq!(summary(TOOL_PLAYER, &ok(), &hidden).unwrap(), "隐藏了战绩");

        let game = json!({"queue": "单双排", "durationS": 1830, "teams": [
            {"win": false, "players": [{"me": false, "champion": {"short": "阿狸"}, "kills": 1, "deaths": 2, "assists": 3}]},
            {"win": true, "players": [{"me": true, "riotId": "我#1", "champion": {"short": "亚索"}, "kills": 7, "deaths": 3, "assists": 9}]},
        ]});
        assert_eq!(
            summary(TOOL_GAME, &json!({"status": "ok", "gameId": 1}), &game).unwrap(),
            "单双排 · 亚索 7/3/9 · 赢了"
        );
        let theirs = json!({"queue": "大乱斗", "durationS": 1250, "teams": [{"win": true, "players": [{"me": false}]}]});
        assert_eq!(
            summary(TOOL_GAME, &json!({"status": "ok"}), &theirs).unwrap(),
            "大乱斗 · 20 分钟"
        );

        let rift = json!({"mode": "rift", "champion": {"short": "亚索"}, "laneName": "中路", "tier": {"tier": "T1", "winRate": 0.5043}});
        assert_eq!(
            summary(TOOL_CHAMPION, &ok(), &rift).unwrap(),
            "亚索 · 中路：T1，胜率 50.4%"
        );
        let opgg = json!({"mode": "rift", "champion": {"short": "亚索"}, "laneName": "中路", "tier": null});
        assert_eq!(summary(TOOL_CHAMPION, &ok(), &opgg).unwrap(), "亚索 · 中路");
        let mayhem =
            json!({"mode": "mayhem", "champion": {"short": "亚索"}, "rank": 3, "winRate": 0.55});
        assert_eq!(
            summary(TOOL_CHAMPION, &ok(), &mayhem).unwrap(),
            "亚索 · 海斗：第 3 名，胜率 55.0%"
        );

        let lane = json!({"mode": "rift", "date": "2026-12-01", "laneNames": [{"id": "mid", "name": "中路"}]});
        assert_eq!(
            summary(TOOL_TIER, &ok(), &lane).unwrap(),
            "峡谷强度榜 · 中路（2026-12-01）"
        );
        let all = json!({"mode": "rift", "date": "2026-12-01", "laneNames": [{"name": "上路"}, {"name": "中路"}]});
        assert_eq!(
            summary(TOOL_TIER, &ok(), &all).unwrap(),
            "峡谷强度榜（2026-12-01）"
        );
        assert_eq!(
            summary(
                TOOL_TIER,
                &ok(),
                &json!({"mode": "mayhem", "date": "20261201"})
            )
            .unwrap(),
            "海斗英雄榜（20261201）"
        );
    }

    /// 清单里的 12 张卡片都有一句摘要：自带的自动化放的（`card{ summary = …, ui = { uri = … } }`，宿主截到 40 字）或者
    /// 工具的结果卡片（这里的 [`summary`]）。没人放的卡片不该在清单里。
    #[test]
    fn every_card_in_the_manifest_comes_with_a_summary() {
        let manifest = crate::plugin::manifest();
        assert_eq!(manifest.cards.len(), 12);
        for card in &manifest.cards {
            let from_tools = manifest.tools.iter().any(|t| {
                t.result_card.as_deref() == Some(card.uri.as_str())
                    && WITH_CARDS.contains(&t.name.as_str())
            });
            let needle = format!("uri = \"{}\"", card.uri);
            let mut from_automations = 0;
            for (file, text) in crate::AUTOMATIONS {
                for (at, _) in text.match_indices(&needle) {
                    let block = &text[text[..at]
                        .rfind("card{")
                        .unwrap_or_else(|| panic!("{file}: {}", card.uri))
                        ..at];
                    assert!(
                        block.contains("summary = "),
                        "{file}：{} 没写 summary",
                        card.uri
                    );
                    from_automations += 1;
                }
            }
            assert!(from_tools || from_automations > 0, "{} 没有谁放", card.uri);
        }
    }

    /// 经插件桥给她的字：带了卡片数据的第一行是摘要，后面照旧是那份 JSON；没带卡片数据的（没在打、开关关着……）一字不变。
    #[test]
    fn the_summary_leads_the_text_only_when_the_card_has_data() {
        let content = json!({"status": "ok", "text": "海斗英雄榜前 10：…"});
        let page = json!({"mode": "mayhem", "date": "20261201", "rows": []});
        let out = crate::plugin::to_output(
            TOOL_TIER,
            Ok(crate::host::ToolResult::content(content.clone())
                .with_page("ui://kotone/lol/tier", page.clone())),
        )
        .unwrap();
        let (first, rest) = out.text.split_once('\n').unwrap();
        assert_eq!(first, "海斗英雄榜（20261201）");
        assert_eq!(serde_json::from_str::<Value>(rest).unwrap(), content);
        assert_eq!(out.structured, Some(page));
        let bare = crate::plugin::to_output(
            TOOL_TIER,
            Ok(crate::host::ToolResult::content(content.clone())),
        )
        .unwrap();
        assert_eq!(bare.text, content.to_string());
        // 不带结果卡片的工具不加
        let other = crate::plugin::to_output(
            "lol.match",
            Ok(crate::host::ToolResult::content(content.clone())
                .with_page("ui://kotone/lol/tier", json!({}))),
        )
        .unwrap();
        assert_eq!(other.text, content.to_string());
    }

    /// 战绩查不到（`error`、一局都没有）：摘要和给她的字都说查不到、带原因，不说“最近没有对局”（8e 审查：以前摘要先看 `games` 空，
    /// 和给她的字对不上）；隐藏了战绩、又查不到的也先说查不到。查到了的照旧。
    #[test]
    fn a_player_whose_records_failed_says_so_like_the_text() {
        use crate::client::history::PlayerHistory;
        for privacy in ["PUBLIC", "PRIVATE"] {
            let history = PlayerHistory {
                riot_id: "某人#123".into(),
                privacy: privacy.into(),
                rank: Some("黄金 2".into()),
                error: Some("客户端没回".into()),
                ..PlayerHistory::default()
            };
            let page = crate::pages::player_page("p1", &history, 0, None);
            let line = summary(TOOL_PLAYER, &ok(), &page).unwrap();
            assert_eq!(line, "战绩查不到（客户端没回）", "{privacy}");
            let text = crate::pages::player_text(&history, None);
            assert!(text.contains("战绩查不到（客户端没回）"), "{text}");
            assert!(!text.contains("最近没有对局"), "{text}");
        }
        // 没有原因、一局都没有：两边都说最近没有对局
        let history = PlayerHistory {
            riot_id: "某人#123".into(),
            privacy: "PUBLIC".into(),
            ..PlayerHistory::default()
        };
        let page = crate::pages::player_page("p1", &history, 0, None);
        assert_eq!(summary(TOOL_PLAYER, &ok(), &page).unwrap(), "最近没有对局");
        assert!(crate::pages::player_text(&history, None).contains("最近没有对局"));
    }

    #[test]
    fn a_failed_call_says_why_and_everything_fits_in_forty_chars() {
        let off = json!({"status": "error", "text": "OP.GG 查不到：连不上\n更多"});
        assert_eq!(
            summary(
                TOOL_CHAMPION,
                &off,
                &json!({"mode": "rift", "champion": {"short": "亚索"}})
            )
            .unwrap(),
            "OP.GG 查不到：连不上"
        );
        let long = json!({"status": "error", "text": "很长".repeat(40)});
        let line = summary(TOOL_TIER, &long, &json!({})).unwrap();
        assert_eq!(line.chars().count(), MAX_CHARS);
        assert!(line.ends_with('…'));
        let name = "名".repeat(60);
        let line = summary(
            TOOL_CHAMPION,
            &ok(),
            &json!({"mode": "rift", "champion": {"short": name}, "laneName": "中路"}),
        )
        .unwrap();
        assert_eq!(line.chars().count(), MAX_CHARS);
    }
}
