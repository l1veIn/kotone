//! 语音输入插件的工具（ADR 070 第 1 期）经假宿主调：屏蔽词、润色、翻译单独用；`process` 照设置跑（必须的步骤失败整次失败、
//! 尽力的步骤失败保留上一步接着跑、没有 Key 跳过润色和翻译）、记一条识别记录、`mark` 记下发没发出去；记录的列、删、清空；
//! 页面的文字都有英文。全部用临时目录和假的模型，不碰真的 `~/.kotone`、不连网。

use std::path::Path;

use kotone_plugin::bridge::Dirs;
use kotone_plugin::testing::{Fake, FakeHost};
use kotone_plugin_voice_input as vi;
use serde_json::{json, Map, Value};

fn dirs(root: &Path) -> Dirs {
    let text = |sub: &str| root.join(sub).to_string_lossy().into_owned();
    Dirs {
        data: text("data"),
        cache: text("cache"),
        logs: text("logs"),
    }
}

/// 宿主给语音输入的工具标的副作用 `input`（和外壳的内置插件表一样，`apps/desktop/src-tauri/src/plugins/host/builtin.rs`：
/// 重发与发送聊天替玩家往游戏里打字）。假宿主照它放行 `kotone/input.send_chat`，和 Kotone 一样（第 2c 期 / 阶段 3B）。
fn input_tools() -> Vec<String> {
    vec!["voice-input.resend".into(), "voice-input.send".into()]
}

/// 起一个语音输入插件：`model` 是假模型（None = 没有 Key；`{input}` 换成发给它的那句），`settings` 是玩家存的设置。
async fn host(root: &Path, model: Option<Result<&str, &str>>, settings: Value) -> FakeHost {
    FakeHost::start_with(
        vi::server(),
        Fake {
            builtin: true,
            dirs: Some(dirs(root)),
            model: model.map(|m| m.map(str::to_string).map_err(str::to_string)),
            settings: settings.as_object().cloned().unwrap_or_default(),
            input_tools: input_tools(),
            ..Fake::default()
        },
    )
    .await
    .expect("语音输入装得上")
}

async fn call(host: &FakeHost, tool: &str, args: Value) -> Value {
    let out = host
        .call_tool(&format!("voice-input.{tool}"), args)
        .await
        .unwrap();
    assert!(!out.is_error, "{tool}: {}", out.text);
    out.structured.unwrap()
}

async fn fails(host: &FakeHost, tool: &str, args: Value) -> String {
    let out = host
        .call_tool(&format!("voice-input.{tool}"), args)
        .await
        .unwrap();
    assert!(out.is_error, "{tool} 应该没做成：{:?}", out.structured);
    out.text
}

fn records_dir(root: &Path) -> std::path::PathBuf {
    vi::records::records_dir(&root.join("data"))
}

#[tokio::test]
async fn filter_masks_with_the_built_in_list_without_a_key() {
    let root = tempfile::tempdir().unwrap();
    let host = host(root.path(), None, json!({})).await;
    let out = call(&host, "filter", json!({"text": "你真傻逼，这波牛逼"})).await;
    assert_eq!(out, json!({"changed": true, "text": "你真**，这波NB"}));
    let out = call(&host, "filter", json!({"text": "好的"})).await;
    assert_eq!(out["changed"], false);
    assert!(host.model_calls().is_empty(), "屏蔽词不问模型");
    host.close().await;
}

/// 自己的词表（设置 `blocklist`）；读不了时屏蔽词失败（这一句不能发）。
#[tokio::test]
async fn filter_uses_the_players_own_list() {
    let root = tempfile::tempdir().unwrap();
    let csv = root.path().join("mine.csv");
    std::fs::write(&csv, "菜鸟,萌新\n").unwrap();
    let host_ = host(
        root.path(),
        None,
        json!({"blocklist": csv.to_string_lossy()}),
    )
    .await;
    let out = call(&host_, "filter", json!({"text": "菜鸟傻逼"})).await;
    assert_eq!(out["text"], "萌新傻逼", "只用自己的词表");
    host_.close().await;

    let host_ = host(root.path(), None, json!({"blocklist": "Z:/没有/这个.csv"})).await;
    let error = fails(&host_, "filter", json!({"text": "菜鸟"})).await;
    assert!(error.contains("屏蔽词 CSV"), "{error}");
    let error = fails(&host_, "process", json!({"text": "菜鸟"})).await;
    assert!(error.contains("屏蔽词 CSV"), "{error}");
    host_.close().await;
}

