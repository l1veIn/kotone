//! 设置命令：读取 / 更新设置（含热键重新注册）、麦克风、语音识别引擎与选项。

use super::hearing as runtime;
use crate::companion::{fillers, roles};
use crate::*;

#[tauri::command]
pub(crate) fn get_settings(state: tauri::State<SharedState>) -> Settings {
    state.settings.read().unwrap().clone()
}

/// 启动时配置恢复诊断；主设置页读取后以 toast 明确告知用户备份路径。
#[tauri::command]
pub(crate) fn get_settings_load_warning(state: tauri::State<SharedState>) -> Option<String> {
    state.settings_load_warning.lock().unwrap().take()
}

/// 补丁会不会改到热键（热键表、旧的热键字段、呼叫键和快捷指令所在的 `assistant`、插件开关、0.1.x 升级状态）。
fn touches_hotkeys(patch: &serde_json::Value) -> bool {
    const KEYS: &[&str] = &[
        "hotkeys",
        "assistant",
        "plugins",
        "ui",
        "automationStopHotkey",
        "radialMenu",
    ];
    patch
        .as_object()
        .is_some_and(|object| KEYS.iter().any(|key| object.contains_key(*key)))
}

fn hotkey_registration_changed(old: &Settings, next: &Settings) -> bool {
    old.hotkey_backend != next.hotkey_backend
        || old.call_hotkey() != next.call_hotkey()
        // 方式（ADR 054）：呼叫键选了自动 / 按住说话要按住登记
        || old.assistant.effective_call_mode() != next.assistant.effective_call_mode()
        // 热键表（ADR 040 D8）：上面的旧字段都是它的镜像，表里别的条目（更新的版本写的）变了也重新算一遍；
        // 自己加的（快捷指令……，第 3 期）键变了、加了 / 删了一条、换了种类都要重新登记（共享资源评估第二节第 13 条），
        // 说的话、自动化的入参按下时才读，不用
        || hotkey_table_changed(old, next)
        || old.radial_menu.enabled != next.radial_menu.enabled
        || old.radial_menu.hotkey != next.radial_menu.hotkey
}

/// 热键表里登记要看的那部分变了没有（[`kotone_core::hotkey_custom::registration_view`]）。
fn hotkey_table_changed(old: &Settings, next: &Settings) -> bool {
    use kotone_core::hotkey_custom::registration_view;
    registration_view(&old.hotkeys) != registration_view(&next.hotkeys)
}

/// 应用级热键（停下、不用听的自己加的）变化：与“听”就绪没有无关，必须重注册。
fn app_hotkey_changed(old: &Settings, next: &Settings) -> bool {
    old.automation_stop_hotkey != next.automation_stop_hotkey
        || old.radial_menu.enabled != next.radial_menu.enabled
        || old.radial_menu.hotkey != next.radial_menu.hotkey
        // 谁先拿到键按表的顺序算（ADR 040 D6）：呼叫键变了，停下热键可能从“被占了”变成能登记；
        // 自己加的不用听的（运行自动化、以前加的调工具）也随应用登记
        || hotkey_table_changed(old, next)
        // 它们能不能按看权限和插件开关（含第三方插件的信任）：变了重新算谁登记
        || (super::hotkey_bind::has_tool_bindings(next)
            && (old.agent.permissions != next.agent.permissions || old.plugins != next.plugins))
}

/// 局部更新配置；热键变化时触发重注册
#[tauri::command]
pub(crate) fn update_settings(
    app: AppHandle,
    state: tauri::State<SharedState>,
    patch: serde_json::Value,
) -> Result<Settings, String> {
    apply_update(app, state, patch, &[])
}

