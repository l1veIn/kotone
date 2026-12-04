//! 对局中的提醒的测试数据（`tests.rs` 和外壳的总线回放共用，`test-support` 特性给外壳）：
//!
//! - 海斗：2026-11-26 录的一整把（`target/lol-probe/20261126-mayhem-midgame`，56 份，每 20 秒一份，1 级到 18 级），
//!   压成 `testdata/mayhem-20261126.json`（名字换成编的，装备的总价从客户端的 `items.json` 抄的）。
//! - 峡谷：拼的（录的那把是海斗，没有分路和峡谷资源）。

use serde_json::{json, Value};

use crate::client::live::{parse_all_game_data, LiveGame};
use crate::client::GameData;

const FIXTURE: &str = include_str!("../testdata/mayhem-20261126.json");

/// 录的那一把的 10 个英雄（英文 id → 编号、名字；Locke 是新英雄，编号是编的）。
const CHAMPIONS: [(&str, i64, &str); 11] = [
    ("Viego", 234, "佛耶戈"),
    ("Lucian", 236, "卢锡安"),
    ("Ashe", 22, "艾希"),
    ("TwistedFate", 4, "崔斯特"),
    ("MasterYi", 11, "易"),
    ("Locke", 950, "洛克"),
    ("Ambessa", 799, "安蓓萨"),
    ("Taliyah", 163, "塔莉垭"),
    ("Leona", 89, "蕾欧娜"),
    ("Viktor", 112, "维克托"),
    ("Soraka", 16, "索拉卡"),
];

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

/// 客户端的游戏资料：这几个英雄，录的那把里出现过的装备（名字、总价、还能不能合成别的）。
pub(crate) fn data() -> GameData {
    let f = fixture();
    let champions: Vec<Value> = CHAMPIONS
        .iter()
        .map(|(alias, id, name)| json!({"id": id, "name": name, "description": name, "alias": alias}))
        .collect();
    let items: Vec<Value> = f["prices"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, v)| {
            json!({"id": id.parse::<i64>().unwrap(), "name": f["items"][id], "priceTotal": v[0],
                   "to": if v[1] == 1 { json!([1]) } else { json!([]) },
                   "iconPath": format!("/lol-game-data/assets/ASSETS/Items/Icons2D/{id}.png")})
        })
        .collect();
    GameData::from_json(
        &Value::Array(champions),
        &Value::Null,
        &Value::Array(items),
        &Value::Null,
        &Value::Null,
    )
}

/// 压过的一帧 → 局内接口 `allgamedata` 的样子 → [`LiveGame`]。`me_as`：把“我”换成这个英雄（测重伤不看你玩什么英雄）。
pub(crate) fn frames(me_as: Option<&str>) -> Vec<LiveGame> {
    let f = fixture();
    let people = f["people"].as_array().unwrap();
    let me = f["me"].as_str().unwrap();
    f["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|frame| {
            let players: Vec<Value> = frame["p"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let who = &people[r[0].as_u64().unwrap() as usize];
                    let name = who["name"].as_str().unwrap();
                    let mut alias = r[1].as_str().unwrap().to_string();
                    if name == me {
                        if let Some(a) = me_as {
                            alias = a.to_string();
                        }
                    }
                    let items: Vec<Value> = r[9]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|id| json!({"itemID": id, "displayName": f["items"][id.to_string()]}))
                        .collect();
                    json!({
                        "championName": r[2], "rawChampionName": format!("game_character_displayname_{alias}"),
                        "team": who["team"], "level": r[3], "isDead": r[4] == 1, "respawnTimer": r[5],
                        "position": "NONE", "isBot": false,
                        "riotId": if name.is_empty() { "#".to_string() } else { format!("{name}#1") },
                        "riotIdGameName": name,
                        "summonerName": if name.is_empty() { who["summoner"].as_str().unwrap().to_string() } else { format!("{name}#1") },
                        "scores": {"kills": r[6], "deaths": r[7], "assists": r[8], "creepScore": 0},
                        "items": items,
                    })
                })
                .collect();
            parse_all_game_data(&json!({
                "activePlayer": {"riotId": format!("{me}#1")},
                "allPlayers": players,
                "events": {"Events": []},
                "gameData": {"gameMode": f["mode"], "gameTime": frame["t"]},
            }))
            .unwrap()
        })
        .collect()
}

// ---------- 峡谷（拼的） ----------

pub(crate) fn rift_player(
    name: &str,
    alias: &str,
    team: &str,
    position: &str,
    level: i64,
) -> Value {
    json!({
        "championName": alias, "rawChampionName": format!("game_character_displayname_{alias}"),
        "team": team, "level": level, "isDead": false, "respawnTimer": 0.0, "position": position,
        "isBot": false, "riotId": format!("{name}#1"), "riotIdGameName": name, "summonerName": format!("{name}#1"),
        "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 0}, "items": [],
        "summonerSpells": {
            "summonerSpellOne": {"displayName": "闪现", "rawDisplayName": "GeneratedTip_SummonerSpell_SummonerFlash_DisplayName"},
            "summonerSpellTwo": {"displayName": "引燃", "rawDisplayName": "GeneratedTip_SummonerSpell_SummonerDot_DisplayName"}
        }
    })
}

/// 一局峡谷在第 `time` 秒：我是中单阿狸；对面上单慎、中单亚索、下路卢锡安；`level` 是对面三个人的等级；
/// `events` 是到这时候为止的局内事件。
pub(crate) fn rift(time: f64, level: i64, events: Value) -> LiveGame {
    parse_all_game_data(&json!({
        "activePlayer": {"riotId": "玩家#1"},
        "allPlayers": [
            rift_player("玩家", "Ahri", "ORDER", "MIDDLE", 6),
            rift_player("队友", "Jinx", "ORDER", "BOTTOM", 6),
            rift_player("敌人一", "Shen", "CHAOS", "TOP", level),
            rift_player("敌人二", "Yasuo", "CHAOS", "MIDDLE", level),
            rift_player("敌人三", "Lucian", "CHAOS", "BOTTOM", level),
        ],
        "events": {"Events": events},
        "gameData": {"gameMode": "CLASSIC", "gameTime": time},
    }))
    .unwrap()
}
