//! 英雄联盟插件看这台电脑的两样（第 4 步 8d-1，ADR 068“平台代码搬进插件要带上测试”）：客户端 `LeagueClientUx.exe` 的进程、
//! 它的命令行（端口和令牌在里面，ADR 035）。以前问旧宿主（`Host::process_ids` / `process_command_line`，背后是
//! `kotone_platform_windows::app_audio::pids_by_name`、`process_cmdline::command_line`）；插件桥没有“看进程”的宿主服务
//! （CS2、原神、游戏库也是自己看），这一小段放在插件自己的 src/ 里。宿主接口 [`crate::host::Host`] 的真的那一份调这里，
//! 测试里的假宿主不调（不碰真客户端）。
//!
//! 读命令行照 LeagueAkari（MIT）的做法：`NtQueryInformationProcess(ProcessCommandLineInformation)`，只要
//! `PROCESS_QUERY_LIMITED_INFORMATION`，**不用管理员**、不读进程内存。

/// 同名的进程最多报这么多个（和以前宿主给的一样）。
pub const MAX_PROCESSES: usize = 32;

/// 叫这个名字的进程（不分大小写）的 pid，最多 [`MAX_PROCESSES`] 个。
pub fn pids_by_name(name: &str) -> Vec<u32> {
    imp::processes()
        .into_iter()
        .filter(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(pid, _)| pid)
        .take(MAX_PROCESSES)
        .collect()
}

/// 这个进程的完整命令行；打不开、读不到时 None。
pub fn command_line(pid: u32) -> Option<String> {
    imp::command_line(pid)
}

