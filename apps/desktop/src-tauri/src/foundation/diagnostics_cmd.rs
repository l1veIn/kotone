//! 诊断命令：ping、导出 / 清空诊断、前端错误日志、资源占用。

use super::diagnostics;
use crate::*;

/// 冒烟测试命令：前端可 invoke("ping") 验证 IPC 通路
#[tauri::command]
pub(crate) fn ping() -> &'static str {
    "pong"
}

/// 导出诊断 ZIP 或仅含用量的凭证。勾选对话后可能包括语音转写。
#[tauri::command]
pub(crate) fn export_diagnostics(
    app: AppHandle,
    path: String,
    window: Option<String>,
    include_conversations: Option<bool>,
    usage_only: Option<bool>,
    all_conversations: Option<bool>,
) -> Result<diagnostics::DiagnosticExportResult, String> {
    let window = diagnostics::DiagnosticWindow::parse(window.as_deref().unwrap_or("all"))?;
    diagnostics::export(
        &app,
        std::path::Path::new(&path),
        window,
        include_conversations.unwrap_or(false),
        usage_only.unwrap_or(false),
        all_conversations.unwrap_or(false),
    )
}

/// 清除本地流程事件与 kotone.log。`stopRecording=true` 时同时关闭后续记录。
#[tauri::command]
pub(crate) fn clear_diagnostics(app: AppHandle, stop_recording: bool) -> Result<(), String> {
    diagnostics::clear(&app, stop_recording)
}

/// 前端全局异常与更新器错误落入持久日志。消息先做主目录脱敏并限制长度。
#[tauri::command]
pub(crate) fn log_frontend_error(context: String, message: String) {
    let context: String = context
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        .take(64)
        .collect();
    let message = diagnostics::redact_home(&message.replace(['\r', '\n'], " "));
    log::log(&format!("frontend error [{context}]: {message}"));
}

// ---------- 设置与配置（§5.3） ----------

/// sysinfo System 常驻进程内存：CPU 百分比依赖两次 refresh 的间隔采样，
/// 复用同一实例才能保证前端每次轮询拿到增量而非 0。
pub(crate) struct ResourceMonitor(pub(crate) Mutex<sysinfo::System>);

/// 当前进程资源占用（前端每 2s 轮询一次）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUsage {
    /// CPU 占用百分比（保留 1 位小数）。sysinfo 语义：自上次 refresh 以来
    /// 的增量采样，首次调用可能为 0；前端 2s 轮询正好提供采样间隔。
    pub cpu_percent: f32,
    /// 常驻内存（字节）
    pub memory_bytes: u64,
}

/// 单次采样当前主进程常驻内存（字节），供加载本地 ASR / OCR 前后测算增量。
/// 不共用 `ResourceMonitor`，避免干扰标题栏 2 秒轮询的 CPU 采样间隔。
pub(crate) fn current_process_memory_bytes() -> u64 {
    let pid = sysinfo::Pid::from_u32(std::process::id());
    let mut sys = sysinfo::System::new();
    sys.refresh_process_specifics(pid, sysinfo::ProcessRefreshKind::new().with_memory());
    sys.process(pid).map(|p| p.memory()).unwrap_or(0)
}

#[tauri::command]
pub(crate) fn get_resource_usage(monitor: tauri::State<ResourceMonitor>) -> ResourceUsage {
    let pid = sysinfo::Pid::from_u32(std::process::id());
    let mut sys = monitor.0.lock().unwrap();
    // 仅刷新本进程的 CPU 与内存，避免游戏时每 2s 遍历全机进程树。
    sys.refresh_process_specifics(
        pid,
        sysinfo::ProcessRefreshKind::new().with_cpu().with_memory(),
    );
    let (cpu_percent, memory_bytes) = sys
        .process(pid)
        .map(|p| ((p.cpu_usage() * 10.0).round() / 10.0, p.memory()))
        .unwrap_or((0.0, 0));
    ResourceUsage {
        cpu_percent,
        memory_bytes,
    }
}

/// 单个第三方插件外部子进程（含其子进程树）的内存占用。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginProcessUsage {
    pub id: String,
    pub name: String,
    pub pid: u32,
    pub memory_bytes: u64,
}

/// 单个本地模型（`asr` / `ocr`）的加载与内存增量明细。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelUsage {
    /// 标识：`"asr"` / `"ocr"`
    pub id: String,
    pub loaded: bool,
    /// 已加载的模型显示名 / 说明（未加载为 `None`）
    pub detail: Option<String>,
    /// 加载前后测得的主进程内存增量（字节）；未加载或未测得正增量时为 `None`
    pub delta_bytes: Option<u64>,
    /// 已加载且允许手动停止卸载时为 `true`
    pub can_stop: bool,
}

