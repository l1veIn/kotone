//! 控制台通道的开关（ADR 032 决定 3，ADR 069 第 4 期从本体的旧「游戏」页搬进游戏库的页面）：游戏的按键数据里声明了
//! `console`（Source 2 游戏，例如 Dota 2）时，玩家在游戏库的页面上打开它 = 在游戏的 `autoexec.cfg` 末尾加 Kotone 那一行
//! （`bind "F23" "exec kotone_say" // Kotone <写入时间>`），关掉 = 删掉那一行。开关就是那一行，不另存设置；发聊天时走不走
//! 控制台由地基每次自己判断（读同一行）。
//!
//! - 只在游戏没运行时改；改已有的 `autoexec.cfg` 前先备份到游戏库数据目录的 `backups/<毫秒>/<盘符>/<原路径>`（以前在
//!   `<KOTONE_HOME>/agent/backups`，照 ADR 030 的样子）。往游戏目录只写 `autoexec.cfg` 和 `kotone_say.cfg` 两个文件。
//! - 写入时间照以前写本地时间、带时区（`2026-12-03 10:04:05 +08:00`）：页面上照原样显示，玩家看的是自己的钟点；地基按
//!   `%Y-%m-%d %H:%M:%S %:z` 读，比的是绝对时间（游戏进程是不是在这之后开的）。
//! - 那一行的写法、认法和地基（`kotone-platform-windows` 的 `console_chat`）一字不差：外壳有测试拿地基的 `find_bind` 读这里
//!   写的行。插件不依赖本体，所以这几行纯函数照抄过来。

use std::path::{Path, PathBuf};

use kotone_plugin::manifest::ConsoleKeys;
use serde::Serialize;

/// 每次发送写的文件（在游戏的 cfg 目录里）。
pub const SAY_FILE: &str = "kotone_say.cfg";
/// 游戏启动时自动执行的配置。
pub const AUTOEXEC_FILE: &str = "autoexec.cfg";
const EXEC: &str = "exec kotone_say";
const MARKER: &str = "// Kotone";

/// 一个时刻（Unix 毫秒）写成这台电脑的本地时间，带时区：`YYYY-MM-DD HH:MM:SS ±HH:MM`（和以前本体写的一样）。
pub fn stamp(unix_ms: i64) -> String {
    let offset = chrono::DateTime::from_timestamp_millis(unix_ms)
        .map(|t| {
            use chrono::Offset;
            t.with_timezone(&chrono::Local)
                .offset()
                .fix()
                .local_minus_utc()
        })
        .unwrap_or(0);
    stamp_at(unix_ms, offset)
}

/// 一个时刻写成某个时区（比 UTC 早 `offset_secs` 秒）的 `YYYY-MM-DD HH:MM:SS ±HH:MM`。
pub fn stamp_at(unix_ms: i64, offset_secs: i32) -> String {
    let secs = unix_ms.div_euclid(1000) + i64::from(offset_secs);
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    let (y, m, d) = civil(days);
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let zone = offset_secs.unsigned_abs() / 60;
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} {sign}{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        zone / 60,
        zone % 60
    )
}

/// 读回 `YYYY-MM-DD HH:MM:SS ±HH:MM`（地基写的本地时间也认）：Unix 毫秒。
pub fn parse_stamp(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, rest) = text.split_once(' ')?;
    let (time, zone) = rest.trim().split_once(' ')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (hh, mm, ss) = (t.next()??, t.next()??, t.next()??);
    let zone = zone.trim();
    let sign = match zone.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let (zh, zm) = zone[1..].split_once(':')?;
    let offset = sign * (zh.parse::<i64>().ok()? * 3600 + zm.parse::<i64>().ok()? * 60);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let days = days_from_civil(y, m, day);
    Some((days * 86_400 + hh * 3600 + mm * 60 + ss - offset) * 1000)
}

