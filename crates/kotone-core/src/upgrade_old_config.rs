//! 读 0.2 以前的配置时的那几样迁移（ADR 072“文件挪到哪”：`settings.rs` 里的旧迁移函数挪到这里，入口是
//! [`super::read_file_json`] / [`super::read_settings`]）。原样挪过来，一行没改（只把可见性改成 `pub(crate)`）。
//!
//! **为什么还在读配置时跑（不只在 0.2 升级那一次跑）**：
//! - 读配置的那条路（`settings::load_from`）也是存盘时核对“只存非默认”的那一份读回来一样的路（`settings::file_json`，ADR 073）：
//!   [`crate::config::overrides::PINNED`] 那几项一直写，就是因为这里有几样迁移看“文件里有没有这一项”；
//! - 装回 rc.17 又升回来（rc.17 存盘时丢掉了 `configVersion`、把 0.2 的配置照它的样子写回去）、玩家或别的工具手改过
//!   `config.json`、Kotone 自己的命令行和工具服务在升级以前读写过配置：这些都要照旧认得旧写法；
//! - 都是“认出旧写法才改、新写法原样不动”的（再跑一遍什么都不改，测试锁着），在 0.2 的配置上跑是空操作。
//!
//! 所以这里只是换了个家、统一一个入口；“0.2 以前的配置第一次启动”这件事（备份、写 `configVersion`）看 [`super::to_0_2`]。

use super::super::settings::{merge_json_objects, Settings};

/// 0.1.x 从未写过 Agent、工具服务或呼叫键迁移标记。已试用过 0.2 的配置保留现状。
///
/// 提醒助手退掉以后（ADR 052），她的连接和呼叫键只在 `assistant.connectionId` / `assistant.hotkey`。
/// 旧配置里的 `ui.legacyUpgrade`（“只用语音输入”的老用户模式，ADR 056 第 3 期删掉）程序不再用，
/// 只在这里当一次性的迁移线索读，不再写回（`UiConfig` 没有这个字段，保存时就没了）：
/// - `optedIn`（启用了她）：两个字段换成 `companionBindings` 里她自己的；
/// - 0.1.x（没有这个字段）、`pending` / `dismissed`（还没启用她）：两个字段原来是旧提醒助手的连接和键，清空，
///   旧连接不会变成她的模型（连接本身还在「API 连接」里）；以前启用过又选回只用语音输入的，
///   `companionBindings` 一样去掉。
///
/// `companionBindings` 读完就去掉。0.1.x 升级怎么搬由 ADR 072 定（`upgrade.rs` 替掉这些迁移函数）。
pub(crate) fn migrate_legacy_upgrade_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let has_agent_settings = object.contains_key("agent")
        || object.contains_key("toolService")
        || object
            .get("assistant")
            .and_then(|assistant| assistant.get("callHotkeyDefaulted"))
            .is_some();
    let legacy = object
        .get_mut("ui")
        .and_then(|ui| ui.as_object_mut())
        .and_then(|ui| ui.remove("legacyUpgrade"));
    let opted_in = match legacy.as_ref().and_then(|value| value.as_str()) {
        None if !has_agent_settings => false,
        Some("pending" | "dismissed") => false,
        Some("optedIn") => true,
        _ => return,
    };
    let Some(assistant) = object
        .entry("assistant")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
    else {
        return;
    };
    let bindings = assistant.remove("companionBindings");
    let hers = |field: &str| {
        bindings
            .as_ref()
            .and_then(|bindings| bindings.get(field))
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string()
    };
    // 还没启用她的一律清空
    let (hotkey, connection_id) = if opted_in {
        (hers("hotkey"), hers("connectionId"))
    } else {
        (String::new(), String::new())
    };
    assistant.insert("hotkey".into(), hotkey.into());
    assistant.insert("connectionId".into(), connection_id.into());
}

