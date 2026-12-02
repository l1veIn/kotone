//! 地基的输出（ADR 061）：桌面那一半。纯逻辑在 `kotone_core::output`。
//!
//! - [`speech`]：全 Kotone 唯一的说话队列（伙伴、自动化、插件、推送、外部 Agent 的话都排它）；
//! - 弹幕：唯一的弹幕位置（不排说话队列，一条飘完再下一条）在覆盖层（[`crate::foundation::overlay::danmaku`]，ADR 074
//!   并进去的）；这里的投递照样用它；
//! - [`deliver`]：把一段话说出来 / 显示成弹幕（以前 `companion/assistant.rs` 里的投递、插件的话、推送的语音、
//!   唤醒应答、试听）；回答方式、弹幕的样子照输出的设置 `output.*`（ADR 061 第 5 期）；
//! - [`voice`]：用谁的声音念（选语音引擎、各引擎的扬声器、拼合成请求——声音用当前会话的角色的，
//!   [`crate::foundation::session`]；ADR 061 第 5 期从 `companion/assistant.rs` 挪过来）；
//! - [`ask_player`]：问玩家（ADR 061 的输出 `ask_player`：卡片上的按钮，或者通话里说出来）；
//! - 入口和方法（ADR 061 第 4 期）：[`methods`] 是三个入口共用的方法登记；[`game_chat_read`] 是入口 `game_chat.read`
//!   （以前伙伴的 `companion.read_chat`）；[`game_voice`] 是入口 `game_voice.say`。`game_chat.send` 的入口在
//!   `foundation/game_chat.rs`（纯逻辑在 `kotone_core::output::game_chat`）。
//!
//! 卡片（`card`）落进当前会话，会话归伙伴：在 `companion::agent::post_card`。
//!
//! 这里不碰伙伴（不 `use crate::companion`，[`tests::output_does_not_reach_into_the_companion`]）：当前会话的角色由外壳登记进
//! 当前会话（[`crate::foundation::session`]），“她刚念过的一句”（通话里认回声用）由外壳在启动时登记进来（[`init`]）。

pub mod ask_player;
pub mod deliver;
pub mod game_chat_read;
pub mod game_voice;
pub mod methods;
pub mod speech;
pub mod voice;

use std::sync::Arc;

use kotone_core::output::settings::SpeechSettings;
use kotone_core::output::SharedOutputs;
use tauri::{AppHandle, Manager};

use crate::foundation::overlay::danmaku;
use speech::SpeechRuntime;

/// 输出的状态（全进程一份）。
pub struct Output {
    pub speech: Arc<SpeechRuntime>,
    /// 最近的输出（ADR 073 `output.recent` 的底座）：地基只有这一份，说话队列往里写；弹幕、一行字、卡片第 2 期接进来。
    pub outputs: SharedOutputs,
    /// 各语音引擎的扬声器。
    pub speakers: voice::Speakers,
    /// 她刚念过（或马上要念）的一句：通话里认回声用（外壳登记）。
    spoken: fn(&str),
}

/// 建好输出。`spoken` 是外壳给的“她刚念过一句”（通话里认回声用）；`speech` 是设置里说话队列的参数（`output.speech`，
/// 配置目录 `kotone.output.speech.*`，ADR 073）。
pub fn init(spoken: fn(&str), speech: SpeechSettings) -> Output {
    let outputs = SharedOutputs::default();
    Output {
        speech: SpeechRuntime::with_outputs(speech.queue_config(), outputs.clone()),
        outputs,
        speakers: voice::Speakers::new(),
        spoken,
    }
}

/// 设置要存了（ADR 073：`kotone.output.speech.*` 改了马上生效）：说话队列的参数变了就换进去，下一句起照新的排。在存设置的
/// 事务里调（`settings_cmd::apply_update` 的 apply / rollback，和热键一样）：几处同时存时，队列换的顺序和存的顺序一样，
/// 最后用的就是存下来的那份。
pub fn settings_changed(app: &AppHandle, old: &SpeechSettings, new: &SpeechSettings) {
    if let Some(speech) = speech_runtime(app) {
        swap_speech(&speech, old, new);
    }
}

/// [`settings_changed`] 换队列参数的那一步（测试直接对着一个队列调）。
pub(crate) fn swap_speech(speech: &SpeechRuntime, old: &SpeechSettings, new: &SpeechSettings) {
    if old != new {
        speech.set_config(new.queue_config());
    }
}

/// 说话队列（还没建好时 None）。
pub fn speech_runtime(app: &AppHandle) -> Option<Arc<SpeechRuntime>> {
    app.try_state::<Output>().map(|o| o.speech.clone())
}

/// 最近的输出（地基共用的那一份；还没建好时 None）。`output.recent` 读它（ADR 073 第 2 期）；说话队列自己往里写 `say`，
/// 弹幕、一行字、卡片经 [`remember`] 写。
pub fn recent_outputs(app: &AppHandle) -> Option<SharedOutputs> {
    app.try_state::<Output>().map(|o| o.outputs.clone())
}

/// 记一条弹幕、一行字、卡片进最近的输出（谁发的、摘要、发没发出去）。还没建好时什么都不做。
pub fn remember(
    app: &AppHandle,
    kind: kotone_core::output::OutputKind,
    caller: kotone_core::catalog::Caller,
    text: &str,
    status: kotone_core::output::OutputStatus,
) {
    if let Some(outputs) = recent_outputs(app) {
        outputs.record(std::time::Instant::now(), kind, caller, text, status);
    }
}

/// 外壳登记的“她刚念过一句”（还没建好时什么都不做）。
pub fn spoken(app: &AppHandle) -> fn(&str) {
    app.try_state::<Output>().map_or(|_| {}, |o| o.spoken)
}

/// 正在输出吗：有一句在念或排着，或者有投递在等弹幕（以前它们都拿着播报锁）。
pub fn busy(app: &AppHandle) -> bool {
    speech_runtime(app).is_some_and(|s| s.busy()) || danmaku::busy(app)
}

/// 停掉正在念的那一句（没人在念时停掉轮到的那一句），`then` 跑完（停语音、收弹幕）以前下一句不开口。
pub fn stop_current(app: &AppHandle, then: impl FnOnce()) {
    match speech_runtime(app) {
        Some(speech) => {
            let _stopping = speech.stop_current();
            then();
        }
        None => then(),
    }
}

/// “停下”（ADR 062）：清空说话队列（排着的都不说了）。返回清掉了几条。
pub fn clear_speech(app: &AppHandle) -> usize {
    speech_runtime(app).map_or(0, |s| s.clear())
}

#[cfg(test)]
mod tests {
    /// 地基的输出不碰伙伴：`foundation/output/` 下的代码（含测试）不引用 `crate::companion`。
    #[test]
    fn output_does_not_reach_into_the_companion() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/foundation/output");
        let mut files = vec![dir.clone()];
        let mut checked = 0;
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            checked += 1;
            // 拼出来，免得这一行自己被查到
            for needle in [
                concat!("crate::", "companion"),
                concat!("super::super::", "companion"),
            ] {
                assert!(
                    !text
                        .lines()
                        .filter(|l| !l.trim_start().starts_with("//"))
                        .any(|l| l.contains(needle)),
                    "{} 引用了伙伴（{needle}）",
                    path.display()
                );
            }
        }
        assert!(checked >= 6, "{checked}");
    }
}
