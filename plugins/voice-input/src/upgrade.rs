//! 升级到 0.2.0（ADR 072 搬迁表，ADR 070 第 1 期）：0.1 / 0.2 rc 存下的文字处理、识别记录设置换成这个插件的设置，0.1 的识别
//! 记录复制过来。
//!
//! 0.1 和 rc 把这两样存在 `plugins.voice-input.settings` 的 `postProcessing`、`history` 下面（更早的 0.1.x 在配置顶层，本体读
//! 配置时挪到同一个地方，`kotone_core::settings::park_retired_voice_input_json`）。外壳启动时把这一段交给 [`plan`]：
//!
//! - `postProcessing`（总开关、多条流程、每步的处理器和配置）**恢复默认**（只开屏蔽词，用自带的词表），改过的在“变了什么”记一笔：
//!   新的设置是固定的 屏蔽词 → 润色 → 翻译 三个开关，旧的流程对不上（以前的润色、翻译还各自选连接和 Key，现在用她的模型）；
//! - `history` 的记几条（`mode` / `maxRecords`）照搬成 `records` / `records_max`：玩家关掉了记录的，不能升级以后又开始记他说的话；
//!   `includeAudio`（连录音一起存）照搬成 `records_audio`；`dir`（自定义的记录目录）是复制旧记录的来源
//!   （[`Plan::old_records`]），记录现在只在插件的数据目录里。自定义目录在复制成功以前留着（`history` 只剩 `{dir}`，复制失败
//!   下次启动还知道从哪复制），复制成了外壳再去掉（[`forget_old_records_dir`]）；
//! - 两个旧键去掉（不留旧名，ADR 072）。
//!
//! 旧记录（`~/.kotone/history/` 或自定义的目录）复制一份到插件的数据目录（[`crate::records::import_old`]，只一次，旧的不删）。

use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::settings::{RECORDS_ALL, RECORDS_CAPPED, RECORDS_OFF};

/// 0.1 / rc 存文字处理的键。
pub const OLD_PROCESSING: &str = "postProcessing";
/// 0.1 / rc 存识别记录设置的键。
pub const OLD_RECORDS: &str = "history";

/// 升级这一次要做的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// 插件设置改了（旧键去掉、记录设置换了名字）：要存盘。
    pub changed: bool,
    /// 给“0.2.0 变了什么”那一页的几笔。
    pub notes: Vec<String>,
    /// 玩家在 0.1 设置里自定义过的识别记录目录（复制旧记录从这里复制；None = 默认的 `~/.kotone/history/`）。
    pub old_records: Option<PathBuf>,
}

