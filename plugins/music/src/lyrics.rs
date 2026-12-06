//! LRC 歌词解析：支持标准 `[mm:ss.xx]` / `[mm:ss.xxx]`、同一行多时间标签、合并原文与译文（`tlyric`）、
//! `[offset:…]` 偏移以及纯音乐 / 无时间戳歌词识别。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 歌词的一行（带毫秒时间戳；有译文时带 `translation`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
}

/// 一首歌解析后的歌词。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    /// 是否有逐行时间戳。
    pub synced: bool,
    /// 是否为纯音乐。
    pub instrumental: bool,
    /// 按 `time_ms` 升序排列的同步歌词行（无时间戳或纯音乐时为空）。
    pub lines: Vec<LyricLine>,
    /// 纯文本歌词（无时间戳原文或同步行拼接）。
    pub plain: String,
}

/// 合并翻译时的最大时间戳误差（毫秒）：网易云 `tlyric` 偶尔与原文差 10–30 ms。
const TRANSLATION_TOLERANCE_MS: u64 = 50;

/// 从网易云 `/api/song/lyric` 响应 JSON 解析歌词。
pub fn parse_netease_lyrics(value: &Value) -> Lyrics {
    let nolyric = value["nolyric"].as_bool().unwrap_or(false)
        || value["pureMusic"].as_bool().unwrap_or(false);
    let lrc = value["lrc"]["lyric"].as_str().unwrap_or("");
    let tlyric = value["tlyric"]["lyric"].as_str();
    let mut parsed = parse_lrc(lrc, tlyric);
    if nolyric && parsed.lines.is_empty() && parsed.plain.is_empty() {
        parsed.instrumental = true;
        parsed.synced = false;
    }
    parsed
}

/// 解析 LRC 原文与可选译文 `tlyric`。
pub fn parse_lrc(lrc: &str, tlyric: Option<&str>) -> Lyrics {
    let raw = lrc.trim();
    if raw.is_empty() {
        return Lyrics::default();
    }

    let (orig_timed, orig_plain) = parse_single_lrc(raw);
    if orig_timed.is_empty() {
        if is_instrumental_text(&orig_plain) {
            return Lyrics {
                synced: false,
                instrumental: true,
                lines: Vec::new(),
                plain: orig_plain,
            };
        }
        return Lyrics {
            synced: false,
            instrumental: false,
            lines: Vec::new(),
            plain: orig_plain,
        };
    }

    // 仅含“纯音乐，请欣赏”等占位句
    if orig_timed.len() == 1 && is_instrumental_text(&orig_timed[0].1) {
        return Lyrics {
            synced: false,
            instrumental: true,
            lines: Vec::new(),
            plain: orig_timed[0].1.clone(),
        };
    }

    let translations = tlyric
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|t| parse_single_lrc(t).0)
        .unwrap_or_default();

    let mut used = vec![false; translations.len()];
    let mut lines = Vec::with_capacity(orig_timed.len());
    for (time_ms, text) in orig_timed {
        let translation = match_translation(time_ms, &translations, &mut used);
        lines.push(LyricLine {
            time_ms,
            text,
            translation,
        });
    }

    let plain = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    Lyrics {
        synced: true,
        instrumental: false,
        lines,
        plain,
    }
}

fn is_instrumental_text(text: &str) -> bool {
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '，' | ',' | '。' | '!' | '！'))
        .collect();
    matches!(
        compact.as_str(),
        "纯音乐请欣赏" | "纯音乐敬请聆听" | "纯音乐无歌词" | "纯音乐"
    )
}

fn match_translation(
    time_ms: u64,
    translations: &[(u64, String)],
    used: &mut [bool],
) -> Option<String> {
    if translations.is_empty() {
        return None;
    }
    let mut best: Option<(usize, u64)> = None;
    for (i, (t_ms, _)) in translations.iter().enumerate() {
        if used[i] {
            continue;
        }
        let diff = time_ms.abs_diff(*t_ms);
        if diff <= TRANSLATION_TOLERANCE_MS && best.is_none_or(|(_, b)| diff < b) {
            best = Some((i, diff));
            if diff == 0 {
                break;
            }
        }
    }
    let (idx, _) = best?;
    used[idx] = true;
    Some(translations[idx].1.clone())
}

/// 解析单份 LRC：返回 `(按时间排序的同步行, 去掉标签后的纯文本)`。
fn parse_single_lrc(input: &str) -> (Vec<(u64, String)>, String) {
    let mut offset_ms: i64 = 0;
    let mut timed: Vec<(u64, usize, String)> = Vec::new();
    let mut plain_lines: Vec<String> = Vec::new();
    let mut seq: usize = 0;

    for raw_line in input.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }

        // 跳过 JSON 样式元数据（网易云偶见 `{"t":0,"c":[...]}` 行）
        if line.starts_with('{') && line.ends_with('}') {
            continue;
        }

        let mut rest = line;
        let mut timestamps: Vec<u64> = Vec::new();
        let mut saw_meta = false;

        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close];
            if let Some(ms) = parse_timestamp(tag) {
                timestamps.push(ms);
                rest = &rest[close + 1..];
            } else if let Some(meta_offset) = parse_offset_tag(tag) {
                offset_ms = meta_offset;
                saw_meta = true;
                rest = &rest[close + 1..];
            } else if is_metadata_tag(tag) {
                saw_meta = true;
                rest = &rest[close + 1..];
            } else {
                break;
            }
        }

        let text = rest.trim();
        if !timestamps.is_empty() {
            if !text.is_empty() {
                for ts in timestamps {
                    seq += 1;
                    timed.push((ts, seq, text.to_string()));
                }
            }
        } else if !saw_meta && !text.is_empty() {
            plain_lines.push(text.to_string());
        }
    }

    if offset_ms != 0 {
        for (ts, _, _) in &mut timed {
            let adjusted = (*ts as i64).saturating_add(offset_ms);
            *ts = adjusted.max(0) as u64;
        }
    }

    timed.sort_by_key(|(ts, order, _)| (*ts, *order));
    let synced = timed.into_iter().map(|(ts, _, text)| (ts, text)).collect();
    (synced, plain_lines.join("\n"))
}