/// 右上角 Hover 明细卡片按需查询的完整资源占用明细。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUsageDetail {
    pub cpu_percent: f32,
    pub main_bytes: u64,
    pub webview_bytes: u64,
    pub total_bytes: u64,
    pub plugins: Vec<PluginProcessUsage>,
    pub local_models: Vec<LocalModelUsage>,
}

#[derive(Debug, Clone)]
struct ProcSample {
    pid: u32,
    parent: Option<u32>,
    name: String,
    memory_bytes: u64,
}

fn is_webview2_process(name: &str) -> bool {
    name.eq_ignore_ascii_case("msedgewebview2.exe") || name.eq_ignore_ascii_case("msedgewebview2")
}

/// 按进程树归属计算：Kotone 主进程、归属当前主进程的 WebView2 子进程树、第三方插件外部子进程树。
fn compute_process_breakdown(
    self_pid: u32,
    procs: &[ProcSample],
    external_plugins: &[kotone_plugin::host::ExternalPluginProcess],
) -> (u64, u64, Vec<PluginProcessUsage>) {
    use std::collections::{HashMap, HashSet, VecDeque};

    let mut by_pid: HashMap<u32, &ProcSample> = HashMap::with_capacity(procs.len());
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        by_pid.insert(p.pid, p);
        if let Some(parent) = p.parent {
            if parent != p.pid {
                children.entry(parent).or_default().push(p.pid);
            }
        }
    }

    let main_bytes = by_pid.get(&self_pid).map(|p| p.memory_bytes).unwrap_or(0);
    let plugin_roots: HashSet<u32> = external_plugins.iter().map(|p| p.pid).collect();

    // 1. 归属当前 kotone.exe 的 WebView2 子进程树（不误算其他应用或另一个 Kotone 实例的 WebView2）
    let mut webview_bytes: u64 = 0;
    let mut visited: HashSet<u32> = HashSet::new();
    visited.insert(self_pid);
    let mut queue: VecDeque<u32> = VecDeque::new();
    if let Some(direct) = children.get(&self_pid) {
        for &child in direct {
            if !plugin_roots.contains(&child) && visited.insert(child) {
                queue.push_back(child);
            }
        }
    }
    while let Some(pid) = queue.pop_front() {
        if let Some(proc) = by_pid.get(&pid) {
            if is_webview2_process(&proc.name) {
                webview_bytes = webview_bytes.saturating_add(proc.memory_bytes);
            }
        }
        if let Some(nexts) = children.get(&pid) {
            for &child in nexts {
                if !plugin_roots.contains(&child) && visited.insert(child) {
                    queue.push_back(child);
                }
            }
        }
    }

    // 2. 第三方插件外部子进程（从插件宿主登记的 PID 出发汇总其子树，兼容降权以 explorer 为父进程的场景）
    let mut plugins = Vec::new();
    for ext in external_plugins {
        if !by_pid.contains_key(&ext.pid) {
            continue;
        }
        let mut seen: HashSet<u32> = HashSet::new();
        let mut q: VecDeque<u32> = VecDeque::new();
        seen.insert(ext.pid);
        q.push_back(ext.pid);
        let mut bytes: u64 = 0;
        while let Some(pid) = q.pop_front() {
            if let Some(proc) = by_pid.get(&pid) {
                bytes = bytes.saturating_add(proc.memory_bytes);
            }
            if let Some(nexts) = children.get(&pid) {
                for &child in nexts {
                    if seen.insert(child) {
                        q.push_back(child);
                    }
                }
            }
        }
        plugins.push(PluginProcessUsage {
            id: ext.id.clone(),
            name: ext.name.clone(),
            pid: ext.pid,
            memory_bytes: bytes,
        });
    }
    plugins.sort_by(|a, b| {
        b.memory_bytes
            .cmp(&a.memory_bytes)
            .then_with(|| a.name.cmp(&b.name))
    });

    (main_bytes, webview_bytes, plugins)
}

