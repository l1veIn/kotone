//! 真起一个第三方插件看 Kotone 会怎么待它（`kotone-cli plugin validate --run`，ADR 065 第 5 期：原来 `plugin check` 的
//! “真起服务器检查”并进 `validate`）。**用宿主同一份代码**：在一个临时的宿主（[`PluginHost`]，临时的 `KOTONE_HOME`）里
//! 照 `mcp.json` 的一项起它（stdio 或 Streamable HTTP），然后：
//!
//! - **连接**：起得来、握得上手（服务器自报的名字和版本）；
//! - **清单**（`kotone://manifest`）：三种第三方的哪一种——0.2 的清单过一遍 `plugin validate` 的同一套检查、`id` 对不对得上
//!   （[`super::manifest::bridge_problem`]）；0.1 的清单报 ✗（工具照常能用，事件和观察项不加载，插件页提示升级）；没有清单报 !
//!   （只给工具）；
//! - **工具**（`tools/list`）：名字合不合规矩；0.2 的清单里 `[[tools]]` 和 `tools/list` 对不对得上；
//! - **观察项**（0.2）：每个真调一次工具，看结果里有没有 `structuredContent`、`field` / `list` / `id` 找不找得到。
//!
//! 三级和 `plugin validate` 一样：✓ 没问题、! 提醒、✗ 要先改。不碰凭据库：Key（`${input:名字}`）由调用的人给（[`Options::secret`]）。

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::config::ServerSpec;
use super::manifest::{self as m, Given};
use super::tools;
use crate::bundle::{Level, Line, Report, Section};
use crate::host::watch::{changed, fresh, lookup, Seen};
use crate::host::{HostConfig, Limits, NoServices, PluginHost};
use crate::{Compare, Manifest, Rules};

/// 真起一次要的东西。
pub struct Options {
    /// 插件 id（玩家在 `mcp.json` 里给的名字）。None = 用清单里的 id（没有清单时用 `plugin`）。
    pub id: Option<String>,
    pub spec: ServerSpec,
    /// `${input:名字}` 的值。
    pub secret: super::SecretFn,
    /// 这一版 Kotone 的版本（比清单的 `kotone`）。
    pub kotone_version: String,
}

fn section(title: &str) -> Section {
    Section {
        title: title.to_string(),
        lines: Vec::new(),
    }
}

fn push(section: &mut Section, level: Level, text: impl Into<String>) {
    section.lines.push(Line {
        level,
        text: text.into(),
    });
}