/// 润色、翻译单独用：用她的模型（风格、语言照参数或设置）；没有 Key 时报一句清楚的错。
#[tokio::test]
async fn polish_and_translate_ask_her_model() {
    let root = tempfile::tempdir().unwrap();
    let host = host(
        root.path(),
        Some(Ok("【{input}】")),
        json!({"translate_to": "日文"}),
    )
    .await;
    let out = call(
        &host,
        "polish",
        json!({"text": "那个闪了", "style": "队友短讯"}),
    )
    .await;
    assert_eq!(out, json!({"text": "【那个闪了】"}));
    let out = call(&host, "translate", json!({"text": "闪现交了"})).await;
    assert_eq!(out["text"], "【闪现交了】");
    let out = call(
        &host,
        "translate",
        json!({"text": "闪现交了", "to": "English"}),
    )
    .await;
    assert_eq!(out["text"], "【闪现交了】");
    let calls = host.model_calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].messages[0].role, "system");
    assert!(
        calls[0].messages[0].content.contains("短"),
        "队友短讯的提示词"
    );
    assert_eq!(calls[0].temperature, Some(0.2f32 as f64));
    assert!(
        calls[1].messages[0].content.contains("Japanese"),
        "设置里的语言"
    );
    assert!(
        calls[2].messages[0].content.contains("闪现 → Flash"),
        "中→英带术语表"
    );
    let error = fails(&host, "polish", json!({"text": "x", "style": "火星文"})).await;
    assert!(error.contains("火星文"), "{error}");
    host.close().await;
}

#[tokio::test]
async fn polish_and_translate_without_a_key_fail_clearly() {
    let root = tempfile::tempdir().unwrap();
    let host = host(root.path(), None, json!({})).await;
    for tool in ["polish", "translate"] {
        let error = fails(&host, tool, json!({"text": "闪现交了"})).await;
        assert!(error.contains("要 Key"), "{tool}: {error}");
        assert!(error.contains("API 连接"), "{tool}: {error}");
    }
    host.close().await;
}

