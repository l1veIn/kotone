//! 读旧的 `.kprofile` 游戏配置包（ZIP：`profile.json` + `icon.<扩展名>`，ADR 069 第 2 期）：游戏库只读它认的那几项（名字、进程名、
//! 启动路径、图标、聊天框区域），别的忽略。包的上限和旧的导入一样（`kotone-core` 的游戏配置，ADR 069 第 4 期删了）。

use std::io::Read as _;
use std::path::Path;

use crate::library::{check_icon, Edit, OldProfile, Region, MAX_ICON_BYTES, MAX_JSON_BYTES};

/// 包最大多大。
const MAX_PACKAGE_BYTES: u64 = 4 * 1024 * 1024;
/// 包里最多几样东西。
const MAX_ENTRIES: usize = 4;

/// 包里读出来的。
pub struct Package {
    pub edit: Edit,
    /// 图标：扩展名和字节（验过了）。
    pub icon: Option<(String, Vec<u8>)>,
    /// 聊天框区域（可选，给 `game_chat.read` OCR 裁切用）。
    pub chat_region: Option<Region>,
}

/// 读一个 `.kprofile`。
pub fn read(path: &Path) -> Result<Package, String> {
    let file =
        std::fs::File::open(path).map_err(|e| format!("打开 {} 失败：{e}", path.display()))?;
    let size = file
        .metadata()
        .map_err(|e| format!("读 {} 失败：{e}", path.display()))?
        .len();
    if size > MAX_PACKAGE_BYTES {
        return Err(format!(
            "游戏配置包不能超过 {}MB",
            MAX_PACKAGE_BYTES / 1024 / 1024
        ));
    }
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("不是游戏配置包（.kprofile）：{e}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!("游戏配置包里不能超过 {MAX_ENTRIES} 样东西"));
    }
    let mut profiles = 0usize;
    let mut icon_entry = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| format!("读游戏配置包失败：{e}"))?;
        let name = entry
            .name()
            .map_err(|e| format!("游戏配置包里有无法识别的文件名：{e}"))?
            .to_string();
        if entry.is_dir() || entry.enclosed_name().is_none() || name.contains(['/', '\\']) {
            return Err(format!("游戏配置包里有不该有的：{name}"));
        }
        match name.as_str() {
            "profile.json" => profiles += 1,
            _ if name.starts_with("icon.") => {
                if icon_entry.replace(name.clone()).is_some() {
                    return Err("游戏配置包里最多一个图标".into());
                }
            }
            _ => return Err(format!("游戏配置包里有无法识别的文件：{name}")),
        }
    }
    if profiles != 1 {
        return Err("游戏配置包里要有、且只有一个 profile.json".into());
    }
    let json = limited(
        archive
            .by_name("profile.json")
            .map_err(|_| "游戏配置包里没有 profile.json".to_string())?,
        MAX_JSON_BYTES,
        "profile.json",
    )?;
    let text = String::from_utf8(json).map_err(|_| "profile.json 要是 UTF-8 文本".to_string())?;
    let old: OldProfile =
        serde_json::from_str(&text).map_err(|e| format!("无法解析 profile.json：{e}"))?;
    let name = old.display_name.trim().to_string();
    if name.is_empty() {
        return Err("profile.json 里没有游戏的名字（displayName）".into());
    }
    let icon = match icon_entry {
        Some(entry) => {
            let bytes = limited(
                archive
                    .by_name(&entry)
                    .map_err(|e| format!("读 {entry} 失败：{e}"))?,
                MAX_ICON_BYTES,
                &entry,
            )?;
            let extension = entry.trim_start_matches("icon.");
            Some((check_icon(extension, &bytes)?.to_string(), bytes))
        }
        None => None,
    };
    Ok(Package {
        edit: Edit {
            id: old.id,
            name,
            process_names: old
                .process_names
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect(),
            launch_path: old.launch_path.trim().to_string(),
            icon: None,
        },
        icon,
        chat_region: old.chat_region,
    })
}

fn limited(reader: impl std::io::Read, limit: u64, what: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("读 {what} 失败：{e}"))?;
    if out.len() as u64 > limit {
        return Err(format!("{what} 不能超过 {}KB", limit / 1024));
    }
    Ok(out)
}
