//! 海斗（海克斯大乱斗）英雄 × 海克斯的胜率：[czgreat/aramhex-data](https://github.com/czgreat/aramhex-data)
//! （**CC BY-NC 4.0**：页面上署名、不能商用；运行时下载到本机，不打包进 Kotone 的仓库）。
//!
//! 照它的 AGENTS.md：先读 `latest.json`（`path` 是最新常规数据的目录，`files` 是 SHA-256），再读
//! `<path>/heroes.json`、`hero_augments.json`、`augments.json`；下载后用 SHA-256 校验；样本少的按
//! `(wins + 英雄胜率 × k) / (games + k)` 平滑，k = 300。
//!
//! 打分（照 aramhex：三选一时给三张卡片各一个分）：平滑后的胜率减去这个英雄的平均胜率，换成“比平均高 / 低几个百分点”。

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const REPO: &str = "github.com/czgreat/aramhex-data";
pub const LICENSE: &str = "CC BY-NC 4.0";
pub const RAW: &str = "https://raw.githubusercontent.com/czgreat/aramhex-data/main";
/// 国内直连腾讯云广州 COS 镜像（由 GitHub Actions 每 6 小时从上游校验同步，免代理直连）。
pub const COS_MIRROR: &str =
    "https://kotone-1258931230.cos.ap-guangzhou.myqcloud.com/releases/data/aramhex-data";
/// 下载地址优先级：国内广州 COS 镜像第一，其余国内代理/CDN 镜像其次，官方 raw.githubusercontent.com 兜底
/// （所有文件均用 latest.json 里的 SHA-256 校验）。
pub const MIRRORS: &[&str] = &[
    COS_MIRROR,
    "https://ghfast.top/https://raw.githubusercontent.com/czgreat/aramhex-data/main",
    "https://gh-proxy.com/https://raw.githubusercontent.com/czgreat/aramhex-data/main",
    "https://gcore.jsdelivr.net/gh/czgreat/aramhex-data@main",
    "https://cdn.jsdelivr.net/gh/czgreat/aramhex-data@main",
    RAW,
];
/// 平滑用的 k（AGENTS.md 建议 300 左右）。
pub const SMOOTH_K: f64 = 300.0;

/// `latest.json`。
#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    pub path: String,
    pub patch: String,
    pub seq: i64,
    pub snapshot_at: String,
    pub matches: i64,
    /// 文件名 → SHA-256。
    pub files: HashMap<String, String>,
}

pub fn parse_latest(v: &Value) -> Option<Latest> {
    let path = v.get("path")?.as_str()?.to_string();
    // 只认 patches/<版本>/<规则> 这样的相对目录，免得被带到别处
    if path.contains("..")
        || path.starts_with('/')
        || !path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_'))
    {
        return None;
    }
    Some(Latest {
        patch: v.get("patch").and_then(Value::as_str).unwrap_or("").into(),
        seq: v.get("seq").and_then(Value::as_i64).unwrap_or(0),
        snapshot_at: v
            .get("snapshot_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        matches: v.get("matches").and_then(Value::as_i64).unwrap_or(0),
        files: v
            .get("files")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, f)| Some((k.clone(), f.get("sha256")?.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        path,
    })
}

/// 下载的文件和 `latest.json` 里的 SHA-256 对得上吗（没写 SHA-256 的不收）。
pub fn verify(latest: &Latest, file: &str, bytes: &[u8]) -> bool {
    let Some(expected) = latest.files.get(file) else {
        return false;
    };
    let got = Sha256::digest(bytes);
    let hex: String = got.iter().map(|b| format!("{b:02x}")).collect();
    hex.eq_ignore_ascii_case(expected)
}

/// 一个英雄在海斗的总体数据。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hero {
    pub games: i64,
    pub wins: i64,
    pub win_rate: f64,
    pub pick_rate: f64,
    pub rank: i64,
}

/// 一个海克斯。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Augment {
    pub name: String,
    /// silver / gold / prismatic。
    pub rarity: String,
}

/// 英雄 × 海克斯的一格。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub games: i64,
    pub wins: i64,
}

/// 海斗的一套核心三件（`core_builds.json`：先后做出的前三件传说装备，已按推荐顺序排好，每个英雄最多 3 套）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreBuild {
    pub items: Vec<i64>,
    pub games: i64,
    pub wins: i64,
    /// 胜率（0..1，文件里的 `win`）。
    pub win_rate: f64,
    /// 选用率（0..1，文件里的 `pick`）。
    pub pick_rate: f64,
}

