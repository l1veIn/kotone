//! 游戏库看这台电脑的那一层：进程、前台、窗口、请求关闭窗口、找装了的游戏、读 Steam 的清单。真的那一份在
//! [`Windows`]；测试换成 [`FakeSystem`]（假进程表、假窗口，不起真游戏、不碰真窗口）。
//!
//! 打开程序、切前台不在这里：走插件桥的 `kotone/desktop.open`、`kotone/window.focus`（以玩家的普通权限打开、切前台的那套
//! 归地基）。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::find::{self, InstalledGame};

/// 一个看得见的顶层窗口（不是 Kotone 自己的、有标题的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// HWND 的数值。
    pub handle: u64,
    pub process: String,
    pub title: String,
    pub minimized: bool,
}

/// 游戏库要问这台电脑的事。
pub trait System: Send + Sync + 'static {
    /// 在跑的进程名（可重复）。
    fn processes(&self) -> Vec<String>;
    /// 在跑的、名字对得上（`matches`）的进程里最早的那个是什么时候开始的（Unix 毫秒）；一个都没有、读不到是 None。只在刚看到一个
    /// 游戏开了时问一次（[`crate::watch::Tracker::step_with`]）：游戏库重启过也知道这一局真正是什么时候开的。
    fn started_ms(&self, _matches: &dyn Fn(&str) -> bool) -> Option<i64> {
        None
    }
    /// 前台窗口所属进程的名字。
    fn foreground(&self) -> Option<String>;
    /// 看得见的顶层窗口（不含 Kotone 自己的）。
    fn windows(&self) -> Vec<Window>;
    /// 请求关闭这个窗口（`WM_CLOSE`，像点了窗口的 X）；从不强制结束进程。
    fn close(&self, window: u64) -> Result<(), String>;
    /// 装了的游戏（[`find::detect`]）。
    fn installed(&self, query: Option<&str>) -> Vec<InstalledGame>;
    /// Steam 游戏的 `appmanifest_<appid>.acf` 的内容（找不到 = None）。
    fn steam_manifest(&self, appid: &str) -> Option<String>;
    /// 战网客户端的程序。
    fn battlenet_client(&self) -> Option<String>;
    /// 米哈游启动器的程序。
    fn hoyoplay_launcher(&self) -> Option<String>;
    /// 装了的游戏的图标（主程序的图标，没有就用 Steam 缓存的；PNG / JPEG 字节）。取不到是 None。
    fn installed_icon(&self, _game: &InstalledGame) -> Option<Vec<u8>> {
        None
    }
    /// 现在（Unix 毫秒）。
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or_default()
    }
}

/// 真的这台电脑。
pub struct Windows;

impl System for Windows {
    fn processes(&self) -> Vec<String> {
        imp::processes()
    }
    fn started_ms(&self, matches: &dyn Fn(&str) -> bool) -> Option<i64> {
        imp::started_ms(matches)
    }
    fn foreground(&self) -> Option<String> {
        imp::foreground()
    }
    fn windows(&self) -> Vec<Window> {
        imp::windows()
    }
    fn close(&self, window: u64) -> Result<(), String> {
        imp::close(window)
    }
    fn installed(&self, query: Option<&str>) -> Vec<InstalledGame> {
        find::detect(query)
    }
    fn steam_manifest(&self, appid: &str) -> Option<String> {
        let path = find::steam::find_manifest(&find::steam_libraries(), appid)?;
        std::fs::read_to_string(path).ok()
    }
    fn battlenet_client(&self) -> Option<String> {
        find::battlenet_client()
    }
    fn hoyoplay_launcher(&self) -> Option<String> {
        find::hoyoplay_launcher()
    }
    fn installed_icon(&self, game: &InstalledGame) -> Option<Vec<u8>> {
        find::icon::game_icon(game, 64)
    }
}

/// 测试用的假电脑：进程表、前台、窗口、装了的游戏、Steam 清单都由测试摆；请求关闭的窗口记下来。
#[derive(Default)]
pub struct FakeSystem {
    pub processes: Mutex<Vec<String>>,
    /// 进程名 → 什么时候开始的（Unix 毫秒）；没摆的问不到（[`System::started_ms`] 是 None）。
    pub started: Mutex<Vec<(String, i64)>>,
    pub foreground: Mutex<Option<String>>,
    pub windows: Mutex<Vec<Window>>,
    pub installed: Mutex<Vec<InstalledGame>>,
    /// appid → acf 内容。
    pub steam_manifests: Mutex<Vec<(String, String)>>,
    pub battlenet_client: Mutex<Option<String>>,
    pub hoyoplay_launcher: Mutex<Option<String>>,
    /// 请求关闭过的窗口。
    pub closed: Mutex<Vec<u64>>,
    /// 固定的“现在”（None = 真的现在）。
    pub now_ms: Mutex<Option<i64>>,
    /// 看过几次进程表（测插件停了以后不再看）。
    pub polls: AtomicUsize,
}

impl FakeSystem {
    /// 看过几次进程表。
    pub fn polls(&self) -> usize {
        self.polls.load(Ordering::SeqCst)
    }

    /// 摆进程表和前台。
    pub fn set(&self, processes: &[&str], foreground: Option<&str>) {
        *self.processes.lock().unwrap() = processes.iter().map(|p| p.to_string()).collect();
        *self.foreground.lock().unwrap() = foreground.map(str::to_string);
    }
}

