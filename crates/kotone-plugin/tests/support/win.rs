//! 测试里看进程的几样（父进程、完整性级别、桌面的进程号），直接调 Win32。不用 `kotone-platform-windows`：它依赖
//! `kotone-core`，放进 dev-dependencies 会让 `cargo tree -p kotone-plugin` 里出现本体（锚点文件夹规矩 2）。

#![allow(dead_code)]

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

/// 普通权限（Medium）的完整性级别。
pub const INTEGRITY_MEDIUM: u32 = 0x2000;

/// `kotone-platform-windows` 的测试开关：Kotone 不是管理员时也走“以桌面为父进程创建”那条路。
pub const FORCE_UNELEVATED_ENV: &str = "KOTONE_SPAWN_UNELEVATED";

/// 桌面外壳（资源管理器）的进程号；没有桌面（服务会话）是 None。
pub fn desktop_pid() -> Option<u32> {
    // SAFETY: 只读查询。
    let hwnd = unsafe { GetShellWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: hwnd 刚拿到，pid 是本地变量。
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// 进程的父进程号（进程不在了是 None）。
pub fn parent_of(pid: u32) -> Option<u32> {
    // SAFETY: 快照句柄用完就关；结构体按文档先填大小。
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID == pid {
                    found = Some(entry.th32ParentProcessID);
                    break;
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// 进程还在不在。
pub fn alive(pid: u32) -> bool {
    parent_of(pid).is_some()
}

/// 进程的完整性级别（读不到是 None）。
pub fn process_integrity(pid: u32) -> Option<u32> {
    // SAFETY: 句柄都在这里关；缓冲区按 GetTokenInformation 说的大小分配。
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let level = if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok() {
            let mut len = 0u32;
            let _ = GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut len);
            let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
            let level = GetTokenInformation(
                token,
                TokenIntegrityLevel,
                Some(buf.as_mut_ptr() as *mut _),
                len,
                &mut len,
            )
            .ok()
            .and_then(|()| {
                let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
                let sid = label.Label.Sid;
                let count = *GetSidSubAuthorityCount(sid);
                (count > 0).then(|| *GetSidSubAuthority(sid, count as u32 - 1))
            });
            let _ = CloseHandle(token);
            level
        } else {
            None
        };
        let _ = CloseHandle(process);
        level
    }
}