// Howard Hinnant 的公历换算（公有领域算法）。
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `autoexec.cfg` 里 Kotone 的那一行（不含换行）。
pub fn bind_line(trigger_key: &str, unix_ms: i64) -> String {
    format!(
        "bind \"{trigger_key}\" \"{EXEC}\" {MARKER} {}",
        stamp(unix_ms)
    )
}

/// 认出来的 Kotone 那一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KotoneBind {
    pub key: String,
    /// 写的时间（原样）和它的 Unix 毫秒；玩家改坏了是 None。
    pub written_at: Option<(String, i64)>,
}

fn kotone_line(line: &str) -> Option<KotoneBind> {
    let line = line.trim();
    let (command, comment) = line.split_once(MARKER)?;
    let command = command.trim();
    if !command.to_ascii_lowercase().starts_with("bind") || !command.contains(EXEC) {
        return None;
    }
    let rest = command[4..].trim_start();
    let key = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or(""),
        None => rest.split_whitespace().next().unwrap_or(""),
    }
    .to_string();
    let comment = comment.trim();
    let written_at = parse_stamp(comment).map(|ms| (comment.to_string(), ms));
    Some(KotoneBind { key, written_at })
}

/// 最后一行 Kotone 的绑定（和游戏执行顺序一致）。
pub fn find_bind(autoexec: &[u8]) -> Option<KotoneBind> {
    autoexec
        .split(|&b| b == b'\n')
        .rev()
        .find_map(|line| kotone_line(&String::from_utf8_lossy(line)))
}

/// 去掉所有 Kotone 的绑定行；别的内容一个字节都不动。
pub fn without_bind(autoexec: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(autoexec.len());
    for line in autoexec.split_inclusive(|&b| b == b'\n') {
        if kotone_line(&String::from_utf8_lossy(line)).is_none() {
            out.extend_from_slice(line);
        }
    }
    out
}

/// 加上 Kotone 的绑定行：先去掉旧的，再追加在末尾；沿用文件原来的换行风格。
pub fn with_bind(autoexec: &[u8], line: &str) -> Vec<u8> {
    let mut out = without_bind(autoexec);
    let eol: &[u8] = if autoexec.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.extend_from_slice(eol);
    }
    out.extend_from_slice(line.as_bytes());
    out.extend_from_slice(eol);
    out
}

/// `<安装目录>/<cfg 目录>`（cfg 目录已经过插件标准的检查：相对、以 cfg 结尾）。
pub fn cfg_dir_in(install_dir: &Path, console: &ConsoleKeys) -> PathBuf {
    let mut dir = install_dir.to_path_buf();
    for part in console.cfg_dir.split(['/', '\\']).filter(|p| !p.is_empty()) {
        dir.push(part);
    }
    dir
}

/// 改文件前备份的目标：`<backups>/<毫秒>/<盘符>/<原路径>`。
pub fn backup_path(backups: &Path, stamp_ms: i64, path: &Path) -> PathBuf {
    use std::path::Component;
    let mut dest = backups.join(stamp_ms.to_string());
    for c in path.components() {
        match c {
            Component::Prefix(p) => {
                let s = p.as_os_str().to_string_lossy();
                let s = s.trim_start_matches(r"\\?\");
                if let Some(unc) = s.strip_prefix(r"\\").or_else(|| s.strip_prefix("UNC\\")) {
                    dest.push("UNC");
                    for part in unc.split('\\').filter(|p| !p.is_empty()) {
                        dest.push(part);
                    }
                } else {
                    dest.push(s.trim_end_matches(':'));
                }
            }
            Component::Normal(n) => dest.push(n),
            _ => {}
        }
    }
    dest
}

/// 开关落到 cfg 目录里的两个文件（调用方已确认游戏没运行）。
pub fn write_switch(
    cfg: &Path,
    trigger_key: &str,
    enabled: bool,
    backups: &Path,
    now_ms: i64,
) -> Result<(), String> {
    if !cfg.is_dir() {
        return Err(format!("游戏目录里没有 {}", cfg.display()));
    }
    let autoexec_path = cfg.join(AUTOEXEC_FILE);
    let say_path = cfg.join(SAY_FILE);
    let old = match std::fs::read(&autoexec_path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("读 {} 失败：{e}", autoexec_path.display())),
    };
    let next = if enabled {
        Some(with_bind(
            old.as_deref().unwrap_or_default(),
            &bind_line(trigger_key, now_ms),
        ))
    } else {
        old.as_deref()
            .filter(|bytes| find_bind(bytes).is_some())
            .map(without_bind)
    };
    if let Some(next) = next {
        if let Some(old) = &old {
            let dest = backup_path(backups, now_ms, &autoexec_path);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("建备份目录失败：{e}"))?;
            }
            std::fs::write(&dest, old).map_err(|e| format!("备份 autoexec.cfg 失败：{e}"))?;
        }
        std::fs::write(&autoexec_path, next)
            .map_err(|e| format!("写 {} 失败：{e}", autoexec_path.display()))?;
    }
    if enabled {
        std::fs::write(&say_path, b"")
            .map_err(|e| format!("建 {} 失败：{e}", say_path.display()))?;
    } else if say_path.exists() {
        std::fs::remove_file(&say_path)
            .map_err(|e| format!("删 {} 失败：{e}", say_path.display()))?;
    }
    Ok(())
}