/// 补丁（界面的通用保存、她和外部 Agent 的 `settings.update`、「设置 → 热键」的加 / 改 / 删）走这一条路：校验、对齐热键表、
/// 冲突、登记。`expect`（`config.set` / `config.revert` 用）：这几个路径存之前应该是的值，在事务里再比一次，不一样整个不存
/// （`kotone_core::config::ops::check_expected`）。
fn apply_update(
    app: AppHandle,
    state: tauri::State<SharedState>,
    patch: serde_json::Value,
    expect: &[(String, serde_json::Value)],
) -> Result<Settings, String> {
    let hearing_manager = app.try_state::<runtime::HearingManager>();
    let configuration_guard = hearing_manager.as_ref().map(|m| m.configuration_guard());
    let manager = app.try_state::<HotkeyManager>();
    if patch.get("connections").is_some() {
        return Err("连接请使用专用接口保存，不能写入通用设置".into());
    }
    if patch
        .get("models")
        .and_then(|models| models.get("dir"))
        .is_some()
    {
        return Err("模型目录请使用目录迁移接口修改".into());
    }
    // 输出设置挪到了 output.*（ADR 061 第 5 期）：写旧路径、不再用的路径的补丁不收（不然静悄悄地什么都没改），说明为什么
    if let Some(refusal) = kotone_core::upgrade::stale_setting_in_patch(&patch) {
        return Err(refusal);
    }
    // 改到热键的补丁要查新冲突（和往游戏里按的键也比：发聊天的方法登记里的按键数据，ADR 063 / 069），在设置事务外先取好
    let profiles = touches_hotkeys(&patch).then(super::hotkey_table_cmd::game_chat_keys);
    // Drop the core admission lock before accepting fresh source events, including
    // error/rollback exits. The runtime pause owns no mutex and may outlive apply.
    let mut input_pause = None;
    let mut input_configuration = None;
    let (old, updated, ()) = state.settings_repository.update_with(
        |next| {
            if !expect.is_empty() {
                let current =
                    serde_json::to_value(&*next).map_err(|e| format!("序列化配置失败: {e}"))?;
                kotone_core::config::ops::check_expected(&current, expect)?;
            }
            let previous = next.clone();
            let mut merged =
                serde_json::to_value(&*next).map_err(|e| format!("序列化配置失败: {e}"))?;
            settings::merge_json(&mut merged, &patch);
            // 避让区（ADR 074）读的时候宽容（写坏的丢掉）：这次改到了 output.overlay 就先严格查，写坏的不收、不悄悄丢
            kotone_core::overlay::model::check_patch(&patch, &merged)?;
            *next = serde_json::from_value(merged).map_err(|e| format!("配置项不合法: {e}"))?;
            // 补丁里写进模型配置的 Key（火山 Access Token、讯飞 APISecret……）存进凭据库，不进 config.json（ADR 048）
            kotone_core::model_secrets::take(next, &previous, state.secrets.as_ref())?;
            // 快捷指令的旧写法照旧受旧的限制（最多 8 条、话 1 到 200 字……）：对齐以后旧字段只是表的镜像，先查
            if next.assistant.companion.quick_messages
                != previous.assistant.companion.quick_messages
            {
                next.assistant.companion.validate()?;
            }
            // 热键：旧字段（hotkey.key、快捷指令……）改了就改表，再照表写回（ADR 040 D8）；下面的检查看的是对齐以后的值
            next.reconcile_hotkeys(&previous);
            // 热键只剩两种（ADR 063）：新写进来的“调一个工具”“打开一个页面”不收，说怎么办
            if let Some(error) =
                kotone_core::hotkey_custom::retired_kind_error(&previous.hotkeys, &next.hotkeys)
            {
                return Err(error);
            }
            next.hotkeys.validate_custom()?;
            next.assistant.normalize_voices();
            next.ui.sidebar.normalize();
            // 左侧栏底部给哪个插件（ADR 066 第 3 期）：存的是插件 id，太长的不是 id
            if next.ui.sidebar_app.len() > 64 {
                next.ui.sidebar_app.clear();
            }
            next.assistant.validate()?;
            next.output.validate()?;
            next.radial_menu.validate()?;
            super::hotkey_bind::validate_new_bindings(&previous, next, |id| {
                if let Some(automation) = crate::automation::saved_get(id) {
                    crate::automation::check_manual_binding(&automation)
                        .map_err(|why| format!("配置项不合法：{why}"))?;
                }
                Ok(())
            })?;
            // 新造成的热键冲突不让存（和别的热键、Esc、往游戏里按的键；已经冲突着、这次没动的不拦，ADR 040 D6）
            if let Some(error) = super::hotkey_table_cmd::new_conflict(
                &previous,
                next,
                profiles.as_deref().unwrap_or_default(),
            ) {
                return Err(error);
            }
            // 热键一直登记着（ADR 056）：改了就重新登记，和“听”就绪没有无关
            if hotkey_registration_changed(&previous, next) {
                input_configuration = Some(state.orchestrator.try_input_configuration_guard()?);
                input_pause = hearing_manager.as_ref().map(|m| m.pause_inputs());
                state.orchestrator.invalidate_hotkey_inputs();
            }
            Ok(())
        },
        |old, next| {
            if hotkey_registration_changed(old, next) {
                if let Some(manager) = manager.as_ref() {
                    manager.register_with_settings(&app, next)?;
                }
            }
            if app_hotkey_changed(old, next) {
                if let Some(manager) = manager.as_ref() {
                    manager.apply_app_hotkeys(next);
                }
            }
            // 说话队列的参数（`kotone.output.speech.*`，ADR 073）：在事务里换（几处同时存时不会让晚到的旧值盖掉新值）
            crate::foundation::output::settings_changed(
                &app,
                &old.output.speech,
                &next.output.speech,
            );
            Ok(())
        },
        |old, next| {
            crate::foundation::output::settings_changed(
                &app,
                &next.output.speech,
                &old.output.speech,
            );
            if hotkey_registration_changed(old, next) {
                if let Some(manager) = manager.as_ref() {
                    manager.register_with_settings(&app, old)?;
                }
            }
            if app_hotkey_changed(old, next) {
                if let Some(manager) = manager.as_ref() {
                    manager.apply_app_hotkeys(old);
                }
            }
            Ok(())
        },
    )?;
    drop(input_configuration);
    drop(input_pause);
    drop(configuration_guard);
    if hotkey_registration_changed(&old, &updated) {
        use tauri::Emitter as _;
        let _ = app.emit(
            "kotone://input-config",
            serde_json::json!({ "assistantHotkey": updated.call_hotkey() }),
        );
    }
    process_log::set_recording_enabled(updated.diagnostics.recording);
    // 悬浮窗的小窗改了宽度 / 最高：马上按新的大小重画（显示着的话窗口跟着变）
    crate::foundation::overlay::floating::settings_changed(
        &app,
        &old.output.bubble,
        &updated.output.bubble,
    );
    // 覆盖层的防录屏捕获开关、锁定显示器改了马上生效
    crate::foundation::overlay::settings_changed(
        &app,
        &old.output.overlay,
        &updated.output.overlay,
    );
    // 设置里关了内置浏览器（ADR 038）：开着的网页都关掉（界面上右侧栏的“网页”跟着设置收起来）
    if old.browser.enabled && !updated.browser.enabled {
        crate::companion::browser::switched_off(&app);
    }
    // 插件开了、关了（ADR 067 第 2 期）：它带的自动化跟着跑或不跑
    if old.plugins != updated.plugins {
        crate::automation::bundled::refresh_soon(&app);
    }
    // 当前角色（名字、声音、唤醒词跟着它）
    roles::remember(&updated.agent.role_id);
    // 换了声音 / 角色 / 引擎：填充话按新声音重新合成（ADR 029 §四；没变就只是过一遍缓存）。
    fillers::refresh(&app);
    // 引擎/模型/模式可能经 patch 变更 → restartNeeded 推导依赖最新配置，推送全量状态
    runtime::snapshot_and_emit(&app, None);
    if old.agent.permissions != updated.agent.permissions {
        kotone_core::permissions::store::sync_companion(&updated.agent.permissions);
    }
    // 统一广播设置变更（前端 patchSettings / settings.update / config.set / config.revert 都走这里），
    // 确保主窗口与悬浮窗都能及时同步最新配置（如小窗卡片显示模式、轻流水收纳方式）。
    {
        use tauri::Emitter as _;
        let _ = app.emit("kotone://settings-changed", &updated);
    }
    Ok(updated)
}

