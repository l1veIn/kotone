//! 热键端口与纯逻辑：HotkeySource 端口、键名解析、按键匹配状态机（与 Win32 解耦，可单测）。
//!
//! LL 钩子实现（kotone-platform-windows）把 Win32 按键事件翻译为 `on_key` 调用，
//! 本模块决定：是否命中热键、产生什么事件（HookEvent）、是否吞键（swallow）。
//!
//! 设计要点：
//! - 修饰键（Ctrl/Alt/Shift）的实时按下态由状态机自己跟踪（LL 钩子事件流驱动），
//!   命中判定要求修饰键状态与配置**严格相等**（配 F8 时 Ctrl+F8 不命中，不劫持组合键）；
//! - 按住不放产生的重复 down 事件被过滤（自己记录按下态，LL 钩子无 KF_REPEAT）；
//! - 吞键规则：完整命中才吞（down 与对应 up 都吞），未命中的一律放行；
//! - Esc 取消：会话激活（session_active）时 Esc down → Cancel 并吞键，
//!   不再依赖 RegisterHotKey 临时注册。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub use crate::hotkey_options::KeyGate;

/// 热键触发模式（用户在设置中选择，默认 toggle 引导时确认）
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HotkeyMode {
    /// 按住说话，松手结束
    Hold,
    /// 按一下开始，再按一下结束
    Toggle,
}

/// 具名辅助热键的稳定 id。上层声明集合与路由；交通层对清单保持开放。
/// 独立语音助手入口，不向游戏注入助手命令。
pub const HK_ASSISTANT: &str = "assistant";
/// 应用级热键：启动 / 停止 Kotone 运行时。与其它具名热键不同，它在 runtime
/// 未运行（主热键未注册）时也必须生效——否则「启动」永远按不到。
pub const HK_RUNTIME_TOGGLE: &str = "runtime-toggle";
/// 应用级热键：立即停止全部自动化（自动化按住的键随之松开）。
pub const HK_AUTOMATION_STOP: &str = "automation-stop";
/// 被动提示（只观察、不吞键）：语音识别没准备好时按了呼叫键，气泡提示怎么启动。
pub const HK_HINT_CALL: &str = "hint-call";
/// 第 1、2 期快捷指令的固定槽位 id：第 n 条快捷指令（`assistant.companion.quickMessages[n-1]`）。第 3 期起快捷指令搬进
/// 热键表、每条用自己的 id（`custom.<id>`），这几个只当外面写的别名认（`hotkeys.conflicts` 的 `except`、改键），
/// 指快捷指令镜像的第 n 条（[`crate::hotkey_custom::resolve_row`]）。
pub const HK_QUICK_MESSAGES: [&str; crate::assistant::MAX_QUICK_MESSAGES] = [
    "quick-message-1",
    "quick-message-2",
    "quick-message-3",
    "quick-message-4",
    "quick-message-5",
    "quick-message-6",
    "quick-message-7",
    "quick-message-8",
];

/// 快捷指令槽位 id（别名）→ 下标。
pub fn quick_message_slot(id: &str) -> Option<usize> {
    HK_QUICK_MESSAGES.iter().position(|slot| *slot == id)
}

/// 热键事件源端口（core）：Windows 低层键鼠钩子与 RegisterHotKey 是两种实现。
///
/// 实现负责平台线程与按键捕获；事件经构造时注入的 sink 外发（HookEvent），
/// 本端口只定义注册/注销/会话激活开关。register 失败时调用方负责回退。
pub trait HotkeySource: Send + Sync {
    /// 注册/改键（实现内部幂等：已注册则先注销）
    fn register(&self, key: &str, mode: HotkeyMode) -> Result<(), String>;
    /// 注销（实现可保留后台线程以便快速重注册）
    fn unregister(&self);
    /// 会话激活开关：active=true 期间 Esc 取消使能
    fn set_cancel_active(&self, active: bool);
    /// 注册/更新/注销一个具名辅助热键（tap 语义）。`id` 由上层声明（见上）；
    /// `combo` 为空 / None = 注销该 id。默认无操作（不支持时安全忽略）。
    fn set_named_hotkey(&self, id: &str, combo: Option<&str>) -> Result<(), String> {
        let _ = (id, combo);
        Ok(())
    }

    /// A named recording action may need both press and release edges. Legacy
    /// sources keep tap support and explicitly reject unsupported hold semantics.
    fn set_named_hotkey_mode(
        &self,
        id: &str,
        combo: Option<&str>,
        mode: HotkeyMode,
    ) -> Result<(), String> {
        if mode == HotkeyMode::Hold && combo.is_some_and(|value| !value.trim().is_empty()) {
            return Err("当前热键后端不支持具名按住模式".into());
        }
        self.set_named_hotkey(id, combo)
    }

    /// 带门的具名热键（ADR 054：只在游戏里管用，门关着时键原样放行）。放行只有低层钩子做得到：
    /// 别的后端只接受一直管用的。
    fn set_named_hotkey_gated(
        &self,
        id: &str,
        combo: Option<&str>,
        mode: HotkeyMode,
        gate: KeyGate,
    ) -> Result<(), String> {
        if gate != KeyGate::Always && combo.is_some_and(|value| !value.trim().is_empty()) {
            return Err("“只在游戏里”的键要用低层键鼠钩子，当前热键后端做不到".into());
        }
        self.set_named_hotkey_mode(id, combo, mode)
    }

    /// 主键的门（说话的第一个键带 `when` 时）。默认只接受一直管用。
    fn set_main_gate(&self, gate: KeyGate) -> Result<(), String> {
        if gate == KeyGate::Always {
            Ok(())
        } else {
            Err("“只在游戏里”的键要用低层键鼠钩子，当前热键后端做不到".into())
        }
    }

    /// 注销全部具名辅助热键（主热键与 Esc 取消不受影响）。默认无操作。
    fn clear_named_hotkeys(&self) {}

    /// 这个具名热键要“听”（ADR 056）：一直登记着，“听”没就绪时键照常放行、事件照发（宿主提示先加载本地识别）。
    /// 放行只有低层钩子做得到；别的后端默认忽略（宿主在“听”没就绪时不往那些后端登记要听的键）。
    fn set_needs_hearing(&self, id: &str, needs: bool) {
        let _ = (id, needs);
    }

    /// 主键要“听”（同 [`Self::set_needs_hearing`]）。
    fn set_main_needs_hearing(&self, needs: bool) {
        let _ = needs;
    }
}

// ---------- VK 码（Win32 常量值；定义为 u32 常量以便跨平台编译与测试） ----------

pub const VK_BACK: u32 = 0x08;
pub const VK_XBUTTON1: u32 = 0x05;
pub const VK_XBUTTON2: u32 = 0x06;
pub const VK_TAB: u32 = 0x09;
pub const VK_RETURN: u32 = 0x0D;
pub const VK_SHIFT: u32 = 0x10;
pub const VK_CONTROL: u32 = 0x11;
pub const VK_MENU: u32 = 0x12; // Alt
pub const VK_PAUSE: u32 = 0x13;
pub const VK_CAPITAL: u32 = 0x14;
pub const VK_ESCAPE: u32 = 0x1B;
/// 主键盘左上角的 ` / ~ 键（呼叫琴音的默认键是 Ctrl + 它）。
pub const VK_OEM_3: u32 = 0xC0;
pub const VK_SPACE: u32 = 0x20;
pub const VK_PRIOR: u32 = 0x21; // PageUp
pub const VK_NEXT: u32 = 0x22; // PageDown
pub const VK_END: u32 = 0x23;
pub const VK_HOME: u32 = 0x24;
pub const VK_LEFT: u32 = 0x25;
pub const VK_UP: u32 = 0x26;
pub const VK_RIGHT: u32 = 0x27;
pub const VK_DOWN: u32 = 0x28;
pub const VK_SNAPSHOT: u32 = 0x2C; // PrintScreen
pub const VK_INSERT: u32 = 0x2D;
pub const VK_DELETE: u32 = 0x2E;
pub const VK_LSHIFT: u32 = 0xA0;
pub const VK_RSHIFT: u32 = 0xA1;
pub const VK_LCONTROL: u32 = 0xA2;
pub const VK_RCONTROL: u32 = 0xA3;
pub const VK_LMENU: u32 = 0xA4;
pub const VK_RMENU: u32 = 0xA5;
pub const VK_F1: u32 = 0x70;
// F1..F24 连续：VK_F1 + (n-1)

/// 热键规格：主键 VK 码 + 要求的修饰键状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeySpec {
    pub vk: u32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl HotkeySpec {
    /// 组合键显示名："Ctrl+Alt+V" 式，与 `parse_hotkey` 兼容（可 roundtrip 写回配置）
    pub fn combo_name(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        parts.push(vk_name(self.vk));
        parts.join("+")
    }

    /// 是否为鼠标侧键。侧键只能由 Windows 低层鼠标钩子接收，
    /// RegisterHotKey / tauri-plugin-global-shortcut 不支持。
    pub fn is_mouse_button(&self) -> bool {
        matches!(self.vk, VK_XBUTTON1 | VK_XBUTTON2)
    }
}

