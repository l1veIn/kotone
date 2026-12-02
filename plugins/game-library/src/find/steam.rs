//! Steam 游戏要不要更新（`game-library.update`）：读 `<库>\steamapps\appmanifest_<appid>.acf` 的 `StateFlags`
//! （Steam 的 `EAppState` 位：2 = 要更新、4 = 装好了、256 / 512 / 1024 = 更新在跑 / 暂停 / 开始了）。纯解析，夹具能测。

use std::path::{Path, PathBuf};

use super::vdf_values;

/// 一个 Steam 游戏的更新情况。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamUpdate {
    /// 装好了，没有要更新的。
    UpToDate,
    /// 有更新等着下（`StateFlags` 带 2）。
    Required,
    /// 更新已经在下、暂停了或刚开始（256 / 512 / 1024）。
    InProgress,
    /// 没装好（没有 4，也不在更新）：可能还在装、卸了一半。
    NotInstalled,
}

impl SteamUpdate {
    /// 要不要去 Steam 里处理（要更新、在更新都算）。
    pub fn needs_update(self) -> bool {
        matches!(self, Self::Required | Self::InProgress)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UpToDate => "up_to_date",
            Self::Required => "update_required",
            Self::InProgress => "updating",
            Self::NotInstalled => "not_installed",
        }
    }
}

/// `appmanifest_<appid>.acf` 的内容 → 更新情况（没有 `StateFlags` 返回 None）。
pub fn steam_update_state(acf: &str) -> Option<SteamUpdate> {
    let flags: u32 = vdf_values(acf, "StateFlags").first()?.parse().ok()?;
    Some(if flags & (256 | 512 | 1024) != 0 {
        SteamUpdate::InProgress
    } else if flags & 2 != 0 {
        SteamUpdate::Required
    } else if flags & 4 != 0 {
        SteamUpdate::UpToDate
    } else {
        SteamUpdate::NotInstalled
    })
}

/// 在这些库里找 `appmanifest_<appid>.acf`。
pub fn find_manifest(libraries: &[PathBuf], appid: &str) -> Option<PathBuf> {
    libraries
        .iter()
        .map(|lib| manifest_path(lib, appid))
        .find(|p| p.is_file())
}

fn manifest_path(library: &Path, appid: &str) -> PathBuf {
    library
        .join("steamapps")
        .join(format!("appmanifest_{appid}.acf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acf(flags: u32) -> String {
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"570\"\n\t\"name\"\t\t\"Dota 2\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"dota 2 beta\"\n}}\n"
        )
    }

    /// StateFlags 的几种：装好了、要更新（4|2 = 6）、在更新（4|1024 等）、没装好。
    #[test]
    fn reads_whether_a_steam_game_needs_an_update() {
        assert_eq!(steam_update_state(&acf(4)), Some(SteamUpdate::UpToDate));
        assert_eq!(steam_update_state(&acf(6)), Some(SteamUpdate::Required));
        assert_eq!(
            steam_update_state(&acf(4 | 1024)),
            Some(SteamUpdate::InProgress)
        );
        assert_eq!(
            steam_update_state(&acf(6 | 512)),
            Some(SteamUpdate::InProgress)
        );
        assert_eq!(steam_update_state(&acf(1)), Some(SteamUpdate::NotInstalled));
        assert_eq!(steam_update_state("\"AppState\" { }"), None);
        assert!(SteamUpdate::Required.needs_update());
        assert!(SteamUpdate::InProgress.needs_update());
        assert!(!SteamUpdate::UpToDate.needs_update());
    }

    /// 多个库里找对应的 appmanifest（夹具目录）。
    #[test]
    fn finds_the_manifest_in_any_library() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(b.path().join("steamapps")).unwrap();
        std::fs::write(
            b.path().join("steamapps").join("appmanifest_570.acf"),
            acf(6),
        )
        .unwrap();
        let libs = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        assert_eq!(
            find_manifest(&libs, "570"),
            Some(b.path().join("steamapps").join("appmanifest_570.acf"))
        );
        assert_eq!(find_manifest(&libs, "730"), None);
    }
}
