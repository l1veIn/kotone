//! 本地模型的加载相位（ADR 056）：Unloaded / Loading / Loaded / Unloading + 要不要重新加载。
//!
//! 原来是“运行时”（`RuntimePhase`：启动 = 预热模型 + 注册热键 + 显示输入条 + 打开入口）。现在只管模型在不在内存里：
//! 热键一直登记着、输入条由语音输入自己显示、没有入口开关；在线识别没有这一步（有 Key 就一直就绪）。
//!
//! 壳持有 `Hearing`（相位 + 加载快照），本模块只做纯迁移 / 推导逻辑，不碰 IO，可单测：
//!
//! ```text
//! Unloaded ──begin_load──▶ Loading ──finish_load──▶ Loaded
//!   ▲                        │ fail_load              │ begin_unload
//!   └────────────────────────┘                          ▼
//!   └─────────────────finish_unload────────────── Unloading
//! ```
//!
//! Loaded 期间切换引擎 / 活动模型 → 要重新加载（不自动重载），再次 load 等价于 unload + load。

/// 本地模型的加载相位
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalModelPhase {
    /// 没加载：按呼叫键只提示先加载
    Unloaded,
    /// 加载中（模型进内存的过渡态）
    Loading,
    /// 已加载：模型在内存，“听”就绪
    Loaded,
    /// 卸下中（取消会话 / 释放模型的过渡态）
    Unloading,
}

impl LocalModelPhase {
    /// IPC/事件 payload 用字符串（与 serde lowercase 一致）
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unloaded => "unloaded",
            Self::Loading => "loading",
            Self::Loaded => "loaded",
            Self::Unloading => "unloading",
        }
    }
}

/// 能否开始加载（仅 Unloaded；Loaded 时要重新加载由 `Hearing` 做 unload + load）
pub fn can_load(p: LocalModelPhase) -> bool {
    p == LocalModelPhase::Unloaded
}

/// 能否开始卸下（仅 Loaded；Unloaded 的 unload 是幂等 no-op）
pub fn can_unload(p: LocalModelPhase) -> bool {
    p == LocalModelPhase::Loaded
}

/// 过渡态（Loading/Unloading）：此时加载 / 卸下请求应拒绝或禁用
pub fn is_transitioning(p: LocalModelPhase) -> bool {
    matches!(p, LocalModelPhase::Loading | LocalModelPhase::Unloading)
}

// ---------- 迁移（非法迁移返回 Err，壳兜底记录日志并保持原相位） ----------

pub fn begin_load(p: LocalModelPhase) -> Result<LocalModelPhase, String> {
    if can_load(p) {
        Ok(LocalModelPhase::Loading)
    } else {
        Err(format!("当前状态（{}）不能加载", p.as_str()))
    }
}

pub fn finish_load(p: LocalModelPhase) -> Result<LocalModelPhase, String> {
    if p == LocalModelPhase::Loading {
        Ok(LocalModelPhase::Loaded)
    } else {
        Err(format!("当前状态（{}）不是加载中", p.as_str()))
    }
}

/// 加载失败回滚：Loading → Unloaded
pub fn fail_load(p: LocalModelPhase) -> Result<LocalModelPhase, String> {
    if p == LocalModelPhase::Loading {
        Ok(LocalModelPhase::Unloaded)
    } else {
        Err(format!("当前状态（{}）不是加载中", p.as_str()))
    }
}

pub fn begin_unload(p: LocalModelPhase) -> Result<LocalModelPhase, String> {
    if can_unload(p) {
        Ok(LocalModelPhase::Unloading)
    } else {
        Err(format!("当前状态（{}）不能卸下", p.as_str()))
    }
}

pub fn finish_unload(p: LocalModelPhase) -> Result<LocalModelPhase, String> {
    if p == LocalModelPhase::Unloading {
        Ok(LocalModelPhase::Unloaded)
    } else {
        Err(format!("当前状态（{}）不是卸下中", p.as_str()))
    }
}

