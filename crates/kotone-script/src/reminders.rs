//! 提醒（ADR 067 第 1 期从 `kotone-core` 搬来）。调度已并入自动化调度器（[`crate::schedule`]，ADR 013）：提醒 = “晚一会儿开始、
//! 只说一句”的程序（ADR 045 D3，`say(args.text)` 等三段固定程序）；投递由程序里的 `say()` / `danmaku()` 负责。
//!
//! 这里只剩只读的旧 `reminders.json` 格式（首次启动时导入）、错过的宽限，以及把调度器接到旧助手的端口上
//! （[`kotone_core::assistant::ReminderScheduler`]）。AI 提出的提醒意图（[`kotone_core::assistant::ReminderIntent`]）和界面沿用的
//! 提醒视图（[`kotone_core::assistant::Reminder`]）留在 `kotone-core`：它们是旧助手端口的进出参数，地基·听（`kotone-stt`）用它们，
//! 不依赖自动化这一块。回答方式（语音 / 弹幕）是地基输出的 [`kotone_core::output::DeliveryKind`]。

use kotone_core::assistant::{Reminder, ReminderIntent, ReminderScheduler};

use crate::schedule::AutomationScheduler;

pub const MISSED_GRACE_MS: u64 = 120_000;

/// 旧版（0.1.x）`reminders.json`：只读，首次启动时导入未到期的提醒；文件本身不改。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacyReminderStore {
    pub version: u32,
    pub reminders: Vec<Reminder>,
}

/// 旧助手（地基·听里的那一路）记下的提醒由自动化调度器安排（外壳把它交给听的编排器）。
impl ReminderScheduler for AutomationScheduler {
    fn schedule_batch(
        &self,
        conversation: &str,
        received_at_ms: u64,
        intents: &[ReminderIntent],
    ) -> Result<Vec<Reminder>, String> {
        AutomationScheduler::schedule_batch(self, conversation, received_at_ms, intents)
    }
}