/// 照设置跑一遍：屏蔽词 → 润色 → 翻译，记一条“处理好了”的记录（原话和处理后的话），回 record。
#[tokio::test]
async fn process_runs_the_settings_pipeline_and_keeps_a_record() {
    let root = tempfile::tempdir().unwrap();
    let host = host(
        root.path(),
        Some(Ok("<{input}>")),
        json!({"polish": true, "translate": true}),
    )
    .await;
    let out = call(&host, "process", json!({"text": "傻逼别送了"})).await;
    assert_eq!(out["text"], "<<**别送了>>");
    assert_eq!(out["sourceText"], "傻逼别送了");
    assert_eq!(out["skipped"], json!([]));
    let steps: Vec<&str> = out["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["step"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["filter", "polish", "translate"]);
    assert!(out["steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["outcome"] == "succeeded"));
    let record = out["record"].as_str().unwrap().to_string();

    let list = call(&host, "records", json!({})).await;
    assert_eq!(list["total"], 1);
    let r = &list["records"][0];
    assert_eq!(r["sessionId"], record.as_str());
    assert_eq!(r["outcome"], "processed");
    assert_eq!(r["finalText"], "<<**别送了>>");
    assert_eq!(r["sourceText"], "傻逼别送了");
    assert!(r["processDurationMs"].is_u64());
    assert!(records_dir(root.path()).join(vi::records::FILE).is_file());

    // 只跑给的几步（照给的顺序）
    let out = call(
        &host,
        "process",
        json!({"text": "闪现", "steps": ["translate", "filter"]}),
    )
    .await;
    assert_eq!(out["text"], "<闪现>");
    assert_eq!(out["steps"][0]["step"], "translate");
    host.close().await;
}

/// 没有 Key：润色、翻译跳过（skipped 里说为什么），屏蔽词照常，记录照记。
#[tokio::test]
async fn process_skips_polish_and_translate_without_a_key() {
    let root = tempfile::tempdir().unwrap();
    let host = host(
        root.path(),
        None,
        json!({"polish": true, "translate": true}),
    )
    .await;
    let out = call(&host, "process", json!({"text": "傻逼别送了"})).await;
    assert_eq!(out["text"], "**别送了");
    let skipped: Vec<&str> = out["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["step"].as_str().unwrap())
        .collect();
    assert_eq!(skipped, ["polish", "translate"]);
    assert!(out["skipped"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("要 Key"));
    assert_eq!(out["steps"].as_array().unwrap().len(), 1);
    assert!(host.model_calls().is_empty());
    let list = call(&host, "records", json!({})).await;
    assert_eq!(list["records"][0]["finalText"], "**别送了");
    // 设置里的状态也说没有 Key
    let status = call(&host, "status", json!({})).await;
    assert_eq!(status["keyReady"], false);
    assert!(status["reason"].is_string());
    host.close().await;
}

/// 尽力的步骤（默认“继续使用上一步结果”）失败：保留上一步的文字接着跑，整次成功；trace 里记着失败和原因。
#[tokio::test]
async fn best_effort_step_failing_keeps_the_previous_text() {
    let root = tempfile::tempdir().unwrap();
    let host = host(
        root.path(),
        Some(Err("服务商说太忙了")),
        json!({"polish": true, "translate": true}),
    )
    .await;
    let out = call(&host, "process", json!({"text": "傻逼别送了"})).await;
    assert_eq!(out["text"], "**别送了");
    let steps = out["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[1]["outcome"], "failed");
    assert!(steps[1]["error"].as_str().unwrap().contains("太忙"));
    assert_eq!(steps[2]["outcome"], "failed");
    let list = call(&host, "records", json!({})).await;
    assert_eq!(list["records"][0]["outcome"], "processed");
    host.close().await;
}

/// 必须的步骤（“停止，不发送”）失败：整次失败（报错，这一句不发），记一条“没发出去”的记录和原因，后面的步骤不跑。
#[tokio::test]
async fn required_step_failing_fails_the_whole_run() {
    let root = tempfile::tempdir().unwrap();
    let host = host(
        root.path(),
        Some(Err("服务商说太忙了")),
        json!({"polish": true, "polish_on_error": "停止，不发送", "translate": true}),
    )
    .await;
    let error = fails(&host, "process", json!({"text": "傻逼别送了"})).await;
    assert!(error.contains("润色失败了，这一句不发"), "{error}");
    assert!(error.contains("太忙"), "{error}");
    assert_eq!(host.model_calls().len(), 1, "翻译没跑");
    let list = call(&host, "records", json!({})).await;
    let r = &list["records"][0];
    assert_eq!(r["outcome"], "error");
    assert_eq!(r["finalText"], "");
    assert_eq!(r["sourceText"], "傻逼别送了");
    assert!(r["error"].as_str().unwrap().contains("太忙"));
    // 试一试也一样失败，但不记
    let error = fails(&host, "try", json!({"text": "傻逼"})).await;
    assert!(error.contains("润色失败了"), "{error}");
    assert_eq!(call(&host, "records", json!({})).await["total"], 1);
    host.close().await;
}

/// mark：记下发出去了（游戏、频道照回执）或者没发出去（原因照回执）；找不到的记录不算错。
#[tokio::test]
async fn mark_writes_the_send_result_on_the_record() {
    let root = tempfile::tempdir().unwrap();
    let host = host(root.path(), None, json!({})).await;
    let first = call(&host, "process", json!({"text": "上路来人"})).await["record"]
        .as_str()
        .unwrap()
        .to_string();
    let second = call(&host, "process", json!({"text": "撤"})).await["record"]
        .as_str()
        .unwrap()
        .to_string();
    let out = call(
        &host,
        "mark",
        json!({"record": first, "result": "sent", "receipt": {
            "ok": true, "game": {"id": "lol", "name": "英雄联盟"}, "channel": {"id": "team", "name": "队伍"}}}),
    )
    .await;
    assert_eq!(
        out,
        json!({"record": first, "outcome": "sent", "found": true})
    );
    call(
        &host,
        "mark",
        json!({"record": second, "result": "failed", "receipt": {"ok": false, "reason": "游戏不在前台"}}),
    )
    .await;
    let list = call(&host, "records", json!({})).await;
    let by_id = |id: &str| {
        list["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sessionId"] == id)
            .unwrap()
            .clone()
    };
    let sent = by_id(&first);
    assert_eq!(sent["outcome"], "sent");
    assert_eq!(sent["game"], json!({"id": "lol", "name": "英雄联盟"}));
    assert_eq!(sent["channel"]["name"], "队伍");
    assert!(sent["error"].is_null());
    let failed = by_id(&second);
    assert_eq!(failed["outcome"], "error");
    assert_eq!(failed["error"], "游戏不在前台");
    let out = call(
        &host,
        "mark",
        json!({"record": "vi-nope", "result": "sent"}),
    )
    .await;
    assert_eq!(out["found"], false);
    fails(&host, "mark", json!({"record": first, "result": "maybe"})).await;
    host.close().await;
}

/// 设置“不记录”：照样处理，不写文件；记几条照设置裁。
#[tokio::test]
async fn records_follow_the_settings() {
    let root = tempfile::tempdir().unwrap();
    let host_ = host(root.path(), None, json!({"records": "不记录"})).await;
    call(&host_, "process", json!({"text": "撤"})).await;
    assert!(!records_dir(root.path()).join(vi::records::FILE).exists());
    host_.close().await;

    let host_ = host(root.path(), None, json!({"records_max": 2})).await;
    for text in ["一", "二", "三"] {
        call(&host_, "process", json!({"text": text})).await;
    }
    let list = call(&host_, "records", json!({})).await;
    assert_eq!(list["total"], 2);
    assert_eq!(list["records"][0]["finalText"], "三");
    let list = call(&host_, "records", json!({"limit": 1})).await;
    assert_eq!(list["records"].as_array().unwrap().len(), 1);
    assert_eq!(list["truncated"], true);
    host_.close().await;
}

#[tokio::test]
async fn records_can_be_deleted_and_cleared() {
    let root = tempfile::tempdir().unwrap();
    let host = host(root.path(), None, json!({})).await;
    for text in ["一", "二", "三"] {
        call(&host, "process", json!({"text": text})).await;
    }
    let list = call(&host, "records", json!({})).await;
    let r = &list["records"][1];
    call(
        &host,
        "records.delete",
        json!({"sessionId": r["sessionId"], "ts": r["ts"]}),
    )
    .await;
    let list = call(&host, "records", json!({})).await;
    assert_eq!(list["total"], 2);
    assert!(list["records"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["finalText"] != "二"));
    call(&host, "records.clear", json!({})).await;
    assert_eq!(call(&host, "records", json!({})).await["total"], 0);
    host.close().await;
}

/// 录音：只认记录目录里 audio/ 下的 wav（不许带路径），没有的回 null。
#[tokio::test]
async fn the_records_page_plays_recordings() {
    let root = tempfile::tempdir().unwrap();
    let dir = records_dir(root.path());
    let name = vi::records::write_audio_in(&dir, "s1", &[0.0f32; 160]).unwrap();
    let host = host(root.path(), None, json!({})).await;
    let out = call(&host, "audio", json!({"file": name})).await;
    assert!(out["data"].as_str().unwrap().starts_with("UklGR"), "RIFF");
    let out = call(&host, "audio", json!({"file": "gone.wav"})).await;
    assert!(out["data"].is_null());
    fails(&host, "audio", json!({"file": "../secret.wav"})).await;
    host.close().await;
}

/// status：每一步开没开、失败时怎么办、用哪份词表；默认只开屏蔽词。blocklist：导出的默认词表。
#[tokio::test]
async fn status_and_the_default_blocklist() {
    let root = tempfile::tempdir().unwrap();
    let host_ = host(root.path(), Some(Ok("x")), json!({})).await;
    let status = call(&host_, "status", json!({})).await;
    assert_eq!(status["keyReady"], true);
    assert!(status.get("reason").is_none());
    let on: Vec<bool> = status["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["on"].as_bool().unwrap())
        .collect();
    assert_eq!(on, [true, false, false]);
    assert_eq!(status["steps"][0]["onError"], "required");
    assert_eq!(status["steps"][1]["onError"], "best-effort");
    assert_eq!(status["steps"][0]["blocklist"]["custom"], false);
    let rules = status["steps"][0]["blocklist"]["rules"].as_u64().unwrap();
    assert!(rules > 10);
    assert_eq!(
        status["records"],
        json!({"mode": "保留最近几条", "max": 1000, "audio": false})
    );
    let csv = call(&host_, "blocklist", json!({})).await;
    assert_eq!(csv["rules"].as_u64(), Some(rules));
    assert!(csv["csv"].as_str().unwrap().contains("傻逼"));
    host_.close().await;

    let host_ = host(root.path(), None, json!({"blocklist": "Z:/没有.csv"})).await;
    let status = call(&host_, "status", json!({})).await;
    assert!(status["steps"][0]["blocklist"]["error"].is_string());
    host_.close().await;
}

/// 重发（第 2 期 / 阶段 3B）：经插件桥调用 `kotone/input.send_chat`——不给记录是最近一条有字的；照记录上的游戏方案、频道和
/// 发去的窗口（`mark` 照回执记下的）；发没发出去写回记录；没发出去不算工具出错，照实回 `ok = false`；找不到的记录说清楚。
#[tokio::test]
async fn resend_goes_through_the_game_chat_entry_and_marks_the_record() {
    let root = tempfile::tempdir().unwrap();
    let host = host(root.path(), None, json!({})).await;
    let first = call(&host, "process", json!({"text": "上路来人"})).await["record"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &host,
        "mark",
        json!({"record": first, "result": "failed", "receipt": {
            "ok": false, "reason": "游戏不在前台",
            "game": {"id": "lol", "name": "英雄联盟"},
            "channel": {"id": "all", "name": "所有人"},
            "window": 4242
        }}),
    )
    .await;
    let out = call(&host, "resend", json!({})).await;
    assert_eq!(out["record"], first.as_str());
    assert_eq!(out["ok"], true);
    assert_eq!(out["text"], "上路来人");
    let calls = host.send_chat_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].lines, ["上路来人"]);
    assert_eq!(calls[0].open_key, "Shift+Enter");
    assert_eq!(calls[0].send_key, "Enter");
    assert_eq!(calls[0].restore_window, Some(4242));
    assert!(calls[0].strict_target);
    let list = call(&host, "records", json!({})).await;
    assert_eq!(list["records"][0]["outcome"], "sent");
    assert!(list["records"][0]["error"].is_null());
    host.close().await;

    let host = FakeHost::start_with(
        vi::server(),
        Fake {
            builtin: true,
            dirs: Some(dirs(root.path())),
            send_chat_fails: Some("游戏不在前台".into()),
            input_tools: input_tools(),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = call(&host, "resend", json!({"record": first})).await;
    assert_eq!(out["ok"], false);
    assert_eq!(out["reason"], "游戏不在前台");
    let list = call(&host, "records", json!({})).await;
    assert_eq!(list["records"][0]["outcome"], "error");
    assert_eq!(list["records"][0]["error"], "游戏不在前台");
    let error = fails(&host, "resend", json!({"record": "vi-nope"})).await;
    assert!(error.contains("找不到"), "{error}");
    host.close().await;
}

/// 阶段 3B：游戏方案管理（列、保存、删、恢复默认）+ 保存/重置时立即刷新生效热词。
#[tokio::test]
async fn profiles_crud_and_immediate_hotword_push() {
    use kotone_plugin::bridge::ForegroundWindowResult;
    let root = tempfile::tempdir().unwrap();
    let host = FakeHost::start_with(
        vi::server(),
        Fake {
            builtin: true,
            dirs: Some(dirs(root.path())),
            foreground_window: Some(ForegroundWindowResult {
                handle: Some(100),
                process: Some("League of Legends.exe".into()),
                title: Some("League of Legends".into()),
                is_kotone: false,
                is_desktop: false,
            }),
            input_tools: input_tools(),
            ..Fake::default()
        },
    )
    .await
    .unwrap();

    let listed = call(&host, "profiles.list", json!({})).await;
    assert_eq!(listed["activeProfile"], "lol");
    let ids: Vec<&str> = listed["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"*") && ids.contains(&"lol") && ids.contains(&"cs2"));

    // 新增自定义方案
    let saved = call(
        &host,
        "profiles.save",
        json!({
            "id": "valorant",
            "name": "无畏契约",
            "processNames": ["VALORANT-Win64-Shipping.exe"],
            "openKey": "Enter",
            "sendKey": "Enter",
            "preOpenMs": 40,
            "prePasteMs": 20,
            "preSendMs": 20,
            "preferClipboardPaste": true,
            "channels": [
                {"id": "team", "label": "队伍", "openKey": "Enter", "default": true},
                {"id": "all", "label": "所有人", "openKey": "Shift+Enter", "default": false}
            ],
            "hotwords": ["下包", "拆包", "捷风"]
        }),
    )
    .await;
    assert_eq!(saved["profile"]["id"], "valorant");
    assert_eq!(
        saved["profile"]["hotwords"],
        json!(["下包", "拆包", "捷风"])
    );

    // 切前台到无畏契约后修改热词，立即推送给地基
    host.set_foreground_window(ForegroundWindowResult {
        handle: Some(200),
        process: Some("VALORANT-Win64-Shipping.exe".into()),
        title: Some("VALORANT".into()),
        is_kotone: false,
        is_desktop: false,
    });
    call(
        &host,
        "profiles.save",
        json!({
            "id": "valorant",
            "name": "无畏契约",
            "processNames": ["VALORANT-Win64-Shipping.exe"],
            "openKey": "Enter",
            "sendKey": "Enter",
            "preOpenMs": 40,
            "prePasteMs": 20,
            "preSendMs": 20,
            "preferClipboardPaste": true,
            "channels": [
                {"id": "team", "label": "队伍", "openKey": "Enter", "default": true}
            ],
            "hotwords": ["下包", "贤者"]
        }),
    )
    .await;
    assert_eq!(
        host.hotwords().last().cloned(),
        Some(vec!["下包".to_string(), "贤者".to_string()])
    );

    // 删除自定义方案；不能删 *
    let deleted = call(&host, "profiles.delete", json!({"id": "valorant"})).await;
    assert_eq!(deleted["deleted"], true);
    let err = fails(&host, "profiles.delete", json!({"id": "*"})).await;
    assert!(err.contains("不能删除"), "{err}");

    // 修改预设后可恢复默认
    call(
        &host,
        "profiles.save",
        json!({
            "id": "cs2",
            "name": "CS2 自定义",
            "processNames": ["cs2.exe"],
            "openKey": "Y",
            "sendKey": "Enter",
            "preOpenMs": 100,
            "prePasteMs": 50,
            "preSendMs": 50,
            "preferClipboardPaste": true,
            "channels": [{"id": "all", "label": "所有人", "openKey": "Y", "default": true}],
            "hotwords": ["自定义词"]
        }),
    )
    .await;
    let restored = call(&host, "profiles.reset", json!({"id": "cs2"})).await;
    assert_eq!(restored["profile"]["name"], "Counter-Strike 2");
    assert!(restored["profile"]["hotwords"].as_array().unwrap().len() > 5);
    host.close().await;
}

/// 阶段 3B：频道状态维护、`voice-input.channel.next` 与 `voice-input.channel.current`。
#[tokio::test]
async fn channel_next_and_current_cycle_and_patch_state() {
    use kotone_plugin::bridge::ForegroundWindowResult;
    let root = tempfile::tempdir().unwrap();
    let host = FakeHost::start_with(
        vi::server(),
        Fake {
            builtin: true,
            dirs: Some(dirs(root.path())),
            foreground_window: Some(ForegroundWindowResult {
                handle: Some(301),
                process: Some("League of Legends.exe".into()),
                title: Some("League of Legends".into()),
                is_kotone: false,
                is_desktop: false,
            }),
            input_tools: input_tools(),
            ..Fake::default()
        },
    )
    .await
    .unwrap();

    // 默认频道是 team
    let cur = call(&host, "channel.current", json!({})).await;
    assert_eq!(
        cur,
        json!({"profile": "lol", "channel": "team", "label": "队伍"})
    );

    // 切一次 → all
    let next1 = call(&host, "channel.next", json!({})).await;
    assert_eq!(
        next1,
        json!({"profile": "lol", "switched": true, "channel": "all", "label": "所有人"})
    );
    let cur = call(&host, "channel.current", json!({})).await;
    assert_eq!(cur["channel"], "all");

    // 再切一次 → 回到 team
    let next2 = call(&host, "channel.next", json!({})).await;
    assert_eq!(next2["switched"], true);
    assert_eq!(next2["channel"], "team");

    // 单频道游戏（通用 *）不切
    let single = call(&host, "channel.next", json!({"profile": "*"})).await;
    assert_eq!(single["switched"], false);
    assert!(single["reason"].as_str().unwrap().contains("只有一个频道"));
    host.close().await;
}

/// 阶段 3B：`voice-input.send` 安全边界与频道解析规则（非玩家拒 Kotone/桌面/非游戏窗口、玩家回落 `*`、不传频道用默认不泄密、
/// 单频道拒 `all` 但允许 `team` 退默认）。
#[tokio::test]
async fn send_enforces_security_boundaries_and_channel_rules() {
    use kotone_plugin::bridge::ForegroundWindowResult;
    let root = tempfile::tempdir().unwrap();
    let host = FakeHost::start_with(
        vi::server(),
        Fake {
            builtin: true,
            dirs: Some(dirs(root.path())),
            foreground_window: Some(ForegroundWindowResult {
                handle: Some(1),
                process: Some("kotone.exe".into()),
                title: Some("Kotone".into()),
                is_kotone: true,
                is_desktop: false,
            }),
            input_tools: input_tools(),
            ..Fake::default()
        },
    )
    .await
    .unwrap();

    // 1. 非玩家拒 Kotone 自身窗口
    let out = call(&host, "send", json!({"text": "hi"})).await;
    assert_eq!(out["ok"], false);
    assert!(out["reason"].as_str().unwrap().contains("Kotone"), "{out}");

    // 2. 非玩家拒桌面
    host.set_foreground_window(ForegroundWindowResult {
        handle: Some(2),
        process: Some("explorer.exe".into()),
        title: None,
        is_kotone: false,
        is_desktop: true,
    });
    let out = call(&host, "send", json!({"text": "hi"})).await;
    assert_eq!(out["ok"], false);
    assert!(out["reason"].as_str().unwrap().contains("桌面"), "{out}");

    // 3. 非玩家拒未知程序；asPlayer = true 允许走 * 通用方案
    host.set_foreground_window(ForegroundWindowResult {
        handle: Some(3),
        process: Some("notepad.exe".into()),
        title: Some("记事本".into()),
        is_kotone: false,
        is_desktop: false,
    });
    let out = call(&host, "send", json!({"text": "hi"})).await;
    assert_eq!(out["ok"], false);
    assert!(
        out["reason"].as_str().unwrap().contains("notepad.exe"),
        "{out}"
    );
    assert!(host.send_chat_calls().is_empty());

    let out = call(&host, "send", json!({"text": "玩家打字", "asPlayer": true})).await;
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["game"]["id"], "*");
    assert_eq!(host.send_chat_calls().len(), 1);
    assert_eq!(host.send_chat_calls()[0].open_key, "Enter");

    // 4. 在 LoL 里切过频道到 all，但伙伴不传 channel 时仍必须发默认频道 team（绝不泄密到 all）
    host.set_foreground_window(ForegroundWindowResult {
        handle: Some(4),
        process: Some("League of Legends.exe".into()),
        title: Some("League of Legends".into()),
        is_kotone: false,
        is_desktop: false,
    });
    call(&host, "channel.next", json!({})).await;
    assert_eq!(
        call(&host, "channel.current", json!({})).await["channel"],
        "all"
    );
    let out = call(&host, "send", json!({"text": "打龙"})).await;
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        out["channel"]["id"], "team",
        "未指定频道必须用默认频道，不跟随玩家临时切过的 all"
    );
    assert_eq!(host.send_chat_calls().last().unwrap().open_key, "Enter");

    // 5. 单频道游戏（原神）：发给更多人（all）拒绝；发给更少人（team）安全退默认
    host.set_foreground_window(ForegroundWindowResult {
        handle: Some(5),
        process: Some("YuanShen.exe".into()),
        title: Some("原神".into()),
        is_kotone: false,
        is_desktop: false,
    });
    let refused_all = call(&host, "send", json!({"text": "hi", "channel": "all"})).await;
    assert_eq!(refused_all["ok"], false, "单频道游戏不能发给更多人 all");
    let ok_team = call(&host, "send", json!({"text": "hi", "channel": "team"})).await;
    assert_eq!(ok_team["ok"], true, "{ok_team}");
    assert_eq!(ok_team["game"]["id"], "genshin");
    host.close().await;
}

/// 处理一句时每一步报进度（第 2 期：地基照它在悬浮窗上写“语音输入 · 润色中…”）。
#[tokio::test]
async fn process_reports_each_step_as_progress() {
    let root = tempfile::tempdir().unwrap();
    let host = host(
        root.path(),
        Some(Ok("({input})")),
        json!({"polish": true, "translate": true}),
    )
    .await;
    call(&host, "process", json!({"text": "傻逼别送了"})).await;
    let progress = host.progress();
    assert!(progress.iter().any(|m| m == "润色中"), "{progress:?}");
    assert!(progress.iter().any(|m| m == "翻译中"), "{progress:?}");
    host.close().await;
}

/// 试一试：照设置跑、不记录。
#[tokio::test]
async fn try_does_not_keep_a_record() {
    let root = tempfile::tempdir().unwrap();
    let host = host(root.path(), Some(Ok("({input})")), json!({"polish": true})).await;
    let out = call(&host, "try", json!({"text": "傻逼"})).await;
    assert_eq!(out["text"], "(**)");
    assert!(out["durationMs"].is_u64());
    assert!(out.get("record").is_none());
    assert_eq!(call(&host, "records", json!({})).await["total"], 0);
    host.close().await;
}

/// 两页和“没发出去”卡片的文字（`t("…")`、`N("…")`）、清单里给玩家看的名字、说明、标题、卡片、热键、设置的字段和选项、自带的
/// 自动化的名字、说明、参数和选项（第 2 期）都有英文；英文里没有用不到的条目。
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let en: Map<String, Value> = serde_json::from_str(include_str!("../messages/en.json")).unwrap();
    let mut wanted: Vec<String> = Vec::new();
    for app in [
        vi::HOME_APP,
        vi::RECORDS_APP,
        vi::PROCESSING_APP,
        vi::PROFILES_APP,
        vi::FAILED_APP,
    ] {
        for marker in ["t(\"", "N(\""] {
            for (at, _) in app.match_indices(marker) {
                let before = app[..at].chars().last();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                    continue;
                }
                let rest = &app[at + marker.len() - 1..];
                let literal: String = serde_json::Deserializer::from_str(rest)
                    .into_iter::<String>()
                    .next()
                    .unwrap()
                    .unwrap();
                wanted.push(literal);
            }
        }
    }
    assert!(wanted.len() > 60, "页面里认出的字太少：{}", wanted.len());
    let manifest = kotone_plugin::Manifest::from_toml(vi::MANIFEST).unwrap();
    wanted.push(manifest.name.clone());
    wanted.push(manifest.description.clone());
    wanted.extend(manifest.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(manifest.pages.iter().map(|p| p.title.clone()));
    for card in &manifest.cards {
        wanted.push(card.title.clone());
        wanted.push(card.description.clone());
    }
    for resource in &manifest.resources {
        wanted.extend(resource.label.clone());
        wanted.push(resource.description.clone());
    }
    for (file, text) in vi::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(!header.name.is_empty(), "{file}");
        wanted.push(header.name.clone());
        wanted.push(header.description.clone());
        for param in &header.params {
            wanted.push(param.label.clone());
            wanted.push(param.description.clone());
            wanted.extend(param.options.iter().cloned());
        }
    }
    let settings = manifest.settings.unwrap();
    for group in &settings.groups {
        wanted.push(group.label.clone());
        wanted.push(group.description.clone());
    }
    for field in &settings.fields {
        wanted.push(field.label.clone());
        wanted.push(field.description.clone());
        wanted.extend(field.options.iter().cloned());
    }
    wanted.retain(|w| !w.is_empty());
    let missing: Vec<&String> = wanted.iter().filter(|w| !en.contains_key(*w)).collect();
    assert!(missing.is_empty(), "没有英文：{missing:?}");
    let unused: Vec<&String> = en.keys().filter(|k| !wanted.contains(k)).collect();
    assert!(unused.is_empty(), "用不到的英文：{unused:?}");
}

/// 送页面的 HTML：翻译嵌进 `MESSAGES`（`</` 写成 `<\/`），页面的其他部分一字不改；两页都是清单里的页面，“没发出去”是清单里的
/// 卡片（第 2 期）。
#[test]
fn the_pages_carry_their_translations() {
    for app in [
        vi::HOME_APP,
        vi::RECORDS_APP,
        vi::PROCESSING_APP,
        vi::PROFILES_APP,
        vi::FAILED_APP,
    ] {
        let html = vi::app_html(app);
        assert_eq!(app.matches(vi::MESSAGES_SLOT).count(), 1);
        assert!(!html.contains(vi::MESSAGES_SLOT));
        let start = html.find("var MESSAGES = ").unwrap() + "var MESSAGES = ".len();
        let end = start
            + html[start..]
                .find(";\r\n")
                .or_else(|| html[start..].find(";\n"))
                .unwrap();
        let embedded: Value = serde_json::from_str(&html[start..end]).unwrap();
        assert_eq!(embedded["en"]["识别记录"], "Recognition records");
        assert!(!html[start..end].contains("</"));
        let (before, after) = app.split_once(vi::MESSAGES_SLOT).unwrap();
        assert!(html.starts_with(before) && html.ends_with(after));
    }
    let manifest = kotone_plugin::Manifest::from_toml(vi::MANIFEST).unwrap();
    let pages: Vec<&str> = manifest.pages.iter().map(|p| p.uri.as_str()).collect();
    assert_eq!(
        pages,
        [
            vi::HOME_PAGE,
            vi::RECORDS_PAGE,
            vi::PROCESSING_PAGE,
            vi::PROFILES_PAGE
        ]
    );
    let cards: Vec<&str> = manifest.cards.iter().map(|c| c.uri.as_str()).collect();
    assert_eq!(cards, [vi::FAILED_CARD]);
}

/// 清单检查（插件标准）没有错；插件只依赖插件桥（Cargo.toml 里没有本体的 crate）。
#[test]
fn the_manifest_is_valid_and_the_crate_only_depends_on_the_bridge() {
    let manifest = kotone_plugin::Manifest::from_toml(vi::MANIFEST).unwrap();
    let problems: Vec<_> = manifest
        .validate(&kotone_plugin::Rules { builtin: true })
        .into_iter()
        .filter(|p| p.is_error())
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let cargo = include_str!("../Cargo.toml");
    for line in cargo
        .lines()
        .filter(|l| l.trim_start().starts_with("kotone"))
    {
        let name = line.trim_start().split(['.', ' ', '=']).next().unwrap();
        assert_eq!(name, "kotone-plugin", "{line}");
    }
}

/// 自带的自动化（ADR 070 第 2 期）：插件文件夹照 `plugin validate` 查没有 ✗；编进 Kotone 的那份（`AUTOMATIONS`，外壳交给宿主）
/// 和 `automations/` 里的文件一个不少、一字不差——加了文件忘了嵌进来这里就红。
#[test]
fn the_bundled_automations_are_valid_and_all_embedded() {
    use kotone_plugin::bundle::{validate_path, Level};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let report = validate_path(dir, &kotone_plugin::Rules { builtin: true }).unwrap();
    let fails: Vec<String> = report
        .sections
        .iter()
        .flat_map(|s| &s.lines)
        .filter(|l| l.level == Level::Fail)
        .map(|l| l.text.clone())
        .collect();
    assert!(fails.is_empty(), "{fails:?}");
    let mut on_disk: Vec<(String, String)> = std::fs::read_dir(dir.join("automations"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "luau"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    on_disk.sort();
    let mut embedded: Vec<(String, String)> = vi::AUTOMATIONS
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    embedded.sort();
    assert_eq!(embedded, on_disk);
    assert_eq!(embedded.len(), 5);
}
