//! 扫描正在运行的语音软件和游戏进程（供同传首页选“听哪个程序”）。

use std::collections::{HashMap, HashSet};

use kotone_plugin::sdk::Bridge;
use serde::Serialize;
use serde_json::Value;

/// 常见语音 / 直播软件（进程名，界面显示名）。
pub const KNOWN_VOICE_APPS: &[(&str, &str)] = &[
    ("Discord.exe", "Discord"),
    ("KOOK.exe", "KOOK"),
    ("ts3client_win64.exe", "TeamSpeak 3"),
    ("TeamSpeak.exe", "TeamSpeak"),
    ("YY.exe", "YY 语音"),
    ("Oopz.exe", "Oopz"),
    ("DoDo.exe", "DoDo"),
    ("QQ.exe", "QQ"),
    ("WeChat.exe", "微信"),
    ("Weixin.exe", "微信"),
    ("steamwebhelper.exe", "Steam 语音"),
    ("OBS64.exe", "OBS"),
];

/// 扫描出来的可监听程序。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessItem {
    pub exe: String,
    pub label: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub foreground: bool,
}

/// 枚举当前在跑的进程 exe 名字（按大小写不敏感去重，保留首次出现的大小写）。
pub fn running_exes() -> Vec<String> {
    #[cfg(windows)]
    {
        imp::running_exes()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
mod imp {
    use std::collections::HashSet;

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    pub fn running_exes() -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        // SAFETY: 只读进程快照；dwSize 先填结构体大小，读完关闭句柄；szExeFile 按 0 结尾截断。
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    if !name.is_empty() && seen.insert(name.to_ascii_lowercase()) {
                        out.push(name);
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        out
    }
}

/// 从给定进程名列表和 `game-library` 共享状态里筛出可监听的程序（前台游戏优先，其次语音软件，再其他在跑游戏；按小写 exe 去重）。
pub fn scan_from(running_exes: &[String], game_library: Option<&Value>) -> Vec<ProcessItem> {
    let mut running_map: HashMap<String, &str> = HashMap::new();
    for exe in running_exes.iter().filter(|e| !e.is_empty()) {
        running_map
            .entry(exe.to_ascii_lowercase())
            .or_insert(exe.as_str());
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(lib) = game_library {
        let foreground_id = lib.get("foreground").and_then(Value::as_str);
        let mut game_ids: Vec<&str> = Vec::new();
        if let Some(fg) = foreground_id {
            game_ids.push(fg);
        }
        if let Some(running) = lib.get("running").and_then(Value::as_array) {
            for id in running.iter().filter_map(Value::as_str) {
                if !game_ids.contains(&id) {
                    game_ids.push(id);
                }
            }
        }
        if let Some(known) = lib.get("known").and_then(Value::as_array) {
            for game_id in game_ids {
                let Some(entry) = known
                    .iter()
                    .find(|g| g.get("id").and_then(Value::as_str) == Some(game_id))
                else {
                    continue;
                };
                let label = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(game_id);
                let is_fg = foreground_id == Some(game_id);
                if let Some(procs) = entry.get("processNames").and_then(Value::as_array) {
                    for proc_name in procs.iter().filter_map(Value::as_str) {
                        let lower = proc_name.to_ascii_lowercase();
                        if let Some(&actual_exe) = running_map.get(&lower) {
                            if seen.insert(lower) {
                                out.push(ProcessItem {
                                    exe: actual_exe.to_string(),
                                    label: label.to_string(),
                                    kind: "game",
                                    foreground: is_fg,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    for &(exe, label) in KNOWN_VOICE_APPS {
        let lower = exe.to_ascii_lowercase();
        if let Some(&actual_exe) = running_map.get(&lower) {
            if seen.insert(lower) {
                out.push(ProcessItem {
                    exe: actual_exe.to_string(),
                    label: label.to_string(),
                    kind: "voice",
                    foreground: false,
                });
            }
        }
    }

    out.sort_by(|a, b| {
        let rank = |item: &ProcessItem| -> u8 {
            if item.foreground {
                0
            } else if item.kind == "voice" {
                1
            } else {
                2
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
            .then_with(|| a.exe.to_ascii_lowercase().cmp(&b.exe.to_ascii_lowercase()))
    });

    out
}

/// 扫描当前可监听的程序（结合 `game-library` 状态）。
pub async fn scan(bridge: &Bridge) -> Vec<ProcessItem> {
    let exes = running_exes();
    let game_lib = bridge.state_get("game-library").await.ok();
    scan_from(&exes, game_lib.as_ref())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn scan_from_matches_games_and_voice_apps_sorted_and_deduped() {
        let exes = vec![
            "notepad.exe".into(),
            "discord.exe".into(),
            "Discord.exe".into(),
            "League of Legends.exe".into(),
            "cs2.exe".into(),
            "KOOK.exe".into(),
        ];
        let game_lib = json!({
            "foreground": "cs2",
            "running": ["lol", "cs2"],
            "known": [
                {
                    "id": "lol",
                    "name": "英雄联盟",
                    "processNames": ["LeagueClientUx.exe", "League of Legends.exe"]
                },
                {
                    "id": "cs2",
                    "name": "Counter-Strike 2",
                    "processNames": ["cs2.exe"]
                }
            ]
        });
        let items = scan_from(&exes, Some(&game_lib));
        assert_eq!(
            items,
            vec![
                ProcessItem {
                    exe: "cs2.exe".into(),
                    label: "Counter-Strike 2".into(),
                    kind: "game",
                    foreground: true,
                },
                ProcessItem {
                    exe: "discord.exe".into(),
                    label: "Discord".into(),
                    kind: "voice",
                    foreground: false,
                },
                ProcessItem {
                    exe: "KOOK.exe".into(),
                    label: "KOOK".into(),
                    kind: "voice",
                    foreground: false,
                },
                ProcessItem {
                    exe: "League of Legends.exe".into(),
                    label: "英雄联盟".into(),
                    kind: "game",
                    foreground: false,
                },
            ]
        );
    }

    #[test]
    fn scan_from_works_without_game_library() {
        let exes = vec!["WeChat.exe".into(), "explorer.exe".into()];
        let items = scan_from(&exes, None);
        assert_eq!(
            items,
            vec![ProcessItem {
                exe: "WeChat.exe".into(),
                label: "微信".into(),
                kind: "voice",
                foreground: false,
            }]
        );
    }
}
