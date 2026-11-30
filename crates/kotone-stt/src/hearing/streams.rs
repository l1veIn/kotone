//! “听”直接画到界面上的流（ADR 057 第 3 期）：录音状态、边说边出字、音量、判停、流程记录。它们不是“发生了一件事”，
//! **不走事件总线**，走“听”自己的界面通道 `kotone://hearing/*`（锚点：流式内容由地基直接画，不经过脚本）。
//! 编排器经 [`super::orchestrator::Emitter`] 发这些名字；外壳的出口（`foundation/bus.rs` 的 `HearingEmitter`）转给
//! 界面，流程记录（[`PROCESS`]）改发总线上的 `kotone.process`，由流程日志订阅。

/// 录音会话的状态：`{state, payload, caseId}`。
pub const STATE: &str = "kotone://hearing/state";
/// 边说边出字：`{text}`。
pub const PARTIAL: &str = "kotone://hearing/partial";
/// 录音音量（RMS，~50ms 一条）：`{rms}`。
pub const LEVEL: &str = "kotone://hearing/level";
/// 静音检测：一直没说话。
pub const VAD_NO_SPEECH: &str = "kotone://hearing/vad-no-speech";
/// 静音检测：说完了，判停。
pub const VAD_STOP: &str = "kotone://hearing/vad-stop";
/// 本地诊断的流程记录：`{caseId, activity, data}`（外壳改发总线上的 `kotone.process`，不给界面）。
pub const PROCESS: &str = "kotone://hearing/process";
/// 旧助手（提醒）这一轮的结果：`{sessionId, text, message, reminders}`。
pub const ASSISTANT: &str = "kotone://hearing/assistant";

/// 全部（测试和出口核对用）。
pub const ALL: [&str; 7] = [
    STATE,
    PARTIAL,
    LEVEL,
    VAD_NO_SPEECH,
    VAD_STOP,
    PROCESS,
    ASSISTANT,
];
