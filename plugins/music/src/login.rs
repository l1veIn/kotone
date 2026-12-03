//! 网易云的登录过期（ADR 043 D11；第 4 步 4a 照 ADR 068“推送怎么拆”：原来的 `login` 推送 → 事件 + 自带的自动化）。
//!
//! - 什么时候算过期：以前登录过（凭据库里存着登录凭据），网易云却说没登录——启动时查账号查不到（[`expired_account`]），
//!   或者用着用着某个接口回“要登录”（[`lost_login`]）。从没登录过的不算（那是“要登录”，见下面的 [`Needed`]）。
//! - 过期了插件发 `music.login_expired {expiredAt}`；自带的自动化“登录过期提醒”（`automations/login-expired.luau`，默认开）
//!   照它放一张卡片（上面是“登录网易云音乐”按钮），key 是这一次过期的编号 `expiredAt`：同一次过期只有一张。登好了插件发
//!   `music.logged_in {nickname, expiredAt}`，那条自动化用同一个 key 再放一次，卡片原地变成“已登录”。
//! - 这一次过期的编号记在插件数据目录的 `login-expired.json` 里（[`Expiry`]）：Kotone 重启以后（凭据还是过期的）再发一次是同一个
//!   编号、同一张卡片；登好了删掉。不给她留说明：她要放歌时工具会告诉她要登录。
//! - 没过期、只是没登录（从没登录过，或者玩家自己退出了）时她要放歌（第 4 步 4b，ADR 066“chatBanner（网易云“要登录”）→ 一张
//!   卡片”）：插件发 `music.login_needed {neededAt}`（[`Needed`] 防抖：上一次发了 [`NEEDED_QUIET`] 以内不再发，还是那一张），
//!   自带的自动化“要登录提醒”（`automations/login-needed.luau`，默认开）照它放一张带“登录网易云音乐”按钮的卡片，key 是
//!   `neededAt`；登好了 `music.logged_in` 带上 `neededAt`，那张卡片原地变成“已登录”。只在内存里（Kotone 重启以后重新算）。

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::{Account, MusicError};

/// 插件数据目录里记着这次过期的编号。
pub const FILE: &str = "login-expired.json";

/// 启动时查账号的结果说明登录过期了没有：存着登录凭据，网易云却说没有账号。查不到（网络、风控）不算。
pub fn expired_account(stored: bool, account: &Result<Option<Account>, MusicError>) -> bool {
    stored && matches!(account, Ok(None))
}

/// 一个接口出的错说明登录过期了没有：存着登录凭据，网易云却回“要登录”。
pub fn lost_login(stored: bool, error: &MusicError) -> bool {
    stored && matches!(error, MusicError::NeedLogin)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 这一次过期（还没重新登好）的编号：记在数据目录里（没有数据目录时只在内存里）。
pub struct Expiry {
    file: Option<PathBuf>,
    at: Mutex<Option<u64>>,
}

impl Expiry {
    /// 读回上次记着的那一次（Kotone 重启前过期了、还没登好）。`data` 是插件的数据目录。
    pub fn load(data: Option<PathBuf>) -> Self {
        let file = data.map(|d| d.join(FILE));
        let at = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|v| v["expiredAt"].as_u64())
            .filter(|at| *at > 0);
        Self {
            file,
            at: Mutex::new(at),
        }
    }

    /// 有一次过期在等玩家登录：它的编号。
    pub fn pending(&self) -> Option<u64> {
        *self.at.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 登录过期了：这一次的编号（已经记着一次就还是那一次）。
    pub fn expired(&self) -> u64 {
        let mut at = self.at.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(at) = *at {
            return at;
        }
        let new = now_ms().max(1);
        if let Some(file) = &self.file {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = std::fs::write(file, json!({ "expiredAt": new }).to_string()) {
                crate::log::log(&format!("music: 登录过期的编号没记下来：{e}"));
            }
        }
        *at = Some(new);
        new
    }

    /// 登好了：之后不再管那一次（返回它的编号，没有过期过是 None）。
    pub fn logged_in(&self) -> Option<u64> {
        let taken = self.at.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
        taken
    }
}

/// 她要放歌、网易云没登录（不是过期）时，上一次发 `music.login_needed` 以后这么久以内不再发（还是那一张卡片）。
pub const NEEDED_QUIET_MS: u64 = 10 * 60 * 1000;

/// “要登录”的防抖（[`NEEDED_QUIET_MS`]）：这一回的编号（第一次发的时间，卡片的 key 用它）和上一次发的时间。只在内存里。
#[derive(Default)]
pub struct Needed {
    last: Mutex<Option<(u64, u64)>>,
}

impl Needed {
    /// 她要放歌、没登录：该发 `music.login_needed` 的话回这一回的编号。上一次发了 [`NEEDED_QUIET_MS`] 以内：不发（None）；
    /// 过了：新的一回（新的编号、新的一张卡片）。
    pub fn due(&self, now: u64) -> Option<u64> {
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, sent)) = *last {
            if now.saturating_sub(sent) < NEEDED_QUIET_MS {
                return None;
            }
        }
        let at = now.max(1);
        *last = Some((at, at));
        Some(at)
    }

    /// [`Needed::due`] 用现在的时间。
    pub fn due_now(&self) -> Option<u64> {
        self.due(now_ms())
    }

    /// 登好了：交出最近这一回的编号（那张卡片原地变成“已登录”），之后重新算。
    pub fn logged_in(&self) -> Option<u64> {
        self.last
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .map(|(at, _)| at)
    }
}

