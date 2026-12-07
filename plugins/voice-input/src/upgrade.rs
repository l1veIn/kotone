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
//!
//! **键和方式**（[`hotkeys`]，第 2 期下半 / 第 4 步 2c，ADR 072 搬迁表“说话键（含方式）和频道切换、重发、文字处理的键”那一行）：
//! 0.1 / rc 的说话键和另外四个键绑到这个插件带的对应自动化上（[`OLD_COMMANDS`]），键、`when`、名字照搬，方式写进“语音输入”的
//! `mode` 参数（中文选项值，[`mode_from_old`]）。对照表在插件里，外壳在插件带的自动化记成实例以后调（本体不写插件名）。

use std::path::PathBuf;

use kotone_plugin::upgrade_note::Said;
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
    pub notes: Vec<Said>,
    /// 玩家在 0.1 设置里自定义过的识别记录目录（复制旧记录从这里复制；None = 默认的 `~/.kotone/history/`）。
    pub old_records: Option<PathBuf>,
}

/// 改写插件存下的设置（`plugins.voice-input.settings`），返回这一次要做的。没有旧键什么都不改（[`Plan::changed`] 是 false）。
pub fn plan(stored: &mut Map<String, Value>) -> Plan {
    let mut plan = Plan::default();
    if let Some(old) = stored.remove(OLD_PROCESSING) {
        plan.changed = true;
        if !is_default_processing(&old) {
            plan.notes.push(Said::reset(
                "文字处理的设置恢复了默认（只开屏蔽词，用自带的词表）：0.2.0 的文字处理在「插件」→「语音输入法」，固定是 屏蔽词 → 润色 → 翻译 三个开关，润色、翻译用她的模型（同一个 Key）；以前的多条流程、自己的词表、每一步选的连接要重新设",
            ));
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

// ---------------------------------------------------------------- 键和方式（第 4 步 2c）

/// “语音输入”（`automations/talk.luau`）的 id。
pub const TALK: &str = "talk";

/// 0.1 / rc 的五个命令（热键表里 `command` 的值）→ 这个插件带的自动化（`automations/<id>.luau` 的 id）、0.1 里这个键的名字、
/// 现在那条自动化的名字。
pub const OLD_COMMANDS: &[(&str, &str, &str, &str)] = &[
    ("voice-input.talk", TALK, "语音输入热键", "语音输入"),
    (
        "voice-input.channel-cycle",
        "channel-next",
        "频道切换热键",
        "切换频道",
    ),
    (
        "voice-input.resend-last",
        "resend-last",
        "重发最近一条热键",
        "重发最近一条",
    ),
    (
        "voice-input.post-process-toggle",
        "toggle-processing",
        "文字处理开关热键",
        "开关文字处理",
    ),
    (
        "voice-input.post-process-cycle",
        "cycle-processing",
        "切换文字处理流程热键",
        "换一种处理",
    ),
];

/// 0.1.x 存四个键的字段（rc 里是热键表的镜像）、对应的自动化、0.1 缺这个字段时用的键（0.1 的缺省）。
pub const OLD_KEY_FIELDS: &[(&str, &str, &str)] = &[
    ("channelCycleHotkey", "channel-next", "Shift+CapsLock"),
    ("resendLastHotkey", "resend-last", ""),
    ("togglePostProcessingHotkey", "toggle-processing", ""),
    ("cyclePostProcessingHotkey", "cycle-processing", ""),
];

/// 说话键和它的方式（`hotkey: {key, mode}`、`interactionMode`、`autoSend`）和以前的输入条（`overlay`）：0.1 / rc 写在顶层，
/// 本体读配置时原样挪进插件设置（`kotone_core::settings::park_retired_voice_input_json`）。“语音输入”搬完一起去掉。
pub const OLD_TALK_FIELDS: &[&str] = &["hotkey", "interactionMode", "autoSend", "overlay"];

/// 插件设置里记着“升级定过、不绑新装默认键”的实例（`["voice-input.talk"]`）：旧说话键搬过来了，或者以前就没绑。外壳每次给新实例
/// 绑默认键以前读它（几次刷新交错、实例重建了也不会再绑 CapsLock）。
pub const NO_DEFAULT_MARK: &str = "upgrade_no_default_key";

/// “语音输入”的 `mode` 参数的缺省（`talk.luau`）。
pub const DEFAULT_MODE: &str = "按住说话";
/// 新装时“语音输入”绑的键（`talk.luau` 的 `hotkey.default_key`）。
pub const DEFAULT_TALK_KEY: &str = "CapsLock";

/// 0.1 / rc 的方式（`interactionMode` 的值、热键表那一条上的 `mode`）→ “语音输入”的 `mode` 参数的中文选项（和呼叫键
/// 同一套名字，`docs/glossary.md`）。认不出来的为 None。
///
/// | 0.1 / rc | 现在 |
/// |---|---|
/// | `push-to-talk`（对讲机）、`hold` | 按住说话 |
/// | `auto`（只在 rc 热键表那一条上） | 自动 |
/// | `one-shot` | 说一句就走 |
/// | `dictation` | 录音笔 |
/// | `solo`（独奏）、`continuous`、`call`（rc 呼叫键的写法） | 一直听 |
pub fn mode_from_old(old: &str) -> Option<&'static str> {
    Some(match old.trim() {
        "push-to-talk" | "hold" => "按住说话",
        "auto" => "自动",
        "one-shot" => "说一句就走",
        "dictation" => "录音笔",
        "solo" | "continuous" | "call" => "一直听",
        _ => return None,
    })
}

/// 升级这一次要对热键表、插件设置、“语音输入”的参数做的（[`hotkeys`]）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HotkeyPlan {
    /// 升级以后的整张热键表：rc 的旧条目原地换成新的，0.1 的（没有旧条目）接在最后。
    pub bindings: Vec<Value>,
    /// [`Self::bindings`] 里这一次新写的几条的下标（外壳逐条查冲突、补 `id`）。
    pub added: Vec<usize>,
    /// 插件设置里要去掉的旧字段。
    pub drop_fields: Vec<String>,
    /// “语音输入”的 `mode` 参数换成这个（中文选项值；None = 不动）。外壳只在玩家没在新版里改过时换。
    pub talk_mode: Option<&'static str>,
    /// 这一次不要给它绑新装默认键的自动化（实例全名 `voice-input.<id>`）：以前说话键没绑的，升级以后照旧没绑。
    pub no_default: Vec<String>,
    /// 给“0.2.0 变了什么”那一页的几笔。
    pub notes: Vec<Said>,
    /// 这一次还没有实例（插件带的自动化没读进来）、下次启动再搬的自动化 id。它们的旧条目、旧字段原样留着。
    pub later: Vec<&'static str>,
}

/// 一个旧键：键、照搬的 `when`、名字、`id`，它自己写的方式（rc 热键表那一条上的 `mode`）。
struct OldKey {
    key: String,
    copied: Map<String, Value>,
    mode: Option<&'static str>,
}

/// 这一条是 0.1 / rc 的哪个命令（[`OLD_COMMANDS`] 的下标）。
fn old_command(binding: &Value) -> Option<usize> {
    if binding.get("say").is_some() {
        return None;
    }
    let command = binding.get("command")?.as_str()?;
    OLD_COMMANDS.iter().position(|(old, ..)| *old == command)
}

/// 指向这个插件的哪条自动化（`automation: "voice-input.<id>"`）。
fn new_target(binding: &Value) -> Option<&str> {
    binding
        .get("automation")?
        .as_str()?
        .strip_prefix(crate::ID)?
        .strip_prefix('.')
}

/// 新装时绑的那一条的样子（CapsLock、按住、别的什么都没写）：玩家没碰过，升级时可以换掉。
fn looks_like_the_default(binding: &Value) -> bool {
    let Some(object) = binding.as_object() else {
        return false;
    };
    binding.get("key").and_then(Value::as_str) == Some(DEFAULT_TALK_KEY)
        && binding.get("press").and_then(Value::as_str) == Some("hold")
        && object
            .keys()
            .all(|k| matches!(k.as_str(), "key" | "automation" | "press" | "id"))
}

/// 全局的方式（rc 热键表那一条上没写 `mode` 时用）：`interactionMode`；没写（0.1.5 起缺这个键按对讲机）是按住说话；`null`
/// 是 0.1 的自定义组合，照 `hotkey.mode` + `autoSend` 推（0.1 `InteractionPolicy::from_settings` 的旧路），对不上五种的换最近的
/// 那种、记一笔。
fn global_mode(stored: &Map<String, Value>) -> (&'static str, Option<Said>) {
    match stored.get("interactionMode") {
        None => (DEFAULT_MODE, None),
        Some(Value::String(old)) => match mode_from_old(old) {
            Some(mode) => (mode, None),
            None => (
                DEFAULT_MODE,
                Some(Said::reset(format!(
                    "以前的语音输入方式“{old}”认不出来，换成了“{DEFAULT_MODE}”"
                ))),
            ),
        },
        Some(_) => {
            let hold = stored
                .get("hotkey")
                .and_then(|h| h.get("mode"))
                .and_then(Value::as_str)
                == Some("hold");
            let auto_send = stored.get("autoSend").and_then(Value::as_bool) == Some(true);
            match (hold, auto_send) {
                (true, true) => ("按住说话", None),
                (false, false) => ("录音笔", None),
                // 保守：留着发前确认（录音笔），不悄悄变成松开就发
                (true, false) => (
                    "录音笔",
                    Some(Said::changed(
                        "以前语音输入是自定义的“按住说、松开先给你看一眼再发”：现在没有这一种，换成了“录音笔”（按一下开始、再按一下结束，先给你看一眼，点“发”才发）；想松开就发，把方式换成“按住说话”",
                    )),
                ),
                (false, true) => (
                    "录音笔",
                    Some(Said::changed(
                        "以前语音输入是自定义的“按一下开始、再按一下直接发”：现在没有这一种，换成了“录音笔”（再按一下先给你看一眼，点“发”才发）；不想看，把方式换成“说一句就走”",
                    )),
                ),
            }
        }
    }
}

/// 0.1 的说话键（`hotkey.key`；没有 `hotkey`、`hotkey` 里没有 `key` 时 0.1 的缺省 CapsLock；写着空的是没绑）。
fn old_talk_key(stored: &Map<String, Value>) -> String {
    match stored.get("hotkey").and_then(|h| h.get("key")) {
        Some(key) => key.as_str().unwrap_or("").trim().to_string(),
        None => DEFAULT_TALK_KEY.to_string(),
    }
}

/// 说话键和另外四个键搬到这个插件带的自动化上（ADR 072 搬迁表那一行）。`stored` 是插件存下的设置（里面有本体挪进来的旧字段），
/// `bindings` 是现在的热键表，`has(id)` 说这条自动化现在有没有实例（插件带的自动化读进来了）。没有要搬的返回 None。
///
/// - **从哪搬**：rc 的热键表里有 `voice-input.*` 命令的条目，就照热键表（一个命令可能有几个键，每个键可能写了自己的方式和
///   `when`）；没有就是 0.1.x，照插件设置里的旧字段（`hotkey.key` 和四个 `*Hotkey`；缺的照 0.1 的缺省）。空的键是没绑。
/// - **搬成什么**：`{key, automation: "voice-input.<id>", press}`（“语音输入”按住，另外四个按一下，照各自说明里的 `hotkey`），
///   旧条目上的 `when`、`label`、`id` 照留；“语音输入”第一个键的方式写进它的 `mode` 参数（[`HotkeyPlan::talk_mode`]），后面
///   方式不一样的键带 `args: {mode}`。
/// - **新版里已经绑过的不覆盖**：这条自动化在热键表里已经有键（玩家在新版里绑的），旧键不搬、记一笔；只有“语音输入”新装时绑的
///   那一条（CapsLock、按住、别的没写）算没碰过，换成旧的说话键——旧说话键不是 CapsLock 时最后只绑旧的，旧的没绑就照旧不绑
///   （[`HotkeyPlan::no_default`]）。
/// - **只做一次**：搬完的旧条目、旧字段去掉；再来一次没有可搬的。这次没有实例的那几条原样留着，下次启动再搬（[`HotkeyPlan::later`]）。
pub fn hotkeys(
    stored: &Map<String, Value>,
    bindings: &[Value],
    has: &dyn Fn(&str) -> bool,
) -> Option<HotkeyPlan> {
    let rc = bindings.iter().any(|b| old_command(b).is_some());
    let parked = OLD_TALK_FIELDS
        .iter()
        .chain(OLD_KEY_FIELDS.iter().map(|(field, ..)| field))
        .any(|field| stored.contains_key(*field));
    if !rc && !parked {
        return None;
    }
    let (global, global_note) = global_mode(stored);
    // 说话键的旧字段还在（输入条不算：rc 只存它的也有）
    let talk_fields = ["hotkey", "interactionMode", "autoSend"]
        .iter()
        .any(|field| stored.contains_key(*field));
    let key_field = |target: &str| {
        OLD_KEY_FIELDS
            .iter()
            .find(|(_, t, _)| *t == target)
            .map(|(field, _, default)| (*field, *default))
    };
    let mut plan = HotkeyPlan::default();
    // rc 热键表里说话键那一条写的方式认不出来的（键（“写的”））
    let mut unknown_modes: Vec<String> = Vec::new();
    // 每个命令：搬不搬（有实例）、要换成的新条目（放在第一个旧条目的位置；0.1 的放最后）
    let mut done = [false; 5];
    let mut fresh: Vec<Vec<Value>> = vec![Vec::new(); OLD_COMMANDS.len()];
    let mut drop_existing: Vec<usize> = Vec::new();
    for (row, (_, target, old_name, new_name)) in OLD_COMMANDS.iter().enumerate() {
        // 旧配置里有没有这一行（None = 没有：不碰，包括新版里绑的键）
        let olds: Option<Vec<OldKey>> = if rc {
            let found: Vec<OldKey> = bindings
                .iter()
                .filter(|b| old_command(b) == Some(row))
                .map(|b| {
                    let mut copied = Map::new();
                    for field in ["when", "label", "id"] {
                        if let Some(v) = b.get(field).filter(|v| v.as_str() != Some("")) {
                            copied.insert(field.into(), v.clone());
                        }
                    }
                    OldKey {
                        key: b
                            .get("key")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string(),
                        copied,
                        mode: match b.get("mode").and_then(Value::as_str) {
                            Some(raw) if !raw.trim().is_empty() => {
                                let mode = mode_from_old(raw);
                                if mode.is_none() && *target == TALK {
                                    unknown_modes.push(format!(
                                        "{}（“{raw}”）",
                                        b.get("key").and_then(Value::as_str).unwrap_or("")
                                    ));
                                }
                                mode
                            }
                            _ => None,
                        },
                    }
                })
                .collect();
            // 表里没有它：rc 里没绑（说话键还看说话键的旧字段在不在：搬完就不在了，再启动不会当成“没绑”）
            let unbound = if *target == TALK {
                talk_fields
            } else {
                key_field(target).is_some_and(|(field, _)| stored.contains_key(field))
            };
            (!found.is_empty() || unbound).then_some(found)
        } else if *target == TALK {
            talk_fields.then(|| {
                vec![OldKey {
                    key: old_talk_key(stored),
                    copied: Map::new(),
                    mode: None,
                }]
            })
        } else {
            let (field, default) = key_field(target).expect("四个键都有字段");
            let key = match stored.get(field) {
                Some(value) => Some(value.as_str().unwrap_or("")),
                // 0.1 缺这个字段：照 0.1 的缺省（只在说话键的旧字段还在、是一份 0.1 的配置时）
                None if stored.contains_key("hotkey") => Some(default),
                None => None,
            };
            key.map(|key| {
                vec![OldKey {
                    key: key.trim().to_string(),
                    copied: Map::new(),
                    mode: None,
                }]
            })
        };
        let Some(olds) = olds else {
            continue;
        };
        if !has(target) {
            plan.later.push(target);
            continue;
        }
        done[row] = true;
        let olds: Vec<OldKey> = olds.into_iter().filter(|o| !o.key.is_empty()).collect();
        let existing: Vec<(usize, &Value)> = bindings
            .iter()
            .enumerate()
            .filter(|(_, b)| new_target(b) == Some(*target))
            .collect();
        let mine: Vec<&str> = existing
            .iter()
            .filter(|(_, b)| *target != TALK || !looks_like_the_default(b))
            .map(|(_, b)| b.get("key").and_then(Value::as_str).unwrap_or(""))
            .collect();
        let old_keys: Vec<&str> = olds.iter().map(|o| o.key.as_str()).collect();
        if !mine.is_empty() {
            // 玩家在新版里已经给它绑了键：不覆盖
            if !olds.is_empty() {
                // 变化：新版里绑的照留，以前的键没搬
                plan.notes.push(Said::changed(format!(
                    "「{old_name}」以前的键 {} 没搬：你在新版里已经给「语音输入法」插件带的自动化“{new_name}”绑了 {}",
                    old_keys.join("、"),
                    mine.join("、")
                )));
            }
            continue;
        }
        // 新装时绑的 CapsLock（没碰过）：换成旧的（旧的没绑就去掉）
        drop_existing.extend(existing.iter().map(|(at, _)| *at));
        if olds.is_empty() {
            if *target == TALK {
                plan.no_default.push(format!("{}.{TALK}", crate::ID));
                plan.notes.push(Said::carried(format!(
                    "以前没设说话键：「语音输入法」插件带的自动化“{new_name}”照旧没绑键，要用的话在「设置 → 热键」或「自动化」页给它绑一个"
                )));
            }
            continue;
        }
        let press = if *target == TALK { "hold" } else { "tap" };
        let primary = olds[0].mode.unwrap_or(global);
        for old in &olds {
            let mut binding = Map::new();
            binding.insert("key".into(), json!(old.key));
            binding.insert(
                "automation".into(),
                json!(format!("{}.{target}", crate::ID)),
            );
            binding.insert("press".into(), json!(press));
            binding.extend(old.copied.clone());
            if *target == TALK {
                let mode = old.mode.unwrap_or(global);
                if mode != primary {
                    binding.insert("args".into(), json!({ "mode": mode }));
                }
            }
            fresh[row].push(Value::Object(binding));
        }
        if *target == TALK {
            plan.talk_mode = Some(primary);
            plan.no_default.push(format!("{}.{TALK}", crate::ID));
            let modes: Vec<String> = olds
                .iter()
                .map(|o| format!("{}（{}）", o.key, o.mode.unwrap_or(global)))
                .collect();
            plan.notes.push(Said::carried(format!(
                "说话键 {}照旧，现在是「语音输入法」插件带的自动化“{new_name}”：方式在「自动化」页或「插件」→「语音输入法」里改；不填 Key 也能用（只做屏蔽词）",
                modes.join("、")
            )));
            if olds.iter().any(|o| o.mode.unwrap_or(global) == "一直听") {
                // 变化：多了一直不开口自己停
                plan.notes.push(Said::changed(
                    "“一直听”（以前叫“独奏”）照旧是说一句发一句、再按一下键停；现在一直不开口也会自己停（和呼叫键的不说话超时一样长）",
                ));
            }
            if let Some(note) = &global_note {
                plan.notes.push(note.clone());
            }
            if !unknown_modes.is_empty() {
                plan.notes.push(Said::reset(format!(
                    "说话键 {} 写的方式认不出来，照“{global}”",
                    unknown_modes.join("、")
                )));
            }
        } else {
            let mut note = format!(
                "「{old_name}」{} 照旧，现在绑到「语音输入法」插件带的自动化“{new_name}”",
                old_keys.join("、")
            );
            if *target != "resend-last" {
                note.push_str(notes::CONFIRM_FIRST);
            }
            plan.notes.push(Said::carried(note));
        }
    }
    if !done.iter().any(|d| *d) {
        return None;
    }
    // 整张表：rc 的旧条目原地换掉（同一个命令的新条目放在它第一个旧条目的位置），换掉的新装默认键去掉，0.1 的接在最后
    let mut placed = [false; 5];
    for (at, binding) in bindings.iter().enumerate() {
        if let Some(row) = old_command(binding).filter(|row| done[*row]) {
            if !placed[row] {
                placed[row] = true;
                for b in fresh[row].drain(..) {
                    plan.added.push(plan.bindings.len());
                    plan.bindings.push(b);
                }
            }
            continue;
        }
        if drop_existing.contains(&at) {
            continue;
        }
        plan.bindings.push(binding.clone());
    }
    for row in fresh.iter_mut() {
        for b in row.drain(..) {
            plan.added.push(plan.bindings.len());
            plan.bindings.push(b);
        }
    }
    // 搬完的旧字段去掉（“语音输入”带着说话键、方式和输入条；另外四个各自的字段）
    if done[0] {
        for field in OLD_TALK_FIELDS {
            if stored.contains_key(*field) {
                plan.drop_fields.push(field.to_string());
            }
        }
        if let Some(note) = stored.get("overlay").and_then(overlay_note) {
            plan.notes.push(note);
        }
    }
    for (field, target, _) in OLD_KEY_FIELDS {
        let row = OLD_COMMANDS.iter().position(|(_, t, ..)| t == target);
        if row.is_some_and(|row| done[row]) && stored.contains_key(*field) {
            plan.drop_fields.push(field.to_string());
        }
    }
    Some(plan)
}

/// 以前的输入条设过不是缺省的样子（不显示 / 一直显示、卡片样式、换过位置）：输入条没了，记一笔。
fn overlay_note(overlay: &Value) -> Option<Said> {
    let is = |field: &str, default: &str| {
        overlay
            .get(field)
            .and_then(Value::as_str)
            .is_none_or(|v| v == default)
    };
    if is("visibility", "on_demand") && is("style", "capsule") && is("position", "auto") {
        return None;
    }
    // 去掉了的
    Some(Said::reset(
        "以前语音输入那条输入条的设置（显示方式、样子、位置）不再用：输入条没了，说话时的“在听 → 发出去了”显示在她的悬浮窗里",
    ))
}

// ---------------------------------------------------------------- 外壳搬的时候记的几笔（第 4 步 9e-2）

/// 旧条目上带过来、规矩不认时可以去掉的字段（名字太长、id 不合规矩……）：外壳搬键存不上时去掉再试一次。
pub const STRIPPABLE: &[&str] = &["label", "id"];

/// 外壳搬识别记录、搬键时给“0.2.0 变了什么”记的几笔（第 4 步 9e-2 从外壳挪进来，外壳只引用；原文和挪以前逐字节一样，外壳
/// `plugins/voice_input.rs` 的测试用哈希锁住）。
///
/// 每一句在这里就说它算哪一类（[`Said`]，第 4 步 10b 审查）；[`CHANGED_ELSEWHERE`] 只是原因的半句。
pub mod notes {
    use kotone_plugin::upgrade_note::{Kind, Said};
    use serde_json::Value;

    /// 搬键存不上的原因之一：读完以后热键表或这个插件的设置被别处改过（几次都这样就写进 [`not_moved`]）。
    pub const CHANGED_ELSEWHERE: &str = "热键表或语音输入的设置刚被别处改过";

    /// 以前自己选的记录文件夹（`old`）里的 `count` 条记录复制了一份到插件的数据目录。
    /// 照搬。
    pub fn records_copied(count: usize, old: &str) -> Said {
        Said::carried(format!(
            "识别记录不再放在自己选的文件夹里：以前的 {count} 条记录（连录音）复制了一份到 Kotone 的数据目录（原来的 {old} 没动，不要了可以自己删）"
        ))
    }

    /// 以前的记录（`old`）这次没复制成（`error`），下次启动再试。
    /// 出错。
    pub fn records_not_copied(old: &str, error: &str) -> Said {
        Said::error(format!(
            "以前的识别记录（{old}）这次没复制成：{error}。下次打开 Kotone 会再试，原来的记录没动"
        ))
    }

    /// 频道切换、文字处理那几个键搬过来时那一笔的后半句（[`super::hotkeys`] 接在“……照旧”后面）。外壳升级时替玩家确认成了（记
    /// [`KEYS_CONFIRMED`]），或者本来就不用确认，就把这半句去掉再记（第 4 步 10c：不然紧跟着“替你确认过了”自相矛盾）；这里的原文不改。
    pub const CONFIRM_FIRST: &str =
        "；它会改 Kotone 这边的设置，第一次按之前要去「插件」→「语音输入法」确认一次";

    /// 搬过来键的附带自动化替玩家确认过了。
    /// [`KEYS_CONFIRMED`] 算哪一类：照搬。
    pub const KEYS_CONFIRMED_KIND: Kind = Kind::Carried;
    pub const KEYS_CONFIRMED: &str = "以前的频道切换、文字处理的键照旧按了就生效：升级时替你在「插件」→「语音输入法」确认过了（新装的第一次用前要确认一次）";

    /// 搬过来键的附带自动化没确认成（`why`），玩家第一次按以前要自己确认。
    /// 变化（要玩家确认一次才照旧）。
    pub fn keys_need_confirming(why: &str) -> Said {
        Said::changed(format!(
            "以前的频道切换、文字处理的键搬过来了，但第一次按之前还要去「插件」→「语音输入法」确认一次（{why}）"
        ))
    }

    /// 旧键 `key` 上带过来的字段 `field`（[`super::STRIPPABLE`] 之一）不合现在的规矩、去掉了；`old` 是原来的值。
    /// 去掉了的（恢复默认那一类）。
    pub fn field_dropped(key: &str, field: &str, old: &Value) -> Said {
        Said::reset(format!(
            "以前的键 {key} 上的{}（{old}）不合现在的规矩，没带过来",
            if field == "label" { "名字" } else { "编号" }
        ))
    }

    /// 玩家在新版里把“语音输入”的方式改成了 `now`，没换回以前的 `old`。
    /// 变化（新版里选的照留，以前的没换回来）。
    pub fn mode_kept(now: &str, old: &str) -> Said {
        Said::changed(format!(
            "你在新版里把“语音输入”的方式改成了“{now}”，没换回以前的“{old}”"
        ))
    }

    /// 以前的方式 `mode` 没写进“语音输入”（`why`）。
    /// 出错。
    pub fn mode_not_written(mode: &str, why: &str) -> Said {
        Said::error(format!(
            "以前的语音输入方式“{mode}”没写进“语音输入”（{why}）：去「自动化」页自己选一下"
        ))
    }

    /// 自带的自动化 `name` 的键 `key` 和别的键冲突（`why`），没绑上。
    /// 出错。
    pub fn key_refused(name: &str, key: &str, why: &str) -> Said {
        Said::error(format!(
            "「语音输入法」插件带的自动化“{name}”的键 {key} 没绑上：{why}。去「设置 → 热键」给它换一个键"
        ))
    }

    /// 这次没搬成（`why`），下次启动再搬。
    /// 出错。
    pub fn not_moved(why: &str) -> Said {
        Said::error(format!(
            "以前语音输入法的键这次没搬成（{why}）：下次打开 Kotone 再搬；在那之前「语音输入法」先用新装的 CapsLock"
        ))
    }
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

    // ---------------------------------------------------------------- 键和方式（第 4 步 2c）

    fn all(_: &str) -> bool {
        true
    }

    fn plan_of(stored: Value, bindings: Value) -> Option<HotkeyPlan> {
        hotkeys(
            stored.as_object().unwrap(),
            bindings.as_array().unwrap(),
            &all,
        )
    }

    /// 照计划改完的样子（外壳做的那一步：整张表换掉、旧字段去掉）。
    fn applied(stored: &Value, plan: &HotkeyPlan) -> (Value, Value) {
        let mut stored = stored.as_object().unwrap().clone();
        for field in &plan.drop_fields {
            stored.remove(field);
        }
        (Value::Object(stored), Value::Array(plan.bindings.clone()))
    }

    const CALL: &str = r#"{"key": "Ctrl+Backquote", "command": "kotone.call"}"#;

    fn call() -> Value {
        serde_json::from_str(CALL).unwrap()
    }

    /// 没有旧东西（新装、已经搬过）：什么都不做。新装时绑的 CapsLock 不算旧的。
    #[test]
    fn nothing_old_moves_nothing() {
        assert_eq!(plan_of(json!({}), json!([call()])), None);
        assert_eq!(
            plan_of(
                json!({"polish": true}),
                json!([call(), {"key": "CapsLock", "automation": "voice-input.talk", "press": "hold", "id": "a1"}])
            ),
            None
        );
    }

    /// 0.1.x（没有热键表里的旧条目）：说话键和四个键从插件设置里的旧字段搬，接在表的最后；方式写进“语音输入”的参数；
    /// 空的键不绑；旧字段（连输入条）都去掉，输入条设过的记一笔；会改设置的三条写明第一次用前要确认。
    #[test]
    fn a_0_1_config_moves_its_keys_and_mode() {
        let stored = json!({
            "hotkey": {"key": "F8", "mode": "toggle"},
            "interactionMode": "dictation",
            "autoSend": false,
            "channelCycleHotkey": "Shift+CapsLock",
            "resendLastHotkey": "Alt+R",
            "togglePostProcessingHotkey": "",
            "cyclePostProcessingHotkey": "Alt+O",
            "overlay": {"visibility": "never", "style": "capsule"},
            "polish": true
        });
        let plan = plan_of(stored.clone(), json!([call()])).unwrap();
        assert_eq!(
            Value::Array(plan.bindings.clone()),
            json!([
                call(),
                {"key": "F8", "automation": "voice-input.talk", "press": "hold"},
                {"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"},
                {"key": "Alt+R", "automation": "voice-input.resend-last", "press": "tap"},
                {"key": "Alt+O", "automation": "voice-input.cycle-processing", "press": "tap"}
            ])
        );
        assert_eq!(plan.added, [1, 2, 3, 4]);
        assert_eq!(plan.talk_mode, Some("录音笔"));
        assert_eq!(plan.no_default, ["voice-input.talk"]);
        assert!(plan.later.is_empty());
        let mut dropped = plan.drop_fields.clone();
        dropped.sort();
        assert_eq!(
            dropped,
            [
                "autoSend",
                "channelCycleHotkey",
                "cyclePostProcessingHotkey",
                "hotkey",
                "interactionMode",
                "overlay",
                "resendLastHotkey",
                "togglePostProcessingHotkey"
            ]
        );
        let notes = plan.notes.join("\n");
        assert!(notes.contains("说话键 F8（录音笔）照旧"), "{notes}");
        assert!(notes.contains("不填 Key 也能用"), "{notes}");
        assert!(notes.contains("输入条"), "{notes}");
        assert!(
            notes.contains("「频道切换热键」Shift+CapsLock 照旧"),
            "{notes}"
        );
        assert_eq!(
            notes.matches("确认一次").count(),
            2,
            "切换频道、换一种处理；重发不用：{notes}"
        );
        // 再来一次：没有可搬的（只做一次）
        let (stored, bindings) = applied(&stored, &plan);
        assert_eq!(stored, json!({"polish": true}));
        assert_eq!(plan_of(stored, bindings), None);
    }

    /// 0.1 缺字段时照 0.1 的缺省：说话键 CapsLock；说话键的旧字段在（是一份 0.1 的配置）时频道切换 Shift+CapsLock；没有
    /// `interactionMode`（0.1.5 起按对讲机）是按住说话。
    #[test]
    fn missing_0_1_fields_mean_the_0_1_defaults() {
        let plan = plan_of(json!({"autoSend": false}), json!([])).unwrap();
        assert_eq!(
            Value::Array(plan.bindings),
            json!([{"key": "CapsLock", "automation": "voice-input.talk", "press": "hold"}])
        );
        assert_eq!(plan.talk_mode, Some("按住说话"));
        let plan = plan_of(json!({"hotkey": {"key": "F8", "mode": "hold"}}), json!([])).unwrap();
        assert_eq!(
            Value::Array(plan.bindings),
            json!([
                {"key": "F8", "automation": "voice-input.talk", "press": "hold"},
                {"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"}
            ])
        );
    }

    /// 方式的对照（ADR 070 / 072）：0.1 的四种、rc 热键表那一条上的五种（含“自动”）、0.1 的自定义组合（`interactionMode: null`，
    /// 照 `hotkey.mode` + `autoSend`）都换成“语音输入”参数认得的中文选项；对不上五种的记一笔。
    #[test]
    fn every_old_mode_has_a_talk_option() {
        let talk = crate::AUTOMATIONS
            .iter()
            .find(|(file, _)| *file == "talk.luau")
            .unwrap()
            .1;
        let options = talk
            .lines()
            .find(|l| l.starts_with("options = [\"按住说话\""))
            .expect("方式的选项");
        for (old, new) in [
            ("push-to-talk", "按住说话"),
            ("hold", "按住说话"),
            ("auto", "自动"),
            ("one-shot", "说一句就走"),
            ("dictation", "录音笔"),
            ("solo", "一直听"),
            ("continuous", "一直听"),
            ("call", "一直听"),
        ] {
            assert_eq!(mode_from_old(old), Some(new), "{old}");
            assert!(
                options.contains(&format!("\"{new}\"")),
                "{new} 不在 {options}"
            );
        }
        assert_eq!(mode_from_old("hands-free"), None);
        for (hotkey_mode, auto_send, mode, noted) in [
            ("hold", true, "按住说话", false),
            ("toggle", false, "录音笔", false),
            // 保守：留着发前确认
            ("hold", false, "录音笔", true),
            ("toggle", true, "录音笔", true),
        ] {
            let plan = plan_of(
                json!({"hotkey": {"key": "F8", "mode": hotkey_mode}, "interactionMode": null, "autoSend": auto_send}),
                json!([]),
            )
            .unwrap();
            assert_eq!(plan.talk_mode, Some(mode), "{hotkey_mode} {auto_send}");
            assert_eq!(
                plan.notes.iter().any(|n| n.contains("自定义")),
                noted,
                "{:?}",
                plan.notes
            );
        }
        let plan = plan_of(
            json!({"hotkey": {"mode": "hold"}, "interactionMode": null, "autoSend": false}),
            json!([]),
        )
        .unwrap();
        assert!(
            plan.notes
                .iter()
                .any(|n| n.contains("想松开就发，把方式换成“按住说话”")),
            "{:?}",
            plan.notes
        );
        let plan = plan_of(json!({"interactionMode": "hands-free"}), json!([])).unwrap();
        assert_eq!(plan.talk_mode, Some("按住说话"));
        assert!(plan.notes.iter().any(|n| n.contains("认不出来")));
        let plan = plan_of(json!({"interactionMode": "solo"}), json!([])).unwrap();
        assert_eq!(plan.talk_mode, Some("一直听"));
        assert!(plan
            .notes
            .iter()
            .any(|n| n.contains("一直不开口也会自己停")));
    }

    /// rc（热键表里有 `voice-input.*` 命令）：照热键表搬，原地换掉；一个命令的几个键都搬，`when`、名字、`id` 照留；第一个键的方式
    /// （那一条上写的“自动”，没写的用全局的）写进参数，方式不一样的键带 `args.mode`；插件设置里的镜像字段不再看、一起去掉。
    #[test]
    fn rc_bindings_move_in_place_with_their_own_modes() {
        let stored = json!({
            "hotkey": {"key": "CapsLock", "mode": "hold"},
            "interactionMode": "push-to-talk",
            "channelCycleHotkey": "Shift+CapsLock",
            "resendLastHotkey": "Alt+R"
        });
        let bindings = json!([
            {"key": "CapsLock", "command": "voice-input.talk", "mode": "auto", "when": "game"},
            call(),
            {"key": "F9", "command": "voice-input.talk", "when": "game:lol", "label": "第二个说话键"},
            {"key": "Shift+CapsLock", "command": "voice-input.channel-cycle"},
            {"key": "Ctrl+1", "command": "kotone.call", "say": "看看小地图", "id": "q1"}
        ]);
        let plan = plan_of(stored.clone(), bindings).unwrap();
        assert_eq!(
            Value::Array(plan.bindings.clone()),
            json!([
                {"key": "CapsLock", "automation": "voice-input.talk", "press": "hold", "when": "game"},
                {"key": "F9", "automation": "voice-input.talk", "press": "hold", "when": "game:lol",
                 "label": "第二个说话键", "args": {"mode": "按住说话"}},
                call(),
                {"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"},
                {"key": "Ctrl+1", "command": "kotone.call", "say": "看看小地图", "id": "q1"}
            ])
        );
        assert_eq!(plan.added, [0, 1, 3]);
        assert_eq!(plan.talk_mode, Some("自动"));
        // rc 的“重发”没在表里（没绑）：镜像字段里的 Alt+R 不算数
        assert!(plan.bindings.iter().all(|b| b["key"] != "Alt+R"));
        let (stored, bindings) = applied(&stored, &plan);
        assert_eq!(stored, json!({}));
        assert_eq!(plan_of(stored, bindings), None);
    }

    /// 新版里已经绑过的不覆盖：玩家给“语音输入”绑了自己的键，旧说话键不搬、方式不动、记一笔；新装时绑的 CapsLock（没碰过）
    /// 换成旧的说话键，最后只绑旧的；另外四条有键的也不搬。
    #[test]
    fn keys_bound_in_the_new_version_are_kept() {
        let stored = json!({"hotkey": {"key": "F8"}, "interactionMode": "one-shot", "channelCycleHotkey": "Shift+CapsLock"});
        let theirs =
            json!({"key": "F7", "automation": "voice-input.talk", "press": "hold", "id": "a9"});
        let their_channel =
            json!({"key": "F6", "automation": "voice-input.channel-next", "press": "tap"});
        let plan = plan_of(stored.clone(), json!([theirs, their_channel])).unwrap();
        assert_eq!(
            Value::Array(plan.bindings.clone()),
            json!([theirs, their_channel])
        );
        assert!(plan.added.is_empty());
        assert_eq!(plan.talk_mode, None);
        let notes = plan.notes.join("\n");
        assert!(notes.contains("F8 没搬") && notes.contains("F7"), "{notes}");
        assert!(
            notes.contains("Shift+CapsLock 没搬") && notes.contains("F6"),
            "{notes}"
        );
        assert!(plan.drop_fields.contains(&"hotkey".to_string()));

        let default = json!({"key": "CapsLock", "automation": "voice-input.talk", "press": "hold", "id": "a1"});
        let plan = plan_of(stored, json!([call(), default])).unwrap();
        assert_eq!(
            Value::Array(plan.bindings),
            json!([
                call(),
                {"key": "F8", "automation": "voice-input.talk", "press": "hold"},
                {"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"}
            ]),
            "只绑旧的 F8，新装的 CapsLock 去掉"
        );
        assert_eq!(plan.talk_mode, Some("说一句就走"));
    }

    /// 以前没设说话键：升级以后照旧没绑（新装时的 CapsLock 不绑，[`HotkeyPlan::no_default`]），记一笔怎么绑。
    #[test]
    fn an_unbound_old_talk_key_stays_unbound() {
        let default = json!({"key": "CapsLock", "automation": "voice-input.talk", "press": "hold"});
        let plan = plan_of(
            json!({"hotkey": {"key": "", "mode": "hold"}, "interactionMode": "push-to-talk", "channelCycleHotkey": ""}),
            json!([call(), default]),
        )
        .unwrap();
        assert_eq!(Value::Array(plan.bindings), json!([call()]));
        assert_eq!(plan.no_default, ["voice-input.talk"]);
        assert_eq!(plan.talk_mode, None);
        assert!(
            plan.notes.iter().any(|n| n.contains("以前没设说话键")),
            "{:?}",
            plan.notes
        );
    }

    /// 插件带的自动化这次没读进来（没有实例）：那几条原样留着（旧条目、旧字段），下次启动再搬；全都没有就什么都不做。
    #[test]
    fn automations_not_read_in_yet_wait_for_the_next_start() {
        let stored = json!({"hotkey": {"key": "F8"}, "interactionMode": "solo", "resendLastHotkey": "Alt+R"});
        let none = hotkeys(stored.as_object().unwrap(), &[], &|_| false);
        assert_eq!(none, None);
        let no_talk = |id: &str| id != TALK;
        let bindings = [json!({"key": "F8", "command": "voice-input.talk"})];
        let plan = hotkeys(stored.as_object().unwrap(), &bindings, &no_talk).unwrap();
        assert_eq!(plan.later, [TALK]);
        assert_eq!(plan.talk_mode, None);
        assert!(plan.no_default.is_empty());
        assert_eq!(
            Value::Array(plan.bindings.clone()),
            json!([{"key": "F8", "command": "voice-input.talk"}]),
            "旧条目留着"
        );
        assert!(plan
            .drop_fields
            .iter()
            .all(|f| !OLD_TALK_FIELDS.contains(&f.as_str())));
        // 下次启动有了：接着搬
        let (stored, bindings) = applied(&stored, &plan);
        let plan = plan_of(stored, bindings).unwrap();
        assert_eq!(plan.talk_mode, Some("一直听"));
        assert_eq!(
            Value::Array(plan.bindings),
            json!([{"key": "F8", "automation": "voice-input.talk", "press": "hold"}])
        );
    }

    /// 边角（第 2c 期审查 7）：`hotkey` 有但没写 `key` 时是 0.1 的缺省 CapsLock（写着空的才是没绑）；rc 热键表那一条写的方式认不出来
    /// 的照全局的、记一笔。
    #[test]
    fn odd_old_values() {
        let plan = plan_of(json!({"hotkey": {"mode": "hold"}}), json!([])).unwrap();
        assert_eq!(plan.bindings[0]["key"], "CapsLock");
        let plan = plan_of(
            json!({"interactionMode": "one-shot"}),
            json!([{"key": "F9", "command": "voice-input.talk", "mode": "walkie"}]),
        )
        .unwrap();
        assert_eq!(plan.talk_mode, Some("说一句就走"));
        assert!(
            plan.notes
                .iter()
                .any(|n| n.contains("F9（“walkie”）") && n.contains("认不出来")),
            "{:?}",
            plan.notes
        );
    }
}
