//! 自动化页面的 Tauri 命令入口。

use std::time::Duration;

use kotone_core::catalog::Caller;
use kotone_script::library::{self, validate_args, AutomationDraft, CreatedBy};
use serde_json::{json, Value};
use tauri::AppHandle;

use super::dispatch::{needs_countdown, run_saved};
use super::saved::{
    confirm_tools, delete, describe, get, list_saved, preview, saved_json, set_instance, store,
    store_arg_images,
};
use super::tool_rules::ToolRules;
use super::{library, list, stop};

#[tauri::command]
pub fn automation_runs(app: AppHandle) -> Result<Value, String> {
    list(&app)
}

/// 设置页的列表：和工具 `automation.list` 一样，另加新建时选的模板（说一句 / 放一行字 / 让她做 / 空白程序，
/// ADR 045 D9；界面按 id 取文案）。
#[tauri::command]
pub fn automation_saved_list(app: AppHandle) -> Result<Value, String> {
    let mut value = list_saved(&app)?;
    value["templates"] = json!(library::templates());
    Ok(value)
}

#[tauri::command]
pub fn automation_get(app: AppHandle, id: String) -> Result<Value, String> {
    get(&app, &id)
}

/// 「自动化」页保存（创建者记为用户），返回存好的定义（[`describe`] 的形状，带 `tools[]`、`needsConfirm`）。
/// `confirm` = 玩家点了“允许并保存”（ADR 046 D3、D9）：存好以后照刚存的这份程序记下要确认的工具（[`confirm_tools`]）；
/// 不传当 false。改了程序的，存的时候就要再点一次“允许并保存”（存的时候确认已经作废了）。
#[tauri::command]
pub fn automation_save(
    app: AppHandle,
    draft: AutomationDraft,
    confirm: Option<bool>,
) -> Result<Value, String> {
    let (saved, notes) = store(&app, draft, CreatedBy::User)?;
    let rules = ToolRules::now(&app);
    let saved = if confirm.unwrap_or(false) {
        confirm_tools(&app, &saved, &rules)
            .map_err(|error| format!("已经存了，但没允许成：{error}"))?
    } else {
        saved
    };
    Ok(saved_json(&saved, &notes, &rules))
}

/// 「自动化」页列表上点“允许”（ADR 046 D3）：`source` 是玩家看到的那份程序，和现在存的不一样（这期间被她、外部 Agent
/// 或另一个窗口改了）就不认。返回确认后的定义（带源码）。
///
/// **确认只有这条路和“允许并保存”（[`automation_save`] 带 `confirm`）能写**（以前热键也有一条确认命令，ADR 063 删了）：
/// 是 Kotone 窗口的命令，不进工具服务（她和外部 Agent 调不到）；插件的页面在回环代理的另一个源里，没有 Kotone 的命令可调；
/// `automation.save` 的草稿带 `confirmed` 直接拒。
#[tauri::command]
pub fn automation_confirm(app: AppHandle, id: String, source: String) -> Result<Value, String> {
    let automation = library(&app)?
        .get(&id)
        .ok_or_else(|| format!("找不到自动化 {id}"))?;
    if automation.action.source().trim() != source.trim() {
        return Err("程序刚被改过，请重新看一遍".into());
    }
    let rules = ToolRules::now(&app);
    let confirmed = confirm_tools(&app, &automation, &rules)?;
    Ok(describe(&confirmed, true, &rules))
}

/// 编辑器里程序下面那一行（[`preview`]）：`source` 是编辑器里现在的程序，`id` 是正在改的那个自动化（新建的不传）。
#[tauri::command]
pub fn automation_tools(app: AppHandle, source: String, id: Option<String>) -> Value {
    let stored = id.and_then(|id| library(&app).ok()?.get(&id));
    preview(&source, stored.as_ref(), &ToolRules::now(&app))
}

#[tauri::command]
pub fn automation_delete(app: AppHandle, id: String) -> Result<bool, String> {
    delete(&app, &id)
}

/// 「自动化」页、插件页上开关插件带的自动化、调它的参数（ADR 067 第 2 期）：`params` 是短名 → 值（null = 恢复默认），放不进的整份
/// 不改。返回改好的样子（和 [`automation_get`] 一样）。
#[tauri::command]
pub fn automation_instance_set(
    app: AppHandle,
    id: String,
    enabled: Option<bool>,
    params: Option<serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    set_instance(&app, &id, enabled, params.as_ref())
}

/// 从某个插件带的自动化复制出来的普通自动化（卸载那个插件时问玩家留不留，ADR 067 第 2 期）：`[{id, name}]`。
#[tauri::command]
pub fn automation_plugin_copies(app: AppHandle, plugin: String) -> Result<Value, String> {
    Ok(json!(library(&app)?
        .copies_of(&plugin)
        .iter()
        .map(|a| json!({"id": a.id, "name": a.name}))
        .collect::<Vec<_>>()))
}

/// 设置页“运行”（▶）：点按钮时前台是 Kotone 自己，所以用到游戏窗口的先倒数 `switch_seconds` 秒
/// （1–30，让用户切到游戏），再以那时的前台窗口为目标运行（返回 `{status: "countdown", seconds}`）；入参先校验，
/// 错了立即返回。倒数后的失败（例如前台仍是 Kotone）用语音 / 弹幕告诉用户。
/// 不用游戏窗口的直接排上（ADR 045 D9），返回 `{status: "started" | "scheduled", id, target: null, dueAtUnixMs}`。
#[tauri::command]
pub fn automation_run_saved(
    app: AppHandle,
    id: String,
    args: serde_json::Map<String, Value>,
    switch_seconds: u64,
) -> Result<Value, String> {
    let automation = library(&app)?
        .get(&id)
        .ok_or_else(|| format!("找不到自动化 {id}"))?;
    let stored = store_arg_images(&automation.params, &args)?;
    validate_args(&automation.params, &stored)?;
    if !needs_countdown(&automation) {
        return run_saved(
            &app,
            &Caller::Player,
            &id,
            &stored,
            kotone_core::clock::now_ms(),
        );
    }
    // 等你确认的、调不了的不用倒数就说（ADR 046 D3）；倒数完安排时还会再查一次
    ToolRules::now(&app)
        .for_automation(&automation)
        .check(automation.action.source(), Some(&automation.confirmed))?;
    let seconds = switch_seconds.clamp(1, 30);
    std::thread::Builder::new()
        .name("kotone-automation-countdown".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            if let Err(error) = run_saved(
                &app,
                &Caller::Player,
                &id,
                &stored,
                kotone_core::clock::now_ms(),
            ) {
                kotone_core::log::log(&format!("automation {id}: ui run failed: {error}"));
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::foundation::output::deliver::deliver(
                        &app2,
                        format!("自动化没能运行：{error}"),
                        Vec::new(),
                        crate::foundation::output::deliver::By::kotone(),
                    )
                    .await;
                });
            }
        })
        .map_err(|e| format!("无法开始倒数：{e}"))?;
    Ok(json!({"status": "countdown", "seconds": seconds}))
}

#[tauri::command]
pub fn automation_stop(app: AppHandle, id: Option<String>) -> usize {
    stop(&app, id.as_deref(), "用户停止")
}
