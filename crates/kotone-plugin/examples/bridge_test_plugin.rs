//! 测试用的小插件，独立进程那一种（`tests/bridge.rs` 起它；`cargo test -p kotone-plugin` 会先编译 examples）。
//! 代码和进程内的那一种是同一份（`tests/support/test_plugin.rs`）。环境变量 `BRIDGE_TEST_ID` /
//! `BRIDGE_TEST_ACTIVATION` 换 id 和启动时机（测试经宿主的 `env` 给）；`BRIDGE_TEST_HANG` 不握手，
//! `BRIDGE_TEST_IGNORE_STDIN` 标准输入关了也不退出。

#[path = "../tests/support/test_plugin.rs"]
mod test_plugin;

#[tokio::main]
async fn main() {
    let id = std::env::var("BRIDGE_TEST_ID").unwrap_or_else(|_| test_plugin::ID.to_string());
    let activation =
        std::env::var("BRIDGE_TEST_ACTIVATION").unwrap_or_else(|_| r#""on_demand""#.to_string());
    // 宿主把 stderr 收进插件日志（测试看得到这一行）
    eprintln!("{id}: 起来了");
    // 测“握手超时算崩”：什么都不回
    if std::env::var_os("BRIDGE_TEST_HANG").is_some() {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        return;
    }
    let ignore_stdin = std::env::var_os("BRIDGE_TEST_IGNORE_STDIN").is_some();
    if let Err(error) = test_plugin::server_with(&id, &activation)
        .serve_stdio()
        .await
    {
        eprintln!("{id}: {error}");
        std::process::exit(2);
    }
    // 测“关闭时等 3 秒再强杀”：标准输入关了也不退出
    if ignore_stdin {
        eprintln!("{id}: 标准输入关了，我偏不走");
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }
}
