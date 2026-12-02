//! 读注册表（只读），64 位、32 位两个视图都试（照 `kotone-platform-windows` 原来那份的规矩：找游戏的那几处只要字符串值和子键名）。
//! 用 `winreg`，不自己调 Win32。

use winreg::enums::{KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
use winreg::RegKey;

pub use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
pub use winreg::HKEY;

fn open(root: HKEY, path: &str, view: u32) -> Option<RegKey> {
    RegKey::predef(root)
        .open_subkey_with_flags(path, KEY_READ | view)
        .ok()
}

const VIEWS: [u32; 2] = [KEY_WOW64_64KEY, KEY_WOW64_32KEY];

/// 读字符串值（REG_SZ / REG_EXPAND_SZ，去掉首尾空白；空的当没有）。
pub fn string(root: HKEY, path: &str, value: &str) -> Option<String> {
    VIEWS.into_iter().find_map(|view| {
        let text: String = open(root, path, view)?.get_value(value).ok()?;
        let text = text.trim().trim_end_matches('\0').trim().to_string();
        (!text.is_empty()).then_some(text)
    })
}

/// 子键名（两个视图合并去重）。
pub fn subkeys(root: HKEY, path: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for view in VIEWS {
        let Some(key) = open(root, path, view) else {
            continue;
        };
        for name in key.enum_keys().flatten() {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}