/// VK 码 → 键名（`vk_from_name` 的反查；未知码兜底 "VK0x.."，不丢信息）
fn vk_name(vk: u32) -> String {
    // A-Z / 0-9 的 VK 码即 ASCII 码
    if (u32::from(b'0')..=u32::from(b'9')).contains(&vk)
        || (u32::from(b'A')..=u32::from(b'Z')).contains(&vk)
    {
        if let Some(c) = char::from_u32(vk) {
            return c.to_string();
        }
    }
    // F1..F24 连续
    if (VK_F1..VK_F1 + 24).contains(&vk) {
        return format!("F{}", vk - VK_F1 + 1);
    }
    let name = match vk {
        VK_XBUTTON1 => "Mouse4",
        VK_XBUTTON2 => "Mouse5",
        VK_SPACE => "Space",
        VK_TAB => "Tab",
        VK_RETURN => "Enter",
        VK_BACK => "Backspace",
        VK_DELETE => "Delete",
        VK_INSERT => "Insert",
        VK_HOME => "Home",
        VK_END => "End",
        VK_PRIOR => "PageUp",
        VK_NEXT => "PageDown",
        VK_UP => "Up",
        VK_DOWN => "Down",
        VK_LEFT => "Left",
        VK_RIGHT => "Right",
        VK_SNAPSHOT => "PrintScreen",
        VK_PAUSE => "Pause",
        VK_CAPITAL => "CapsLock",
        VK_ESCAPE => "Escape",
        VK_OEM_3 => "Backquote",
        _ => return format!("VK0x{vk:02X}"),
    };
    name.to_string()
}

/// 键名 → VK 码（大小写不敏感）；不识别返回 None
fn vk_from_name(name: &str) -> Option<u32> {
    let n = name.trim();
    if n.chars().count() == 1 {
        let c = n.chars().next()?.to_ascii_uppercase();
        match c {
            // A-Z / 0-9 的 VK 码即 ASCII 码
            'A'..='Z' | '0'..='9' => return Some(c as u32),
            _ => {}
        }
    }
    let lower = n.to_ascii_lowercase();
    // F1..F24
    if let Some(num) = lower.strip_prefix('f') {
        if let Ok(k) = num.parse::<u32>() {
            if (1..=24).contains(&k) {
                return Some(VK_F1 + (k - 1));
            }
        }
    }
    let vk = match lower.as_str() {
        "mouse4" | "xbutton1" => VK_XBUTTON1,
        "mouse5" | "xbutton2" => VK_XBUTTON2,
        "space" => VK_SPACE,
        "tab" => VK_TAB,
        "enter" | "return" => VK_RETURN,
        "esc" | "escape" => VK_ESCAPE,
        "backspace" | "back" => VK_BACK,
        "delete" | "del" => VK_DELETE,
        "insert" | "ins" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "pgup" => VK_PRIOR,
        "pagedown" | "pgdn" => VK_NEXT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "printscreen" | "print" => VK_SNAPSHOT,
        "pause" => VK_PAUSE,
        "capslock" | "caps" => VK_CAPITAL,
        "backquote" | "`" | "~" | "grave" | "tilde" => VK_OEM_3,
        _ => return None,
    };
    Some(vk)
}

/// 修饰键名（不能作为主键）
fn modifier_from_name(name: &str) -> Option<Modifier> {
    match name.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(Modifier::Ctrl),
        "alt" | "menu" => Some(Modifier::Alt),
        "shift" => Some(Modifier::Shift),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Modifier {
    Ctrl,
    Alt,
    Shift,
}

/// 解析热键配置串："F8"、"Alt+V"、"Ctrl+Shift+F7"、"Mouse4"、"Escape"。
/// 主键必须是最后一个分量且不能是修饰键；修饰键顺序无关、重复无害。
pub fn parse_hotkey(key: &str) -> Option<HotkeySpec> {
    let parts: Vec<&str> = key
        .split('+')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let (main, mods) = parts.split_last()?;
    let vk = vk_from_name(main)?;
    if modifier_from_name(main).is_some() {
        return None; // 主键不能是修饰键（"Alt"、"Ctrl" 单独不作热键）
    }
    let mut spec = HotkeySpec {
        vk,
        ctrl: false,
        alt: false,
        shift: false,
    };
    for m in mods {
        match modifier_from_name(m)? {
            Modifier::Ctrl => spec.ctrl = true,
            Modifier::Alt => spec.alt = true,
            Modifier::Shift => spec.shift = true,
        }
    }
    Some(spec)
}

// ---------- 匹配状态机 ----------

/// 按键动作（LL 钩子事件流抽象）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Down,
    Up,
}

/// 命中后产生的事件（发给 orchestrator）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookEvent {
    /// hold 模式：目标键按下
    HoldPressed,
    /// hold 模式：目标键松开
    HoldReleased,
    /// toggle 模式：目标键按下（已过滤重复）
    Toggle,
    /// 会话激活期间 Esc 取消
    Cancel,
    /// 具名辅助热键按下（tap 语义，按住不重复触发）；id 由上层声明。
    NamedHotkey { id: String },
    /// A named hold action, with physical edges preserved independently of the main key.
    NamedHold { id: String, pressed: bool },
    /// 诊断：主键按下但严格修饰键匹配失败（未吞键、不触发业务）。
    /// 「钩子活着但主键被放行」只能靠它区分于「钩子被 Windows 静默摘除」——
    /// 0.1.6 第四步排障：webview 聚焦时 CapsLock 落进 DOM 无钩子上报。
    MainKeyMissed { ctrl: bool, alt: bool, shift: bool },
    /// 诊断：某个具名热键的键按下了，但修饰键对不上、也没有别的热键要它（没吞键、不触发业务）。
    /// 和 [`HookEvent::MainKeyMissed`] 一样，用来区分“钩子活着但修饰键卡住 / 按错”和“钩子被摘了”；
    /// `id` 是第一个用这个键的具名热键。只在按着修饰键时报（不带修饰键按是平常打字 / 放技能），
    /// 按住不放的重复按下只报一次。被动提示键不报。ADR 040 第 4 步删主键位以前补上。
    NamedKeyMissed {
        id: String,
        ctrl: bool,
        alt: bool,
        shift: bool,
    },
}

