//! 第三方插件（ADR 065 第 5 期，原来的 `kotone-remote-plugin` 并到这里）：玩家在 `KOTONE_HOME/mcp.json` 里加的 MCP 服务器，
//! **全部由插件桥的新宿主（[`crate::host::PluginHost`]）起**——stdio 和 Streamable HTTP，降权、Job Object、生命周期、日志都是
//! 新宿主那一套。这一层管的是“`mcp.json` 里的一项”在 Kotone 里的样子：
//!
//! - **配置**（[`McpFile`]、[`ServerSpec`]）：`mcpServers` 格式（事实标准，单向门照抄）；Key 写成 `${input:名字}`，存在凭据库，
//!   起的时候才填进去（[`ServerSpec::resolve`]）。**玩家已有的 `mcp.json` 原样能用**。
//! - **导入**（[`import`]）：粘贴配置，或者从 Claude Desktop、VS Code 的配置文件里挑；明文的 Key 搬进凭据库。
//! - **三种第三方**（[`manifest`]）：0.2 清单的完整走桥；0.1 清单的只给工具、插件页提示升级；没有清单的只给工具（原则 5）。
//! - **连接**（[`Server`]）：清单、工具清单记在磁盘上（`remote-cache.json`，Kotone 重开不用先把每个服务器都起一遍）；
//!   `tools/list_changed`；第一次连上才知道它给了 0.2 清单的，换成完整走桥（同一个插件 id）。
//! - **工具**（[`tools`]）：名字、给谁、只读；询问规则和“结果一律不可信”在外壳。
//! - **它的 MCP App**：`ui://` 不限于 `ui://<id>/`，按“哪个服务器给的”记归属（[`Server::owns_uri`]）。
//! - **头像**（[`icon`]）：服务器只给了 `https://` 图标的，下载一次存到插件自己的目录。
//!
//! 照谁做：Goose（rmcp 当客户端、一个扩展一份配置）、VS Code / Claude Desktop（`mcp.json`、信任提示、配置改了要重新信任）、
//! Hermes Agent（剥掉看不见的字符、子进程只拿配置里写的环境变量）、Claude Code（结果和说明的长度上限）。

mod config;
pub mod csp;
pub mod icon;
pub mod import;
pub mod manifest;
pub mod probe;
pub mod sanitize;
mod server;
pub mod tools;

pub use config::{
    check_id, placeholder, placeholders, valid_key_name, Launch as SpecLaunch, McpFile, ServerSpec,
    FILE_NAME, RESERVED_IDS,
};
pub use manifest::{stub_manifest, Broken, Given, Legacy, LegacyEvent, Preset};
pub use server::{
    app_pages, page_slug, About, AppPage, Kind, Known, SecretFn, Server, Status, ToolInfo,
    CACHE_FILE, LOCAL_FILE,
};

/// 删掉一个第三方插件时清干净（ADR 065 第 5 期审查）：装进来的包（`<插件目录>/package/`，同名再加时不会用到旧包里的
/// `plugin.toml` 和程序）、记着的工具清单、它经桥存的凭据（`plugin:<id>:*`）。插件的数据目录 `data/`（以及 `cache/`、
/// `logs/`）不动：ADR 065 没写删插件时删不删（待玩家定）。`mcp.json` 里 `${input:名字}` 的 Key 由外壳删（它知道是哪几个）。
pub fn forget(host: &crate::host::PluginHost, id: &str) {
    let dir = host.plugin_dir(id);
    let _ = std::fs::remove_dir_all(dir.join(crate::host::package::PACKAGE_DIR));
    let _ = std::fs::remove_file(dir.join(CACHE_FILE));
    host.forget_secrets(id);
}

/// 工具调用的结果（协议原样，[`Server::call`] 交回这个）。
pub use kotone_mcp::ToolCallResult;

/// 信任记在插件设置的哪个键（`plugins.<id>.settings.trusted` = 信任时那份配置的指纹）。
pub const TRUST_KEY: &str = "trusted";

/// 插件设置里记的信任是不是这一份配置的（配置变了就不算，要重新信任）。
pub fn trusted_in(settings: &serde_json::Value, fingerprint: &str) -> bool {
    !fingerprint.is_empty()
        && settings.get(TRUST_KEY).and_then(serde_json::Value::as_str) == Some(fingerprint)
}

/// `主机[:端口]` 拆开（IPv6 的 `[::1]:8080` 也认）。
fn split_host(authority: &str) -> (&str, &str) {
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if authority.starts_with('[') {
        if let Some(end) = authority.find(']') {
            return authority.split_at(end + 1);
        }
    }
    match authority.rfind(':') {
        Some(i) => authority.split_at(i),
        None => (authority, ""),
    }
}

/// 网址的主机（小写；`localhost` 照原样）。
pub fn url_host(url: &str) -> Option<String> {
    let (_, rest) = url.trim().split_once("://")?;
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, _) = split_host(&rest[..cut]);
    Some(host.to_ascii_lowercase())
}

/// 本机的地址：`127.0.0.1`（整个 127.0.0.0/8）、`localhost`、`[::1]`。
pub fn local_host(host: &str) -> bool {
    host == "localhost" || host == "[::1]" || host.starts_with("127.")
}