/// 页面上显示的状态（和旧「游戏」页一样的几项）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// 这个游戏的按键数据声明了控制台通道。
    pub supported: bool,
    /// Steam 安装目录（没找到 = None）。
    pub install_dir: Option<String>,
    /// 游戏的 cfg 目录（找到安装目录才有）。
    pub cfg_dir: Option<String>,
    /// `autoexec.cfg` 里有 Kotone 那一行。
    pub enabled: bool,
    /// 那一行的写入时间（原样）。
    pub written_at: Option<String>,
    /// 绑的键和按键数据里的触发键不一样（玩家改过文件）。
    pub key_mismatch: bool,
    pub trigger_key: String,
    /// 游戏正在运行（这时不能切换）。
    pub game_running: bool,
    /// 游戏在运行，但是在打开开关之前开的（重启游戏后生效）。
    pub needs_restart: bool,
}

/// 算状态要的、从电脑上看到的：安装目录、游戏在不在跑、最早的游戏进程什么时候开的。
pub struct Seen {
    pub install_dir: Option<PathBuf>,
    pub running: bool,
    pub started_ms: Option<i64>,
}

/// 照看到的算状态（读 `autoexec.cfg`）。
pub fn status(console: Option<&ConsoleKeys>, seen: &Seen) -> Status {
    let trigger_key = console.map(|c| c.trigger_key.clone()).unwrap_or_default();
    let mut status = Status {
        supported: console.is_some(),
        install_dir: None,
        cfg_dir: None,
        enabled: false,
        written_at: None,
        key_mismatch: false,
        trigger_key,
        game_running: false,
        needs_restart: false,
    };
    let Some(console) = console else {
        return status;
    };
    status.game_running = seen.running;
    let Some(install) = &seen.install_dir else {
        return status;
    };
    status.install_dir = Some(install.to_string_lossy().into_owned());
    let cfg = cfg_dir_in(install, console);
    status.cfg_dir = Some(cfg.to_string_lossy().into_owned());
    let bind = std::fs::read(cfg.join(AUTOEXEC_FILE))
        .ok()
        .and_then(|text| find_bind(&text));
    if let Some(bind) = bind {
        status.enabled = true;
        status.key_mismatch = !bind.key.eq_ignore_ascii_case(console.trigger_key.trim());
        status.written_at = bind.written_at.as_ref().map(|(text, _)| text.clone());
        if status.game_running {
            status.needs_restart = match (seen.started_ms, bind.written_at.map(|(_, ms)| ms)) {
                (Some(started), Some(written)) => started <= written,
                _ => true,
            };
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn stamps_round_trip_and_read_local_offsets() {
        // 2026-12-03 02:04:05 UTC
        let ms = 1_796_263_445_000;
        assert_eq!(stamp_at(ms, 0), "2026-12-03 02:04:05 +00:00");
        assert_eq!(stamp_at(ms, 8 * 3600), "2026-12-03 10:04:05 +08:00");
        assert_eq!(
            stamp_at(ms, -(5 * 3600 + 1800)),
            "2026-12-02 20:34:05 -05:30"
        );
        assert_eq!(stamp_at(0, 8 * 3600), "1970-01-01 08:00:00 +08:00");
        // 写的是这台电脑的本地时间，读回同一个时刻
        let text = stamp(ms);
        assert_eq!(parse_stamp(&text), Some(ms));
        let offset = chrono::Local
            .timestamp_millis_opt(ms)
            .unwrap()
            .format("%:z")
            .to_string();
        assert!(text.ends_with(&offset), "{text} 是本地时间（{offset}）");
        // 地基以前写的本地时间（+08:00）也读得回同一个时刻
        assert_eq!(parse_stamp("2026-12-03 10:04:05 +08:00"), Some(ms));
        assert_eq!(parse_stamp("1970-01-01 00:00:00 +00:00"), Some(0));
        assert_eq!(
            parse_stamp("2024-02-29 23:59:59 -05:30"),
            Some(1_709_270_999_000)
        );
        assert_eq!(parse_stamp("坏了"), None);
    }

    #[test]
    fn enabling_twice_keeps_one_line_and_disabling_removes_only_ours() {
        let line = bind_line("F23", 0);
        assert_eq!(
            line,
            format!("bind \"F23\" \"exec kotone_say\" // Kotone {}", stamp(0))
        );
        let original = b"sv_cheats 0\r\nbind \"F1\" \"say hi\"\r\n";
        let once = with_bind(original, &line);
        let twice = with_bind(&once, &bind_line("F23", 1000));
        assert_eq!(
            String::from_utf8_lossy(&twice)
                .matches("kotone_say")
                .count(),
            1
        );
        assert!(String::from_utf8_lossy(&twice).ends_with(&format!("{}\r\n", stamp(1000))));
        let bind = find_bind(&twice).unwrap();
        assert_eq!(bind.key, "F23");
        assert_eq!(bind.written_at.unwrap().1, 1000);
        assert_eq!(without_bind(&twice), original.to_vec());
    }

    #[test]
    fn the_switch_writes_two_files_backs_up_first_and_reports_status() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("dota 2 beta");
        let cfg = install.join("game").join("dota").join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join(AUTOEXEC_FILE), b"fps_max 240\n").unwrap();
        let backups = root.path().join("backups");
        let console = ConsoleKeys {
            cfg_dir: "game/dota/cfg".into(),
            trigger_key: "F23".into(),
        };
        let seen = Seen {
            install_dir: Some(install.clone()),
            running: false,
            started_ms: None,
        };
        let before = status(Some(&console), &seen);
        assert!(before.supported && !before.enabled);
        assert!(before.cfg_dir.unwrap().ends_with("cfg"));

        write_switch(&cfg, "F23", true, &backups, 5_000).unwrap();
        let on = status(Some(&console), &seen);
        assert!(on.enabled && !on.key_mismatch);
        assert_eq!(on.written_at, Some(stamp(5_000)));
        assert!(cfg.join(SAY_FILE).is_file());
        let backup = backup_path(&backups, 5_000, &cfg.join(AUTOEXEC_FILE));
        assert_eq!(std::fs::read(backup).unwrap(), b"fps_max 240\n");

        // 游戏在打开开关之前就开着：要重启才生效
        let running = Seen {
            running: true,
            started_ms: Some(4_000),
            ..seen
        };
        assert!(status(Some(&console), &running).needs_restart);

        write_switch(&cfg, "F23", false, &backups, 6_000).unwrap();
        assert_eq!(
            std::fs::read(cfg.join(AUTOEXEC_FILE)).unwrap(),
            b"fps_max 240\n"
        );
        assert!(!cfg.join(SAY_FILE).exists());
        assert!(!status(None, &running).supported);
    }
}
