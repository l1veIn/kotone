//! 游戏语音用到的那一小段音频设备代码（ADR 068“用到的平台代码搬进插件自己的 `src/`”）：VB-CABLE 的设备名判断、转发哪个
//! 真麦克风、录音设备最近当过默认的先后、线性重采样。
//!
//! **为什么另有一份**：这几段在系统适配层（`crates/kotone-platform-windows` 的 `virtual_cable.rs`、`default_order.rs`、
//! `audio.rs` 的 `Resampler` / `input_device`）里**本体自己也在用**（收音、回声消除、播放、命令行的 `looks_virtual`），所以
//! 原处留着；插件只依赖插件桥（锚点文件夹规矩 2），不能再依赖系统适配层，就把游戏语音要的那几段连同测试抄过来。两份的规矩
//! 一样（“跟随系统默认、而系统默认是 CABLE Output 时改用上一个默认的真麦克风”），改一边要对照另一边（测试名都照原样）。
//! 读注册表改用 `winreg`（和游戏库插件一样），不抄系统适配层的 `registry.rs`。

use cpal::traits::{DeviceTrait, HostTrait};

/// VB-CABLE 的播放端（Kotone 往这里放声音）。
pub const CABLE_INPUT: &str = "CABLE Input";
/// VB-CABLE 的录音端（游戏选它当麦克风）。
pub const CABLE_OUTPUT: &str = "CABLE Output";

/// 设备名是不是 VB-CABLE 的某一端（只认标准 VB-CABLE，不认 A+B / C+D 等其他版本）。
pub fn is_cable(name: &str, end: &str) -> bool {
    name.starts_with(end) && name.contains("VB-Audio Virtual Cable")
}

/// 是不是 CABLE Output：她说给队友听的话、转给队友的麦克风都从这里出来。
pub fn is_cable_output(name: &str) -> bool {
    is_cable(name, CABLE_OUTPUT)
}

/// 看名字像不像虚拟声卡（VB-CABLE 各版本、VoiceMeeter、名字里带 Virtual / 虚拟的）。只用来挑真麦克风，不拦玩家明确选的设备。
pub fn looks_virtual(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("cable") || n.contains("virtual") || n.contains("vb-audio") || name.contains("虚拟")
}

/// 设置里的录音设备是不是“跟随系统默认”。
pub fn follows_default(device_id: &str) -> bool {
    device_id.is_empty() || device_id == "default"
}

const NO_DEFAULT: &str = "未找到系统默认音频输入设备（请检查麦克风连接与系统权限）";

/// 转发实际用哪个录音设备。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputChoice {
    /// 跟随系统默认，系统默认就是它。
    SystemDefault(String),
    /// 跟随系统默认，但系统默认是 CABLE Output（`cable`），改用真麦克风 `mic`。
    InsteadOfCable { mic: String, cable: String },
    /// 玩家明确选的设备。
    Named(String),
}

impl InputChoice {
    /// 要打开的设备名。
    pub fn name(&self) -> &str {
        match self {
            Self::SystemDefault(name) | Self::Named(name) => name,
            Self::InsteadOfCable { mic, .. } => mic,
        }
    }
}

/// 选录音设备（纯逻辑）。`requested` 是设置里的设备（`default` / 空 = 跟随系统默认，其余是设备名），`system_default` 是
/// Windows 现在的默认录音设备名，`inputs` 列出全部录音设备，最近当过默认的在前（[`by_recent_default`]；只在要用时才调）。
///
/// 跟随系统默认、而系统默认是 CABLE Output 时（`game-voice.default_mic` 为只认 Windows 默认麦克风的游戏改的），改用上一个
/// 默认——排在前面的第一个看着不像虚拟声卡的录音设备，和 Windows 自己在默认设备被拔掉时的选法一样；一个也没有就报错、说
/// 怎么办。玩家明确选的设备照用（转发那边再拦掉明确选成 CABLE Output 的，[`crate::router`]）。
pub fn choose_input(
    requested: &str,
    system_default: Option<&str>,
    inputs: impl FnOnce() -> Result<Vec<String>, String>,
) -> Result<InputChoice, String> {
    if follows_default(requested) {
        let name = system_default.ok_or_else(|| NO_DEFAULT.to_string())?;
        if !is_cable_output(name) {
            return Ok(InputChoice::SystemDefault(name.to_string()));
        }
        let mic = inputs()?
            .into_iter()
            .find(|n| !looks_virtual(n))
            .ok_or_else(|| {
                format!(
                    "系统默认麦克风是 {name}（她说给队友听的虚拟麦克风），没找到别的麦克风：\
                     接上麦克风再试，或者在「设置 → 声音」里选你的麦克风"
                )
            })?;
        return Ok(InputChoice::InsteadOfCable {
            mic,
            cable: name.to_string(),
        });
    }
    inputs()?
        .into_iter()
        .find(|name| name == requested)
        .map(InputChoice::Named)
        .ok_or_else(|| format!("未找到音频输入设备: {requested}"))
}