/// 解析时间标签：`mm:ss` / `mm:ss.x` / `mm:ss.xx` / `mm:ss.xxx` / `mm:ss:xx`。
fn parse_timestamp(tag: &str) -> Option<u64> {
    let tag = tag.trim();
    let (min_str, rest) = tag.split_once(':')?;
    if min_str.is_empty() || !min_str.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let minutes: u64 = min_str.parse().ok()?;

    let (sec_str, frac_str) = if let Some((s, f)) = rest.split_once('.') {
        (s, Some(f))
    } else if let Some((s, f)) = rest.split_once(':') {
        (s, Some(f))
    } else {
        (rest, None)
    };

    if sec_str.is_empty() || sec_str.len() > 2 || !sec_str.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let seconds: u64 = sec_str.parse().ok()?;
    if seconds >= 60 {
        return None;
    }

    let millis: u64 = match frac_str {
        None => 0,
        Some(f) if f.is_empty() || !f.chars().all(|c| c.is_ascii_digit()) => return None,
        Some(f) => {
            let digits: &str = if f.len() > 3 { &f[..3] } else { f };
            let val: u64 = digits.parse().ok()?;
            match digits.len() {
                1 => val * 100,
                2 => val * 10,
                3 => val,
                _ => return None,
            }
        }
    };

    minutes
        .checked_mul(60_000)?
        .checked_add(seconds * 1000)?
        .checked_add(millis)
}

fn parse_offset_tag(tag: &str) -> Option<i64> {
    let (key, val) = tag.split_once(':')?;
    if !key.trim().eq_ignore_ascii_case("offset") {
        return None;
    }
    val.trim().parse::<i64>().ok()
}

fn is_metadata_tag(tag: &str) -> bool {
    let Some((key, _)) = tag.split_once(':') else {
        return false;
    };
    let key = key.trim();
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_standard_timestamps_and_multiple_tags_per_line() {
        let lrc = "\
[ti:晴天]
[ar:周杰伦]
[00:01.5]故事的小黄花
[00:12.34][01:23.456]从出生那年就飘着
[00:05:20]童年的荡秋千
[00:20]随记忆一直晃到现在
[bad:line:nope
[99:99.00]非法秒数
";
        let parsed = parse_lrc(lrc, None);
        assert!(parsed.synced);
        assert!(!parsed.instrumental);
        let got: Vec<(u64, &str)> = parsed
            .lines
            .iter()
            .map(|l| (l.time_ms, l.text.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (1_500, "故事的小黄花"),
                (5_200, "童年的荡秋千"),
                (12_340, "从出生那年就飘着"),
                (20_000, "随记忆一直晃到现在"),
                (83_456, "从出生那年就飘着"),
            ]
        );
        assert!(parsed.plain.contains("故事的小黄花"));
    }

    #[test]
    fn merges_translations_within_tolerance() {
        let lrc = "\
[00:10.00]Hello world
[00:15.50]Good night
[00:20.00]Only original
";
        let tlyric = "\
[00:10.02]你好世界
[00:15.50]晚安
[00:30.00]孤立译文
";
        let parsed = parse_lrc(lrc, Some(tlyric));
        assert!(parsed.synced);
        assert_eq!(parsed.lines.len(), 3);
        assert_eq!(parsed.lines[0].translation.as_deref(), Some("你好世界"));
        assert_eq!(parsed.lines[1].translation.as_deref(), Some("晚安"));
        assert_eq!(parsed.lines[2].translation, None);
    }

    #[test]
    fn detects_instrumental_and_unsynced_lyrics() {
        let inst = parse_netease_lyrics(&json!({"nolyric": true}));
        assert!(inst.instrumental);
        assert!(!inst.synced);
        assert!(inst.lines.is_empty());

        let inst_text = parse_lrc("[00:00.00]纯音乐，请欣赏", None);
        assert!(inst_text.instrumental);
        assert!(!inst_text.synced);

        let plain = parse_lrc("第一行没有时间戳\n第二行也没有", None);
        assert!(!plain.synced);
        assert!(!plain.instrumental);
        assert!(plain.lines.is_empty());
        assert_eq!(plain.plain, "第一行没有时间戳\n第二行也没有");

        let empty = parse_lrc("   \n\t ", None);
        assert!(!empty.synced);
        assert!(!empty.instrumental);
        assert!(empty.plain.is_empty());
    }

    #[test]
    fn applies_offset_and_skips_json_meta_lines() {
        let lrc = "\
{\"t\":0,\"c\":[{\"tx\":\"作词 : 测试\"}]}
[offset:500]
[00:01.00]第一句
[00:02.00]第二句
";
        let parsed = parse_lrc(lrc, None);
        assert!(parsed.synced);
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].time_ms, 1_500);
        assert_eq!(parsed.lines[1].time_ms, 2_500);
    }
}