/// 后端自己改设置（例如换角色）：和设置页保存一样生效，并通知各窗口刷新。
pub(crate) fn update_settings_from_backend(
    app: &AppHandle,
    patch: serde_json::Value,
) -> Result<Settings, String> {
    update_settings_expecting(app, patch, &[])
}

/// 和 [`update_settings_from_backend`] 一样，存之前在事务里再比一次这几个路径的值（`config.set` / `config.revert`）。
pub(crate) fn update_settings_expecting(
    app: &AppHandle,
    patch: serde_json::Value,
    expect: &[(String, serde_json::Value)],
) -> Result<Settings, String> {
    apply_update(app.clone(), app.state(), patch, expect)
}

#[tauri::command]
pub(crate) fn list_audio_devices() -> Vec<AudioDevice> {
    platform_audio::list_devices()
}

#[tauri::command]
pub(crate) fn set_audio_device(state: tauri::State<SharedState>, id: String) -> Result<(), String> {
    state
        .settings_repository
        .update(|next| {
            next.audio_device_id = id;
            Ok(())
        })
        .map(|_| ())
}

// ---------- STT 引擎（§5.3） ----------

#[tauri::command]
pub(crate) async fn list_stt_engines(
    state: tauri::State<'_, SharedState>,
) -> Result<Vec<EngineInfo>, String> {
    let engines = state.engines.clone();
    tauri::async_runtime::spawn_blocking(move || engines.list_info())
        .await
        .map_err(|error| format!("列举引擎失败：{error}"))
}