/// 默认呼叫键从 ` 改成 Ctrl+`（[`crate::assistant::CALL_HOTKEY_REVISION`]）：更早的配置里还是旧默认的
/// 呼叫键跟着改，并记上版本，之后玩家自己设回 ` 不会再被改。在 [`migrate_legacy_upgrade_json`] 之后跑：
/// 0.1.x 升级用户的呼叫键那时已经搬到 `assistant.hotkey`（还没启用她的是空的）。
pub(crate) fn migrate_call_hotkey_json(user: &mut serde_json::Value) {
    use crate::assistant::{CALL_HOTKEY_REVISION, DEFAULT_CALL_HOTKEY, OLD_DEFAULT_CALL_HOTKEY};
    let Some(assistant) = user
        .get_mut("assistant")
        .and_then(|assistant| assistant.as_object_mut())
    else {
        return;
    };
    let revision = assistant
        .get("callHotkeyRevision")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    if revision >= u64::from(CALL_HOTKEY_REVISION) {
        return;
    }
    if let Some(value) = assistant
        .get_mut("hotkey")
        .filter(|value| value.as_str() == Some(OLD_DEFAULT_CALL_HOTKEY))
    {
        *value = DEFAULT_CALL_HOTKEY.into();
    }
    assistant.insert("callHotkeyRevision".into(), CALL_HOTKEY_REVISION.into());
}

/// 通话（ADR 033）取代“回答完接着听”：以前把接着听关掉（`followUpSeconds: 0`）的玩家不想她一直听，
/// 新字段缺省成“不通话”；其余用缺省 30 秒。已经有 `callIdleSeconds` 的不动。
pub(crate) fn migrate_call_idle_json(user: &mut serde_json::Value) {
    let Some(assistant) = user
        .get_mut("assistant")
        .and_then(|assistant| assistant.as_object_mut())
    else {
        return;
    };
    if assistant.contains_key("callIdleSeconds") {
        return;
    }
    if assistant.get("followUpSeconds").and_then(|v| v.as_u64()) == Some(0) {
        assistant.insert("callIdleSeconds".into(), 0.into());
    }
}

/// 呼叫以后怎么听的缺省改成了自动（ADR 054），只给新装：配置文件里没有 `assistant.callMode` 的老用户照旧是说一句就走，
/// 读取时写明（旧版本认识这个值）。玩家选过的不动。
pub(crate) fn migrate_call_mode_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let Some(assistant) = object
        .entry("assistant")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
    else {
        return;
    };
    assistant
        .entry("callMode")
        .or_insert_with(|| "one-shot".into());
}

/// 插件重构（ADR 038）：旧的 `lol.enabled`（ADR 035，英雄联盟对局数据）搬到 `plugins.lol.sources.client`
/// （英雄联盟插件的“读客户端数据”开关）。已经有新字段的按新字段；旧段落读完就丢掉，下次保存不再写
/// （旧版本读不到 `lol` 时按默认“开”，这是装回旧版的代价）。
pub fn migrate_plugins_json(user: &mut serde_json::Value) {
    park_retired_game_voice_json(user);
    migrate_music_json(user);
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let Some(old) = object.remove("lol") else {
        return;
    };
    let Some(enabled) = old.get("enabled").and_then(|v| v.as_bool()) else {
        return;
    };
    let plugins = object
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}));
    let Some(lol) = plugins
        .as_object_mut()
        .map(|p| p.entry("lol").or_insert_with(|| serde_json::json!({})))
        .and_then(|lol| lol.as_object_mut())
    else {
        return;
    };
    let Some(sources) = lol
        .entry("sources")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
    else {
        return;
    };
    sources.entry("client").or_insert(enabled.into());
}