#[cfg(windows)]
mod imp {
    use windows::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
    use windows::Win32::Foundation::{CloseHandle, UNICODE_STRING};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    /// 在跑的进程（pid、可执行文件名；Toolhelp 快照）。
    pub fn processes() -> Vec<(u32, String)> {
        let mut out = Vec::new();
        // SAFETY: 只读快照：结构体照文档先填 dwSize，读完关掉句柄；szExeFile 按 0 结尾截断，不越界。
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot, &mut entry).is_ok() {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    out.push((
                        entry.th32ProcessID,
                        String::from_utf16_lossy(&entry.szExeFile[..len]),
                    ));
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snapshot);
        }
        out
    }

    /// `ProcessCommandLineInformation`（Windows 8.1 起）。
    const PROCESS_COMMAND_LINE_INFORMATION: PROCESSINFOCLASS = PROCESSINFOCLASS(60);
    /// 缓冲区不够大（两次查询之间命令行变长了也是这几个）。
    const TOO_SMALL: [u32; 3] = [0xC000_0004, 0xC000_0023, 0x8000_0005];

    pub fn command_line(pid: u32) -> Option<String> {
        // SAFETY: 只查询（PROCESS_QUERY_LIMITED_INFORMATION）；缓冲区按系统说的大小、8 字节对齐分配，读出来的 UNICODE_STRING
        // 由 `unicode_in` 核对过落在缓冲区里才读；用完关掉句柄。
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut needed = 0u32;
            // 第一次只问要多大的缓冲区（返回“缓冲区太小”是预期的）。
            let _ = NtQueryInformationProcess(
                handle,
                PROCESS_COMMAND_LINE_INFORMATION,
                std::ptr::null_mut(),
                0,
                &mut needed,
            );
            let mut text = None;
            // 按说的大小读；两次之间变长了（回“不够大”）就按新的大小再读一次，只重试一次
            for _ in 0..2 {
                if (needed as usize) < std::mem::size_of::<UNICODE_STRING>() {
                    break;
                }
                let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
                let size = needed;
                let status = NtQueryInformationProcess(
                    handle,
                    PROCESS_COMMAND_LINE_INFORMATION,
                    buf.as_mut_ptr().cast(),
                    size,
                    &mut needed,
                );
                if status.is_ok() {
                    text = unicode_in(&buf);
                    break;
                }
                if !TOO_SMALL.contains(&(status.0 as u32)) || needed <= size {
                    break;
                }
            }
            let _ = CloseHandle(handle);
            text
        }
    }

    /// 缓冲区开头的 UNICODE_STRING 指向的字：它的 `Buffer` 到 `Buffer + Length` 要整个落在这块缓冲区里（`Length` 是字节数、
    /// 偶数），否则不读。
    pub(super) fn unicode_in(buf: &[u64]) -> Option<String> {
        let head = std::mem::size_of::<UNICODE_STRING>();
        let bytes = std::mem::size_of_val(buf);
        if bytes < head {
            return None;
        }
        // SAFETY: 缓冲区至少有一个 UNICODE_STRING 那么大，8 字节对齐（u64）；读出来的是普通数据。
        let us = unsafe { &*(buf.as_ptr() as *const UNICODE_STRING) };
        let len = usize::from(us.Length);
        if us.Buffer.is_null() || len == 0 || !len.is_multiple_of(2) {
            return None;
        }
        let start = buf.as_ptr() as usize;
        let at = us.Buffer.0 as usize;
        let end = at.checked_add(len)?;
        if at < start + head || end > start + bytes || !at.is_multiple_of(2) {
            return None;
        }
        // SAFETY: 上面核过 [at, at + len) 落在 buf 里、按 u16 对齐。
        let chars = unsafe { std::slice::from_raw_parts(us.Buffer.0, len / 2) };
        Some(String::from_utf16_lossy(chars))
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn processes() -> Vec<(u32, String)> {
        Vec::new()
    }

    pub fn command_line(_pid: u32) -> Option<String> {
        None
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 进程快照（只读）看得到跑着测试的这个程序自己，pid 对得上。
    #[test]
    fn the_snapshot_sees_this_test_process() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_string();
        assert!(
            pids_by_name(&name.to_ascii_uppercase()).contains(&std::process::id()),
            "{name}"
        );
        assert!(pids_by_name("kotone-no-such-process.exe").is_empty());
    }

    /// 读得到自己的命令行（以前在 kotone-platform-windows 的 `process_cmdline`，测试一起搬过来）；没有的进程读不到。
    #[test]
    fn reads_our_own_command_line() {
        let cmd = command_line(std::process::id()).expect("自己的命令行");
        let exe = std::env::current_exe().unwrap();
        let stem = exe.file_stem().unwrap().to_string_lossy().to_string();
        assert!(cmd.contains(&stem), "{cmd}");
        assert_eq!(command_line(u32::MAX), None);
    }

    /// 读命令行前核对：UNICODE_STRING 指的字要整个落在缓冲区里，落在外面、长度是奇数、空指针都不读。
    #[test]
    fn the_command_line_must_sit_inside_the_buffer() {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::UNICODE_STRING;

        let head = std::mem::size_of::<UNICODE_STRING>();
        let text: Vec<u16> = "LeagueClientUx.exe --app-port=1".encode_utf16().collect();
        let mut buf = vec![0u64; (head + text.len() * 2).div_ceil(8)];
        let base = buf.as_mut_ptr() as *mut u8;
        let write = |buf: &mut Vec<u64>, at: *mut u16, length: usize| {
            let us = UNICODE_STRING {
                Length: length as u16,
                MaximumLength: length as u16,
                Buffer: PWSTR(at),
            };
            // SAFETY: 缓冲区开头至少有一个 UNICODE_STRING 那么大，8 字节对齐。
            unsafe { std::ptr::write(buf.as_mut_ptr() as *mut UNICODE_STRING, us) };
        };
        // SAFETY: 字写在 UNICODE_STRING 后面、缓冲区里面。
        let chars = unsafe { base.add(head) } as *mut u16;
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), chars, text.len()) };

        write(&mut buf, chars, text.len() * 2);
        assert_eq!(
            imp::unicode_in(&buf).as_deref(),
            Some("LeagueClientUx.exe --app-port=1")
        );
        // 长度超出缓冲区
        write(&mut buf, chars, text.len() * 2 + 64);
        assert_eq!(imp::unicode_in(&buf), None);
        // 指到缓冲区外面（前面）
        let outside = [0u16; 8];
        write(&mut buf, outside.as_ptr() as *mut u16, 4);
        assert_eq!(imp::unicode_in(&buf), None);
        // 指到开头的 UNICODE_STRING 自己身上
        write(&mut buf, base as *mut u16, 4);
        assert_eq!(imp::unicode_in(&buf), None);
        // 奇数长度、空指针、零长度
        write(&mut buf, chars, 3);
        assert_eq!(imp::unicode_in(&buf), None);
        write(&mut buf, std::ptr::null_mut(), 4);
        assert_eq!(imp::unicode_in(&buf), None);
        write(&mut buf, chars, 0);
        assert_eq!(imp::unicode_in(&buf), None);
        // 缓冲区比 UNICODE_STRING 还小
        assert_eq!(imp::unicode_in(&[0u64; 1]), None);
    }
}