/// `music.login_needed` 的数据。
pub fn needed_event(at: u64) -> Value {
    json!({ "neededAt": at })
}

/// `music.logged_in` 的数据加上“要登录”那一回的编号（有的话）。
pub fn with_needed(mut data: Value, needed_at: Option<u64>) -> Value {
    if let Some(at) = needed_at {
        data["neededAt"] = json!(at);
    }
    data
}

/// `music.login_expired` 的数据。
pub fn expired_event(at: u64) -> Value {
    json!({ "expiredAt": at })
}

/// `music.logged_in` 的数据。
pub fn logged_in_event(account: &Account, expired_at: Option<u64>) -> Value {
    let mut data = json!({ "nickname": account.nickname });
    if let Some(at) = expired_at {
        data["expiredAt"] = json!(at);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> Account {
        Account {
            id: "1".into(),
            nickname: "琴音".into(),
            avatar_url: None,
            vip: false,
        }
    }

    /// ADR 043 D11：以前登录过、网易云说没有账号才算过期；查不到（网络、风控）、从没登录过的不算。
    #[test]
    fn expiry_needs_a_stored_login_that_netease_refuses() {
        assert!(expired_account(true, &Ok(None)));
        assert!(!expired_account(false, &Ok(None)));
        assert!(!expired_account(true, &Ok(Some(account()))));
        assert!(!expired_account(
            true,
            &Err(MusicError::Network("timeout".into()))
        ));
        assert!(lost_login(true, &MusicError::NeedLogin));
        assert!(!lost_login(false, &MusicError::NeedLogin));
        assert!(!lost_login(true, &MusicError::RateLimited("-462".into())));
    }

    /// 她要放歌、没登录：第一次发；10 分钟以内再要不发（还是那一张）；过了是新的一回；登好了交出最近那一回的编号、之后重新算。
    #[test]
    fn login_needed_is_debounced_and_handed_to_logged_in() {
        const T: u64 = 1_800_000_000_000;
        let needed = Needed::default();
        assert_eq!(needed.logged_in(), None, "没要过登录");
        assert_eq!(needed.due(T), Some(T));
        assert_eq!(needed.due(T + 60_000), None, "10 分钟以内不再发");
        assert_eq!(needed.due(T + NEEDED_QUIET_MS - 1), None);
        assert_eq!(
            needed.due(T + NEEDED_QUIET_MS),
            Some(T + NEEDED_QUIET_MS),
            "过了：新的一回"
        );
        assert_eq!(needed.logged_in(), Some(T + NEEDED_QUIET_MS));
        assert_eq!(needed.logged_in(), None);
        assert_eq!(
            needed.due(T + NEEDED_QUIET_MS + 1),
            Some(T + NEEDED_QUIET_MS + 1),
            "登好以后重新算"
        );
        assert_eq!(needed_event(7), json!({"neededAt": 7}));
        assert_eq!(
            with_needed(logged_in_event(&account(), Some(7)), Some(9)),
            json!({"nickname": "琴音", "expiredAt": 7, "neededAt": 9})
        );
        assert_eq!(
            with_needed(logged_in_event(&account(), None), None),
            json!({"nickname": "琴音"})
        );
    }

    /// 同一次过期只有一个编号（Kotone 重启以后读回来还是它）；登好了编号交出去、文件删掉，下次过期是新的一次。
    #[test]
    fn one_number_per_expiry_kept_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let expiry = Expiry::load(Some(dir.path().to_path_buf()));
        assert_eq!(expiry.pending(), None);
        let first = expiry.expired();
        assert_eq!(expiry.expired(), first, "同一次过期还是那个编号");
        let again = Expiry::load(Some(dir.path().to_path_buf()));
        assert_eq!(again.pending(), Some(first), "Kotone 重启以后读回来");
        assert_eq!(again.logged_in(), Some(first));
        assert!(!dir.path().join(FILE).exists());
        assert_eq!(again.logged_in(), None);
        assert_eq!(Expiry::load(Some(dir.path().to_path_buf())).pending(), None);
        assert_eq!(expired_event(7), json!({"expiredAt": 7}));
        assert_eq!(
            logged_in_event(&account(), Some(7)),
            json!({"nickname": "琴音", "expiredAt": 7})
        );
        assert_eq!(
            logged_in_event(&account(), None),
            json!({"nickname": "琴音"})
        );
    }
}
