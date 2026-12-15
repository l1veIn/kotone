//! 时间和 id（core 不引时间 crate；UTC 日历用 Howard Hinnant 算法）。
//!
//! 原来在 `eval.rs` 里；评测搬进 `kotone-stt::hearing` 以后（ADR 056），识别记录、流程日志、游戏配置、诊断还要用，
//! 所以留在 core。

/// 现在的 Unix 时间（毫秒）。以前在 `reminders`（提醒、自动化、用量、识别记录都用它）；ADR 067 第 1 期提醒搬进 `kotone-script`，
/// 它是通用的时钟，留在这里。
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// epoch 天数 → 公历（年, 月, 日）
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn utc_now_parts() -> (i64, u32, u32, u32, u32, u32, u32) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let days = (now.as_secs() / 86400) as i64;
    let secs = (now.as_secs() % 86400) as u32;
    let (y, m, d) = civil_from_days(days);
    (
        y,
        m,
        d,
        secs / 3600,
        secs % 3600 / 60,
        secs % 60,
        now.subsec_millis(),
    )
}

/// ISO 8601 UTC（简化：不带本地时区偏移）
pub fn utc_now_iso() -> String {
    let (y, m, d, hh, mm, ss, _) = utc_now_parts();
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// ISO 8601 UTC（毫秒精度，供流程事件稳定排序）。
pub fn utc_now_iso_millis() -> String {
    let (y, m, d, hh, mm, ss, ms) = utc_now_parts();
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{ms:03}Z")
}

/// 当前时刻往前推 `hours` 小时的 UTC 毫秒时间戳（诊断包时间窗）。
pub fn utc_iso_millis_ago(hours: u64) -> String {
    utc_iso_millis(now_ms().saturating_sub(hours.saturating_mul(3_600_000)))
}

/// 把同一个毫秒边界用于账本、事件筛选和导出清单。
pub fn utc_iso_millis(epoch_ms: u64) -> String {
    let then = std::time::Duration::from_millis(epoch_ms);
    let days = (then.as_secs() / 86400) as i64;
    let secs = (then.as_secs() % 86400) as u32;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{ms:03}Z",
        hh = secs / 3600,
        mm = secs % 3600 / 60,
        ss = secs % 60,
        ms = then.subsec_millis()
    )
}

pub fn utc_compact() -> String {
    let (y, m, d, hh, mm, ss, _) = utc_now_parts();
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

/// 时间戳式会话 ID：YYYYMMDD-HHMMSS-<毫秒尾>
pub fn new_session_id() -> String {
    let (_, _, _, _, _, _, ms) = utc_now_parts();
    format!("{}-{ms:03}", utc_compact())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        // 2026-07-25 = epoch 20659 天（20454 = 2026-01-01，+205 天）
        assert_eq!(civil_from_days(20659), (2026, 7, 25));
        // 闰日：2000-02-29 = epoch 11016 天
        assert_eq!(civil_from_days(11016), (2000, 2, 29));
    }
}