impl System for FakeSystem {
    fn processes(&self) -> Vec<String> {
        self.polls.fetch_add(1, Ordering::SeqCst);
        self.processes.lock().unwrap().clone()
    }
    fn started_ms(&self, matches: &dyn Fn(&str) -> bool) -> Option<i64> {
        let running = self.processes.lock().unwrap().clone();
        self.started
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| matches(name) && running.contains(name))
            .map(|(_, at)| *at)
            .min()
    }
    fn foreground(&self) -> Option<String> {
        self.foreground.lock().unwrap().clone()
    }
    fn windows(&self) -> Vec<Window> {
        self.windows.lock().unwrap().clone()
    }
    fn close(&self, window: u64) -> Result<(), String> {
        self.closed.lock().unwrap().push(window);
        Ok(())
    }
    fn installed(&self, query: Option<&str>) -> Vec<InstalledGame> {
        let all = self.installed.lock().unwrap().clone();
        match query {
            Some(q) => all
                .into_iter()
                .filter(|g| g.name.to_lowercase().contains(&q.to_lowercase()))
                .collect(),
            None => all,
        }
    }
    fn steam_manifest(&self, appid: &str) -> Option<String> {
        self.steam_manifests
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _)| id == appid)
            .map(|(_, text)| text.clone())
    }
    fn battlenet_client(&self) -> Option<String> {
        self.battlenet_client.lock().unwrap().clone()
    }
    fn hoyoplay_launcher(&self) -> Option<String> {
        self.hoyoplay_launcher.lock().unwrap().clone()
    }
    fn now_ms(&self) -> i64 {
        self.now_ms.lock().unwrap().unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or_default()
        })
    }
}

#[cfg(windows)]
mod imp {
    use super::Window;
    use windows::core::BOOL;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW, WM_CLOSE,
    };

    /// 进程表（PID → 名字），Toolhelp 快照。
    fn snapshot() -> Vec<(u32, String)> {
        let mut out = Vec::new();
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
                    out.push((
                        entry.th32ProcessID,
                        String::from_utf16_lossy(&entry.szExeFile[..len]),
                    ));
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    pub fn processes() -> Vec<String> {
        snapshot().into_iter().map(|(_, name)| name).collect()
    }

    /// FILETIME（1601 年起的 100 纳秒）和 Unix 毫秒差多少个 100 纳秒。
    const UNIX_EPOCH_FILETIME: u64 = 116_444_736_000_000_000;

    /// 名字对得上的进程里最早开始的那个（`GetProcessTimes` 的创建时间）。打不开的（权限不够、刚退出）跳过；只要“查询有限信息”的
    /// 权限，对管理员身份、受保护的游戏进程一般也读得到。
    pub fn started_ms(matches: &dyn Fn(&str) -> bool) -> Option<i64> {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        snapshot()
            .into_iter()
            .filter(|(pid, name)| *pid != 0 && matches(name))
            .filter_map(|(pid, _)| unsafe {
                let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
                let mut created = FILETIME::default();
                let mut exited = FILETIME::default();
                let mut kernel = FILETIME::default();
                let mut user = FILETIME::default();
                let read =
                    GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
                let _ = CloseHandle(handle);
                read.ok()?;
                let ticks =
                    (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
                let ms = ticks.checked_sub(UNIX_EPOCH_FILETIME)? / 10_000;
                i64::try_from(ms).ok().filter(|ms| *ms > 0)
            })
            .min()
    }

    fn pid_of(window: HWND) -> u32 {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut pid));
        }
        pid
    }

    pub fn foreground() -> Option<String> {
        let window = unsafe { GetForegroundWindow() };
        if window.0.is_null() {
            return None;
        }
        let pid = pid_of(window);
        (pid != 0)
            .then(|| snapshot().into_iter().find(|(p, _)| *p == pid))
            .flatten()
            .map(|(_, name)| name)
    }

    fn cloaked(window: HWND) -> bool {
        let mut value = 0u32;
        unsafe {
            DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                &mut value as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && value != 0
        }
    }

    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<HWND>);
        list.push(window);
        BOOL(1)
    }

    pub fn windows() -> Vec<Window> {
        let mut handles: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(collect), LPARAM(&mut handles as *mut _ as isize));
        }
        let names = snapshot();
        let own = std::process::id();
        handles
            .into_iter()
            .filter_map(|window| unsafe {
                if !IsWindowVisible(window).as_bool() || cloaked(window) {
                    return None;
                }
                let pid = pid_of(window);
                if pid == 0 || pid == own {
                    return None;
                }
                let len = GetWindowTextLengthW(window);
                if len <= 0 {
                    return None;
                }
                let mut buf = vec![0u16; len as usize + 1];
                let got = GetWindowTextW(window, &mut buf);
                let title = String::from_utf16_lossy(&buf[..got.max(0) as usize]);
                if title.trim().is_empty() {
                    return None;
                }
                let process = names.iter().find(|(p, _)| *p == pid)?.1.clone();
                Some(Window {
                    handle: window.0 as usize as u64,
                    process,
                    title,
                    minimized: IsIconic(window).as_bool(),
                })
            })
            .collect()
    }

    pub fn close(handle: u64) -> Result<(), String> {
        let window = HWND(handle as usize as *mut std::ffi::c_void);
        unsafe {
            if !IsWindow(Some(window)).as_bool() {
                return Err("窗口已经关闭".into());
            }
            if pid_of(window) == std::process::id() {
                return Err("不动 Kotone 自己的窗口".into());
            }
            PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0))
                .map_err(|e| format!("请求关闭窗口失败：{e}"))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Window;

    pub fn processes() -> Vec<String> {
        Vec::new()
    }
    pub fn started_ms(_matches: &dyn Fn(&str) -> bool) -> Option<i64> {
        None
    }
    pub fn foreground() -> Option<String> {
        None
    }
    pub fn windows() -> Vec<Window> {
        Vec::new()
    }
    pub fn close(_handle: u64) -> Result<(), String> {
        Err("只支持 Windows".into())
    }
}
