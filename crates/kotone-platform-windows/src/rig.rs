//! 轻量只读硬件与环境基础快照（`system.rig` 地基工具用）：
//! 显卡名、显示器分辨率与当前/最高刷新率、鼠标“提高指针精确度”、系统代理开关。
//! 全部走纯用户态 Win32 API，毫秒级返回、不启动外部进程、不改任何系统设置。

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayRig {
    pub name: String,
    pub primary: bool,
    pub width: u32,
    pub height: u32,
    pub current_hz: u32,
    pub max_hz: u32,
    pub refresh_dropping: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformRig {
    pub gpus: Vec<String>,
    pub displays: Vec<DisplayRig>,
    pub mouse_enhance_pointer_precision: Option<bool>,
    pub proxy_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_server: Option<String>,
}

#[cfg(windows)]
pub fn probe() -> PlatformRig {
    use std::collections::BTreeSet;
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, EnumDisplaySettingsW, DEVMODEW, DISPLAY_DEVICEW,
        DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_PRIMARY_DEVICE, ENUM_CURRENT_SETTINGS,
        ENUM_REGISTRY_SETTINGS,
    };
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETMOUSE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    let mut gpu_set = BTreeSet::new();
    let mut gpus = Vec::new();
    let mut displays = Vec::new();

    unsafe {
        let mut idx = 0u32;
        loop {
            let mut dev: DISPLAY_DEVICEW = std::mem::zeroed();
            dev.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            if !EnumDisplayDevicesW(PCWSTR::null(), idx, &mut dev, 0).as_bool() {
                break;
            }
            idx += 1;

            let active = (dev.StateFlags & DISPLAY_DEVICE_ACTIVE).0 != 0;
            if !active {
                continue;
            }
            let gpu_name = utf16z(&dev.DeviceString);
            if !gpu_name.is_empty()
                && !gpu_name.contains("Microsoft Basic")
                && gpu_set.insert(gpu_name.clone())
            {
                gpus.push(gpu_name);
            }

            let device_name = utf16z(&dev.DeviceName);
            let mut cur: DEVMODEW = std::mem::zeroed();
            cur.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            let got = EnumDisplaySettingsW(
                PCWSTR(dev.DeviceName.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut cur,
            )
            .as_bool()
                || EnumDisplaySettingsW(
                    PCWSTR(dev.DeviceName.as_ptr()),
                    ENUM_REGISTRY_SETTINGS,
                    &mut cur,
                )
                .as_bool();
            if !got || cur.dmPelsWidth == 0 || cur.dmPelsHeight == 0 {
                continue;
            }

            let cur_w = cur.dmPelsWidth;
            let cur_h = cur.dmPelsHeight;
            let cur_hz = cur.dmDisplayFrequency;
            let mut max_hz = cur_hz;

            let mut mode_idx = 0u32;
            loop {
                let mut mode: DEVMODEW = std::mem::zeroed();
                mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
                if !EnumDisplaySettingsW(
                    PCWSTR(dev.DeviceName.as_ptr()),
                    windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(mode_idx),
                    &mut mode,
                )
                .as_bool()
                {
                    break;
                }
                mode_idx += 1;
                if mode.dmPelsWidth == cur_w
                    && mode.dmPelsHeight == cur_h
                    && mode.dmDisplayFrequency > max_hz
                {
                    max_hz = mode.dmDisplayFrequency;
                }
            }

            let primary = (dev.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE).0 != 0;
            displays.push(DisplayRig {
                name: device_name,
                primary,
                width: cur_w,
                height: cur_h,
                current_hz: cur_hz,
                max_hz,
                refresh_dropping: max_hz > cur_hz + 5,
            });
        }
    }

    // 鼠标“提高指针精确度”（SPI_GETMOUSE 返回 3 个 i32，第 3 个非 0 表示开启）
    let mouse_enhance_pointer_precision = unsafe {
        let mut params = [0i32; 3];
        let ok = SystemParametersInfoW(
            SPI_GETMOUSE,
            0,
            Some(params.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok();
        ok.then_some(params[2] != 0)
    };

    // 系统 HTTP 代理开关
    const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let proxy_enabled =
        super::registry::number(HKEY_CURRENT_USER, INTERNET_SETTINGS, "ProxyEnable").unwrap_or(0)
            != 0;
    let proxy_server = if proxy_enabled {
        super::registry::string(HKEY_CURRENT_USER, INTERNET_SETTINGS, "ProxyServer")
    } else {
        None
    };

    PlatformRig {
        gpus,
        displays,
        mouse_enhance_pointer_precision,
        proxy_enabled,
        proxy_server,
    }
}

#[cfg(windows)]
fn utf16z(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

#[cfg(not(windows))]
pub fn probe() -> PlatformRig {
    PlatformRig::default()
}
