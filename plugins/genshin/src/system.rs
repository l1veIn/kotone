//! 原神插件看这台电脑的两样：BetterGI 开着没有、装在哪。真的那一份在 [`Windows`]（Toolhelp 快照，只读进程名）；测试换成假的
//! （不起真 BetterGI）。
//!
//! 以前问老宿主的 `Host::process_ids`；插件桥没有“看进程”的宿主服务（ADR 065 的表里没有，游戏库也是自己看），这一小段平台代码
//! 放在插件自己的 src/ 里（和游戏库的 `system.rs` 一样）。启动 BetterGI、问允不允许自动化输入都经桥。

use crate::bgi::Install;
use crate::install::Found;

/// 原神插件要问这台电脑的事。
pub trait System: Send + Sync + 'static {
    /// BetterGI 开着没有（有叫 [`BGI_PROCESS`] 的进程，不分大小写）。拍一次进程快照：后台只在有运行开着、或者刚有人调过
    /// 工具时才问（`genshin::Genshin`）。
    fn bettergi_running(&self) -> bool;

    /// 找 BetterGI（设置里的路径；空 = 自己在常见位置、开始菜单里找，[`crate::install::locate`]）。要看各盘、开始菜单：插件
    /// 记住结果，改了设置、隔一阵才重新找（`genshin::Genshin`）。测试换成数次数的。
    fn locate(&self, setting: &str) -> Result<(Install, Found), Vec<String>> {
        crate::install::locate(setting)
    }
}

/// BetterGI 的进程名。
pub const BGI_PROCESS: &str = "BetterGI.exe";

/// 真的这台电脑。
pub struct Windows;

impl System for Windows {
    fn bettergi_running(&self) -> bool {
        imp::processes()
            .iter()
            .any(|name| name.eq_ignore_ascii_case(BGI_PROCESS))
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

    /// 真的进程快照（只读）：看得到跑着测试的这个程序自己（以前这一段在 kotone-platform-windows，ADR 068“平台代码搬进插件要带上测试”）。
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
