//! 地基的委托工具的桌面实现（ADR 058 第 3 期：原来的 `exits/tool_config.rs` 按 `owner` 拆开，伙伴、自动化、游戏库的各回各的
//! 块，见 [`super::catalog::invoke_from`]）：人在引导页与设置页里能做的配置，Agent 经工具服务也能做，且调用的是与设置页
//! **同一个** Tauri 命令函数（校验、落盘、热键重注册、运行时状态推送完全一致）。
//!
//! - 参数按工具解析（未知字段 / 类型错误 → `INVALID_ARGUMENTS`）。
//! - 工具改动设置后发 `kotone://settings-changed`，打开着的设置窗口据此刷新，不会显示过期值。（以前识别记录的变更发
//!   `kotone://history-updated`：ADR 070 第 1 期识别记录搬进语音输入插件，它的页面自己刷新）
//! - 下载类工具受理即返回，进度与结果经工具事件总线发布（`model.download.*`、
//!   `speech.model.download.*`）；与设置页共用唯一的下载名额。
//! - API key 只写：`connections.upsert` 把它交给系统凭据库，任何返回值与日志里都不出现。

use std::time::{Duration, Instant};

use crate::companion::agent;
use crate::foundation::hearing::{self, wake};
use crate::foundation::{
    computer, hotkey_table_cmd, model_catalog, speech_cmd, speech_models, usage,
};

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter as _, Listener as _, Manager};

use kotone_core::catalog::Caller;
use kotone_core::log;
use kotone_core::model_catalog::ModelCategory;
use kotone_tools::catalog as c;
use kotone_tools::host::HostError;

use super::catalog::{blocking, parse, to_json, HostResult, IdArgs, NoArgs};

use crate::SharedState;