#[tauri::command]
pub(crate) fn set_stt_engine(
    app: AppHandle,
    state: tauri::State<SharedState>,
    id: String,
) -> Result<(), String> {
    if state.engines.get(&id).is_none() {
        return Err(format!("未注册的 STT 引擎: {id}"));
    }
    let canonical = kotone_core::stt_ids::canonical_stt_engine(&id).to_string();
    state.settings_repository.update(|next| {
        next.stt_engine = canonical;
        Ok(())
    })?;
    // Running 期间换引擎 → restartNeeded 推导变化，推送全量状态
    runtime::snapshot_and_emit(&app, None);
    Ok(())
}

#[tauri::command]
pub(crate) fn get_engine_options(
    state: tauri::State<SharedState>,
    id: String,
) -> serde_json::Value {
    let guard = state.settings.read().unwrap();
    guard
        .engine_options
        .get(&id)
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

// ---------- 游戏 profile（§5.3） ----------

#[cfg(test)]
mod hotkey_settings_tests {
    use super::{app_hotkey_changed, hotkey_registration_changed};
    use kotone_core::settings::Settings;

    /// 停下热键是应用级热键：它变化时必须被识别为「需要重新落键」（以前用“启动 / 停止本地语音识别”的键举例，ADR 063 第 2 期
    /// 删了它，换成停下热键的旧字段）。
    #[test]
    fn runtime_toggle_hotkey_tracked_separately_from_runtime_hotkeys() {
        let old = Settings::default();
        let mut next = old.clone();
        next.automation_stop_hotkey = "Alt+F10".into();
        assert!(app_hotkey_changed(&old, &next));
        assert!(!hotkey_registration_changed(&old, &next));

        next.hotkey_backend = kotone_core::settings::HotkeyBackend::Llhook;
        assert!(hotkey_registration_changed(&old, &next));
    }

    #[test]
    fn changing_the_call_key_requires_registration_but_not_voice_settings() {
        let old = Settings::default();
        let mut next = old.clone();
        next.assistant.speech_volume = 30;
        assert!(!hotkey_registration_changed(&old, &next));
        next.assistant.hotkey = "F7".into();
        next.reconcile_hotkeys(&old);
        assert!(hotkey_registration_changed(&old, &next));
    }

    fn quick(id: &str, hotkey: &str) -> kotone_core::assistant::QuickMessage {
        kotone_core::assistant::QuickMessage {
            id: id.into(),
            text: "帮我看看队友说了什么".into(),
            hotkey: hotkey.into(),
            ..Default::default()
        }
    }

    /// 旧写法改快捷指令（`settings.update` / 唤醒页）：和桌面端 `update_settings` 一样对齐进热键表。
    fn with_quick(
        old: &Settings,
        edit: impl FnOnce(&mut Vec<kotone_core::assistant::QuickMessage>),
    ) -> Settings {
        let mut next = old.clone();
        edit(&mut next.assistant.companion.quick_messages);
        next.reconcile_hotkeys(old);
        next
    }

    /// 共享资源评估第二节第 13 条：语音识别开着时改快捷指令的键，要立即重新登记。快捷指令在热键表里（第 3 期），
    /// 每条用自己的 id 登记：键变了、加了一条带键的、删了一条、从“说一句”换成“运行自动化”（随识别 → 随应用）都算；
    /// 加了一条没绑键的、只改说的话、只改自动化的入参不算（按下时才读）。
    #[test]
    fn changing_a_quick_message_hotkey_requires_registration() {
        let mut old = Settings::default();
        old.assistant.companion.quick_messages = vec![quick("q1", ""), quick("q2", "F7")];
        old.reconcile_hotkeys(&Settings::default());
        let next = with_quick(&old, |q| q[0].hotkey = "F6".into());
        assert!(hotkey_registration_changed(&old, &next), "绑了一个键");
        let next = with_quick(&old, |q| q[1].hotkey = "F8".into());
        assert!(hotkey_registration_changed(&old, &next), "换了一个键");
        let next = with_quick(&old, |q| {
            q.remove(1);
        });
        assert!(hotkey_registration_changed(&old, &next), "删了一条带键的");
        let next = with_quick(&old, |q| q.push(quick("q3", "F9")));
        assert!(hotkey_registration_changed(&old, &next), "加了一条带键的");
        let next = with_quick(&old, |q| q[1].automation_id = "auto-1".into());
        assert!(
            hotkey_registration_changed(&old, &next) && app_hotkey_changed(&old, &next),
            "换成运行自动化：识别没在跑也登记"
        );
        let next = with_quick(&old, |q| q.push(quick("q3", "")));
        assert!(
            !hotkey_registration_changed(&old, &next),
            "加了一条没绑键的"
        );
        let next = with_quick(&old, |q| q[1].text = "我们推塔".into());
        assert_ne!(next.hotkeys, old.hotkeys, "话在表里改了");
        assert!(!hotkey_registration_changed(&old, &next), "只改了话");
        assert!(!app_hotkey_changed(&old, &next));
    }
}

#[cfg(test)]
mod speech_settings_tests {
    use std::sync::{Arc, RwLock};

    use kotone_core::output::settings::SpeechSettings;
    use kotone_core::settings::{Settings, SettingsRepository};

    use crate::foundation::output::speech::SpeechRuntime;
    use crate::foundation::output::swap_speech;

    /// 说话队列的参数在存设置的事务里换（apply 里换、rollback 里换回，和热键一样）：几处同时存，队列最后用的就是存下来的
    /// 那份（以前在事务外换，读的是自己那次存的值，晚到的旧值会盖掉别人刚存的新值）。
    #[test]
    fn speech_parameters_follow_the_saved_settings_under_concurrent_saves() {
        let dir = tempfile::tempdir().unwrap();
        let repository = Arc::new(SettingsRepository::new_at(
            Arc::new(RwLock::new(Settings::default())),
            dir.path().join("config.json"),
        ));
        let runtime = SpeechRuntime::new(SpeechSettings::default().queue_config());
        let savers: Vec<_> = (0..6u32)
            .map(|saver| {
                let repository = repository.clone();
                let runtime = runtime.clone();
                std::thread::spawn(move || {
                    for round in 0..10u32 {
                        repository
                            .update_with(
                                |next| {
                                    next.output.speech.merge_window_ms = 100 * saver + round;
                                    next.output.speech.queue_max_len = 2 + (saver + round) % 18;
                                    Ok(())
                                },
                                |old, next| {
                                    swap_speech(&runtime, &old.output.speech, &next.output.speech);
                                    Ok(())
                                },
                                |old, next| {
                                    swap_speech(&runtime, &next.output.speech, &old.output.speech);
                                    Ok(())
                                },
                            )
                            .unwrap();
                    }
                })
            })
            .collect();
        for saver in savers {
            saver.join().unwrap();
        }
        assert_eq!(
            runtime.config(),
            repository.snapshot().output.speech.queue_config()
        );
        // apply 失败回滚：队列换回存之前的
        let before = repository.snapshot().output.speech;
        let failed = repository.update_with(
            |next| {
                next.output.speech.interrupt_min_urgency = 3;
                Ok(())
            },
            |old, next| {
                swap_speech(&runtime, &old.output.speech, &next.output.speech);
                Err::<(), _>("热键登记不上".to_string())
            },
            |old, next| {
                swap_speech(&runtime, &next.output.speech, &old.output.speech);
                Ok(())
            },
        );
        assert!(failed.is_err());
        assert_eq!(runtime.config(), before.queue_config());
    }
}