/// 按最近当过默认的先后排设备名（纯逻辑）：`levels` 里有的按 Level 从大到小；一样大的、没有的照原来的顺序，没有的排在最后。
///
/// Windows 在 MMDevices 注册表里给每个录音设备记一个 `Level:0`（控制台角色）：设成默认时它变成最大的，所以按它从大到小排就是
/// “现在的默认、上一个默认、再上一个……”。这几项没有公开文档（和切默认设备用的 `IPolicyConfig` 一样），所以只拿它排先后：
/// 读不到、对不上名字的设备照枚举顺序排在后面，不报错。
pub fn by_recent_default(mut names: Vec<String>, levels: &[(String, u64)]) -> Vec<String> {
    let level = |name: &String| levels.iter().find(|(n, _)| n == name).map(|(_, l)| *l);
    names.sort_by_key(|name| std::cmp::Reverse(level(name)));
    names
}

#[cfg(windows)]
mod imp {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    use winreg::RegKey;

    const CAPTURE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
    /// `PKEY_Device_DeviceDesc`（例如“麦克风”）。
    const DEVICE_DESC: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
    /// `PKEY_DeviceInterface_FriendlyName`（例如“PD200X Podcast Microphone”）。
    const INTERFACE_NAME: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
    /// `DeviceState` 的低 4 位是状态，1 = 正在用（高位是别的标记）。
    const STATE_MASK: u32 = 0xF;
    const DEVICE_STATE_ACTIVE: u32 = 1;

    fn number(key: &RegKey, name: &str) -> Option<u64> {
        key.get_value::<u32, _>(name)
            .map(u64::from)
            .or_else(|_| key.get_value::<u64, _>(name))
            .ok()
    }

    /// 本机正在用的录音设备的（名字，`Level:0`）。名字照 Windows 拼友好名的写法“设备说明 (接口名)”，和 cpal 给的设备名一样。
    /// 64 位、32 位两个视图都试（和系统适配层一样）。
    pub fn capture_levels() -> Vec<(String, u64)> {
        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(capture) = root.open_subkey_with_flags(CAPTURE, KEY_READ | view) else {
                continue;
            };
            let found: Vec<(String, u64)> = capture
                .enum_keys()
                .filter_map(Result::ok)
                .filter_map(|guid| {
                    let key = capture
                        .open_subkey_with_flags(&guid, KEY_READ | view)
                        .ok()?;
                    let state = key.get_value::<u32, _>("DeviceState").ok()?;
                    if state & STATE_MASK != DEVICE_STATE_ACTIVE {
                        return None;
                    }
                    let level = number(&key, "Level:0")?;
                    let properties = key
                        .open_subkey_with_flags("Properties", KEY_READ | view)
                        .ok()?;
                    let desc: String = properties.get_value(DEVICE_DESC).ok()?;
                    let name: String = properties.get_value(INTERFACE_NAME).ok()?;
                    Some((format!("{} ({})", desc.trim(), name.trim()), level))
                })
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }
}

/// 本机正在用的录音设备的（名字，`Level:0`）；读不到时是空的。
#[cfg(windows)]
pub use imp::capture_levels;

#[cfg(not(windows))]
pub fn capture_levels() -> Vec<(String, u64)> {
    Vec::new()
}

/// 录音设备名（cpal 枚举的顺序）。
pub fn input_names(host: &cpal::Host) -> Result<Vec<String>, String> {
    Ok(host
        .input_devices()
        .map_err(|e| format!("枚举音频输入设备失败: {e}"))?
        .filter_map(|d| d.name().ok())
        .collect())
}

/// 播放设备名。
pub fn output_names(host: &cpal::Host) -> Result<Vec<String>, String> {
    Ok(host
        .output_devices()
        .map_err(|e| format!("枚举播放设备失败: {e}"))?
        .filter_map(|d| d.name().ok())
        .collect())
}

/// 录音设备，最近当过默认的在前（找“上一个默认”用）。
fn inputs_by_recent_default(host: &cpal::Host) -> Result<Vec<String>, String> {
    Ok(by_recent_default(input_names(host)?, &capture_levels()))
}

fn find_input(host: &cpal::Host, name: &str) -> Result<cpal::Device, String> {
    host.input_devices()
        .map_err(|e| format!("枚举音频输入设备失败: {e}"))?
        .find(|d| d.name().is_ok_and(|n| n == name))
        .ok_or_else(|| format!("未找到音频输入设备: {name}"))
}