/// 两个热键组合是否冲突（解析后 spec 相等；解析失败不视为冲突，由注册路径报错）
pub fn combos_conflict(a: &str, b: &str) -> bool {
    match (parse_hotkey(a), parse_hotkey(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// 一次按键的判定结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchOutcome {
    /// true = 吞掉该键（不 CallNextHookEx，游戏收不到）
    pub swallow: bool,
    pub event: Option<HookEvent>,
    /// 捕获模式（热键录入）下命中的组合键；非捕获模式恒为 None
    pub captured: Option<HotkeySpec>,
}

const PASS: MatchOutcome = MatchOutcome {
    swallow: false,
    event: None,
    captured: None,
};

/// 热键匹配状态机：跟踪修饰键实时状态与主键按下态，过滤重复 down。
pub struct HookMatcher {
    spec: HotkeySpec,
    mode: HotkeyMode,
    enabled: bool,
    /// 具名辅助热键：稳定 id、严格修饰键匹配 spec、触发模式和门（什么时候管用，ADR 054）。声明顺序即
    /// 优先级（与主键同 vk 不同修饰键时互不干扰，未命中的具名键落回主键分支）。门关着的键像没登记一样。
    named_specs: Vec<(String, HotkeySpec, HotkeyMode, KeyGate)>,
    /// 主键的门（说话的第一个键带 `when` 时）。
    main_gate: KeyGate,
    /// 最前面是哪个游戏（[`crate::hotkey_options::foreground_game_cell`]；测试换成自己的）。回调里只读它。
    foreground: &'static AtomicU64,
    /// 被动具名热键 id：命中照样产生事件，但按下、重复按下、松开都不吞键（键照常传给游戏）。
    passive: Vec<String>,
    /// 要“听”的具名热键 id（ADR 056）：一直登记着；“听”没就绪时像被动键一样放行、事件照发（D8：只提示、不吞键）。
    needs_hearing: Vec<String>,
    /// 主键要“听”（同上）。
    main_needs_hearing: bool,
    /// “听”就绪没有（[`crate::hotkey_options::hearing_ready_cell`]；测试换成自己的）。回调里只读它。
    hearing: &'static AtomicBool,
    /// 这一次按下是放行的（被动键，或者按下时“听”没就绪）的具名热键：重复按下和松开也放行。
    named_down_passive: Vec<String>,
    /// 主键这一次按下是放行的（按下时“听”没就绪）：重复按下和松开也放行。
    main_passive: bool,
    /// 当前被按住（已命中 down 未 up）的具名热键 id，用于重复 down 过滤与成对处理 up
    named_down: Vec<String>,
    /// 重新登记（清掉具名热键、停用、换主键）时还按着的具名热键：(id, 键, 模式, 门)。同一个 id 照原样（键、模式、门都不变）
    /// 再登记回来时接着算“按着”——连发照旧吞、不当新的按下，松开照旧报（ADR 063：按住的运行自动化等的就是这一下）。
    /// 键变了、没再登记、或者这期间这个键松开了，就丢掉。不用听、不放行的才留（要听的呼叫键等照旧：重新登记就忘掉）。
    kept_down: Vec<(String, HotkeySpec, HotkeyMode, KeyGate)>,
    /// 修饰键对不上、报过 [`HookEvent::NamedKeyMissed`] 的那个主键（按住不放的重复按下不再报，松开时清掉）
    named_missed: Option<u32>,
    // 修饰键实时按下态
    ctrl: bool,
    alt: bool,
    shift: bool,
    // 主键物理按下态（重复 down 过滤）
    main_down: bool,
    /// 本次按下的 down 是否命中被吞（对应 up 也要吞）
    main_matched: bool,
    /// hold 模式已发出 HoldPressed（修饰键中途松开也必须补 HoldReleased）
    hold_fired: bool,
    esc_down: bool,
    esc_matched: bool,
    /// 会话激活（state != idle）：Esc 取消使能
    session_active: bool,
    /// 捕获模式（热键录入）：吞掉主键、不产生 HookEvent，非修饰键 down 报告组合键
    capture_active: bool,
    /// 捕获到的主键：捕获结束可能早于物理 keyup，仍需吞掉对应重复 down / up，
    /// 避免 Tab、Space、Enter 等按键落进 WebView 改变焦点或触发控件。
    capture_swallow_vk: Option<u32>,
}

impl HookMatcher {
    pub fn new(spec: HotkeySpec, mode: HotkeyMode) -> Self {
        Self {
            spec,
            mode,
            enabled: true,
            named_specs: Vec::new(),
            main_gate: KeyGate::Always,
            foreground: crate::hotkey_options::foreground_game_cell(),
            passive: Vec::new(),
            needs_hearing: Vec::new(),
            main_needs_hearing: false,
            hearing: crate::hotkey_options::hearing_ready_cell(),
            named_down_passive: Vec::new(),
            main_passive: false,
            named_down: Vec::new(),
            kept_down: Vec::new(),
            named_missed: None,
            ctrl: false,
            alt: false,
            shift: false,
            main_down: false,
            main_matched: false,
            hold_fired: false,
            esc_down: false,
            esc_matched: false,
            session_active: false,
            capture_active: false,
            capture_swallow_vk: None,
        }
    }

    /// 运行时改键/改模式：重置全部按下态（保留具名热键配置——它们由独立设置项
    /// 驱动，主键改键不应顺手清掉它们）
    pub fn set_config(&mut self, spec: HotkeySpec, mode: HotkeyMode) {
        self.keep_held();
        let kept_down = std::mem::take(&mut self.kept_down);
        let named_specs = std::mem::take(&mut self.named_specs);
        let passive = std::mem::take(&mut self.passive);
        let needs_hearing = std::mem::take(&mut self.needs_hearing);
        let foreground = self.foreground;
        let hearing = self.hearing;
        *self = Self::new(spec, mode);
        self.named_specs = named_specs;
        self.passive = passive;
        self.needs_hearing = needs_hearing;
        self.foreground = foreground;
        self.hearing = hearing;
        // 具名热键的配置留着：按着的照原样接着算按着
        self.kept_down = kept_down;
        let ids: Vec<String> = self.named_specs.iter().map(|(id, ..)| id.clone()).collect();
        for id in ids {
            self.restore_held(&id);
        }
    }

    /// 还按着的具名热键（不用听、不放行的）记进 [`Self::kept_down`]，从按下态里拿掉。
    fn keep_held(&mut self) {
        for id in std::mem::take(&mut self.named_down) {
            let keep = !self.named_down_passive.contains(&id)
                && !self.needs_hearing.contains(&id)
                && !self.passive.contains(&id);
            let spec = self
                .named_specs
                .iter()
                .find(|(existing, ..)| *existing == id)
                .cloned();
            if let (true, Some(entry)) = (keep, spec) {
                self.kept_down.retain(|(existing, ..)| *existing != id);
                self.kept_down.push(entry);
            }
        }
        self.named_down_passive.clear();
    }

    /// `id` 现在的登记和记着的一样（键、模式、门都不变）：接着算按着。不一样就丢掉记着的。
    fn restore_held(&mut self, id: &str) {
        let Some(at) = self
            .kept_down
            .iter()
            .position(|(existing, ..)| existing == id)
        else {
            return;
        };
        let (_, spec, mode, gate) = self.kept_down.remove(at);
        let same = self
            .named_specs
            .iter()
            .any(|entry| entry.0 == id && entry.1 == spec && entry.2 == mode && entry.3 == gate);
        if same && !self.named_down.iter().any(|d| d == id) {
            self.named_down.push(id.to_string());
        }
    }

    /// 主键的门（改键 `set_config` 会重置成一直，之后再设）。
    pub fn set_main_gate(&mut self, gate: KeyGate) {
        self.main_gate = gate;
    }

    /// 测试用：换一个“最前面是哪个游戏”的原子量。
    pub fn with_foreground_source(mut self, foreground: &'static AtomicU64) -> Self {
        self.foreground = foreground;
        self
    }

    /// 测试用：换一个“听就绪没有”的原子量。
    pub fn with_hearing_source(mut self, hearing: &'static AtomicBool) -> Self {
        self.hearing = hearing;
        self
    }

    /// 这个具名热键要不要“听”（ADR 056；改键 [`Self::set_named_spec_gated`] 会清掉，之后再设）。
    pub fn set_needs_hearing(&mut self, id: &str, needs: bool) {
        self.needs_hearing.retain(|existing| existing != id);
        if needs
            && self
                .named_specs
                .iter()
                .any(|(existing, _, _, _)| existing == id)
        {
            self.needs_hearing.push(id.to_string());
        }
    }

    /// 主键要不要“听”（改键 `set_config` 会重置成不要，之后再设）。
    pub fn set_main_needs_hearing(&mut self, needs: bool) {
        self.main_needs_hearing = needs;
    }

    /// 要听的键现在“听”没就绪：放行。
    fn hearing_closed(&self, id: &str) -> bool {
        self.needs_hearing.iter().any(|existing| existing == id)
            && !self.hearing.load(Ordering::Relaxed)
    }

    /// 配置/更新/清除一个具名热键（None = 关闭该 id）。同 id 已存在时原位更新
    /// （保持声明顺序），否则追加到末尾。
    pub fn set_named_spec(&mut self, id: &str, spec: Option<HotkeySpec>) {
        self.set_named_spec_mode(id, spec, HotkeyMode::Toggle);
    }

    pub fn set_named_spec_mode(&mut self, id: &str, spec: Option<HotkeySpec>, mode: HotkeyMode) {
        self.set_named_spec_gated(id, spec, mode, KeyGate::Always);
    }

    /// 同 [`Self::set_named_spec_mode`]，带门（ADR 054：只在游戏里管用的键，门关着时原样放行）。
    pub fn set_named_spec_gated(
        &mut self,
        id: &str,
        spec: Option<HotkeySpec>,
        mode: HotkeyMode,
        gate: KeyGate,
    ) {
        // 原样再登记一遍（键、模式、门都不变）：按着的接着算按着（[`Self::kept_down`]）
        let unchanged = spec.is_some_and(|spec| {
            self.named_specs
                .iter()
                .any(|e| e.0 == id && e.1 == spec && e.2 == mode && e.3 == gate)
        });
        if unchanged
            && self.named_down.iter().any(|d| d == id)
            && !self.named_down_passive.iter().any(|d| d == id)
            && !self.needs_hearing.iter().any(|d| d == id)
            && !self.passive.iter().any(|d| d == id)
        {
            self.kept_down.retain(|(existing, ..)| existing != id);
            self.kept_down
                .push((id.to_string(), spec.unwrap(), mode, gate));
        }
        self.passive.retain(|existing| existing != id);
        self.needs_hearing.retain(|existing| existing != id);
        self.named_down.retain(|existing| existing != id);
        self.named_down_passive.retain(|existing| existing != id);
        match spec {
            Some(spec) => {
                if let Some(entry) = self
                    .named_specs
                    .iter_mut()
                    .find(|(existing, _, _, _)| existing == id)
                {
                    entry.1 = spec;
                    entry.2 = mode;
                    entry.3 = gate;
                } else {
                    self.named_specs.push((id.to_string(), spec, mode, gate));
                }
            }
            None => self
                .named_specs
                .retain(|(existing, _, _, _)| existing != id),
        }
        self.restore_held(id);
    }

    /// 配置/清除一个被动具名热键（None = 关闭该 id）：命中时产生 `NamedHotkey` 事件，
    /// 但这个键的按下、重复按下和松开都照常传给前台程序。
    pub fn set_passive_spec(&mut self, id: &str, spec: Option<HotkeySpec>) {
        self.set_passive_spec_gated(id, spec, KeyGate::Always);
    }

    /// 同 [`Self::set_passive_spec`]，带门。
    pub fn set_passive_spec_gated(&mut self, id: &str, spec: Option<HotkeySpec>, gate: KeyGate) {
        let enabled = spec.is_some();
        self.set_named_spec_gated(id, spec, HotkeyMode::Toggle, gate);
        if enabled {
            self.passive.push(id.to_string());
        }
    }

    fn is_passive(&self, id: &str) -> bool {
        self.passive.iter().any(|existing| existing == id)
    }

    /// 注销全部具名热键（含被动提示；主键与 Esc 取消不受影响）
    pub fn clear_named_specs(&mut self) {
        // 还按着的记下来：原样再登记回来时接着算按着（ADR 063）
        self.keep_held();
        self.named_specs.clear();
        self.passive.clear();
        self.needs_hearing.clear();
        self.named_down.clear();
        self.named_down_passive.clear();
        self.named_missed = None;
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.main_down = false;
            self.main_matched = false;
            self.hold_fired = false;
            self.main_passive = false;
            // 具名热键还按着的记下来（重新登记先停用再登记，ADR 063）
            self.keep_held();
            self.named_missed = None;
            self.esc_down = false;
            self.esc_matched = false;
        }
    }

    pub fn set_session_active(&mut self, active: bool) {
        self.session_active = active;
    }

    /// 捕获模式开关（热键录入）。捕获期间吞掉被录入的主键、不产生 HookEvent：
    /// 非修饰键 down 报告 `captured` 组合键；Esc down 不捕获（留给调用层当取消信号）。
    /// 捕获优先于 enabled：未注册热键时也能用（CLI/首次设置录入）。
    pub fn set_capture_active(&mut self, active: bool) {
        self.capture_active = active;
    }

    /// 修饰键状态物理同步（LL 钩子回调每个事件前调用，值为 GetAsyncKeyState）。
    /// 修饰键我们从不吞键，物理状态永远准确——以它为准可自愈一切「修饰键
    /// down 收到、up 丢失」（安全桌面 / UAC / 钩链异常）造成的修饰键卡死，
    /// 否则主键会因严格修饰键匹配失败被永久放行（0.1.6 第四步排障发现）。
    /// 只同步修饰键；主键/切换键按下态仍由事件流驱动（主键命中后被吞，
    /// 物理状态无法区分「按住未命中」与「已松开」，不能盲信）。
    pub fn sync_modifiers(&mut self, ctrl: bool, alt: bool, shift: bool) {
        self.ctrl = ctrl;
        self.alt = alt;
        self.shift = shift;
    }

    fn mods_match(&self) -> bool {
        self.ctrl == self.spec.ctrl && self.alt == self.spec.alt && self.shift == self.spec.shift
    }

    /// 输入一个按键事件，输出吞键与事件判定（钩子回调里唯一入口）
    pub fn on_key(&mut self, vk: u32, action: KeyAction) -> MatchOutcome {
        let down = action == KeyAction::Down;
        // 重新登记的空当里这个键松开了：记着的“按着”作废（不然再登记回来会把下一次按下当连发吞掉）
        if !down && !self.kept_down.is_empty() {
            self.kept_down.retain(|(_, spec, _, _)| spec.vk != vk);
        }

        // 捕获结果会在主键 down 时立即回传，调用方可能在物理 keyup 前关闭捕获。
        // 对这一个主键持续吞到 keyup，不能让 Tab/Space 等尾事件落进 WebView。
        if self.capture_swallow_vk == Some(vk) {
            if !down {
                self.capture_swallow_vk = None;
            }
            return MatchOutcome {
                swallow: true,
                event: None,
                captured: None,
            };
        }

        // 修饰键：只跟踪状态，永不吞键（吞 Ctrl/Alt/Shift 会破坏游戏操作）
        match vk {
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT => {
                self.shift = down;
                return PASS;
            }
            VK_CONTROL | VK_LCONTROL | VK_RCONTROL => {
                self.ctrl = down;
                return PASS;
            }
            VK_MENU | VK_LMENU | VK_RMENU => {
                self.alt = down;
                return PASS;
            }
            _ => {}
        }

        // 捕获模式：录入热键组合（设置页「点击录入」/ CLI --capture）。
        // 吞掉被录入的主键、不产生 HookEvent；Esc down 不捕获（调用层据此发取消信号）。
        if self.capture_active {
            if down && vk != VK_ESCAPE {
                self.capture_swallow_vk = Some(vk);
                return MatchOutcome {
                    swallow: true,
                    event: None,
                    captured: Some(HotkeySpec {
                        vk,
                        ctrl: self.ctrl,
                        alt: self.alt,
                        shift: self.shift,
                    }),
                };
            }
            return PASS;
        }

        // 具名辅助热键：先于 enabled 判定。它们由独立设置项驱动，其中应用级热键
        // （如「启动 / 停止 Kotone」）必须在主热键未注册时（runtime 未运行）也能用，
        // 因此不受 `enabled`（主键使能）约束；未命中时落回主键分支。
        // 声明顺序即优先级；不同具名键也可同 vk 不同修饰键，先声明者先匹配。
        //
        // 一次物理按下只按按下那一刻的修饰键算（和主键位一样）：按住不放时先松开 / 换了修饰键，
        // 后面的重复按下仍归按下时命中的那一个（吞、不再触发），没命中的仍算没命中（放行、不触发），
        // 不会换成同一个键的另一个热键；按住的热键照样等这个键松开才算松开。
        // 最前面是哪个游戏：只读一个原子量（钩子回调里不做别的，ADR 054）
        let foreground = self.foreground.load(Ordering::Relaxed);
        if down {
            if let Some((id, _, _, _)) = self
                .named_specs
                .iter()
                .find(|(id, ns, _, _)| ns.vk == vk && self.named_down.iter().any(|d| d == id))
            {
                // 已命中按住的重复 down：吞（这一次按下放行的照样放行）但不重复触发
                return MatchOutcome {
                    swallow: !self.named_down_passive.iter().any(|d| d == id),
                    event: None,
                    captured: None,
                };
            }
            if self.named_missed == Some(vk) {
                return PASS; // 没命中的那次按下还按着：重复按下照样放行，报过的诊断不再报
            }
        }
        let main_held = self.enabled && self.main_down && vk == self.spec.vk;
        let mut missed: Option<String> = None;
        for i in 0..self.named_specs.len() {
            if main_held {
                break; // 这个键正作为主键按着：重复按下和松开都归主键分支
            }
            let (id, ns, mode, gate) = &self.named_specs[i];
            if vk != ns.vk {
                continue;
            }
            // 门关着（只在游戏里管用、现在不在游戏里）：这个键像没登记——不吞、不触发、不算没命中。
            // 按下时开着的那一次，松开照样归它（上面的 named_down 和下面的松开分支）
            if down && !gate.open(foreground) {
                continue;
            }
            // 被动提示键、“听”没就绪时要听的键：事件照发，键照常传给游戏。
            let swallow = !self.is_passive(id);
            if down {
                let matched = self.ctrl == ns.ctrl && self.alt == ns.alt && self.shift == ns.shift;
                if matched {
                    let id = id.clone();
                    let mode = *mode;
                    let pass = !swallow || self.hearing_closed(&id);
                    if pass {
                        self.named_down_passive.push(id.clone());
                    }
                    self.named_down.push(id.clone());
                    return MatchOutcome {
                        swallow: !pass,
                        event: Some(match mode {
                            HotkeyMode::Toggle => HookEvent::NamedHotkey { id },
                            HotkeyMode::Hold => HookEvent::NamedHold { id, pressed: true },
                        }),
                        captured: None,
                    };
                }
                // 未命中：落到后续具名键 / 主键分支（同 vk 不同修饰键场景）；都没人要时报诊断（被动提示键不算）
                if missed.is_none() && swallow {
                    missed = Some(id.clone());
                }
            } else if self.named_down.iter().any(|existing| existing == id) {
                let id = id.clone();
                let mode = *mode;
                self.named_down.retain(|existing| *existing != id);
                let passed = self.named_down_passive.contains(&id);
                self.named_down_passive.retain(|existing| *existing != id);
                return MatchOutcome {
                    swallow: !passed,
                    event: (mode == HotkeyMode::Hold)
                        .then_some(HookEvent::NamedHold { id, pressed: false }),
                    captured: None,
                };
            }
            // 非本键按下的 up：落到后续具名键 / 主键分支
        }
        if !down && self.named_missed == Some(vk) {
            self.named_missed = None;
            return PASS;
        }

        // 具名热键的键按下了、修饰键对不上，主键也不是它（主键自己报 MainKeyMissed）、也不是 Esc：
        // 键照常放行；按着修饰键时报诊断（不带修饰键按是平常打字 / 放技能，不记，免得刷满诊断记录）
        if let Some(id) = missed {
            let main_owns = self.enabled && vk == self.spec.vk;
            if !main_owns && vk != VK_ESCAPE {
                self.named_missed = Some(vk);
                if !(self.ctrl || self.alt || self.shift) {
                    return PASS;
                }
                return MatchOutcome {
                    swallow: false,
                    event: Some(HookEvent::NamedKeyMissed {
                        id,
                        ctrl: self.ctrl,
                        alt: self.alt,
                        shift: self.shift,
                    }),
                    captured: None,
                };
            }
        }

        // 主键（enabled=false = 未注册主热键：全部放行，仅上面的具名热键和会话中的 Esc 取消仍然生效——
        // 语音输入插件关着时没有主键，她的会话照样能 Esc 取消，ADR 038）
        if !self.enabled && vk != VK_ESCAPE {
            return PASS;
        }
        if self.enabled && vk == self.spec.vk {
            // 主键的门关着（说话的第一个键只在游戏里管用）：原样放行，也不报诊断
            if down && !self.main_down && !self.main_gate.open(foreground) {
                return PASS;
            }
            return if down {
                if self.main_down {
                    // 按住不放的重复 down：命中过则继续吞（防游戏收到连发），不产生事件
                    MatchOutcome {
                        swallow: self.main_matched,
                        event: None,
                        captured: None,
                    }
                } else {
                    self.main_down = true;
                    let matched = self.mods_match();
                    // 主键要“听”、“听”没就绪（ADR 056）：事件照发，这一次按下（连同重复按下、松开）放行
                    let pass = self.main_needs_hearing && !self.hearing.load(Ordering::Relaxed);
                    self.main_matched = matched && !pass;
                    self.main_passive = matched && pass;
                    if matched {
                        let event = match self.mode {
                            HotkeyMode::Hold => {
                                self.hold_fired = true;
                                HookEvent::HoldPressed
                            }
                            HotkeyMode::Toggle => HookEvent::Toggle,
                        };
                        MatchOutcome {
                            swallow: !pass,
                            event: Some(event),
                            captured: None,
                        }
                    } else {
                        // 严格修饰键匹配失败：不吞键、不触发业务，但上报诊断事件。
                        // 钩子存活但主键被放行（webview 收到 DOM keydown）的唯一
                        // 解释就是修饰键状态卡住，日志据此与「钩子被静默摘除」区分
                        MatchOutcome {
                            swallow: false,
                            event: Some(HookEvent::MainKeyMissed {
                                ctrl: self.ctrl,
                                alt: self.alt,
                                shift: self.shift,
                            }),
                            captured: None,
                        }
                    }
                }
            } else {
                if !self.main_down {
                    return PASS; // 游离 up（如禁用时按下的）
                }
                self.main_down = false;
                let swallow = self.main_matched;
                self.main_matched = false;
                let passed = std::mem::take(&mut self.main_passive);
                if self.mode == HotkeyMode::Hold && self.hold_fired {
                    // hold 已触发：无论修饰键当前状态如何都必须补释放事件并吞键（按下时放行的照样放行）
                    self.hold_fired = false;
                    MatchOutcome {
                        swallow: !passed,
                        event: Some(HookEvent::HoldReleased),
                        captured: None,
                    }
                } else {
                    MatchOutcome {
                        swallow,
                        event: None,
                        captured: None,
                    }
                }
            };
        }

        // Esc 取消（会话激活时；主键本身是 Esc 时上面的分支已接管）
        if vk == VK_ESCAPE {
            return if down {
                if self.esc_down {
                    MatchOutcome {
                        swallow: self.esc_matched,
                        event: None,
                        captured: None,
                    }
                } else {
                    self.esc_down = true;
                    let matched = self.session_active;
                    self.esc_matched = matched;
                    if matched {
                        MatchOutcome {
                            swallow: true,
                            event: Some(HookEvent::Cancel),
                            captured: None,
                        }
                    } else {
                        PASS
                    }
                }
            } else {
                if !self.esc_down {
                    return PASS;
                }
                self.esc_down = false;
                let swallow = self.esc_matched;
                self.esc_matched = false;
                MatchOutcome {
                    swallow,
                    event: None,
                    captured: None,
                }
            };
        }

        PASS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 具名热键的测试 id：钩子对 id 是开放的（宿主自己定），这几个是原来语音输入的几个热键用的 id，测试只看匹配。
    const HK_CHANNEL_CYCLE: &str = "channel-cycle";
    const HK_RESEND_LAST: &str = "resend-last";

    // ---------- 键名解析 ----------

    #[test]
    fn parse_function_key() {
        let s = parse_hotkey("F8").unwrap();
        assert_eq!(
            s,
            HotkeySpec {
                vk: 0x77,
                ctrl: false,
                alt: false,
                shift: false
            }
        );
        assert_eq!(parse_hotkey("f1").unwrap().vk, VK_F1);
        assert_eq!(parse_hotkey("F12").unwrap().vk, VK_F1 + 11);
        assert_eq!(parse_hotkey("F24").unwrap().vk, VK_F1 + 23);
        assert!(parse_hotkey("F25").is_none());
        assert!(parse_hotkey("F0").is_none());
    }

    #[test]
    fn backquote_is_the_call_key() {
        for name in ["Backquote", "`", "~", "backquote"] {
            assert_eq!(parse_hotkey(name).unwrap().vk, VK_OEM_3, "{name}");
        }
        assert_eq!(vk_name(VK_OEM_3), "Backquote");
    }

    #[test]
    fn parse_letter_and_digit() {
        assert_eq!(parse_hotkey("V").unwrap().vk, u32::from(b'V'));
        assert_eq!(parse_hotkey("v").unwrap().vk, u32::from(b'V'));
        assert_eq!(parse_hotkey("7").unwrap().vk, u32::from(b'7'));
    }

    #[test]
    fn parse_modifier_combos() {
        let s = parse_hotkey("Alt+V").unwrap();
        assert!(s.alt && !s.ctrl && !s.shift && s.vk == u32::from(b'V'));

        let s = parse_hotkey("ctrl + shift + f7").unwrap();
        assert!(s.ctrl && s.shift && !s.alt && s.vk == VK_F1 + 6);

        // 修饰键顺序无关、重复无害
        let s = parse_hotkey("Shift+Ctrl+F7").unwrap();
        assert!(s.ctrl && s.shift);
        let s = parse_hotkey("Ctrl+Ctrl+F7").unwrap();
        assert!(s.ctrl);
    }

    #[test]
    fn parse_named_keys() {
        assert_eq!(parse_hotkey("Escape").unwrap().vk, VK_ESCAPE);
        assert_eq!(parse_hotkey("esc").unwrap().vk, VK_ESCAPE);
        assert_eq!(parse_hotkey("Space").unwrap().vk, VK_SPACE);
        assert_eq!(parse_hotkey("Enter").unwrap().vk, VK_RETURN);
        assert_eq!(parse_hotkey("Tab").unwrap().vk, VK_TAB);
    }

    #[test]
    fn parse_mouse_side_buttons_and_aliases() {
        let mouse4 = parse_hotkey("Mouse4").unwrap();
        assert_eq!(mouse4.vk, VK_XBUTTON1);
        assert!(mouse4.is_mouse_button());
        assert_eq!(mouse4.combo_name(), "Mouse4");

        let mouse5 = parse_hotkey("Ctrl+XButton2").unwrap();
        assert_eq!(mouse5.vk, VK_XBUTTON2);
        assert!(mouse5.ctrl && mouse5.is_mouse_button());
        assert_eq!(mouse5.combo_name(), "Ctrl+Mouse5");
        assert_eq!(parse_hotkey("xbutton1"), parse_hotkey("mouse4"));
        assert!(combos_conflict("Alt+XButton2", "Alt+Mouse5"));
    }

    #[test]
    fn parse_rejects_invalid() {
        assert!(parse_hotkey("").is_none());
        assert!(parse_hotkey("NotAKey").is_none());
        assert!(parse_hotkey("Alt").is_none(), "修饰键不能单独作主键");
        assert!(parse_hotkey("Ctrl+Shift").is_none());
        assert!(parse_hotkey("Win+F8").is_none(), "不支持的修饰键名");
        assert!(parse_hotkey("Alt+NotAKey").is_none());
    }

    // ---------- 匹配状态机 ----------

    fn matcher(key: &str, mode: HotkeyMode) -> HookMatcher {
        HookMatcher::new(parse_hotkey(key).unwrap(), mode)
    }

    fn down(m: &mut HookMatcher, vk: u32) -> MatchOutcome {
        m.on_key(vk, KeyAction::Down)
    }
    fn up(m: &mut HookMatcher, vk: u32) -> MatchOutcome {
        m.on_key(vk, KeyAction::Up)
    }

    #[test]
    fn toggle_plain_key_fires_once_and_swallows() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        let r = down(&mut m, 0x77);
        assert_eq!(r.event, Some(HookEvent::Toggle));
        assert!(r.swallow);
        // 按住不放的重复 down：吞但不重复发事件
        let r = down(&mut m, 0x77);
        assert_eq!(r.event, None);
        assert!(r.swallow);
        // up：吞（对应被吞的 down），无事件
        let r = up(&mut m, 0x77);
        assert_eq!(r.event, None);
        assert!(r.swallow);
        // 松开后再按：再次触发
        let r = down(&mut m, 0x77);
        assert_eq!(r.event, Some(HookEvent::Toggle));
    }

    #[test]
    fn modifier_must_match_strictly() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        // 配置无修饰键：Ctrl+F8 不命中、不吞；上报 MainKeyMissed 诊断事件
        down(&mut m, VK_LCONTROL);
        let r = down(&mut m, 0x77);
        assert!(!r.swallow);
        assert_eq!(
            r.event,
            Some(HookEvent::MainKeyMissed {
                ctrl: true,
                alt: false,
                shift: false
            })
        );
        up(&mut m, 0x77);
        up(&mut m, VK_LCONTROL);

        // 配置 Alt+V：先按 Alt 再按 V 才命中；未按 Alt 不命中、不吞 + 诊断事件
        let mut m = matcher("Alt+V", HotkeyMode::Toggle);
        let r = down(&mut m, u32::from(b'V'));
        assert!(!r.swallow, "未按 Alt 时不命中");
        assert_eq!(
            r.event,
            Some(HookEvent::MainKeyMissed {
                ctrl: false,
                alt: false,
                shift: false
            })
        );
        up(&mut m, u32::from(b'V'));
        down(&mut m, VK_LMENU);
        let r = down(&mut m, u32::from(b'V'));
        assert_eq!(r.event, Some(HookEvent::Toggle));
        assert!(r.swallow);
        // Alt 本身永不吞（放行给系统/游戏）
        let r = up(&mut m, VK_LMENU);
        assert_eq!(r, PASS);
    }

    #[test]
    fn hold_mode_press_release_pair() {
        let mut m = matcher("F8", HotkeyMode::Hold);
        assert_eq!(down(&mut m, 0x77).event, Some(HookEvent::HoldPressed));
        // 重复 down 不产生第二个 pressed
        assert_eq!(down(&mut m, 0x77).event, None);
        assert_eq!(up(&mut m, 0x77).event, Some(HookEvent::HoldReleased));
        // 第二轮
        assert_eq!(down(&mut m, 0x77).event, Some(HookEvent::HoldPressed));
        assert_eq!(up(&mut m, 0x77).event, Some(HookEvent::HoldReleased));
    }

    #[test]
    fn mouse_side_button_supports_toggle_and_hold() {
        let mut toggle = matcher("Mouse4", HotkeyMode::Toggle);
        let down_result = down(&mut toggle, VK_XBUTTON1);
        assert!(down_result.swallow);
        assert_eq!(down_result.event, Some(HookEvent::Toggle));
        assert!(up(&mut toggle, VK_XBUTTON1).swallow);

        let mut hold = matcher("Mouse5", HotkeyMode::Hold);
        assert_eq!(
            down(&mut hold, VK_XBUTTON2).event,
            Some(HookEvent::HoldPressed)
        );
        assert_eq!(
            up(&mut hold, VK_XBUTTON2).event,
            Some(HookEvent::HoldReleased)
        );
    }

    #[test]
    fn hold_survives_modifier_released_mid_hold() {
        // Alt+V hold：按住 Alt → 按 V（开始）→ 松开 Alt → 松开 V（仍必须结束会话）
        let mut m = matcher("Alt+V", HotkeyMode::Hold);
        down(&mut m, VK_LMENU);
        assert_eq!(
            down(&mut m, u32::from(b'V')).event,
            Some(HookEvent::HoldPressed)
        );
        up(&mut m, VK_LMENU); // Alt 中途松开
        let r = up(&mut m, u32::from(b'V'));
        assert_eq!(
            r.event,
            Some(HookEvent::HoldReleased),
            "hold 已开始就必须补释放"
        );
        assert!(r.swallow);
    }

    #[test]
    fn esc_cancel_only_when_session_active() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        // 会话未激活：Esc 放行、无事件
        assert_eq!(down(&mut m, VK_ESCAPE), PASS);
        up(&mut m, VK_ESCAPE);

        m.set_session_active(true);
        let r = down(&mut m, VK_ESCAPE);
        assert_eq!(r.event, Some(HookEvent::Cancel));
        assert!(r.swallow, "会话期间吞 Esc，避免触发游戏内菜单");
        // 重复 down 不重复 Cancel
        assert_eq!(down(&mut m, VK_ESCAPE).event, None);
        // up 同样吞掉
        assert!(up(&mut m, VK_ESCAPE).swallow);

        // 会话结束：Esc 恢复放行
        m.set_session_active(false);
        assert_eq!(down(&mut m, VK_ESCAPE), PASS);
    }

    #[test]
    fn disabled_matcher_passes_everything() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_enabled(false);
        assert_eq!(down(&mut m, 0x77), PASS);
        m.set_enabled(true);
        // 重新启用后可正常触发（按下态已重置）
        assert_eq!(down(&mut m, 0x77).event, Some(HookEvent::Toggle));
    }

    /// 没有主键（语音输入插件关着，ADR 038）：主键停用、全部放行，但她的会话照样能 Esc 取消。
    #[test]
    fn disabled_main_key_still_cancels_an_active_session_with_esc() {
        let mut m = matcher("F24", HotkeyMode::Toggle);
        m.set_enabled(false);
        assert_eq!(down(&mut m, 0x87), PASS, "占位主键不参与匹配");
        assert_eq!(down(&mut m, VK_ESCAPE), PASS, "没有会话：Esc 放行");
        assert!(!up(&mut m, VK_ESCAPE).swallow);
        m.set_session_active(true);
        let r = down(&mut m, VK_ESCAPE);
        assert_eq!(r.event, Some(HookEvent::Cancel));
        assert!(r.swallow);
        assert!(up(&mut m, VK_ESCAPE).swallow);
        m.set_session_active(false);
        assert_eq!(down(&mut m, VK_ESCAPE), PASS);
    }

    #[test]
    fn unmatched_keys_pass_through() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        assert_eq!(down(&mut m, u32::from(b'A')), PASS);
        assert_eq!(down(&mut m, VK_RETURN), PASS);
        assert_eq!(up(&mut m, VK_SPACE), PASS);
    }

    // ---------- 捕获模式（热键录入） ----------

    #[test]
    fn combo_name_roundtrip() {
        for s in [
            "F7",
            "F24",
            "Alt+V",
            "Ctrl+Shift+F7",
            "Ctrl+Alt+Shift+A",
            "Space",
            "Up",
            "PrintScreen",
        ] {
            let spec = parse_hotkey(s).unwrap();
            assert_eq!(
                parse_hotkey(&spec.combo_name()).unwrap(),
                spec,
                "roundtrip: {s}"
            );
        }
        // 未知 VK 码兜底 VK0x..（不可 parse 但不丢信息）
        assert_eq!(
            HotkeySpec {
                vk: 0xFF,
                ctrl: false,
                alt: false,
                shift: false
            }
            .combo_name(),
            "VK0xFF"
        );
    }

    #[test]
    fn capture_reports_combo_with_modifiers() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_capture_active(true);
        // 修饰键照常跟踪、不吞
        assert_eq!(down(&mut m, VK_LCONTROL), PASS);
        assert_eq!(down(&mut m, VK_LMENU), PASS);
        let r = down(&mut m, u32::from(b'V'));
        assert_eq!(
            r.captured,
            Some(HotkeySpec {
                vk: u32::from(b'V'),
                ctrl: true,
                alt: true,
                shift: false,
            })
        );
        assert_eq!(r.captured.unwrap().combo_name(), "Ctrl+Alt+V");
        // 松开修饰键后再按：组合态更新
        up(&mut m, VK_LCONTROL);
        up(&mut m, VK_LMENU);
        let r = down(&mut m, 0x77);
        assert_eq!(r.captured.unwrap().combo_name(), "F8");
    }

    #[test]
    fn capture_esc_is_not_captured() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_capture_active(true);
        // Esc down 不捕获（调用层当取消信号）、不吞键
        let r = down(&mut m, VK_ESCAPE);
        assert_eq!(r, PASS);
        assert_eq!(r.captured, None);
    }

    #[test]
    fn capture_swallows_main_key_and_fires_no_events() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_capture_active(true);
        m.set_session_active(true);
        // 即使按下已注册的主键：报告 captured 而非 HookEvent，并吞键
        let r = down(&mut m, 0x77);
        assert!(r.swallow);
        assert_eq!(r.event, None);
        assert!(r.captured.is_some());
        // 捕获层通常会在 down 后立即结束；对应的重复 down / up 仍必须吞掉。
        m.set_capture_active(false);
        assert!(down(&mut m, 0x77).swallow);
        let r = up(&mut m, 0x77);
        assert!(r.swallow);
        assert_eq!(r.event, None);
        // Esc 在捕获期也不发 Cancel（录入优先于会话取消）
        m.set_capture_active(true);
        assert_eq!(down(&mut m, VK_ESCAPE), PASS);
        // 结束捕获后恢复正常匹配
        m.set_capture_active(false);
        assert_eq!(down(&mut m, 0x77).event, Some(HookEvent::Toggle));
    }

    #[test]
    fn capture_works_when_disabled() {
        // 未注册热键（matcher disabled）时也能录入（CLI / 首次设置场景）
        let mut m = matcher("F24", HotkeyMode::Toggle);
        m.set_enabled(false);
        m.set_capture_active(true);
        let r = down(&mut m, u32::from(b'G'));
        assert_eq!(r.captured.unwrap().combo_name(), "G");
    }

    // ---------- 具名辅助热键（channel-cycle / resend-last 及其余） ----------

    #[test]
    fn named_hotkey_fires_with_strict_modifiers() {
        let mut m = matcher("CapsLock", HotkeyMode::Toggle);
        m.set_named_spec(HK_CHANNEL_CYCLE, parse_hotkey("Shift+CapsLock"));
        // 无 Shift：命中主键而非具名热键
        let r = down(&mut m, VK_CAPITAL);
        assert_eq!(r.event, Some(HookEvent::Toggle));
        assert!(r.swallow);
        up(&mut m, VK_CAPITAL);
        // Shift+CapsLock：命中具名热键，不触发录制
        down(&mut m, VK_LSHIFT);
        let r = down(&mut m, VK_CAPITAL);
        assert_eq!(
            r.event,
            Some(HookEvent::NamedHotkey {
                id: HK_CHANNEL_CYCLE.into()
            })
        );
        assert!(r.swallow);
        // 重复 down 不重复触发
        assert_eq!(down(&mut m, VK_CAPITAL).event, None);
        // up 吞键、无事件
        let r = up(&mut m, VK_CAPITAL);
        assert!(r.swallow);
        assert_eq!(r.event, None);
        up(&mut m, VK_LSHIFT);
        // Shift 本身永不吞（放行给游戏）
    }

    #[test]
    fn named_hotkey_rejects_extra_modifiers() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_named_spec(HK_CHANNEL_CYCLE, parse_hotkey("Shift+F9"));
        // Ctrl+Shift+F9：修饰键不严格相等，不命中
        down(&mut m, VK_LCONTROL);
        down(&mut m, VK_LSHIFT);
        let r = down(&mut m, VK_F1 + 8);
        // 不吞、不触发，只报诊断（ADR 040 第 4 步准备）
        assert!(!r.swallow);
        assert_eq!(
            r.event,
            Some(HookEvent::NamedKeyMissed {
                id: HK_CHANNEL_CYCLE.into(),
                ctrl: true,
                alt: false,
                shift: true
            })
        );
        up(&mut m, VK_F1 + 8);
        up(&mut m, VK_LSHIFT);
        up(&mut m, VK_LCONTROL);
    }

    #[test]
    fn named_spec_survives_main_rekey_and_clears_on_none() {
        let mut m = matcher("CapsLock", HotkeyMode::Toggle);
        m.set_named_spec(HK_CHANNEL_CYCLE, parse_hotkey("Shift+CapsLock"));
        // 主键改键不清掉具名热键
        m.set_config(parse_hotkey("F8").unwrap(), HotkeyMode::Toggle);
        down(&mut m, VK_LSHIFT);
        assert_eq!(
            down(&mut m, VK_CAPITAL).event,
            Some(HookEvent::NamedHotkey {
                id: HK_CHANNEL_CYCLE.into()
            })
        );
        up(&mut m, VK_CAPITAL);
        up(&mut m, VK_LSHIFT);
        // 清除后不再触发
        m.set_named_spec(HK_CHANNEL_CYCLE, None);
        down(&mut m, VK_LSHIFT);
        assert_eq!(down(&mut m, VK_CAPITAL), PASS);
        up(&mut m, VK_CAPITAL);
        up(&mut m, VK_LSHIFT);
    }

    #[test]
    fn named_hotkey_fires_while_main_key_disabled() {
        // 具名热键不受主键使能约束：应用级热键（启动/停止 Kotone）必须在
        // runtime 未运行、主热键未注册时依然能触发。
        let mut m = matcher("CapsLock", HotkeyMode::Toggle);
        m.set_named_spec(HK_RUNTIME_TOGGLE, parse_hotkey("Shift+CapsLock"));
        m.set_enabled(false);
        down(&mut m, VK_LSHIFT);
        let r = down(&mut m, VK_CAPITAL);
        assert_eq!(
            r.event,
            Some(HookEvent::NamedHotkey {
                id: HK_RUNTIME_TOGGLE.into()
            })
        );
        assert!(r.swallow);
        up(&mut m, VK_CAPITAL);
        up(&mut m, VK_LSHIFT);
        // 未注册的主键本身仍然放行
        assert_eq!(down(&mut m, VK_CAPITAL), PASS, "主键未注册时必须放行");
        up(&mut m, VK_CAPITAL);
    }

    #[test]
    fn combos_conflict_detects_same_spec() {
        assert!(combos_conflict("Shift+CapsLock", "shift + capslock"));
        assert!(combos_conflict("Ctrl+Shift+F7", "Shift+Ctrl+F7"));
        assert!(!combos_conflict("CapsLock", "Shift+CapsLock"));
        assert!(!combos_conflict("F8", "F9"));
        // 解析失败不视为冲突（注册路径会单独报错）
        assert!(!combos_conflict("NotAKey", "F8"));
    }

    #[test]
    fn resend_named_hotkey_fires_with_strict_modifiers() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_named_spec(HK_RESEND_LAST, parse_hotkey("Alt+F9"));
        // 无 Alt：不命中、不吞（F9 非主键 → 整体放行）
        let r = down(&mut m, VK_F1 + 8);
        assert_eq!(r, PASS);
        up(&mut m, VK_F1 + 8);
        // Alt+F9：命中重发键
        down(&mut m, VK_LMENU);
        let r = down(&mut m, VK_F1 + 8);
        assert_eq!(
            r.event,
            Some(HookEvent::NamedHotkey {
                id: HK_RESEND_LAST.into()
            })
        );
        assert!(r.swallow);
        // 重复 down 不重复触发
        assert_eq!(down(&mut m, VK_F1 + 8).event, None);
        // up 吞键、无事件
        let r = up(&mut m, VK_F1 + 8);
        assert!(r.swallow);
        assert_eq!(r.event, None);
        up(&mut m, VK_LMENU);
        // 松开后再次按：再次触发
        down(&mut m, VK_LMENU);
        assert_eq!(
            down(&mut m, VK_F1 + 8).event,
            Some(HookEvent::NamedHotkey {
                id: HK_RESEND_LAST.into()
            })
        );
        up(&mut m, VK_F1 + 8);
        up(&mut m, VK_LMENU);
    }

    #[test]
    fn resend_named_hotkey_rejects_extra_modifiers() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_named_spec(HK_RESEND_LAST, parse_hotkey("Alt+F9"));
        // Ctrl+Alt+F9：修饰键不严格相等，不命中
        down(&mut m, VK_LCONTROL);
        down(&mut m, VK_LMENU);
        let r = down(&mut m, VK_F1 + 8);
        // 不吞、不触发，只报诊断（ADR 040 第 4 步准备）
        assert!(!r.swallow);
        assert_eq!(
            r.event,
            Some(HookEvent::NamedKeyMissed {
                id: HK_RESEND_LAST.into(),
                ctrl: true,
                alt: true,
                shift: false
            })
        );
        up(&mut m, VK_F1 + 8);
        up(&mut m, VK_LMENU);
        up(&mut m, VK_LCONTROL);
    }

    #[test]
    fn two_named_same_vk_different_modifiers() {
        // 主键 CapsLock、具名 Shift+CapsLock、具名 Alt+CapsLock：三者互不干扰
        let mut m = matcher("CapsLock", HotkeyMode::Toggle);
        m.set_named_spec(HK_CHANNEL_CYCLE, parse_hotkey("Shift+CapsLock"));
        m.set_named_spec(HK_RESEND_LAST, parse_hotkey("Alt+CapsLock"));
        // 裸 CapsLock：主键
        let r = down(&mut m, VK_CAPITAL);
        assert_eq!(r.event, Some(HookEvent::Toggle));
        up(&mut m, VK_CAPITAL);
        // Shift+CapsLock：第一个具名热键
        down(&mut m, VK_LSHIFT);
        let r = down(&mut m, VK_CAPITAL);
        assert_eq!(
            r.event,
            Some(HookEvent::NamedHotkey {
                id: HK_CHANNEL_CYCLE.into()
            })
        );
        up(&mut m, VK_CAPITAL);
        up(&mut m, VK_LSHIFT);
        // Alt+CapsLock：第二个具名热键
        down(&mut m, VK_LMENU);
        let r = down(&mut m, VK_CAPITAL);
        assert_eq!(
            r.event,
            Some(HookEvent::NamedHotkey {
                id: HK_RESEND_LAST.into()
            })
        );
        up(&mut m, VK_CAPITAL);
        up(&mut m, VK_LMENU);
    }

    #[test]
    fn named_spec_survives_main_rekey_and_clears_on_none_resend() {
        let mut m = matcher("CapsLock", HotkeyMode::Toggle);
        m.set_named_spec(HK_RESEND_LAST, parse_hotkey("Alt+F9"));
        // 主键改键不清掉具名热键
        m.set_config(parse_hotkey("F8").unwrap(), HotkeyMode::Toggle);
        down(&mut m, VK_LMENU);
        assert_eq!(
            down(&mut m, VK_F1 + 8).event,
            Some(HookEvent::NamedHotkey {
                id: HK_RESEND_LAST.into()
            })
        );
        up(&mut m, VK_F1 + 8);
        up(&mut m, VK_LMENU);
        // 清除后不再触发
        m.set_named_spec(HK_RESEND_LAST, None);
        down(&mut m, VK_LMENU);
        assert_eq!(down(&mut m, VK_F1 + 8), PASS);
        up(&mut m, VK_F1 + 8);
        up(&mut m, VK_LMENU);
    }

    #[test]
    fn named_specs_clear_all_and_replace_in_place() {
        let mut m = matcher("F8", HotkeyMode::Toggle);
        m.set_named_spec(HK_CHANNEL_CYCLE, parse_hotkey("Shift+CapsLock"));
        m.set_named_spec(HK_RESEND_LAST, parse_hotkey("Alt+F9"));
        assert_eq!(m.named_specs.len(), 2);
        // 同 id 原位更新保持顺序
        m.set_named_spec(HK_CHANNEL_CYCLE, parse_hotkey("Ctrl+F6"));
        assert_eq!(m.named_specs.len(), 2);
        assert_eq!(m.named_specs[0].1, parse_hotkey("Ctrl+F6").unwrap());
        // 全部清除
        m.clear_named_specs();
        assert!(m.named_specs.is_empty());
        assert!(m.named_down.is_empty());
    }

    #[test]
    fn named_hold_preserves_release_after_modifiers_change_and_filters_repeat() {
        for combo in ["Ctrl+F9", "Ctrl+Mouse4"] {
            let mut m = matcher("F8", HotkeyMode::Toggle);
            let spec = parse_hotkey(combo).unwrap();
            m.set_named_spec_mode(HK_ASSISTANT, Some(spec), HotkeyMode::Hold);
            down(&mut m, VK_CONTROL);
            let pressed = down(&mut m, spec.vk);
            assert!(pressed.swallow);
            assert_eq!(
                pressed.event,
                Some(HookEvent::NamedHold {
                    id: HK_ASSISTANT.into(),
                    pressed: true
                })
            );
            assert_eq!(down(&mut m, spec.vk).event, None);
            up(&mut m, VK_CONTROL);
            let released = up(&mut m, spec.vk);
            assert!(released.swallow);
            assert_eq!(
                released.event,
                Some(HookEvent::NamedHold {
                    id: HK_ASSISTANT.into(),
                    pressed: false
                })
            );
            assert_eq!(up(&mut m, spec.vk), PASS);
            assert_eq!(down(&mut m, VK_F1 + 7).event, Some(HookEvent::Toggle));
        }
    }

    #[test]
    fn passive_hint_fires_but_never_swallows_and_clears_with_named_specs() {
        // 被动提示的 id 对钩子是开放的（宿主自己定）；这里用一个测试 id 盯住一个要听的热键：
        // 按下发事件，但键照常传给游戏。
        const HINT_ID: &str = "hint-test";
        let mut m = matcher("CapsLock", HotkeyMode::Hold);
        m.set_enabled(false);
        let caps = parse_hotkey("CapsLock").unwrap();
        m.set_passive_spec(HINT_ID, Some(caps));
        let pressed = down(&mut m, caps.vk);
        assert!(!pressed.swallow, "被动提示键不能吞键");
        assert_eq!(
            pressed.event,
            Some(HookEvent::NamedHotkey { id: HINT_ID.into() })
        );
        // 按住的重复按下不重复提示，也不吞
        let repeat = down(&mut m, caps.vk);
        assert!(!repeat.swallow);
        assert_eq!(repeat.event, None);
        let released = up(&mut m, caps.vk);
        assert!(!released.swallow);
        assert_eq!(released.event, None);
        // 修饰键不一致时不提示
        let f9 = parse_hotkey("Ctrl+F9").unwrap();
        m.set_passive_spec(HK_HINT_CALL, Some(f9));
        assert_eq!(down(&mut m, f9.vk), PASS);
        up(&mut m, f9.vk);
        // 普通具名键照旧吞键；改成普通具名键后不再被动
        m.set_named_spec(HK_HINT_CALL, Some(f9));
        down(&mut m, VK_CONTROL);
        assert!(down(&mut m, f9.vk).swallow);
        up(&mut m, f9.vk);
        up(&mut m, VK_CONTROL);
        // 关闭 / 清空后都不再触发
        m.set_passive_spec(HINT_ID, None);
        assert_eq!(down(&mut m, caps.vk), PASS);
        up(&mut m, caps.vk);
        m.set_passive_spec(HINT_ID, Some(caps));
        m.clear_named_specs();
        assert!(m.passive.is_empty());
        assert_eq!(down(&mut m, caps.vk), PASS);
    }

    #[test]
    fn named_mode_change_keeps_tap_actions_and_release_pairs_independent() {
        let mut m = matcher("F8", HotkeyMode::Hold);
        m.set_named_spec_mode(HK_ASSISTANT, parse_hotkey("F9"), HotkeyMode::Hold);
        m.set_named_spec(HK_CHANNEL_CYCLE, parse_hotkey("F10"));
        assert_eq!(
            down(&mut m, VK_F1 + 9).event,
            Some(HookEvent::NamedHotkey {
                id: HK_CHANNEL_CYCLE.into()
            })
        );
        assert_eq!(up(&mut m, VK_F1 + 9).event, None);
        m.set_named_spec_mode(HK_ASSISTANT, parse_hotkey("F9"), HotkeyMode::Toggle);
        assert_eq!(
            down(&mut m, VK_F1 + 8).event,
            Some(HookEvent::NamedHotkey {
                id: HK_ASSISTANT.into()
            })
        );
        assert_eq!(up(&mut m, VK_F1 + 8).event, None);
    }

    // ---------- 要“听”的键一直登记着（ADR 056） ----------

    #[test]
    fn hearing_keys_stay_registered_and_pass_through_until_hearing_is_ready() {
        static READY: AtomicBool = AtomicBool::new(false);
        READY.store(false, Ordering::SeqCst);
        // 主键（说话）按住说话、呼叫键按住、频道切换按一下：都要听
        let mut m = matcher("CapsLock", HotkeyMode::Hold).with_hearing_source(&READY);
        m.set_main_needs_hearing(true);
        let call = parse_hotkey("F9").unwrap();
        m.set_named_spec_mode(HK_ASSISTANT, Some(call), HotkeyMode::Hold);
        m.set_needs_hearing(HK_ASSISTANT, true);
        let stop = parse_hotkey("F10").unwrap();
        m.set_named_spec(HK_AUTOMATION_STOP, Some(stop));
        let caps = parse_hotkey("CapsLock").unwrap();

        // 没就绪：事件照发（宿主据此提示先加载），键照常传给游戏——按下、重复按下、松开都不吞
        let pressed = down(&mut m, caps.vk);
        assert_eq!(pressed.event, Some(HookEvent::HoldPressed));
        assert!(!pressed.swallow, "没就绪时说话键不能吞");
        assert!(!down(&mut m, caps.vk).swallow);
        let released = up(&mut m, caps.vk);
        assert_eq!(released.event, Some(HookEvent::HoldReleased));
        assert!(!released.swallow);
        let pressed = down(&mut m, call.vk);
        assert_eq!(
            pressed.event,
            Some(HookEvent::NamedHold {
                id: HK_ASSISTANT.into(),
                pressed: true
            })
        );
        assert!(!pressed.swallow, "没就绪时呼叫键不能吞");
        assert!(!down(&mut m, call.vk).swallow);
        assert!(!up(&mut m, call.vk).swallow);
        // 不用听的键（停下）一直吞
        assert!(down(&mut m, stop.vk).swallow);
        assert!(up(&mut m, stop.vk).swallow);

        // 就绪了：不用重新登记，同一套键开始吞
        READY.store(true, Ordering::SeqCst);
        let pressed = down(&mut m, caps.vk);
        assert_eq!(pressed.event, Some(HookEvent::HoldPressed));
        assert!(pressed.swallow);
        assert!(up(&mut m, caps.vk).swallow);
        assert!(down(&mut m, call.vk).swallow);
        assert!(up(&mut m, call.vk).swallow);
    }

    #[test]
    fn hearing_flip_mid_press_keeps_the_press_and_its_release_together() {
        static READY: AtomicBool = AtomicBool::new(false);
        READY.store(false, Ordering::SeqCst);
        let mut m = matcher("CapsLock", HotkeyMode::Hold).with_hearing_source(&READY);
        m.set_main_needs_hearing(true);
        let call = parse_hotkey("F9").unwrap();
        m.set_named_spec_mode(HK_ASSISTANT, Some(call), HotkeyMode::Hold);
        m.set_needs_hearing(HK_ASSISTANT, true);
        let caps = parse_hotkey("CapsLock").unwrap();
        // 按下时没就绪（放行），按着的时候加载好了：重复按下和松开照样放行（游戏收到成对的按下 / 松开）
        assert!(!down(&mut m, caps.vk).swallow);
        assert!(!down(&mut m, call.vk).swallow);
        READY.store(true, Ordering::SeqCst);
        assert!(!down(&mut m, caps.vk).swallow);
        assert!(!up(&mut m, caps.vk).swallow);
        assert!(!down(&mut m, call.vk).swallow);
        assert!(!up(&mut m, call.vk).swallow);
        // 反过来：按下时就绪（吞），按着的时候卸下了：松开照样吞
        assert!(down(&mut m, caps.vk).swallow);
        assert!(down(&mut m, call.vk).swallow);
        READY.store(false, Ordering::SeqCst);
        assert!(up(&mut m, caps.vk).swallow);
        assert!(up(&mut m, call.vk).swallow);
    }

    #[test]
    fn hearing_marks_follow_rebinding_and_clearing() {
        static READY: AtomicBool = AtomicBool::new(false);
        READY.store(false, Ordering::SeqCst);
        let mut m = matcher("CapsLock", HotkeyMode::Hold).with_hearing_source(&READY);
        let call = parse_hotkey("F9").unwrap();
        // 没登记的 id 标不上
        m.set_needs_hearing(HK_ASSISTANT, true);
        assert!(m.needs_hearing.is_empty());
        m.set_named_spec(HK_ASSISTANT, Some(call));
        m.set_needs_hearing(HK_ASSISTANT, true);
        assert!(!down(&mut m, call.vk).swallow);
        up(&mut m, call.vk);
        // 改键会清掉标记（宿主改完再标），清空具名热键也清掉
        m.set_named_spec(HK_ASSISTANT, Some(call));
        assert!(down(&mut m, call.vk).swallow);
        up(&mut m, call.vk);
        m.set_needs_hearing(HK_ASSISTANT, true);
        m.clear_named_specs();
        assert!(m.needs_hearing.is_empty());
        // 主键改键以后要重新标
        m.set_main_needs_hearing(true);
        m.set_config(parse_hotkey("CapsLock").unwrap(), HotkeyMode::Hold);
        let caps = parse_hotkey("CapsLock").unwrap();
        assert!(down(&mut m, caps.vk).swallow);
        up(&mut m, caps.vk);
    }
}

#[cfg(test)]
#[path = "hotkey_press_tests.rs"]
mod press_tests;