/// 海斗的一组召唤师技能（`hero_spells.json`：键是按数字排好的 `a+b`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpellPair {
    pub spells: [i64; 2],
    pub games: i64,
    pub wins: i64,
    pub win_rate: f64,
    pub low_sample: bool,
}

/// 读好的一份数据。
#[derive(Debug, Clone, Default)]
pub struct Dataset {
    pub patch: String,
    pub snapshot_at: String,
    pub matches: i64,
    pub heroes: HashMap<i64, Hero>,
    pub augments: HashMap<i64, Augment>,
    pub cells: HashMap<i64, HashMap<i64, Cell>>,
    /// 海斗出装（`core_builds.json`，可选文件：16.22 起才有；没有时空，[`Dataset::add_builds`]）。
    pub core_builds: HashMap<i64, Vec<CoreBuild>>,
    /// 海斗的召唤师技能（`hero_spells.json`，可选文件）。
    pub spells: HashMap<i64, Vec<SpellPair>>,
}

fn i(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn f(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn id(key: &str) -> Option<i64> {
    key.parse().ok().filter(|x: &i64| *x > 0)
}

impl Dataset {
    pub fn from_json(latest: &Latest, heroes: &Value, augments: &Value, cells: &Value) -> Self {
        let obj = |v: &Value| v.as_object().cloned().unwrap_or_default();
        Self {
            patch: latest.patch.clone(),
            snapshot_at: latest.snapshot_at.clone(),
            matches: latest.matches,
            heroes: obj(heroes)
                .iter()
                .filter_map(|(k, h)| {
                    Some((
                        id(k)?,
                        Hero {
                            games: i(h, "games"),
                            wins: i(h, "wins"),
                            win_rate: f(h, "win_rate"),
                            pick_rate: f(h, "pick_rate"),
                            rank: i(h, "rank"),
                        },
                    ))
                })
                .collect(),
            augments: obj(augments)
                .iter()
                .filter_map(|(k, a)| {
                    Some((
                        id(k)?,
                        Augment {
                            name: a.get("name")?.as_str()?.to_string(),
                            rarity: a
                                .get("rarity")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        },
                    ))
                })
                .collect(),
            cells: obj(cells)
                .iter()
                .filter_map(|(k, row)| {
                    let row = row.as_object()?;
                    Some((
                        id(k)?,
                        row.iter()
                            .filter_map(|(a, c)| {
                                Some((
                                    id(a)?,
                                    Cell {
                                        games: i(c, "games"),
                                        wins: i(c, "wins"),
                                    },
                                ))
                            })
                            .collect(),
                    ))
                })
                .collect(),
            core_builds: HashMap::new(),
            spells: HashMap::new(),
        }
    }

    /// 加上两个可选文件：`core_builds.json`（英雄 → `[{items, games, wins, win, pick}]`）和 `hero_spells.json`
    /// （英雄 → `{"4+32": {games, wins, win_rate, low_sample}}`）。读不懂的跳过；缺的文件传 `Value::Null`。
    /// 照 aramhex-data 的 AGENTS.md（“文件格式”一节）。选人卡片的海斗出装和一键导入用（ADR 043 B 轮）。
    pub fn add_builds(&mut self, core_builds: &Value, spells: &Value) {
        let obj = |v: &Value| v.as_object().cloned().unwrap_or_default();
        self.core_builds = obj(core_builds)
            .iter()
            .filter_map(|(k, list)| {
                let builds: Vec<CoreBuild> = list
                    .as_array()?
                    .iter()
                    .filter_map(|b| {
                        let items: Vec<i64> = b
                            .get("items")?
                            .as_array()?
                            .iter()
                            .filter_map(|x| match x {
                                Value::String(s) => s.parse().ok(),
                                other => other.as_i64(),
                            })
                            .filter(|x: &i64| *x > 0)
                            .collect();
                        (!items.is_empty()).then(|| CoreBuild {
                            items,
                            games: i(b, "games"),
                            wins: i(b, "wins"),
                            win_rate: f(b, "win"),
                            pick_rate: f(b, "pick"),
                        })
                    })
                    .collect();
                (!builds.is_empty()).then(|| (id(k).unwrap_or(0), builds))
            })
            .filter(|(k, _)| *k > 0)
            .collect();
        self.spells = obj(spells)
            .iter()
            .filter_map(|(k, row)| {
                let mut pairs: Vec<SpellPair> = row
                    .as_object()?
                    .iter()
                    .filter_map(|(pair, c)| {
                        let (a, b) = pair.split_once('+')?;
                        let (mut a, mut b): (i64, i64) =
                            (a.trim().parse().ok()?, b.trim().parse().ok()?);
                        // 闪现（4）放前面（和 101 的一样，照 Akari）
                        if b == 4 && a != 4 {
                            std::mem::swap(&mut a, &mut b);
                        }
                        Some(SpellPair {
                            spells: [a, b],
                            games: i(c, "games"),
                            wins: i(c, "wins"),
                            win_rate: f(c, "win_rate"),
                            low_sample: c
                                .get("low_sample")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        })
                    })
                    .collect();
                // 用的人最多的在前（固定规则：照选用的局数排，一样多时照编号）
                pairs.sort_by(|x, y| y.games.cmp(&x.games).then(x.spells.cmp(&y.spells)));
                Some((id(k)?, pairs)).filter(|(_, p)| !p.is_empty())
            })
            .collect();
    }

    /// 这个英雄海斗里用得最多的召唤师技能（闪现放前面）；没有数据时 None。
    pub fn top_spells(&self, hero: i64) -> Option<&SpellPair> {
        self.spells.get(&hero)?.first()
    }

    pub fn is_empty(&self) -> bool {
        self.heroes.is_empty()
    }

    /// 这个英雄拿这个海克斯的分（[`score`]）；没有数据时 None。
    pub fn score(&self, hero: i64, augment: i64) -> Option<AugmentScore> {
        let base = self.heroes.get(&hero)?.win_rate;
        let cell = self.cells.get(&hero)?.get(&augment)?;
        Some(score(base, *cell))
    }

    /// 这个英雄最好的几个海克斯（按分数，样本至少 `min_games` 局）。
    pub fn best_for(&self, hero: i64, limit: usize, min_games: i64) -> Vec<(i64, AugmentScore)> {
        let Some(base) = self.heroes.get(&hero).map(|h| h.win_rate) else {
            return Vec::new();
        };
        let mut out: Vec<(i64, AugmentScore)> = self
            .cells
            .get(&hero)
            .map(|row| {
                row.iter()
                    .filter(|(_, c)| c.games >= min_games)
                    .map(|(a, c)| (*a, score(base, *c)))
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by(|a, b| b.1.smoothed.total_cmp(&a.1.smoothed));
        out.truncate(limit);
        out
    }

    /// 按名字找海克斯（截图识别出来的名字；去掉空白比较）。
    pub fn augment_by_name(&self, name: &str) -> Option<i64> {
        let want: String = name.chars().filter(|c| !c.is_whitespace()).collect();
        if want.is_empty() {
            return None;
        }
        self.augments
            .iter()
            .find(|(_, a)| {
                a.name
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
                    == want
            })
            .map(|(id, _)| *id)
    }
}

/// 一个海克斯给一个英雄的分。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AugmentScore {
    pub games: i64,
    /// 原始胜率（0..1）。
    pub win_rate: f64,
    /// 平滑后的胜率。
    pub smoothed: f64,
    /// 比这个英雄的平均高（正）/ 低（负）几个百分点（平滑后）。
    pub delta: f64,
    /// 样本少（不到 k 局）。
    pub low_sample: bool,
}

pub fn score(hero_win_rate: f64, cell: Cell) -> AugmentScore {
    let games = cell.games.max(0) as f64;
    let raw = if games > 0.0 {
        cell.wins as f64 / games
    } else {
        hero_win_rate
    };
    let smoothed = (cell.wins as f64 + hero_win_rate * SMOOTH_K) / (games + SMOOTH_K);
    AugmentScore {
        games: cell.games,
        win_rate: (raw * 1e4).round() / 1e4,
        smoothed: (smoothed * 1e4).round() / 1e4,
        delta: ((smoothed - hero_win_rate) * 1000.0).round() / 10.0,
        low_sample: games < SMOOTH_K,
    }
}

/// 页面上要写的署名。
pub fn attribution(d: &Dataset) -> String {
    format!(
        "海斗数据：{REPO}（{LICENSE}，版本 {}，截至 {}，{} 局）",
        d.patch, d.snapshot_at, d.matches
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn latest() -> Latest {
        parse_latest(
            &json!({"path": "patches/16.23/normal", "patch": "16.23", "seq": 20,
            "snapshot_at": "2026-11-20T08:00:00+08:00", "matches": 4991976,
            "files": {"heroes.json": {"sha256": "abc"}}}),
        )
        .unwrap()
    }

    #[test]
    fn latest_and_verify() {
        let l = latest();
        assert_eq!(l.path, "patches/16.23/normal");
        assert_eq!(l.seq, 20);
        assert!(parse_latest(&json!({"path": "../etc"})).is_none());
        assert!(parse_latest(&json!({"path": "https://x"})).is_none());
        let mut l = l;
        // sha256("hi")
        l.files.insert(
            "x.json".into(),
            "8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4".into(),
        );
        assert!(verify(&l, "x.json", b"hi"));
        assert!(!verify(&l, "x.json", b"ho"));
        assert!(!verify(&l, "y.json", b"hi"), "没写 SHA-256 的不收");
    }

    #[test]
    fn scores_are_smoothed_against_the_hero() {
        let d = Dataset::from_json(
            &latest(),
            &json!({"39": {"games": 100000, "wins": 50000, "win_rate": 0.5, "pick_rate": 0.01, "rank": 3}}),
            &json!({"1001": {"name": "泰坦的坚决", "rarity": "prismatic"}, "1002": {"name": "尖端发明家", "rarity": "gold"}}),
            &json!({"39": {"1001": {"games": 3000, "wins": 1800}, "1002": {"games": 30, "wins": 30}}}),
        );
        let big = d.score(39, 1001).unwrap();
        assert!(!big.low_sample);
        assert!(big.delta > 8.0 && big.delta < 10.0, "{big:?}");
        // 30 局全胜：样本少，平滑后只高一点点
        let small = d.score(39, 1002).unwrap();
        assert!(small.low_sample && small.win_rate == 1.0);
        assert!(small.delta < big.delta);
        assert!(d.score(39, 9999).is_none());
        assert_eq!(d.best_for(39, 5, 100).len(), 1);
        assert_eq!(d.augment_by_name("泰坦的 坚决"), Some(1001));
        assert!(attribution(&d).contains("CC BY-NC 4.0"));
        assert!(
            d.core_builds.is_empty() && d.spells.is_empty(),
            "两个可选文件没加时是空的"
        );
    }

    /// 海斗出装和召唤师技能（照 2026-11-26 的 `patches/16.23/normal` 里艾瑞莉娅那几行的样子）：核心三件照文件的顺序，
    /// 召唤师技能按局数排、用得最多的在前；读不懂的跳过。
    #[test]
    fn core_builds_and_spells_for_mayhem() {
        let mut d = Dataset::from_json(&latest(), &json!({}), &json!({}), &json!({}));
        d.add_builds(
            &json!({
                "39": [
                    {"games": 33719, "items": ["3153", "6333", "2517"], "ordered": true, "pick": 0.0296, "win": 0.5727, "wins": 19313},
                    {"games": 38698, "items": ["3153", "3078", "6333"], "ordered": true, "pick": 0.0339, "win": 0.5214, "wins": 20178},
                    {"games": 1, "items": [], "win": 0.5}
                ],
                "x": [{"items": ["1"]}],
                "157": "坏的"
            }),
            &json!({
                "39": {
                    "1+4": {"games": 339, "low_sample": true, "win_rate": 0.4719, "wins": 160},
                    "4+32": {"games": 52000, "low_sample": false, "win_rate": 0.5101, "wins": 26525},
                    "14+4": {"games": 9000, "low_sample": false, "win_rate": 0.49, "wins": 4410},
                    "坏": {"games": 1}
                }
            }),
        );
        let builds = &d.core_builds[&39];
        assert_eq!(builds.len(), 2, "没装备的那一条跳过");
        assert_eq!(builds[0].items, [3153, 6333, 2517]);
        assert!((builds[0].win_rate - 0.5727).abs() < 1e-9);
        assert_eq!(d.core_builds.len(), 1, "id 不是数字的、不是列表的跳过");
        let top = d.top_spells(39).unwrap();
        assert_eq!(top.spells, [4, 32]);
        assert_eq!(top.games, 52000);
        assert_eq!(d.spells[&39].len(), 3);
        assert_eq!(d.spells[&39][2].spells, [4, 1], "闪现放前面");
        assert!(d.top_spells(157).is_none());
    }
}