/// 放歌（`music` 段：音质、音量，ADR 034）搬进放歌插件（ADR 038 第 4 步）：→ `plugins.music.settings`；
/// 左侧栏里的音乐页（`music`）成了插件页（`plugin:music`）。新字段已经有了的不覆盖。
pub(crate) fn migrate_music_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    if let Some(serde_json::Value::Object(old)) = object.remove("music") {
        if !old.is_empty() {
            let plugins = object
                .entry("plugins")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(settings) = plugins
                .as_object_mut()
                .map(|p| p.entry("music").or_insert_with(|| serde_json::json!({})))
                .and_then(|p| p.as_object_mut())
                .map(|p| p.entry("settings").or_insert_with(|| serde_json::json!({})))
                .and_then(|s| s.as_object_mut())
            {
                for (key, value) in old {
                    settings.entry(key).or_insert(value);
                }
            }
        }
    }
    let sidebar = object
        .get_mut("ui")
        .and_then(|ui| ui.get_mut("sidebar"))
        .and_then(|s| s.as_object_mut());
    if let Some(sidebar) = sidebar {
        for key in ["order", "hidden"] {
            if let Some(serde_json::Value::Array(ids)) = sidebar.get_mut(key) {
                for id in ids.iter_mut() {
                    if id.as_str() == Some("music") {
                        *id = serde_json::Value::String("plugin:music".into());
                    }
                }
            }
        }
    }
}

/// 0.2 以前的游戏语音（`voiceChat` 段，ADR 020）：读配置时原样挪进 `plugins.game-voice.settings.voiceChat`（名字不变、程序不读，
/// 只带着走；已经有了的以那里为准）。换成游戏语音插件的开关和设置（`enabled` → 插件开关，`includeMic` / `micDeviceId` /
/// `micGain` → 插件设置，记下的原来的默认麦克风 → 插件数据目录）在插件里做（`kotone_plugin_game_voice::upgrade`，外壳启动时调，
/// 第 4 步 3b；以前这里的 `migrate_voice_chat_json` 挪过去了，本体不认插件的设置）。
pub fn park_retired_game_voice_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let Some(old) = object.remove(RETIRED_GAME_VOICE) else {
        return;
    };
    let plugins = object
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}));
    let Some(settings) = plugins
        .as_object_mut()
        .map(|p| {
            p.entry(GAME_VOICE_PLUGIN)
                .or_insert_with(|| serde_json::json!({}))
        })
        .and_then(|p| p.as_object_mut())
        .map(|p| p.entry("settings").or_insert_with(|| serde_json::json!({})))
        .and_then(|s| s.as_object_mut())
    else {
        return;
    };
    settings
        .entry(RETIRED_GAME_VOICE.to_string())
        .or_insert(old);
}

/// 0.1.x 游戏语音存在顶层的那一段（[`park_retired_game_voice_json`]）。
pub const RETIRED_GAME_VOICE: &str = "voiceChat";
pub(crate) const GAME_VOICE_PLUGIN: &str = "game-voice";

pub(crate) const VOICE_INPUT_PLUGIN: &str = "voice-input";

/// 语音输入删掉以后（ADR 056 第 2 期）程序不再读、但 0.2.0 升级要搬的旧字段（ADR 072 搬迁表“说话键（含方式）和
/// 频道切换、重发、文字处理的键”那一行，和悬浮窗）。读配置时从顶层原样挪进 `plugins.voice-input.settings`，名字不变，
/// 只带着走、程序不读；插件设置照原样存，所以每次保存照样写回。ADR 072 从那里搬。
///
/// 这几项 rc.17 自己就存在 `plugins.voice-input.settings` 下面，顶层的只会是 0.1.x 写的：那里已经有了，以那里为准。
///
/// 文字处理（`postProcessing`）和识别记录（`history`）的设置 ADR 070 第 1 期搬进了语音输入插件（`plugins/voice-input`），本体
/// 不再读：以前它们读的时候搬回顶层、存的时候寄存回去；现在和这几项一样只带着走，语音输入插件升级时换成它自己的设置字段、
/// 去掉这两个旧键（`kotone_plugin_voice_input::upgrade`，外壳启动时调）。
pub const RETIRED_VOICE_INPUT_IN_PLUGIN: &[&str] = &[
    "overlay",
    "channelCycleHotkey",
    "resendLastHotkey",
    "togglePostProcessingHotkey",
    "cyclePostProcessingHotkey",
    "postProcessing",
    "history",
];
/// 这三项（说话键和它的方式、交互方式、旧的自动发送）rc.17 一直写在顶层：顶层有就以顶层为准（装回 rc.17 改过的也算数）。
pub const RETIRED_VOICE_INPUT_AT_TOP: &[&str] = &["hotkey", "interactionMode", "autoSend"];

