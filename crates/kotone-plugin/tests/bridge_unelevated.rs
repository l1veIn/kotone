//! 插件进程一律降到普通权限启动（ADR 065“生命周期”，照 `kotone-mcp` 的 stdio）：用测试开关
//! （`KOTONE_SPAWN_UNELEVATED`，只在这个测试程序里设）强制走“以桌面为父进程创建”的那条路，看插件进程的父进程是桌面、
//! 完整性级别和桌面一样（平常的电脑上就是普通 Medium）。没有桌面（CI 的服务会话）就跳过。
//!
//! Kotone 真以管理员运行时的手动验法：管理员身份启动 Kotone，装一个第三方插件让它起来，任务管理器“详细信息”里加
//! “提升的权限”一列，插件进程是“否”。
#![cfg(all(windows, feature = "host"))]

#[path = "support/test_plugin.rs"]
mod test_plugin;
#[path = "support/win.rs"]
mod win;

use std::sync::Arc;
use std::time::Duration;

use kotone_core::bus::Bus;
use kotone_plugin::host::{HostConfig, Launch, NoServices, PluginHost};
use kotone_plugin::Manifest;
use serde_json::json;
use win::{parent_of, process_integrity, INTEGRITY_MEDIUM};

fn plugin_exe() -> std::path::PathBuf {
    let name = format!("bridge_test_plugin{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join("examples").join(&name))
        .find(|p| p.is_file())
        .expect("找不到测试插件：先 `cargo test -p kotone-plugin --features host`")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_processes_run_unelevated_under_the_desktop() {
    let Some(desktop) = win::desktop_pid() else {
        eprintln!("[bridge_unelevated] 跳过：没有桌面");
        return;
    };
    // 这个测试程序只有这一个测试，设环境变量不影响别的测试
    std::env::set_var(win::FORCE_UNELEVATED_ENV, "1");
    let home = tempfile::tempdir().unwrap();
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits.startup = Duration::from_secs(30);
    let host = PluginHost::new(config, Arc::new(NoServices), Arc::new(Bus::default()));
    host.add(
        Manifest::from_toml(test_plugin::MANIFEST).unwrap(),
        Launch::stdio(plugin_exe().to_string_lossy(), Vec::new()),
    )
    .unwrap();
    let who = host
        .call_tool("bridge-test.whoami", json!({}))
        .await
        .unwrap()
        .structured
        .unwrap();
    let pid = who["pid"].as_u64().unwrap() as u32;
    assert_ne!(pid, std::process::id(), "插件在自己的进程里");
    assert_eq!(parent_of(pid), Some(desktop), "插件进程是桌面起的");
    let desktop_level = process_integrity(desktop).expect("读得到桌面的完整性级别");
    assert_eq!(process_integrity(pid), Some(desktop_level));
    if desktop_level == INTEGRITY_MEDIUM {
        assert_eq!(process_integrity(pid), Some(INTEGRITY_MEDIUM), "普通权限");
    } else {
        eprintln!("[bridge_unelevated] 桌面本身是 {desktop_level:#x}（关了 UAC 的管理员），只比对和桌面一样");
    }
    host.shutdown().await;
    // 关掉以后进程没了（先关输入，等 3 秒再强杀）
    let start = std::time::Instant::now();
    while parent_of(pid).is_some() && start.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let alive = parent_of(pid).is_some();
    if alive {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output();
    }
    assert!(!alive, "插件进程还在");
}