/// 要不要重新加载（状态里的 `restartNeeded`）：Loaded 期间，加载快照（引擎/活动模型）与当前配置不一致
/// → 变更要重新加载才生效。仅 Loaded 相位有义（没加载时恒 false）。
pub fn reload_needed(
    phase: LocalModelPhase,
    started: Option<(&str, &str)>,
    current: (&str, &str),
) -> bool {
    if phase != LocalModelPhase::Loaded {
        return false;
    }
    match started {
        Some((se, sm)) => se != current.0 || sm != current.1,
        // Loaded 但无快照属内部异常；保守起见不提示重新加载
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_full_cycle() {
        let p = LocalModelPhase::Unloaded;
        let p = begin_load(p).unwrap();
        assert_eq!(p, LocalModelPhase::Loading);
        let p = finish_load(p).unwrap();
        assert_eq!(p, LocalModelPhase::Loaded);
        let p = begin_unload(p).unwrap();
        assert_eq!(p, LocalModelPhase::Unloading);
        let p = finish_unload(p).unwrap();
        assert_eq!(p, LocalModelPhase::Unloaded);
    }

    #[test]
    fn load_failure_rolls_back_to_unloaded() {
        let p = begin_load(LocalModelPhase::Unloaded).unwrap();
        let p = fail_load(p).unwrap();
        assert_eq!(p, LocalModelPhase::Unloaded);
    }

    #[test]
    fn illegal_transitions_error() {
        assert!(begin_load(LocalModelPhase::Loaded).is_err());
        assert!(begin_load(LocalModelPhase::Loading).is_err());
        assert!(begin_unload(LocalModelPhase::Unloaded).is_err());
        assert!(finish_load(LocalModelPhase::Unloaded).is_err());
        assert!(finish_unload(LocalModelPhase::Loaded).is_err());
        assert!(fail_load(LocalModelPhase::Loaded).is_err());
    }

    #[test]
    fn guards_match_phases() {
        assert!(can_load(LocalModelPhase::Unloaded));
        assert!(!can_load(LocalModelPhase::Loaded));
        assert!(can_unload(LocalModelPhase::Loaded));
        assert!(!can_unload(LocalModelPhase::Unloaded));
        assert!(is_transitioning(LocalModelPhase::Loading));
        assert!(is_transitioning(LocalModelPhase::Unloading));
        assert!(!is_transitioning(LocalModelPhase::Loaded));
    }

    #[test]
    fn reload_needed_matrix() {
        let started = Some((
            "sherpa-onnx-x-asr-zh-en",
            "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05",
        ));
        // 同配置 → 不需要
        assert!(!reload_needed(
            LocalModelPhase::Loaded,
            started,
            (
                "sherpa-onnx-x-asr-zh-en",
                "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05"
            )
        ));
        // 换模型 → 需要
        assert!(reload_needed(
            LocalModelPhase::Loaded,
            started,
            ("sherpa-onnx-x-asr-zh-en", "other-model")
        ));
        // 换引擎 → 需要
        assert!(reload_needed(
            LocalModelPhase::Loaded,
            started,
            (
                "sherpa-onnx-sensevoice-zh",
                "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05"
            )
        ));
        // 非 Loaded 相位恒 false
        assert!(!reload_needed(
            LocalModelPhase::Unloaded,
            started,
            ("a", "b")
        ));
        assert!(!reload_needed(
            LocalModelPhase::Loading,
            started,
            ("a", "b")
        ));
        // 无快照不提示
        assert!(!reload_needed(LocalModelPhase::Loaded, None, ("a", "b")));
    }

    #[test]
    fn phase_serde_lowercase() {
        let j = serde_json::to_string(&LocalModelPhase::Loading).unwrap();
        assert_eq!(j, "\"loading\"");
        let p: LocalModelPhase = serde_json::from_str("\"loaded\"").unwrap();
        assert_eq!(p, LocalModelPhase::Loaded);
        assert_eq!(LocalModelPhase::Unloading.as_str(), "unloading");
    }
}