/// 读：把 [`RETIRED_VOICE_INPUT_IN_PLUGIN`]、[`RETIRED_VOICE_INPUT_AT_TOP`] 从顶层挪进 `plugins.voice-input.settings`。
pub fn park_retired_voice_input_json(user: &mut serde_json::Value) {
    let Some(object) = user.as_object_mut() else {
        return;
    };
    let moved: Vec<(&str, serde_json::Value, bool)> = RETIRED_VOICE_INPUT_IN_PLUGIN
        .iter()
        .map(|key| (*key, false))
        .chain(RETIRED_VOICE_INPUT_AT_TOP.iter().map(|key| (*key, true)))
        .filter_map(|(key, top_wins)| object.remove(key).map(|v| (key, v, top_wins)))
        .collect();
    if moved.is_empty() {
        return;
    }
    let plugins = object
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}));
    let Some(settings) = plugins
        .as_object_mut()
        .map(|p| {
            p.entry(VOICE_INPUT_PLUGIN)
                .or_insert_with(|| serde_json::json!({}))
        })
        .and_then(|p| p.as_object_mut())
        .map(|p| p.entry("settings").or_insert_with(|| serde_json::json!({})))
        .and_then(|s| s.as_object_mut())
    else {
        return;
    };
    for (key, value, top_wins) in moved {
        if top_wins {
            settings.insert(key.to_string(), value);
        } else {
            settings.entry(key.to_string()).or_insert(value);
        }
    }
}

/// 旧家族引擎 id / `online-asr` 伞：加载时改写成现在的引擎 id，并把旧键选项抄到新键。
pub(crate) fn migrate_legacy_engine_ids(s: &mut Settings) {
    let from = s.stt_engine.clone();
    let to = match from.as_str() {
        "sherpa-onnx-x-asr-zh-en" => "sherpa-streaming",
        "sherpa-onnx-sensevoice" | "sherpa-onnx-funasr-nano" => "sherpa-offline",
        "online-asr" => {
            let hinted = s
                .engine_options
                .get("online-asr")
                .and_then(|v| v.get("model"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if s.active_model_id == "volcano-asr" || hinted == "volcano-asr" {
                "volcano-asr"
            } else if s.active_model_id == "iflytek-asr" || hinted == "iflytek-asr" {
                "iflytek-asr"
            } else {
                "volcano-asr"
            }
        }
        _ => return,
    };
    copy_engine_options_key(&mut s.engine_options, &from, to);
    if s.active_model_id.trim().is_empty() {
        if let Some(model) = s
            .engine_options
            .get(&from)
            .and_then(|v| v.get("model"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            s.active_model_id = model.to_string();
        }
    }
    s.stt_engine = to.to_string();
}

pub(crate) fn copy_engine_options_key(opts: &mut serde_json::Value, from: &str, to: &str) {
    let Some(src) = opts.get(from).cloned() else {
        return;
    };
    if from == to {
        return;
    }
    if !opts.is_object() {
        *opts = serde_json::json!({});
    }
    let Some(base) = opts.as_object_mut() else {
        return;
    };
    let dest = base
        .entry(to.to_string())
        .or_insert_with(|| serde_json::json!({}));
    merge_json_objects(dest, &src);
}
