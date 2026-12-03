//! 把 Windows 默认麦克风改成 CABLE Output 之前原来的默认录音设备（“改回”、卸载时的 `game-voice.cleanup` 用）。以前存在插件设置里
//! （`previousDefaultMic` / `previousCommunicationsMic`），这不是玩家要调的设置，第 4 步 3b 挪到插件数据目录的 `default-mic.json`；
//! 升级时外壳把旧设置里的照搬过来（[`crate::upgrade::Plan::remembered`]）。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 数据目录里的文件名。
pub const FILE: &str = "default-mic.json";

/// 记下的原来的默认录音设备（MMDevice ID）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Remembered {
    /// 原来的默认录音设备（控制台、多媒体角色）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_default_mic: Option<String>,
    /// 原来的默认通信录音设备。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_communications_mic: Option<String>,
}

impl Remembered {
    pub fn is_empty(&self) -> bool {
        self.previous_default_mic.is_none() && self.previous_communications_mic.is_none()
    }
}

/// 文件在哪（`data` 是插件数据目录）。
pub fn path(data: &Path) -> PathBuf {
    data.join(FILE)
}

/// 读（没有、读不懂都当没记）。
pub fn load(data: &Path) -> Remembered {
    std::fs::read_to_string(path(data))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 写；空的就删掉文件。
pub fn save(data: &Path, remembered: &Remembered) -> Result<(), String> {
    let file = path(data);
    if remembered.is_empty() {
        return match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("删不掉 {}：{e}", file.display())),
        };
    }
    std::fs::create_dir_all(data).map_err(|e| format!("建不了 {}：{e}", data.display()))?;
    let text = serde_json::to_string_pretty(remembered).map_err(|e| e.to_string())?;
    std::fs::write(&file, text).map_err(|e| format!("写不进 {}：{e}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_forgets() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Remembered::default());
        let r = Remembered {
            previous_default_mic: Some("{0.0.1}".into()),
            previous_communications_mic: None,
        };
        save(dir.path(), &r).unwrap();
        assert_eq!(load(dir.path()), r);
        let text = std::fs::read_to_string(path(dir.path())).unwrap();
        assert!(text.contains("previousDefaultMic") && !text.contains("previousCommunicationsMic"));
        save(dir.path(), &Remembered::default()).unwrap();
        assert!(!path(dir.path()).exists());
        save(dir.path(), &Remembered::default()).unwrap();
    }
}