/// 跑一次（要在 tokio 运行时里调）。
pub async fn run(options: &Options) -> Report {
    let home = std::env::temp_dir().join(format!(
        "kotone-validate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    let report = run_in(options, &home).await;
    let _ = std::fs::remove_dir_all(&home);
    report
}

async fn run_in(options: &Options, home: &std::path::Path) -> Report {
    let mut report = Report {
        plugin: options.id.clone().unwrap_or_default(),
        target: options.spec.summary(),
        sections: Vec::new(),
        manifest: None,
    };
    let mut config = HostConfig::new(home, options.kotone_version.clone());
    config.limits = Limits {
        startup: Duration::from_secs(30),
        backoff: vec![Duration::from_secs(60)],
        crash_limit: 1,
        shutdown_grace: Duration::from_secs(1),
        ..Limits::default()
    };
    let bus = Arc::new(kotone_core::bus::Bus::default());
    let host = PluginHost::new(config, Arc::new(NoServices), bus);
    let first_id = options.id.clone().unwrap_or_else(|| "plugin".into());

    // 连接：先按只给工具起（不知道它有没有 0.2 清单）
    let mut connect = section("连接");
    let launch = match options.spec.resolve(&|name| (options.secret)(name)) {
        Ok(launch) => launch,
        Err(missing) => {
            push(
                &mut connect,
                Level::Fail,
                format!("还没给 Key：{}", missing.join("、")),
            );
            report.sections.push(connect);
            return report;
        }
    };
    let _ = host.add_tools_only(m::stub_manifest(&first_id), launch.clone());
    if let Err(why) = host.ensure_started(&first_id).await {
        let reason = host
            .status(&first_id)
            .and_then(|s| s.reason)
            .unwrap_or_else(|| why.to_string());
        push(&mut connect, Level::Fail, format!("起不来：{reason}"));
        report.sections.push(connect);
        host.shutdown().await;
        return report;
    }
    let listing = host.listing(&first_id).unwrap_or_default();
    let about = listing.server.clone().unwrap_or(Value::Null);
    push(
        &mut connect,
        Level::Ok,
        format!(
            "连上了（{} {}，{}）",
            about.get("name").and_then(Value::as_str).unwrap_or("?"),
            about.get("version").and_then(Value::as_str).unwrap_or("?"),
            if options.spec.is_stdio() {
                "子进程"
            } else {
                "Streamable HTTP"
            }
        ),
    );
    report.sections.push(connect);

    // 清单
    let mut manifest_section = section("清单（kotone://manifest）");
    let given = match (&listing.manifest, &listing.manifest_error) {
        (Some(text), _) => m::read(text, false),
        (None, Some(error)) => Given::broken(error.clone()),
        (None, None) => Given::None,
    };
    let mut bridged: Option<Manifest> = None;
    match given {
        Given::None => push(
            &mut manifest_section,
            Level::Warn,
            "没有清单：Kotone 只给它的工具（没有事件、状态、界面、观察项）。要完整接上，照插件标准 0.2 给 kotone://manifest",
        ),
        Given::Legacy(legacy) => {
            push(
                &mut manifest_section,
                Level::Fail,
                format!(
                    "这是插件标准 {} 的清单：工具照常能用，事件和观察项不加载，插件页写“这个插件要升级到新标准”。照 docs/plugin-standard-0.1-to-0.2.md 升级",
                    legacy.standard
                ),
            );
            if !legacy.events.is_empty() {
                let names: Vec<String> = legacy.events.iter().map(|e| e.name.clone()).collect();
                push(
                    &mut manifest_section,
                    Level::Warn,
                    format!("升级以前收不到的事件：{}", names.join("、")),
                );
            }
        }
        Given::Broken(why) => push(&mut manifest_section, Level::Fail, why.text),
        Given::Current(manifest) => {
            let id = options.id.clone().unwrap_or_else(|| manifest.id.clone());
            report.plugin = id.clone();
            for problem in manifest.validate(&Rules { builtin: false }) {
                let level = if problem.is_error() {
                    Level::Fail
                } else {
                    Level::Warn
                };
                push(
                    &mut manifest_section,
                    level,
                    format!("{}：{}", problem.at, problem.text),
                );
            }
            match m::bridge_problem(&manifest, &id, &options.kotone_version) {
                Some(problem) => push(&mut manifest_section, Level::Fail, problem),
                None => {
                    push(
                        &mut manifest_section,
                        Level::Ok,
                        format!(
                            "插件标准 {} 的清单：Kotone 完整接上（事件、状态、方法、观察项）",
                            crate::STANDARD
                        ),
                    );
                    bridged = Some((*manifest).clone());
                }
            }
            report.manifest = Some(*manifest);
        }
    }
    report.sections.push(manifest_section);

    // 工具
    let mut tool_section = section("工具（tools/list）");
    let listed: Vec<String> = listing
        .tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    let bad: Vec<&String> = listed
        .iter()
        .filter(|n| !tools::valid_tool_name(n))
        .collect();
    push(
        &mut tool_section,
        Level::Ok,
        format!("{} 个工具", listed.len() - bad.len()),
    );
    if !bad.is_empty() {
        push(
            &mut tool_section,
            Level::Warn,
            format!(
                "名字不合 MCP 规矩的工具 Kotone 不要：{}",
                bad.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ),
        );
    }
    if let Some(manifest) = &bridged {
        let declared: BTreeSet<&str> = manifest.tools.iter().map(|t| t.name.as_str()).collect();
        let listed_set: BTreeSet<&str> = listed.iter().map(String::as_str).collect();
        let missing: Vec<&str> = declared.difference(&listed_set).copied().collect();
        let extra: Vec<&str> = listed_set.difference(&declared).copied().collect();
        if !missing.is_empty() {
            push(
                &mut tool_section,
                Level::Fail,
                format!(
                    "清单 [[tools]] 里有、tools/list 里没有：{}",
                    missing.join("、")
                ),
            );
        }
        if !extra.is_empty() {
            push(
                &mut tool_section,
                Level::Warn,
                format!(
                    "tools/list 里有、清单 [[tools]] 里没有（Kotone 不认）：{}",
                    extra.join("、")
                ),
            );
        }
    }
    report.sections.push(tool_section);

    // 页面（MCP Apps）：读得到、是网页、CSP 里会被丢掉的地址
    let mut page_section = section("页面（MCP Apps，ui://）");
    let resources: Vec<kotone_mcp::Resource> = listing
        .resources
        .iter()
        .filter_map(|r| serde_json::from_value(r.clone()).ok())
        .collect();
    let tool_list: Vec<kotone_mcp::Tool> = listing
        .tools
        .iter()
        .filter_map(|t| serde_json::from_value(t.clone()).ok())
        .collect();
    let pages = super::app_pages(&resources, &tool_list);
    if pages.is_empty() {
        push(
            &mut page_section,
            Level::Ok,
            "没有 ui:// 页面：点开插件卡片显示一页工具列表",
        );
    }
    for (uri, title) in pages {
        match host.read_resource(&first_id, &uri).await {
            Err(e) => push(
                &mut page_section,
                Level::Fail,
                format!("{uri}（{title}）读不了：{e}"),
            ),
            Ok(read) => {
                let mime = read
                    .mime_type
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .replace(' ', "");
                if !mime.starts_with("text/html") {
                    push(
                        &mut page_section,
                        Level::Fail,
                        format!("{uri}（{title}）的类型是 \"{mime}\"：要是 text/html;profile=mcp-app，Kotone 不显示"),
                    );
                    continue;
                }
                push(
                    &mut page_section,
                    Level::Ok,
                    format!(
                        "{uri}（{title}）读得到：{} KiB",
                        read.text.len().div_ceil(1024)
                    ),
                );
                let listed = resources
                    .iter()
                    .find(|r| r.uri == uri)
                    .and_then(|r| r.meta.clone());
                let meta = read
                    .meta
                    .clone()
                    .filter(|m| m.get("ui").is_some())
                    .or(listed);
                let dropped = super::csp::dropped_csp(meta.as_ref());
                if !dropped.is_empty() {
                    push(
                        &mut page_section,
                        Level::Warn,
                        format!(
                            "{uri} 的 _meta.ui.csp 里这些会被丢掉（本机、局域网的地址，或者写法不对）：{}",
                            dropped.join("、")
                        ),
                    );
                }
            }
        }
    }
    report.sections.push(page_section);

    // 观察项：按 0.2 清单完整接上以后每个真调一次
    if let Some(manifest) = bridged.filter(|m| !m.watches.is_empty()) {
        let mut watch_section = section("观察项（watches）");
        host.remove(&first_id).await;
        // 按需起（等游戏的、一直开着的在这里都当按需）
        let mut manifest = manifest;
        manifest.activation = None;
        let watches = manifest.watches.clone();
        let events = manifest.events.clone();
        match host.add(manifest, launch) {
            Err(why) => push(&mut watch_section, Level::Fail, why),
            Ok(()) => {
                for watch in &watches {
                    let fields: Vec<String> = events
                        .iter()
                        .find(|e| e.name == watch.event)
                        .and_then(|e| e.schema.get("properties"))
                        .and_then(Value::as_object)
                        .map(|p| p.keys().cloned().collect())
                        .unwrap_or_default();
                    let at = format!("{} ← {}", watch.event, watch.tool);
                    let outcome = host
                        .call_tool(&watch.tool, Value::Object(watch.arguments.clone()))
                        .await;
                    let value = match outcome {
                        Err(e) => {
                            push(
                                &mut watch_section,
                                Level::Fail,
                                format!("{at}：调不了：{e}"),
                            );
                            continue;
                        }
                        Ok(o) if o.is_error => {
                            push(
                                &mut watch_section,
                                Level::Fail,
                                format!("{at}：工具说出错了：{}", o.text),
                            );
                            continue;
                        }
                        Ok(o) => match o.structured {
                            Some(v) => v,
                            None => {
                                push(
                                    &mut watch_section,
                                    Level::Fail,
                                    format!("{at}：结果里没有 structuredContent"),
                                );
                                continue;
                            }
                        },
                    };
                    let checked = match watch.compare {
                        Compare::Changed => {
                            let field = watch.field.as_deref().unwrap_or_default();
                            changed(&mut None, &value, field, &watch.to, &fields).map(|_| ())
                        }
                        Compare::New => {
                            let list = watch.list.as_deref();
                            let id_field = watch.id.as_deref().unwrap_or("id");
                            let ok = fresh(&mut Seen::default(), &value, list, id_field, &fields)
                                .map(|_| ());
                            if ok.is_ok() {
                                let items = lookup(&value, list.unwrap_or(""))
                                    .and_then(Value::as_array)
                                    .map_or(0, Vec::len);
                                let with_id = lookup(&value, list.unwrap_or(""))
                                    .and_then(Value::as_array)
                                    .map_or(0, |a| {
                                        a.iter().filter(|i| lookup(i, id_field).is_some()).count()
                                    });
                                if items > 0 && with_id == 0 {
                                    push(
                                        &mut watch_section,
                                        Level::Warn,
                                        format!("{at}：列表里的元素都没有 {id_field} 字段"),
                                    );
                                }
                            }
                            ok
                        }
                    };
                    match checked {
                        Ok(()) => push(&mut watch_section, Level::Ok, format!("{at}：查得到")),
                        Err(why) => push(&mut watch_section, Level::Fail, format!("{at}：{why}")),
                    }
                }
            }
        }
        report.sections.push(watch_section);
    }
    host.shutdown().await;
    report
}