/// 按设置找录音设备：`default` / 空 = 跟随系统默认，其余是设备名。用哪个由 [`choose_input`] 定，同时交回选的结果（转发还要拦掉
/// 明确选成 CABLE Output 的）。
pub fn input_device(
    host: &cpal::Host,
    device_id: &str,
) -> Result<(cpal::Device, InputChoice), String> {
    let default = host.default_input_device();
    let default_name = default.as_ref().and_then(|d| d.name().ok());
    let choice = choose_input(device_id, default_name.as_deref(), || {
        inputs_by_recent_default(host)
    })?;
    let device = match &choice {
        InputChoice::SystemDefault(_) => default.ok_or_else(|| NO_DEFAULT.to_string())?,
        InputChoice::InsteadOfCable { mic, .. } => find_input(host, mic)?,
        InputChoice::Named(name) => find_input(host, name)?,
    };
    Ok((device, choice))
}

/// 线性插值重采样器（任意 src → dst），跨块保持相位连续。
pub struct Resampler {
    step: f64,     // src_rate / dst_rate
    next_pos: f64, // 下一个输出点在源坐标中的位置（相对当前块）
}

impl Resampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        Self {
            step: src_rate as f64 / dst_rate as f64,
            next_pos: 0.0,
        }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        if input.is_empty() {
            return out;
        }
        let len = input.len() as f64;
        while self.next_pos < len {
            let pos = self.next_pos;
            let i = pos.floor() as usize;
            let frac = (pos - i as f64) as f32;
            let a = input[i.min(input.len() - 1)];
            let b = input[(i + 1).min(input.len() - 1)];
            out.push(a + (b - a) * frac);
            self.next_pos += self.step;
        }
        self.next_pos -= len;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CABLE: &str = "CABLE Output (VB-Audio Virtual Cable)";
    const USB: &str = "麦克风 (USB Audio)";

    fn devices(names: &[&str]) -> impl FnOnce() -> Result<Vec<String>, String> {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        move || Ok(names)
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    // ---- 照抄 kotone-platform-windows/src/virtual_cable.rs 的测试（规矩一样）

    /// 评估第二节第 4 条：`game-voice.default_mic` 把系统默认麦克风设成 CABLE Output 以后，跟随系统默认的转发不该听 CABLE Output。
    #[test]
    fn following_the_default_never_hears_cable_output() {
        let choice = choose_input(
            "default",
            Some(CABLE),
            devices(&[CABLE, "CABLE-A Output (VB-Audio Cable A)", USB]),
        )
        .unwrap();
        assert_eq!(
            choice,
            InputChoice::InsteadOfCable {
                mic: USB.into(),
                cable: CABLE.into()
            }
        );
        assert_eq!(choice.name(), USB);
        // 空字符串也是跟随系统默认
        assert_eq!(
            choose_input("", Some(CABLE), devices(&[USB, CABLE]))
                .unwrap()
                .name(),
            USB
        );
    }

    #[test]
    fn a_real_default_is_used_as_is_without_listing_devices() {
        let choice = choose_input("default", Some(USB), || -> Result<Vec<String>, String> {
            panic!("系统默认是真麦克风时不用列设备")
        });
        assert_eq!(choice, Ok(InputChoice::SystemDefault(USB.into())));
        // 别的虚拟声卡是玩家自己的安排（例如 VoiceMeeter），不是 Kotone 往里放声音的那个：照用
        let voicemeeter = "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)";
        assert_eq!(
            choose_input("default", Some(voicemeeter), devices(&[USB])).unwrap(),
            InputChoice::SystemDefault(voicemeeter.into())
        );
    }

    #[test]
    fn a_device_the_player_picked_is_used_even_if_it_is_cable_output() {
        assert_eq!(
            choose_input(CABLE, Some(USB), devices(&[USB, CABLE])).unwrap(),
            InputChoice::Named(CABLE.into())
        );
        assert_eq!(
            choose_input("麦克风 (拔掉了)", Some(USB), devices(&[USB, CABLE])),
            Err("未找到音频输入设备: 麦克风 (拔掉了)".to_string())
        );
    }

    #[test]
    fn cable_as_default_with_no_real_mic_says_what_to_do() {
        let err = choose_input(
            "default",
            Some(CABLE),
            devices(&[CABLE, "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)"]),
        )
        .unwrap_err();
        assert!(
            err.contains("CABLE Output") && err.contains("设置 → 声音"),
            "{err}"
        );
        assert!(choose_input("default", None, devices(&[USB]))
            .unwrap_err()
            .contains("未找到系统默认音频输入设备"));
    }

    /// 有好几个真麦克风时用上一个默认（`inputs` 已经按最近当过默认的排好），不是枚举出来的第一个。
    #[test]
    fn with_several_real_mics_the_previous_default_wins() {
        let by_recent = by_recent_default(
            vec![
                "麦克风 (EDIFIER M30 Plus)".into(),
                "麦克风 (PD200X Podcast Microphone)".into(),
                CABLE.into(),
            ],
            &[
                (CABLE.into(), 145),
                ("麦克风 (PD200X Podcast Microphone)".into(), 144),
                ("麦克风 (EDIFIER M30 Plus)".into(), 141),
            ],
        );
        assert_eq!(
            choose_input("default", Some(CABLE), || Ok(by_recent))
                .unwrap()
                .name(),
            "麦克风 (PD200X Podcast Microphone)"
        );
    }

    #[test]
    fn only_the_standard_cable_counts_as_cable_but_all_look_virtual() {
        assert!(is_cable_output(CABLE));
        assert!(is_cable(
            "CABLE Input (VB-Audio Virtual Cable)",
            CABLE_INPUT
        ));
        assert!(!is_cable_output("CABLE-A Output (VB-Audio Cable A)"));
        assert!(!is_cable_output(USB));
        for name in [
            CABLE,
            "CABLE Input (VB-Audio Virtual Cable)",
            "CABLE-A Output (VB-Audio Cable A)",
            "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)",
            "VoiceMeeter Virtual Output",
            "虚拟声卡驱动",
        ] {
            assert!(looks_virtual(name), "{name}");
        }
        assert!(!looks_virtual("麦克风 (Realtek(R) Audio)"));
        assert!(!looks_virtual("Microphone (USB Audio Device)"));
    }

    // ---- 照抄 kotone-platform-windows/src/default_order.rs 的测试

    /// 开发机的样子（2026-11-25 只读看到的）：默认是 PD200X（Level 144），枚举顺序里 EDIFIER 在前。
    /// `game-voice.default_mic` 把默认切成 CABLE Output 以后，CABLE 变成最大的（145）。
    #[test]
    fn the_previous_default_comes_right_after_the_current_one() {
        let enumerated = names(&[
            "麦克风 (EDIFIER M30 Plus)",
            "麦克风 (PD200X Podcast Microphone)",
            "Headset Microphone (Oculus Virtual Audio Device)",
            "CABLE Output (VB-Audio Virtual Cable)",
            "麦克风 (Maono AI Microphone)",
            "麦克风 (没有记录的设备)",
        ]);
        let levels = [
            ("CABLE Output (VB-Audio Virtual Cable)".to_string(), 145),
            ("麦克风 (PD200X Podcast Microphone)".to_string(), 144),
            ("麦克风 (EDIFIER M30 Plus)".to_string(), 141),
            ("麦克风 (Maono AI Microphone)".to_string(), 141),
            (
                "Headset Microphone (Oculus Virtual Audio Device)".to_string(),
                140,
            ),
            ("麦克风 (已经拔掉的)".to_string(), 999),
        ];
        assert_eq!(
            by_recent_default(enumerated.clone(), &levels),
            names(&[
                "CABLE Output (VB-Audio Virtual Cable)",
                "麦克风 (PD200X Podcast Microphone)",
                "麦克风 (EDIFIER M30 Plus)",
                "麦克风 (Maono AI Microphone)",
                "Headset Microphone (Oculus Virtual Audio Device)",
                "麦克风 (没有记录的设备)",
            ])
        );
        // 读不到注册表：照枚举顺序
        assert_eq!(by_recent_default(enumerated.clone(), &[]), enumerated);
    }

    // ---- 照抄 kotone-platform-windows/src/audio.rs 的重采样测试

    #[test]
    fn resampler_identity_when_rates_equal() {
        let mut r = Resampler::new(16000, 16000);
        let input: Vec<f32> = (0..100).map(|i| i as f32).collect();
        let out = r.process(&input);
        assert_eq!(out.len(), input.len());
        for (a, b) in out.iter().zip(input.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn resampler_downsamples_48k_to_16k() {
        let mut r = Resampler::new(48000, 16000);
        let input = vec![0.5f32; 4800]; // 100ms @48k
        let out = r.process(&input);
        // 应输出约 1600 个采样（100ms @16k）
        assert!((out.len() as i64 - 1600).abs() <= 1, "got {}", out.len());
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn resampler_continuous_across_chunks() {
        let mut r = Resampler::new(48000, 16000);
        let mut total = 0usize;
        for _ in 0..10 {
            total += r.process(&vec![1.0f32; 480]).len(); // 10ms 每块
        }
        // 100ms 总量 → 1600 ± 1
        assert!((total as i64 - 1600).abs() <= 1, "got {total}");
    }

    /// 真机：读这台电脑的录音设备当默认的先后（只读注册表），和 cpal 的设备名对得上。
    #[test]
    #[ignore = "reads this machine's registry"]
    fn capture_levels_match_cpal_names() {
        let levels = capture_levels();
        let host = cpal::default_host();
        let inputs = input_names(&host).unwrap();
        println!("{levels:#?}\n{inputs:#?}");
        assert!(levels.iter().any(|(name, _)| inputs.contains(name)));
    }
}
