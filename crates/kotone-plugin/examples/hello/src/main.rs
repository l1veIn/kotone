//! `hello.exe`：独立进程那一种（第三方插件就是这样），经标准输入输出说 MCP。由 Kotone 启动，不用自己开。
//! 这个文件同时是 `kotone-plugin` 的 example `hello_plugin`（它的 tests/hello.rs 起它）。

#[tokio::main]
async fn main() {
    if let Err(error) = hello::server().serve_stdio().await {
        eprintln!("hello: {error}");
        std::process::exit(2);
    }
}
