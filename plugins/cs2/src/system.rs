//! CS2 插件看这台电脑的两样：CS2 开着没有、装在哪。真的那一份在 [`Windows`]（Toolhelp 快照，只读进程名；注册表和 Steam 的
//! 几个小文件，[`crate::steam`]）；测试换成假的（不起真 CS2、不找真 Steam）。
//!
//! 以前问老宿主的 `Host::process_ids`（cs2.exe 还在不在）、由外壳交进来找 Steam 的那一份；插件桥没有“看进程”的宿主服务
//! （ADR 065 的表里没有，游戏库、原神插件也是自己看），这一小段平台代码放在插件自己的 src/ 里（第 4 步 7a，和原神插件的
//! `system.rs` 一样）。

use std::path::PathBuf;

/// CS2 插件要问这台电脑的事。
pub trait System: Send + Sync + 'static {
    /// CS2 开着没有（有叫 [`CS2_PROCESS`] 的进程，不分大小写）。拍一次进程快照：只在要写 / 删 cfg 又碰上 CS2 开着时隔一阵问一次、
    /// 对 cfg 时、没连上又被问 `cs2.state` / `cs2.rounds` 时问（`plugin::Cs2`）。
    fn cs2_running(&self) -> bool;

    /// Steam 里的 CS2 装在哪（[`crate::steam::find_cs2`]）。插件记住结果，不反复找。
    fn find_cs2(&self) -> Option<PathBuf> {
        crate::steam::find_cs2()
    }

    /// cfg 目录在哪（[`crate::cfg::locate`]：测试的 `KOTONE_CS2_DIR`、隔离的实例不找、不然照 [`System::find_cs2`]）。插件的测试
    /// 换成临时目录。
    fn cfg_where(&self) -> crate::cfg::Where {
        crate::cfg::locate(|| self.find_cs2())
    }
}

/// CS2 的进程名。
pub const CS2_PROCESS: &str = "cs2.exe";

/// 真的这台电脑。
pub struct Windows;

impl System for Windows {
    fn cs2_running(&self) -> bool {
        imp::processes()
            .iter()
            .any(|name| name.eq_ignore_ascii_case(CS2_PROCESS))
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    /// 在跑的进程名（Toolhelp 快照）。
    pub fn processes() -> Vec<String> {
        let mut out = Vec::new();
        // SAFETY: 只读快照：结构体照文档先填 dwSize，读完关掉句柄；szExeFile 按 0 结尾截断，不越界。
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
                    out.push(String::from_utf16_lossy(&entry.szExeFile[..len]));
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

#[cfg(not(windows))]
mod imp {
    pub fn processes() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真的进程快照（只读）：看得到跑着测试的这个程序自己（以前这一段在 kotone-platform-windows，ADR 068“平台代码搬进插件要带上
    /// 测试”）。
    #[cfg(windows)]
    #[test]
    fn the_snapshot_sees_this_test_process() {
        let me = std::env::current_exe().unwrap();
        let me = me
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_uppercase();
        assert!(
            imp::processes()
                .iter()
                .any(|p| p.to_ascii_uppercase() == me),
            "{me}"
        );
    }
}
