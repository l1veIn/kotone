//! 会话生命周期交互策略（ADR-006）：BeginTrigger × EndTrigger × PostFinalize
//! 正交组装。她的会话照预设开始（唤醒、呼叫键的说一句就走是 one-shot，呼叫键的录音笔 / 按住说话照录音笔，
//! 见编排器的 `begin_admitted_with`）。原来从语音输入的设置（`interactionMode`、`hotkey.mode`、`autoSend`）
//! 推导策略的那一段跟着语音输入删了（ADR 056 第 2 期）。
//!
//! - B3（VAD 静音判停）由 ADR-007 接入：one-shot / solo 预设生效，VAD 帧判定与
//!   判停状态机见 `crate::hearing::vad`；
//! - solo（独奏模式）= one-shot 触发三元组 + continuous 连续标志。

// 预设是设置里的东西，留在 core（ADR 056）；这里接着用原来的名字。
pub use kotone_core::hotkey_options::InteractionMode;

/// 开始触发（ADR-006 决策点 1）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeginTrigger {
    /// A1：热键按住开始
    HotkeyHold,
    /// A2：热键点按开始
    HotkeyToggle,
    // A3：VAD 检测语音（Phase 3 全时免按，本期不做）
}

/// 结束触发（ADR-006 决策点 2；Esc 取消恒在，不在枚举内）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndTrigger {
    /// B1：松开热键结束
    HotkeyRelease,
    /// B2：再按一次热键结束
    HotkeyPress,
    /// B3：VAD 静音判停（ADR-007；热键按下强制结束恒在兜底）
    VadSilence,
}

/// 转写完成后的处置（ADR-006 决策点 3）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostFinalize {
    /// C1：直接发送
    SendDirect,
    /// C2：预览确认（单键语义：Preview 态触发键 = 确认发送）
    PreviewConfirm,
}

/// 组装后的交互策略：orchestrator 的热键路由只读这个结构
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InteractionPolicy {
    pub begin: BeginTrigger,
    pub end: EndTrigger,
    pub post: PostFinalize,
    /// 连续模式（solo）：发送完成不停机，自动开下一段回到 Listening；
    ///  Listening 态点按热键 = 停止会话（不发送在途段）
    pub continuous: bool,
}

impl InteractionPolicy {
    /// 预设策略
    pub fn from_preset(mode: InteractionMode) -> Self {
        match mode {
            InteractionMode::PushToTalk => Self {
                begin: BeginTrigger::HotkeyHold,
                end: EndTrigger::HotkeyRelease,
                post: PostFinalize::SendDirect,
                continuous: false,
            },
            InteractionMode::Dictation => Self {
                begin: BeginTrigger::HotkeyToggle,
                end: EndTrigger::HotkeyPress,
                post: PostFinalize::PreviewConfirm,
                continuous: false,
            },
            InteractionMode::OneShot => Self {
                begin: BeginTrigger::HotkeyToggle,
                end: EndTrigger::VadSilence,
                post: PostFinalize::SendDirect,
                continuous: false,
            },
            InteractionMode::Solo => Self {
                begin: BeginTrigger::HotkeyToggle,
                end: EndTrigger::VadSilence,
                post: PostFinalize::SendDirect,
                continuous: true,
            },
        }
    }

    /// 当前策略命中的预设（混合组合为 None，设置页可显示「自定义」）
    pub fn preset(&self) -> Option<InteractionMode> {
        if *self == Self::from_preset(InteractionMode::PushToTalk) {
            Some(InteractionMode::PushToTalk)
        } else if *self == Self::from_preset(InteractionMode::Dictation) {
            Some(InteractionMode::Dictation)
        } else if *self == Self::from_preset(InteractionMode::Solo) {
            // solo 与 one-shot 触发三元组相同，靠 continuous 区分（先判 solo）
            Some(InteractionMode::Solo)
        } else if *self == Self::from_preset(InteractionMode::OneShot) {
            Some(InteractionMode::OneShot)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_preset_is_a2_b3_c1() {
        let p = InteractionPolicy::from_preset(InteractionMode::OneShot);
        assert_eq!(p.begin, BeginTrigger::HotkeyToggle);
        assert_eq!(p.end, EndTrigger::VadSilence);
        assert_eq!(p.post, PostFinalize::SendDirect);
        assert!(!p.continuous);
        assert_eq!(p.preset(), Some(InteractionMode::OneShot));
    }

    #[test]
    fn solo_preset_is_one_shot_plus_continuous() {
        let p = InteractionPolicy::from_preset(InteractionMode::Solo);
        // 触发三元组与 one-shot 相同（A2+B3+C1），唯一区别 continuous=true
        assert_eq!(p.begin, BeginTrigger::HotkeyToggle);
        assert_eq!(p.end, EndTrigger::VadSilence);
        assert_eq!(p.post, PostFinalize::SendDirect);
        assert!(p.continuous);
        // preset() 靠 continuous 区分 solo / one-shot，不串档
        assert_eq!(p.preset(), Some(InteractionMode::Solo));
        assert_eq!(
            InteractionPolicy::from_preset(InteractionMode::OneShot).preset(),
            Some(InteractionMode::OneShot)
        );
    }

    #[test]
    fn assistant_interaction_modes_are_never_continuous() {
        // 原来在 core 的 assistant 测试里（legacy_assistant_solo_becomes_push_to_talk）：她的交互方式都不连续
        for mode in [
            kotone_core::assistant::AssistantInteractionMode::PushToTalk,
            kotone_core::assistant::AssistantInteractionMode::Dictation,
            kotone_core::assistant::AssistantInteractionMode::OneShot,
        ] {
            assert!(!InteractionPolicy::from_preset(mode.into()).continuous);
        }
    }
}
