//! 识别引擎的 id：旧配置里的 sherpa 家族 id 映射到运行时 I/O 引擎、合并会话选项时要读的 `engineOptions` 键。
//!
//! 识别的端口和注册表在 `kotone_stt::hearing::stt`（ADR 056）；这两个是设置（`Settings::session_options`）也要用的纯映射，留在 core。

/// 旧配置里的 sherpa 家族 id → 运行时 I/O 引擎。
pub fn canonical_stt_engine(id: &str) -> &str {
    match id {
        "sherpa-onnx-x-asr-zh-en" => "sherpa-streaming",
        "sherpa-onnx-sensevoice" | "sherpa-onnx-funasr-nano" => "sherpa-offline",
        id => id,
    }
}

/// 合并 session options 时要读的 engineOptions 键：旧家族 id 在前，I/O id 在后。
pub fn stt_engine_option_keys(id: &str) -> &'static [&'static str] {
    match id {
        "sherpa-onnx-x-asr-zh-en" | "sherpa-streaming" => {
            &["sherpa-onnx-x-asr-zh-en", "sherpa-streaming"]
        }
        "sherpa-onnx-sensevoice" => &["sherpa-onnx-sensevoice", "sherpa-offline"],
        "sherpa-onnx-funasr-nano" => &["sherpa-onnx-funasr-nano", "sherpa-offline"],
        "sherpa-offline" => &["sherpa-offline"],
        "volcano-asr" => &["online-asr", "volcano-asr"],
        "iflytek-asr" => &["online-asr", "iflytek-asr"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_ids_map_to_io_runtimes() {
        assert_eq!(
            canonical_stt_engine("sherpa-onnx-x-asr-zh-en"),
            "sherpa-streaming"
        );
        assert_eq!(
            canonical_stt_engine("sherpa-onnx-sensevoice"),
            "sherpa-offline"
        );
        assert_eq!(
            canonical_stt_engine("sherpa-onnx-funasr-nano"),
            "sherpa-offline"
        );
        assert_eq!(canonical_stt_engine("sherpa-streaming"), "sherpa-streaming");
        assert_eq!(canonical_stt_engine("mock-stream"), "mock-stream");
    }
}