/// `speech.status` 的参数（ADR 048）：`check` = 用现在的设置试一下这一家（模型 ID，如 `minimax-tts`）。
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct SpeechStatusArgs {
    check: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PatchArgs {
    patch: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActivateArgs {
    #[serde(default)]
    engine_id: Option<String>,
    model_id: String,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModelIdArgs {
    id: String,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DescribeArgs {
    #[serde(default)]
    query: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CategoryArgs {
    #[serde(default)]
    category: Option<String>,
}

fn category_of(tool: &str, value: Option<&str>) -> Result<ModelCategory, HostError> {
    ModelCategory::parse(value.unwrap_or("")).ok_or_else(|| {
        HostError::InvalidArguments(format!("{tool}: category 只能是 asr、ocr 或 tts"))
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DirArgs {
    dir: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpsertConnectionArgs {
    connection: kotone_core::connection::Connection,
    api_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeyArgs {
    key: String,
    /// 正在改的那一项的 id（不和自己比，ADR 040）；不传 = 新加的键。
    #[serde(default)]
    except: Option<String>,
    /// 这个键什么时候管用（`always` / `game` / `game:<id>`，ADR 054）；不传 = 一直。
    #[serde(default)]
    when: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnabledArgs {
    enabled: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportDiagnosticsArgs {
    window: Option<String>,
    include_conversations: Option<bool>,
    usage_only: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClearDiagnosticsArgs {
    stop_recording: Option<bool>,
}

fn settings_snapshot(app: &AppHandle) -> Value {
    serde_json::to_value(crate::get_settings(app.state())).unwrap_or(Value::Null)
}

/// 工具改动设置后通知设置窗口刷新（窗口未打开时无人接收）。
/// 设置在工具或陪玩流程里被改动后通知打开着的设置窗口刷新。
pub(crate) fn notify_settings_changed(app: &AppHandle) {
    settings_changed(app);
}

fn settings_changed(app: &AppHandle) {
    let _ = app.emit("kotone://settings-changed", settings_snapshot(app));
}

/// “听”的状态（`settings.update`、`models.activate` 的结果里带着）。
fn hearing_snapshot(app: &AppHandle) -> Value {
    hearing::current_status(app, None)
        .and_then(|status| serde_json::to_value(status).ok())
        .unwrap_or(Value::Null)
}

/// 设置页命令的校验错误（反序列化 / 取值不合法）归为参数错误，其余是执行失败。
fn settings_error(message: String) -> HostError {
    if message.starts_with("配置项不合法") {
        HostError::InvalidArguments(message)
    } else {
        HostError::Failed(message)
    }
}

/// 地基的委托工具（设置、模型、听、声音、连接、热键、提权、开机启动、诊断、用量、“现在的状态”和共享世界状态表、打开页面、
/// 看画面操作游戏；识别记录和文字处理 ADR 070 第 1 期搬进了语音输入插件）。由 [`super::catalog::invoke_from`]
/// 按能力目录里的 `owner` 交过来。
/// `caller`：谁调的（ADR 059 第 1 期起她和外部 Agent 分得开）：`game.act` 拿输入锁、真按之前照权限表判都照它。
pub(crate) async fn invoke(
    app: &AppHandle,
    tool: &str,
    args: Value,
    caller: &Caller,
) -> HostResult {
    match tool {
        // 地基的“现在的状态”（ADR 058）
        kotone_core::catalog::state::NAME => {
            let _: NoArgs = parse(tool, args)?;
            Ok(crate::foundation::catalog::state(app))
        }
        // 读共享世界状态表（ADR 075）
        kotone_core::catalog::state::GET => {
            let args: kotone_core::catalog::state::GetArgs = parse(tool, args)?;
            crate::foundation::catalog::state_get(&args)
        }
        kotone_core::catalog::state::SCHEMA => {
            let args: kotone_core::catalog::state::SchemaArgs = parse(tool, args)?;
            crate::foundation::catalog::state_schema(&args)
        }
        c::TOOL_SETTINGS_GET => {
            let _: NoArgs = parse(tool, args)?;
            Ok(settings_snapshot(app))
        }
        // 读游戏聊天（ADR 061 第 4 期的入口，以前伙伴的 companion.read_chat）
        c::TOOL_GAME_CHAT_READ => {
            let _: NoArgs = parse(tool, args)?;
            let snapshot = super::output::game_chat_read::read(app, caller).await?;
            Ok(snapshot.to_json())
        }
        // 配置目录（ADR 073 第 2 期）：查、改、看偏离默认的、撤销、最近的输出
        c::TOOL_CONFIG_SEARCH => super::config_cmd::invoke(app, tool, args, caller).await,
        c::TOOL_CONFIG_SET => super::config_cmd::invoke(app, tool, args, caller).await,
        c::TOOL_CONFIG_DIFF => super::config_cmd::invoke(app, tool, args, caller).await,
        c::TOOL_CONFIG_REVERT => super::config_cmd::invoke(app, tool, args, caller).await,
        c::TOOL_OUTPUT_RECENT => super::config_cmd::invoke(app, tool, args, caller).await,
        c::TOOL_LLM_COMPLETE => super::llm::complete(app, args, caller).await,
        c::TOOL_RADIAL_LIST => super::radial_menu::invoke_list(app, args),
        c::TOOL_RADIAL_SET_SLOT => super::radial_menu::invoke_set_slot(app, args),
        c::TOOL_RADIAL_CLEAR_SLOT => super::radial_menu::invoke_clear_slot(app, args),
        c::TOOL_SYSTEM_RIG => {
            let _: NoArgs = parse(tool, args)?;
            let app_clone = app.clone();
            blocking(move || Ok(collect_system_rig(&app_clone))).await
        }
        c::TOOL_PLUGINS_LIST => {
            let _: NoArgs = parse(tool, args)?;
            Ok(compact_plugins_list(crate::plugins::plugins::list(app)))
        }
        c::TOOL_PLUGINS_MARKET => {
            let MarketQueryArgs { query } = if args.is_null() {
                MarketQueryArgs::default()
            } else {
                parse(tool, args)?
            };
            let mut value = crate::plugins::host::market_cmd::plugin_market_list(None, None)
                .await
                .map_err(HostError::Failed)?;
            if let Some(q) = query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let needle = q.to_ascii_lowercase();
                if let Some(list) = value.get_mut("plugins").and_then(Value::as_array_mut) {
                    list.retain(|item| {
                        let hit = |k: &str| {
                            item.get(k)
                                .and_then(Value::as_str)
                                .is_some_and(|s| s.to_ascii_lowercase().contains(&needle))
                        };
                        let tag_hit =
                            item.get("tags")
                                .and_then(Value::as_array)
                                .is_some_and(|arr| {
                                    arr.iter().any(|t| {
                                        t.as_str().is_some_and(|s| {
                                            s.to_ascii_lowercase().contains(&needle)
                                        })
                                    })
                                });
                        hit("id") || hit("name") || hit("description") || tag_hit
                    });
                }
            }
            Ok(value)
        }
        c::TOOL_PLUGINS_INSTALL => {
            let IdOnlyArgs { id } = parse(tool, args)?;
            let id = id.trim().to_string();
            if id.is_empty() {
                return Err(HostError::InvalidArguments("id 不能为空".into()));
            }
            crate::plugins::host::market_cmd::plugin_market_install(
                app.clone(),
                "market".into(),
                id,
                None,
                None,
                None,
                None,
            )
            .await
            .map_err(HostError::Failed)
        }
        c::TOOL_PLUGINS_SET_ENABLED => {
            let PluginEnabledArgs { id, enabled } = parse(tool, args)?;
            let id = id.trim().to_string();
            if id.is_empty() {
                return Err(HostError::InvalidArguments("id 不能为空".into()));
            }
            crate::foundation::settings_cmd::update_settings_from_backend(
                app,
                json!({ "plugins": { &id: { "enabled": enabled } } }),
            )
            .map_err(HostError::Failed)?;
            Ok(json!({ "id": id, "enabled": enabled }))
        }
        c::TOOL_SETTINGS_DESCRIBE => {
            let DescribeArgs { query } = if args.is_null() {
                DescribeArgs::default()
            } else {
                parse(tool, args)?
            };
            let fields = kotone_core::config::foundation::describe(query.as_deref());
            let dedicated: Vec<Value> = kotone_core::config::foundation::INTERNAL
                .iter()
                .map(|(path, how)| json!({"path": path, "how": how}))
                .collect();
            Ok(json!({"fields": fields, "dedicated": dedicated}))
        }
        c::TOOL_WAKE_STATUS => {
            let _: NoArgs = parse(tool, args)?;
            Ok(serde_json::to_value(wake::status(app)).unwrap_or(Value::Null))
        }
        c::TOOL_WAKE_MODEL_DOWNLOAD => {
            let _: NoArgs = parse(tool, args)?;
            wake::download_model(app).await.map_err(HostError::Failed)?;
            Ok(serde_json::to_value(wake::status(app)).unwrap_or(Value::Null))
        }
        c::TOOL_APP_RESTART => {
            let _: NoArgs = parse(tool, args)?;
            schedule_restart(app);
            Ok(json!({"status": "restarting"}))
        }
        c::TOOL_SETTINGS_UPDATE => {
            let PatchArgs { patch } = parse(tool, args)?;
            if !patch.is_object() {
                return Err(HostError::InvalidArguments("patch 必须是对象".into()));
            }
            if patch.get("connections").is_some() {
                return Err(HostError::InvalidArguments(
                    "连接请用 connections.upsert / connections.delete 修改".into(),
                ));
            }
            if patch.get("models").and_then(|m| m.get("dir")).is_some() {
                return Err(HostError::InvalidArguments(
                    "模型目录请用 models.dir.set 修改（会迁移已有模型）".into(),
                ));
            }
            let before = settings_snapshot(app);
            let updated =
                crate::update_settings(app.clone(), app.state(), patch).map_err(settings_error)?;
            let after = serde_json::to_value(&updated).unwrap_or(Value::Null);
            let hearing = hearing_snapshot(app);
            let effects = kotone_core::config::foundation::effects(
                kotone_core::config::foundation::changed_paths(&before, &after),
                hearing["restartNeeded"] == true,
            );
            Ok(json!({"settings": updated, "hearing": hearing, "effects": effects}))
        }
        c::TOOL_AUDIO_DEVICES => {
            let _: NoArgs = parse(tool, args)?;
            let selected = app
                .state::<SharedState>()
                .settings
                .read()
                .unwrap()
                .audio_device_id
                .clone();
            Ok(json!({"devices": crate::list_audio_devices(), "selected": selected}))
        }
        c::TOOL_STT_ENGINES => {
            let _: NoArgs = parse(tool, args)?;
            let engines = crate::list_stt_engines(app.state()).await?;
            let current = app
                .state::<SharedState>()
                .settings
                .read()
                .unwrap()
                .stt_engine
                .clone();
            Ok(json!({"engines": engines, "current": current}))
        }
        c::TOOL_MODELS_LIST => {
            let CategoryArgs { category } = if args.is_null() {
                CategoryArgs::default()
            } else {
                parse(tool, args)?
            };
            let category = category_of(tool, category.as_deref())?;
            if category != ModelCategory::Asr {
                let list_app = app.clone();
                let models = tauri::async_runtime::spawn_blocking(move || {
                    model_catalog::list_blocking(&list_app, category)
                })
                .await
                .map_err(|e| HostError::Failed(e.to_string()))??;
                let dir = crate::get_models_dir(app.state());
                return Ok(json!({
                    "category": category.as_str(),
                    "models": models,
                    "dir": dir,
                    "active": {"modelId": model_catalog::active_id(app, category)},
                    "downloading": kotone_stt::download::is_active(),
                }));
            }
            let models = crate::list_models().await?;
            let dir = crate::get_models_dir(app.state());
            let (engine, model_id) = {
                let state = app.state::<SharedState>();
                let settings = state.settings.read().unwrap();
                let engine = settings.stt_engine.clone();
                let model_id = kotone_stt::model::active_model_from(&settings, &engine);
                (engine, model_id)
            };
            Ok(json!({
                "models": models,
                "dir": dir,
                "active": {"engine": engine, "modelId": model_id},
                "downloading": kotone_stt::download::is_active(),
            }))
        }
        c::TOOL_MODELS_DOWNLOAD => {
            let ModelIdArgs { id, category } = parse(tool, args)?;
            let category = category_of(tool, category.as_deref())?;
            if category != ModelCategory::Asr {
                let known = list_catalog(app, category)
                    .await?
                    .into_iter()
                    .find(|m| m.id == id)
                    .ok_or_else(|| {
                        HostError::InvalidArguments(format!("未知模型 {id}（见 models.list）"))
                    })?;
                if known.backend != kotone_core::model_catalog::CatalogBackend::Local
                    || known.size_bytes == 0
                {
                    return Err(HostError::InvalidArguments(format!("{id} 无需下载")));
                }
                if kotone_stt::download::is_active() {
                    return Err(HostError::Busy(
                        "已有模型下载进行中；等它完成或先 models.download.cancel".into(),
                    ));
                }
                start_catalog_download(app, category, id.clone());
                return Ok(json!({"status": "started", "id": id, "category": category.as_str()}));
            }
            if kotone_stt::model::multi_model_dir(&id).is_none()
                && id != kotone_stt::model::VAD_MODEL_ID
            {
                return Err(HostError::InvalidArguments(format!(
                    "未知模型 {id}（见 models.list）"
                )));
            }
            if kotone_stt::download::is_active() {
                return Err(HostError::Busy(
                    "已有模型下载进行中；等它完成或先 models.download.cancel".into(),
                ));
            }
            start_model_download(app, id.clone());
            Ok(json!({"status": "started", "id": id}))
        }
        c::TOOL_MODELS_DOWNLOAD_CANCEL => {
            let _: NoArgs = parse(tool, args)?;
            let active = kotone_stt::download::is_active();
            let speech = app.state::<speech_models::SpeechModelManager>();
            if speech.is_downloading() {
                speech_models::cancel_speech_model_download(speech);
            } else {
                crate::cancel_download();
            }
            Ok(json!({"requested": active}))
        }
        c::TOOL_MODELS_DELETE => {
            let ModelIdArgs { id, category } = parse(tool, args)?;
            let category = category_of(tool, category.as_deref())?;
            if category != ModelCategory::Asr {
                let was_active = model_catalog::delete(app, category, &id)?;
                settings_changed(app);
                return Ok(json!({"wasActive": was_active}));
            }
            let outcome = crate::delete_model(app.clone(), app.state(), id)?;
            settings_changed(app);
            to_json(outcome)
        }
        c::TOOL_MODELS_ACTIVATE => {
            let ActivateArgs {
                engine_id,
                model_id,
                category,
            } = parse(tool, args)?;
            let category = category_of(tool, category.as_deref())?;
            if category != ModelCategory::Asr {
                let activate_app = app.clone();
                let id = model_id.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    model_catalog::activate(&activate_app, category, &id)
                })
                .await
                .map_err(|e| HostError::Failed(e.to_string()))??;
                settings_changed(app);
                return Ok(json!({"category": category.as_str(), "activeModelId": model_id}));
            }
            let engine_id = engine_id.ok_or_else(|| {
                HostError::InvalidArguments("models.activate: asr 需要 engineId".into())
            })?;
            crate::set_active_model(app.clone(), app.state(), engine_id, model_id)?;
            settings_changed(app);
            Ok(hearing_snapshot(app))
        }
        c::TOOL_MODELS_DIR_SET => {
            let DirArgs { dir } = parse(tool, args)?;
            let migration = crate::set_models_dir(app.clone(), app.state(), dir)?;
            settings_changed(app);
            to_json(migration)
        }
        c::TOOL_MODELS_INSTALL_GUIDE => {
            let ModelIdArgs { id, category } = parse(tool, args)?;
            let category = category_of(tool, category.as_deref())?;
            if category != ModelCategory::Asr {
                return to_json(
                    model_catalog::install_guide(app, category, &id)
                        .map_err(HostError::InvalidArguments)?,
                );
            }
            to_json(crate::get_model_install_guide(id).map_err(HostError::InvalidArguments)?)
        }
        c::TOOL_SPEECH_STATUS => {
            let SpeechStatusArgs { check } = parse(tool, args)?;
            let package = speech_models::get_speech_model_status(app.clone());
            let (voices, voices_error) =
                match crate::foundation::output::voice::list_speech_voices(app.clone()).await {
                    Ok(voices) => (
                        serde_json::to_value(voices).unwrap_or(json!([])),
                        Value::Null,
                    ),
                    Err(error) => (json!([]), json!(error)),
                };
            // 她现在用哪家、怎么计费、Key 从哪来，以及每一家的状态（ADR 048；不含 Key）
            let mut result = json!({
                "package": package, "voices": voices, "voicesError": voices_error,
                "engine": speech_cmd::current(app),
                "providers": speech_cmd::providers(app),
            });
            if let Some(model_id) = check.filter(|id| !id.trim().is_empty()) {
                let outcome = speech_cmd::check(app, &model_id)
                    .await
                    .map_err(HostError::InvalidArguments)?;
                result["check"] = to_json(outcome)?;
            }
            Ok(result)
        }
        c::TOOL_SPEECH_MODEL_DOWNLOAD => {
            let _: NoArgs = parse(tool, args)?;
            if speech_models::get_speech_model_status(app.clone()).installed {
                return Ok(json!({"status": "installed"}));
            }
            if kotone_stt::download::is_active() {
                return Err(HostError::Busy(
                    "已有模型下载进行中；等它完成或先 models.download.cancel".into(),
                ));
            }
            start_speech_download(app);
            Ok(json!({"status": "started"}))
        }
        c::TOOL_CONNECTIONS_PRESETS => {
            let _: NoArgs = parse(tool, args)?;
            Ok(json!({"presets": crate::list_connection_presets()}))
        }
        c::TOOL_CONNECTIONS_LIST => {
            let _: NoArgs = parse(tool, args)?;
            Ok(json!({"connections": crate::list_connections(app.state())?}))
        }
        c::TOOL_CONNECTIONS_UPSERT => {
            let UpsertConnectionArgs {
                connection,
                api_key,
            } = parse(tool, args)?;
            let api_key = api_key.filter(|key| !key.trim().is_empty());
            crate::upsert_connection(app.clone(), app.state(), connection, api_key)
                .map_err(settings_error)?;
            settings_changed(app);
            Ok(json!({"connections": crate::list_connections(app.state())?}))
        }
        c::TOOL_CONNECTIONS_DELETE => {
            let IdArgs { id } = parse(tool, args)?;
            crate::delete_connection(app.clone(), app.state(), id)?;
            settings_changed(app);
            Ok(json!({"connections": crate::list_connections(app.state())?}))
        }
        c::TOOL_HOTKEYS_STATUS => {
            let _: NoArgs = parse(tool, args)?;
            // 登记状态 + 「设置 → 热键」那张表（每个热键是谁的、在哪改、和谁冲突，ADR 040）
            let mut status = to_json(crate::get_hotkey_status(app.clone()))?;
            let table = to_json(hotkey_table_cmd::table(app))?;
            if let (Some(status), Value::Object(table)) = (status.as_object_mut(), table) {
                status.extend(table);
            }
            Ok(status)
        }
        c::TOOL_HOTKEYS_CONFLICTS => {
            let KeyArgs { key, except, when } = parse(tool, args)?;
            to_json(hotkey_table_cmd::check_at(
                app,
                &key,
                &kotone_core::hotkey_options::KeyWhen::parse(when.as_deref()),
                except.as_deref(),
            ))
        }
        c::TOOL_INPUT_CHECK => {
            let _: NoArgs = parse(tool, args)?;
            to_json(crate::check_input_environment(app.clone()).await?)
        }
        c::TOOL_ELEVATION_STATUS => {
            let _: NoArgs = parse(tool, args)?;
            to_json(crate::get_elevation_status(app.state()))
        }
        c::TOOL_ELEVATION_RESTART => {
            let _: NoArgs = parse(tool, args)?;
            schedule_elevated_restart(app);
            Ok(json!({"status": "restarting"}))
        }
        c::TOOL_AUTOSTART_STATUS => {
            let _: NoArgs = parse(tool, args)?;
            Ok(json!({"enabled": crate::get_autostart_enabled()}))
        }
        c::TOOL_AUTOSTART_SET => {
            let EnabledArgs { enabled } = parse(tool, args)?;
            crate::set_autostart_enabled(enabled)?;
            Ok(json!({"enabled": crate::get_autostart_enabled()}))
        }
        c::TOOL_DIAGNOSTICS_EXPORT => {
            let ExportDiagnosticsArgs {
                window,
                include_conversations,
                usage_only,
            } = parse(tool, args)?;
            if let Some(w) = window.as_deref() {
                super::diagnostics::DiagnosticWindow::parse(w)
                    .map_err(HostError::InvalidArguments)?;
            }
            let dir = kotone_core::settings::kotone_dir().join("exports");
            std::fs::create_dir_all(&dir)
                .map_err(|e| HostError::Failed(format!("创建导出目录失败：{e}")))?;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default();
            let prefix = if usage_only == Some(true) {
                "kotone-usage"
            } else {
                "kotone-diagnostics"
            };
            let path = dir.join(format!("{prefix}-{stamp}.zip"));
            let result = crate::export_diagnostics(
                app.clone(),
                path.to_string_lossy().into_owned(),
                window,
                include_conversations,
                usage_only,
                // 工具调用没有设置页的全历史提示，保留调用方指定的时间范围。
                None,
            )?;
            let mut value = to_json(result)?;
            if let Some(map) = value.as_object_mut() {
                map.insert("path".into(), json!(path.to_string_lossy()));
            }
            Ok(value)
        }
        c::TOOL_DIAGNOSTICS_CLEAR => {
            let ClearDiagnosticsArgs { stop_recording } = parse(tool, args)?;
            let stop = stop_recording.unwrap_or(false);
            crate::clear_diagnostics(app.clone(), stop)?;
            if stop {
                settings_changed(app);
            }
            Ok(json!({"cleared": true}))
        }
        c::TOOL_APP_RESOURCES => {
            let _: NoArgs = parse(tool, args)?;
            to_json(crate::get_resource_usage(app.state()))
        }
        c::TOOL_USAGE_SUMMARY => {
            let _: NoArgs = parse(tool, args)?;
            let mut summary = usage::summary(app);
            // 本段对话：模型、语音、读屏、搜索分开（正在回答的对话，没有就是当前对话）。
            if let Some((id, since)) = agent::active_conversation(app) {
                summary["conversation"] = usage::conversation(&id, since);
            }
            Ok(summary)
        }
        // 不打断玩家：界面说直接显示了还是放在右侧栏等玩家点（ui_open.rs）
        c::TOOL_UI_OPEN => crate::ui_open::open(app, &args)
            .await
            .map_err(HostError::InvalidArguments),
        c::TOOL_GAME_LOOK => {
            let a: GameLookArgs = if args.is_null() {
                GameLookArgs::default()
            } else {
                parse(tool, args)?
            };
            let zoom = match a.zoom {
                None => None,
                Some(z) if z.len() == 4 => Some([z[0], z[1], z[2], z[3]]),
                Some(_) => {
                    return Err(HostError::InvalidArguments(
                        "zoom 必须是 [x0, y0, x1, y1]".into(),
                    ))
                }
            };
            let app = app.clone();
            // 在线读屏的费用记给看的那一方（ADR 067）
            let by = caller.clone();
            // 这次调用被丢下（本轮停止、超时）时排着的识别出队（地基的识别队列，第三批审查）
            let cancel = kotone_core::ocr::OcrCancel::new();
            let _dropped = crate::foundation::ocr_queue::CancelOnDrop(cancel.clone());
            blocking(move || {
                kotone_core::usage::with_source(&by, || computer::look(&app, zoom, &cancel))
            })
            .await
        }
        c::TOOL_GAME_ACT => {
            let a: GameActArgs = parse(tool, args)?;
            kotone_core::computer::actions::parse_plan(&a.actions)
                .map_err(HostError::InvalidArguments)?;
            // 调用被丢弃（本轮停止、超时）时，守卫让进行中的操作停下并松开按住的键。
            let flag = std::sync::Arc::new(std::sync::Mutex::new(None));
            let _guard = computer::CallGuard { flag: flag.clone() };
            let app = app.clone();
            // 她和外部 Agent 的 game.act 都从工具服务进来，调用方跟着过来（她经 `call_as`，外部 Agent 经 HTTP）
            let who = caller.clone();
            blocking(move || computer::act(&app, who, &a.observation_id, &a.actions, &flag)).await
        }
        other => Err(HostError::Failed(format!("桌面端未实现工具 {other}"))),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GameLookArgs {
    #[serde(default)]
    zoom: Option<Vec<f64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GameActArgs {
    observation_id: String,
    actions: Value,
}

/// 后台下载模型：进度（至多每秒一次）与结果发布到工具事件总线。
fn start_model_download(app: &AppHandle, id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let progress_id = id.clone();
        let last = std::sync::Mutex::new(Instant::now() - Duration::from_secs(1));
        let listener = app.listen("kotone://download", move |event| {
            let Ok(payload) = serde_json::from_str::<Value>(event.payload()) else {
                return;
            };
            if payload["id"] != progress_id.as_str() {
                return;
            }
            let mut last = last.lock().unwrap();
            if last.elapsed() < Duration::from_secs(1) {
                return;
            }
            *last = Instant::now();
            crate::foundation::bus::publish_kotone(
                "model.download.progress",
                json!({"id": progress_id, "downloadedBytes": payload["downloaded"], "totalBytes": payload["total"]}),
            );
        });
        let started = Instant::now();
        let result = crate::download_model(app.clone(), app.state(), id.clone()).await;
        app.unlisten(listener);
        let ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(()) => {
                log::log(&format!("tool service: model download finished id={id}"));
                crate::foundation::bus::publish_kotone(
                    "model.download.finished",
                    json!({"id": id, "durationMs": ms}),
                );
                settings_changed(&app);
            }
            Err(error) => {
                let cancelled = kotone_stt::download::is_cancelled(&error);
                crate::foundation::bus::publish_kotone(
                    "model.download.failed",
                    json!({"id": id, "cancelled": cancelled, "message": error, "durationMs": ms}),
                );
            }
        }
    });
}

async fn list_catalog(
    app: &AppHandle,
    category: ModelCategory,
) -> Result<Vec<kotone_core::model_catalog::CatalogModel>, HostError> {
    let list_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || model_catalog::list_blocking(&list_app, category))
        .await
        .map_err(|e| HostError::Failed(e.to_string()))?
        .map_err(HostError::Failed)
}

/// 后台下载 OCR / TTS 本地模型：进度（至多每秒一次）与结果发布到工具事件总线，事件带 category。
fn start_catalog_download(app: &AppHandle, category: ModelCategory, id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let progress_id = id.clone();
        let last = std::sync::Mutex::new(Instant::now() - Duration::from_secs(1));
        let listener = app.listen("kotone://download", move |event| {
            let Ok(payload) = serde_json::from_str::<Value>(event.payload()) else {
                return;
            };
            if payload["id"] != progress_id.as_str() {
                return;
            }
            let mut last = last.lock().unwrap();
            if last.elapsed() < Duration::from_secs(1) {
                return;
            }
            *last = Instant::now();
            crate::foundation::bus::publish_kotone(
                "model.download.progress",
                json!({"id": progress_id, "category": category.as_str(), "downloadedBytes": payload["downloaded"], "totalBytes": payload["total"]}),
            );
        });
        let started = Instant::now();
        let result = model_catalog::download(&app, category, &id).await;
        app.unlisten(listener);
        let ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(()) => {
                log::log(&format!(
                    "tool service: model download finished category={} id={id}",
                    category.as_str()
                ));
                crate::foundation::bus::publish_kotone(
                    "model.download.finished",
                    json!({"id": id, "category": category.as_str(), "durationMs": ms}),
                );
                settings_changed(&app);
            }
            Err(error) => {
                let cancelled =
                    kotone_stt::download::is_cancelled(&error) || error.contains("已取消");
                crate::foundation::bus::publish_kotone(
                    "model.download.failed",
                    json!({"id": id, "category": category.as_str(), "cancelled": cancelled, "message": error, "durationMs": ms}),
                );
            }
        }
    });
}

/// 后台下载 Kokoro 语音包：结果发布到工具事件总线（进度见 speech.status）。
fn start_speech_download(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        let result = speech_models::download_speech_model(app.clone()).await;
        let ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(status) => crate::foundation::bus::publish_kotone(
                "speech.model.download.finished",
                json!({"status": status, "durationMs": ms}),
            ),
            Err(error) => crate::foundation::bus::publish_kotone(
                "speech.model.download.failed",
                json!({"cancelled": kotone_stt::download::is_cancelled(&error) || error.contains("已取消"), "message": error, "durationMs": ms}),
            ),
        }
    });
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MarketQueryArgs {
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdOnlyArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PluginEnabledArgs {
    id: String,
    enabled: bool,
}

fn collect_system_rig(app: &AppHandle) -> Value {
    use sysinfo::System;

    let mut sys = System::new();
    sys.refresh_cpu();
    sys.refresh_memory();

    let cpu_brand = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_default();
    let physical_cores = sys.physical_core_count().unwrap_or(0);
    let logical_cores = sys.cpus().len();
    let total_gb = (sys.total_memory() as f64 / (1024.0 * 1024.0 * 1024.0) * 10.0).round() / 10.0;
    let used_gb = (sys.used_memory() as f64 / (1024.0 * 1024.0 * 1024.0) * 10.0).round() / 10.0;
    let os = System::long_os_version().unwrap_or_else(|| std::env::consts::OS.to_string());

    let plat = kotone_platform_windows::rig::probe();
    let input_names: Vec<String> = crate::list_audio_devices()
        .into_iter()
        .map(|d| d.name)
        .collect();
    let output_names: Vec<String> = kotone_platform_windows::audio::list_output_devices()
        .into_iter()
        .map(|d| d.name)
        .collect();
    let elevated = kotone_platform_windows::elevation::is_elevated();
    let selected_audio = app
        .try_state::<crate::SharedState>()
        .map(|s| s.settings.read().unwrap().audio_device_id.clone())
        .unwrap_or_default();

    json!({
        "os": os,
        "cpu": {
            "brand": cpu_brand,
            "physicalCores": physical_cores,
            "logicalCores": logical_cores,
        },
        "memory": {
            "totalGb": total_gb,
            "usedGb": used_gb,
        },
        "gpus": plat.gpus,
        "displays": plat.displays,
        "input": {
            "mouseEnhancePointerPrecision": plat.mouse_enhance_pointer_precision,
        },
        "audio": {
            "selectedInputId": selected_audio,
            "inputDevices": input_names,
            "outputDevices": output_names,
        },
        "network": {
            "proxyEnabled": plat.proxy_enabled,
            "proxyServer": plat.proxy_server,
        },
        "elevated": elevated,
    })
}

/// 将给界面用的完整插件列表（含大段事件表与风险文案，常超 100 KB）压缩成适合模型阅读的摘要，
/// 避免单次 `plugins.list` 被截断导致看不到其余插件。
fn compact_plugins_list(raw: Value) -> Value {
    let items = raw.as_array().cloned().unwrap_or_default();
    let plugins: Vec<Value> = items
        .into_iter()
        .filter_map(|item| {
            let manifest = item.get("manifest")?;
            let id = manifest.get("id")?.as_str()?;
            let name = manifest.get("name").and_then(Value::as_str).unwrap_or(id);
            let description = manifest
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let games = manifest
                .get("games")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let enabled = item
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let remote = item.get("remote");
            let builtin = remote.is_none();
            let version = remote
                .and_then(|r| {
                    r.get("version")
                        .or_else(|| r.pointer("/kotoneManifest/manifest/version"))
                        .and_then(Value::as_str)
                })
                .or_else(|| item.pointer("/about/version").and_then(Value::as_str))
                .unwrap_or("");
            let source_flags = item.get("sources").and_then(Value::as_object);
            let sources: Vec<Value> = manifest
                .get("sources")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| {
                            let sid = s.get("id")?.as_str()?;
                            let sname = s.get("name").and_then(Value::as_str).unwrap_or(sid);
                            let senabled = source_flags
                                .and_then(|m| m.get(sid))
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            Some(json!({
                                "id": sid,
                                "name": sname,
                                "enabled": senabled,
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(json!({
                "id": id,
                "name": name,
                "description": description,
                "builtin": builtin,
                "enabled": enabled,
                "version": version,
                "games": games,
                "sources": sources,
            }))
        })
        .collect();
    json!({ "plugins": plugins })
}

/// 普通重启（`app.restart`）：先让响应送出，再走正常的退出流程（RunEvent::Exit 里收尾）后重启。
fn schedule_restart(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        log::log("tool service: app.restart accepted, restarting");
        app.request_restart();
    });
}

/// 管理员重启：先让响应送出，再弹 UAC（等待用户不受工具期限限制）。用户同意后与设置页
/// 「以管理员权限重启」相同——立即退出，由新的提权实例接替；拒绝则发布
/// `elevation.restart.failed`，本实例继续运行。
fn schedule_elevated_restart(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let result = tauri::async_runtime::spawn_blocking(
            kotone_platform_windows::elevation::restart_as_admin,
        )
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        match result {
            Ok(()) => {
                log::log("tool service: elevation.restart accepted, exiting");
                app.exit(0);
            }
            Err(error) => {
                log::log(&format!("tool service: elevation.restart failed: {error}"));
                crate::foundation::bus::publish_kotone(
                    "elevation.restart.failed",
                    json!({"message": error}),
                );
            }
        }
    });
}