/// 按需查询完整资源占用明细（仅在 Hover 卡片打开时请求，避免后台常驻遍历进程树）。
#[tauri::command]
pub(crate) async fn get_resource_usage_detail(
    app: AppHandle,
    monitor: tauri::State<'_, ResourceMonitor>,
) -> Result<ResourceUsageDetail, String> {
    let self_pid = std::process::id();
    let cpu_percent = {
        let sys = monitor.0.lock().unwrap();
        sys.process(sysinfo::Pid::from_u32(self_pid))
            .map(|p| (p.cpu_usage() * 10.0).round() / 10.0)
            .unwrap_or(0.0)
    };
    let external_plugins = crate::plugins::host::host()
        .map(kotone_plugin::host::PluginHost::external_processes)
        .unwrap_or_default();
    let asr = super::hearing::local_snapshot(&app);
    let ocr = app
        .try_state::<super::ocr_engines::OcrEngines>()
        .map(|engines| engines.local_snapshot())
        .unwrap_or_default();
    let local_models = vec![
        LocalModelUsage {
            id: "asr".into(),
            loaded: asr.loaded,
            detail: asr.detail,
            delta_bytes: asr.delta_bytes,
            can_stop: asr.loaded,
        },
        LocalModelUsage {
            id: "ocr".into(),
            loaded: ocr.loaded,
            detail: ocr.detail,
            delta_bytes: ocr.delta_bytes,
            can_stop: ocr.loaded,
        },
    ];

    let (main_bytes, webview_bytes, plugins) = tauri::async_runtime::spawn_blocking(move || {
        let mut sys = sysinfo::System::new();
        sys.refresh_processes_specifics(sysinfo::ProcessRefreshKind::new().with_memory());
        let procs: Vec<ProcSample> = sys
            .processes()
            .iter()
            .map(|(pid, p)| ProcSample {
                pid: pid.as_u32(),
                parent: p.parent().map(sysinfo::Pid::as_u32),
                name: p.name().to_string(),
                memory_bytes: p.memory(),
            })
            .collect();
        compute_process_breakdown(self_pid, &procs, &external_plugins)
    })
    .await
    .map_err(|e| format!("采样进程内存明细失败：{e}"))?;

    let plugin_sum: u64 = plugins.iter().map(|p| p.memory_bytes).sum();
    let total_bytes = main_bytes
        .saturating_add(webview_bytes)
        .saturating_add(plugin_sum);

    Ok(ResourceUsageDetail {
        cpu_percent,
        main_bytes,
        webview_bytes,
        total_bytes,
        plugins,
        local_models,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_plugin::host::ExternalPluginProcess;

    fn proc_sample(pid: u32, parent: Option<u32>, name: &str, mb: u64) -> ProcSample {
        ProcSample {
            pid,
            parent,
            name: name.into(),
            memory_bytes: mb * 1024 * 1024,
        }
    }

    #[test]
    fn process_breakdown_sums_only_own_webview2_and_plugin_subtrees() {
        let procs = vec![
            proc_sample(100, Some(1), "kotone.exe", 120),
            // 归属本进程的 WebView2 主进程 + 渲染/GPU 子进程
            proc_sample(200, Some(100), "msedgewebview2.exe", 40),
            proc_sample(201, Some(200), "msedgewebview2.exe", 65),
            proc_sample(202, Some(200), "msedgewebview2.exe", 35),
            // 其他应用的 WebView2，绝不能计入
            proc_sample(900, Some(888), "msedgewebview2.exe", 500),
            // 降权启动（父进程是 explorer 999）的第三方插件：cmd -> node
            proc_sample(300, Some(999), "cmd.exe", 5),
            proc_sample(301, Some(300), "node.exe", 45),
            // 另一个第三方插件（单进程）
            proc_sample(400, Some(100), "python.exe", 80),
        ];
        let externals = vec![
            ExternalPluginProcess {
                id: "alpha".into(),
                name: "Alpha MCP".into(),
                pid: 300,
            },
            ExternalPluginProcess {
                id: "beta".into(),
                name: "Beta MCP".into(),
                pid: 400,
            },
            ExternalPluginProcess {
                id: "exited".into(),
                name: "Exited MCP".into(),
                pid: 9999,
            },
        ];

        let (main_bytes, webview_bytes, plugins) =
            compute_process_breakdown(100, &procs, &externals);
        let mb = 1024 * 1024;
        assert_eq!(main_bytes, 120 * mb);
        assert_eq!(webview_bytes, (40 + 65 + 35) * mb);
        assert_eq!(
            plugins,
            vec![
                PluginProcessUsage {
                    id: "beta".into(),
                    name: "Beta MCP".into(),
                    pid: 400,
                    memory_bytes: 80 * mb,
                },
                PluginProcessUsage {
                    id: "alpha".into(),
                    name: "Alpha MCP".into(),
                    pid: 300,
                    memory_bytes: 50 * mb,
                },
            ]
        );
    }

    #[test]
    fn current_process_memory_bytes_is_nonzero() {
        assert!(current_process_memory_bytes() > 0);
    }
}

// ---------- 会话控制 / 调试 ----------