/// 改写插件存下的设置（`plugins.voice-input.settings`），返回这一次要做的。没有旧键什么都不改（[`Plan::changed`] 是 false）。
pub fn plan(stored: &mut Map<String, Value>) -> Plan {
    let mut plan = Plan::default();
    if let Some(old) = stored.remove(OLD_PROCESSING) {
        plan.changed = true;
        if !is_default_processing(&old) {
            plan.notes.push(
                "文字处理的设置恢复了默认（只开屏蔽词，用自带的词表）：0.2.0 的文字处理在「插件」→「语音输入」，固定是 屏蔽词 → 润色 → 翻译 三个开关，润色、翻译用她的模型（同一个 Key）；以前的多条流程、自己的词表、每一步选的连接要重新设"
                    .into(),
            );
        }
    }
    if let Some(old) = stored.remove(OLD_RECORDS) {
        let mode = old.get("mode").and_then(Value::as_str).unwrap_or("capped");
        let records = match mode {
            "off" => RECORDS_OFF,
            "keep-all" => RECORDS_ALL,
            _ => RECORDS_CAPPED,
        };
        // 默认值不写（宿主照清单的默认值给）
        if records != RECORDS_CAPPED {
            stored.entry("records").or_insert_with(|| json!(records));
        }
        if let Some(max) = old.get("maxRecords").and_then(Value::as_u64) {
            if max != 1000 && records == RECORDS_CAPPED {
                stored
                    .entry("records_max")
                    .or_insert_with(|| json!(max.clamp(1, 100_000)));
            }
        }
        if old.get("includeAudio").and_then(Value::as_bool) == Some(true) {
            stored.entry("records_audio").or_insert_with(|| json!(true));
        }
        let dir = old
            .get("dir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty());
        // 自定义的目录复制成功以前留着（只剩它），下次启动还知道从哪复制；去掉由外壳在复制成了以后做
        let kept = dir.map(|d| json!({ "dir": d }));
        plan.changed = kept.as_ref() != Some(&old);
        if let Some(kept) = kept {
            stored.insert(OLD_RECORDS.into(), kept);
        }
        plan.old_records = dir.map(PathBuf::from);
    }
    plan
}

/// 以前的识别记录从自定义目录复制成了（或者确认没有可复制的）：去掉留着的 `history.dir`。去掉了回 true（要存盘）。
pub fn forget_old_records_dir(stored: &mut Map<String, Value>) -> bool {
    stored.remove(OLD_RECORDS).is_some()
}

/// 0.1 默认的文字处理：开着、只有“屏蔽词”那一条流程、里面一步自带词表的屏蔽词（各项可能缺省）。
fn is_default_processing(old: &Value) -> bool {
    let Some(pipelines) = old.get("pipelines").and_then(Value::as_array) else {
        // 更早的单流程格式（`pipeline: {id, steps}`）：0.1 读的时候没有步骤、或者读不懂（步骤缺 id / processorId）的换成
        // 默认的屏蔽词流程，有步骤的包成一条（以前本体的 `migrate_legacy_post_processing_json`）。照它认：换成默认的算默认；
        // 包成一条的只有“开着、只有自带词表的屏蔽词”和默认一样
        let steps = old
            .get("pipeline")
            .and_then(|p| p.get("steps"))
            .and_then(Value::as_array);
        let Some(steps) = steps else {
            return true;
        };
        let unreadable = steps.iter().any(|step| {
            step.get("id").and_then(Value::as_str).is_none()
                || step.get("processorId").and_then(Value::as_str).is_none()
        });
        return steps.is_empty()
            || unreadable
            || (old.get("enabled").and_then(Value::as_bool) != Some(false)
                && steps.iter().all(is_default_blocklist_step));
    };
    if old.get("enabled").and_then(Value::as_bool) == Some(false) || pipelines.len() != 1 {
        return false;
    }
    let pipeline = &pipelines[0];
    if pipeline
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("blocklist")
        != "blocklist"
    {
        return false;
    }
    pipeline
        .get("steps")
        .and_then(Value::as_array)
        .is_some_and(|steps| steps.len() == 1 && is_default_blocklist_step(&steps[0]))
}

fn is_default_blocklist_step(step: &Value) -> bool {
    step.get("processorId").and_then(Value::as_str) == Some("builtin.blocklist-filter")
        && step.get("enabled").and_then(Value::as_bool) != Some(false)
        && step
            .get("config")
            .and_then(|c| c.get("csvPath"))
            .and_then(Value::as_str)
            .is_none_or(|p| p.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn nothing_old_changes_nothing() {
        let mut s = stored(json!({"polish": true, "overlay": {"x": 1}}));
        let before = s.clone();
        assert_eq!(plan(&mut s), Plan::default());
        assert_eq!(s, before);
    }

    /// 默认的文字处理（rc 每次存盘都写的那份）、默认的记录设置：键去掉，不记“变了什么”。
    #[test]
    fn defaults_are_dropped_quietly() {
        let mut s = stored(json!({
            "postProcessing": {"enabled": true, "activePipelineId": "blocklist", "pipelines": [{
                "id": "blocklist", "displayName": "屏蔽词", "steps": [{
                    "id": "blocklist-1", "processorId": "builtin.blocklist-filter", "enabled": true,
                    "config": {}, "timeoutMs": 5000, "onError": "required"}]}]},
            "history": {"mode": "capped", "maxRecords": 1000, "includeAudio": false, "dir": ""},
            "overlay": {"x": 1}
        }));
        let p = plan(&mut s);
        assert!(p.changed);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        assert_eq!(p.old_records, None);
        assert_eq!(s, stored(json!({"overlay": {"x": 1}})));
    }

    #[test]
    fn changed_processing_is_reset_with_a_note() {
        for old in [
            // 总开关关了（rc 存的都带 pipelines；不带的照 0.1 读成默认，见下一条测试）
            json!({"enabled": false, "pipelines": [{"id": "blocklist", "steps": [
                {"id": "b", "processorId": "builtin.blocklist-filter", "config": {}}]}]}),
            json!({"pipelines": [{"id": "default", "steps": []}, {"id": "blocklist", "steps": []}]}),
            json!({"pipelines": [{"id": "blocklist", "steps": [{"processorId": "builtin.blocklist-filter", "config": {"csvPath": "C:/my.csv"}}]}]}),
            json!({"pipelines": [{"id": "x", "steps": [{"processorId": "writing.openai-compat", "config": {}}]}]}),
        ] {
            let mut s = stored(json!({ "postProcessing": old }));
            let p = plan(&mut s);
            assert!(p.changed);
            assert_eq!(p.notes.len(), 1, "{old}");
            assert!(p.notes[0].contains("恢复了默认"));
            assert!(s.is_empty());
        }
    }

    /// 更早的单流程格式（0.1.x 顶层的 `postProcessing.pipeline`，本体读配置时原样挪过来）：0.1 自己就会换成默认的（空的、读不懂的）
    /// 不记；有自己步骤的记一笔。
    #[test]
    fn legacy_single_pipeline_follows_what_0_1_did() {
        for (old, noted) in [
            (
                json!({"enabled": false, "pipeline": {"id": "default", "steps": []}}),
                false,
            ),
            (
                json!({"enabled": true, "pipeline": {"steps": [{"kind": "blocklist"}]}}),
                false,
            ),
            (json!({"enabled": true}), false),
            (json!({"enabled": false}), false),
            (
                json!({"enabled": true, "pipeline": {"id": "x", "steps": [
                    {"id": "b", "processorId": "builtin.blocklist-filter", "config": {}}]}}),
                false,
            ),
            (
                json!({"enabled": true, "pipeline": {"id": "mine", "steps": [
                    {"id": "s1", "processorId": "mock.append-exclamation", "enabled": true}]}}),
                true,
            ),
        ] {
            let mut s = stored(json!({ "postProcessing": old }));
            let p = plan(&mut s);
            assert!(p.changed && s.is_empty(), "{old}");
            assert_eq!(p.notes.len(), usize::from(noted), "{old}");
        }
    }

    /// 关掉了记录的照样关着（隐私）；全部保留、自己的条数、连录音一起存照搬；自定义目录是复制的来源，复制成以前留着。
    #[test]
    fn records_settings_carry_over() {
        let mut s = stored(json!({"history": {"mode": "off", "maxRecords": 1000}}));
        let p = plan(&mut s);
        assert_eq!(s, stored(json!({"records": "不记录"})));
        assert!(p.notes.is_empty());

        let mut s = stored(json!({"history": {"mode": "keep-all"}}));
        plan(&mut s);
        assert_eq!(s, stored(json!({"records": "全部保留"})));

        let mut s = stored(
            json!({"history": {"mode": "capped", "maxRecords": 50, "includeAudio": true, "dir": "D:/rec"}}),
        );
        let p = plan(&mut s);
        assert_eq!(
            s,
            stored(json!({"records_max": 50, "records_audio": true, "history": {"dir": "D:/rec"}}))
        );
        assert_eq!(p.old_records, Some(PathBuf::from("D:/rec")));
        assert!(p.changed);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        // 复制没成、下次启动：还从那里复制，设置不再改
        let p = plan(&mut s);
        assert_eq!(p.old_records, Some(PathBuf::from("D:/rec")));
        assert!(!p.changed && p.notes.is_empty());
        // 复制成了：外壳去掉它
        assert!(forget_old_records_dir(&mut s));
        assert_eq!(s, stored(json!({"records_max": 50, "records_audio": true})));
        assert!(!forget_old_records_dir(&mut s));
        // 已经有新设置（rc 里改过插件设置）就不盖
        let mut s = stored(json!({"history": {"mode": "off"}, "records": "全部保留"}));
        plan(&mut s);
        assert_eq!(s, stored(json!({"records": "全部保留"})));
    }

    /// 换来的值是这个插件的设置认得的（清单里的选项）。
    #[test]
    fn new_values_are_valid_settings() {
        let manifest = kotone_plugin::Manifest::from_toml(crate::MANIFEST).unwrap();
        let fields = manifest.settings.unwrap().fields;
        let mut s = stored(json!({"history": {"mode": "off"}}));
        plan(&mut s);
        let mut t =
            stored(json!({"history": {"mode": "capped", "maxRecords": 3, "includeAudio": true}}));
        plan(&mut t);
        s.extend(t);
        // 放不进字段的值宿主会当没存过（effective_values 丢掉）：换来的都留得下
        let effective = kotone_plugin::validate::effective_values(&fields, &s);
        for (key, value) in &s {
            assert_eq!(effective.get(key), Some(value), "{key}");
        }
    }
}
