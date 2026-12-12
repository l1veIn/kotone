//! `kotone-cli plugin`：插件作者用的检查，和玩家装插件的最小入口（插件标准 0.2，`docs/plugin-standard.md`；ADR 065）。
//!
//! - `plugin validate <文件夹 | plugin.toml | 清单.json>`：静态检查——清单、Schema、命名空间，`skills/`、`automations/`、
//!   `messages/` 的基本格式。不连服务器、不跑代码，检查本身在 `kotone_plugin::bundle`（宿主装插件时用同一份）。
//! - `plugin validate --run`（ADR 065 第 5 期：原来 `plugin check` 的“真起服务器检查”并到这里）：照 `mcp.json` 的一项真起它，
//!   **用宿主同一份代码**（`kotone_plugin::host::third_party::probe`）看 Kotone 会怎么待它——三种第三方的哪一种（0.2 完整走桥 /
//!   0.1 只给工具、要升级 / 没有清单只给工具）、工具、观察项真调一次。服务器的给法和 `mcp.json` 的一条一样：
//!   `--command <程序> [-- 参数…]`（子进程）、`--url <网址>`（Streamable HTTP），或者 `--config <文件> [--id <名字>]`。
//! - `plugin check`：旧名字，照 `validate --run` 跑（参数一样），先在 stderr 说一句换名了。
//! - `plugin install <文件夹 | zip> [--sha256 <值>] [--command <包里的程序> [-- 参数…]]`：从文件夹或 zip 装（zip 要校验 sha256），
//!   装到 `<KOTONE_HOME>/plugins/<id>/package/`；给了 `--command` 就顺带在 `mcp.json` 里写一条怎么起它（`kotone_plugin::host::package`）。
//!
//! 共同的：
//!
//! - 检查不碰凭据库、不读 `~/.kotone`：配置里的 `${input:名字}` 只从环境变量 `KOTONE_INPUT_<名字>` 读（名字转大写，字母数字
//!   以外的换成 `_`），读不到就报错说明；填进去的 Key 不出现在输出里。
//! - 输出：给人看的 ✓ / ! / ✗ 清单；`--json` 给机器。
//! - 退出码：有 ✗ 是 1；只有 ! 是 0（`--strict` 时 ! 也算 1）；参数、配置、路径不对是 2。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{Args, Subcommand};
use kotone_plugin::host::market::{self, DetectedSource, MarketOptions, MarketProgress};
use kotone_plugin::host::package;
use kotone_plugin::host::third_party::{check_id, probe, McpFile, ServerSpec};
use serde_json::{json, Map, Value};

/// 不写 `--id` 时插件 id 的占位。
const DEFAULT_ID: &str = "plugin";

#[derive(Subcommand, Debug)]
pub enum PluginCommand {
    /// 照插件标准 0.2 检查一个插件：静态查文件夹（或 plugin.toml、JSON 清单）；加 --run 真起它的服务器看 Kotone 会怎么待它
    Validate(ValidateArgs),
    /// 旧名字：照 `plugin validate --run` 跑（参数一样）
    Check(CheckArgs),
    /// 从本地文件夹 / .zip、npm 包或 GitHub 仓库装一个插件到 KOTONE_HOME/plugins/<id>/package
    Install(InstallArgs),
    /// 按插件标准 0.2 检查并打包成 <id>-<version>.zip、.zip.sha256 与 npm package.json
    Pack(PackArgs),
    /// 浏览插件市场
    Market(MarketArgs),
    /// 更新已安装的第三方插件（含失败自动回滚）
    Update(UpdateArgs),
    /// 卸载第三方插件（清理 package/、install.json、cache/ 与 mcp.json，保留 data/ 与 logs/）
    Uninstall(UninstallArgs),
}

/// 一个服务器怎么起（和 `mcp.json` 的一条一样）。
#[derive(Args, Debug, Default, Clone)]
pub struct ServerArgs {
    /// 子进程：要运行的程序（它的参数写在 -- 后面，如 `--command node -- server.js`）
    #[arg(long)]
    command: Option<String>,
    /// 子进程的参数（写在 -- 后面）
    #[arg(last = true)]
    args: Vec<String>,
    /// 子进程的环境变量 NAME=值（可写多次）
    #[arg(long = "env", value_name = "NAME=值")]
    env: Vec<String>,
    /// 子进程的工作目录
    #[arg(long)]
    cwd: Option<String>,
    /// Streamable HTTP：服务器的网址
    #[arg(long)]
    url: Option<String>,
    /// HTTP 请求头 NAME=值（可写多次）
    #[arg(long = "header", value_name = "NAME=值")]
    header: Vec<String>,
    /// 读一个 mcp.json 格式的文件（{"mcpServers": {…}}），用 --id 那一条（只有一条时可以不写）
    #[arg(long)]
    config: Option<PathBuf>,
    /// 插件 id：玩家在 mcp.json 里给的短名（不写 = 用它清单里的 id）
    #[arg(long)]
    id: Option<String>,
}

impl ServerArgs {
    fn given(&self) -> usize {
        [
            self.command.is_some(),
            self.url.is_some(),
            self.config.is_some(),
        ]
        .into_iter()
        .filter(|b| *b)
        .count()
    }
}

#[derive(Args, Debug)]
pub struct ValidateArgs {
    /// 插件文件夹（里面有 plugin.toml），或者 plugin.toml、kotone://manifest 的 JSON 文件（--run 时不写）
    path: Option<PathBuf>,
    /// 真起它的服务器检查（用 --command / --url / --config 给出怎么起）
    #[arg(long)]
    run: bool,
    #[command(flatten)]
    server: ServerArgs,
    /// 输出 JSON（给脚本、CI）
    #[arg(long)]
    json: bool,
    /// ! 也算没过（退出码 1）
    #[arg(long)]
    strict: bool,
    /// 检查的是 Kotone 自己带的内置插件（可以用内置插件的 id；只管静态检查）
    #[arg(long)]
    builtin: bool,
}

#[derive(Args, Debug)]
pub struct CheckArgs {
    #[command(flatten)]
    server: ServerArgs,
    /// 输出 JSON（给脚本、CI）
    #[arg(long)]
    json: bool,
    /// ! 也算没过（退出码 1）
    #[arg(long)]
    strict: bool,
    /// 旧参数，不再用（Kotone 的插件桥只用 2025-11-25 的握手）
    #[arg(long, hide = true)]
    no_modern: bool,
}

#[derive(Args, Debug)]
pub struct InstallArgs {
    /// 插件来源：市场 id（steam 或 market:steam）、本地文件夹 / .zip，npm 包（@scope/pkg 或 npm:pkg），或 GitHub 仓库（https://github.com/owner/repo）
    source: String,
    /// zip 的 sha256（不写就读旁边的 <文件名>.sha256）
    #[arg(long)]
    sha256: Option<String>,
    /// 怎么起它：包里的程序（相对包的目录）。不写时自动识别 package.json 或包内可执行文件
    #[arg(long)]
    command: Option<String>,
    /// npm registry 地址（默认 https://registry.npmmirror.com，自动回退 https://registry.npmjs.org）
    #[arg(long)]
    registry: Option<String>,
    /// GitHub 下载镜像前缀（如 https://gh-proxy.com/）
    #[arg(long)]
    mirror: Option<String>,
    /// 程序的参数（写在 -- 后面）
    #[arg(last = true)]
    args: Vec<String>,
}

#[derive(Args, Debug)]
pub struct PackArgs {
    /// 插件文件夹（里面有 plugin.toml）
    dir: PathBuf,
    /// 输出目录（默认当前目录）
    #[arg(long)]
    out: Option<PathBuf>,
    /// npm 包作用域（默认 @kotone-plugins）
    #[arg(long, default_value = "@kotone-plugins")]
    npm_scope: String,
    /// 包内启动程序路径（相对插件目录，写入 package.json 的 kotone.command）
    #[arg(long)]
    command: Option<String>,
}

#[derive(Args, Debug)]
pub struct MarketArgs {
    #[command(subcommand)]
    action: MarketCommand,
}

#[derive(Subcommand, Debug)]
pub enum MarketCommand {
    /// 列出插件市场的所有插件与本地安装状态
    List {
        /// npm registry 地址（默认 https://registry.npmmirror.com）
        #[arg(long)]
        registry: Option<String>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct UpdateArgs {
    /// 插件 id
    id: String,
    /// npm registry 地址
    #[arg(long)]
    registry: Option<String>,
    /// GitHub 下载镜像前缀
    #[arg(long)]
    mirror: Option<String>,
}

#[derive(Args, Debug)]
pub struct UninstallArgs {
    /// 插件 id
    id: String,
}

/// 换名的那一句（`plugin check` 先说这个）。
pub const CHECK_RENAMED: &str =
    "plugin check 换成了 plugin validate --run（参数一样），这次照它跑。以后请用 plugin validate --run";

pub async fn run(command: PluginCommand) -> i32 {
    match command {
        PluginCommand::Validate(args) if args.run => {
            if args.path.is_some() {
                eprintln!("--run 是真起服务器检查：不写文件夹，用 --command / --url / --config 给出怎么起");
                return 2;
            }
            cmd_run(&args.server, args.json, args.strict).await
        }
        PluginCommand::Validate(args) => cmd_validate(&args),
        PluginCommand::Check(args) => {
            eprintln!("{CHECK_RENAMED}");
            cmd_run(&args.server, args.json, args.strict).await
        }
        PluginCommand::Install(args) => cmd_install(&args).await,
        PluginCommand::Pack(args) => cmd_pack(&args),
        PluginCommand::Market(args) => cmd_market(args).await,
        PluginCommand::Update(args) => cmd_update(&args).await,
        PluginCommand::Uninstall(args) => cmd_uninstall(&args),
    }
}

fn cmd_validate(args: &ValidateArgs) -> i32 {
    let Some(path) = &args.path else {
        eprintln!("要给插件文件夹（或 plugin.toml、JSON 清单）；真起服务器检查加 --run");
        return 2;
    };
    if args.server.given() > 0 {
        eprintln!("--command / --url / --config 要和 --run 一起用");
        return 2;
    }
    let rules = kotone_plugin::Rules {
        builtin: args.builtin,
    };
    let report = match kotone_plugin::bundle::validate_path(path, &rules) {
        Ok(report) => report,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if args.json {
        println!("{}", validate_json(&report, args.strict));
    } else {
        print!("{}", human_validate(&report, args.strict));
    }
    report.exit_code(args.strict)
}

/// `--json` 的输出：和 `check` 一样带 `counts`、`exitCode`。
pub fn validate_json(report: &kotone_plugin::bundle::Report, strict: bool) -> String {
    use kotone_plugin::bundle::Level as V;
    let mut value = serde_json::to_value(report).unwrap_or_else(|_| json!({}));
    value["counts"] = json!({
        "ok": report.count(V::Ok),
        "warn": report.count(V::Warn),
        "fail": report.count(V::Fail),
    });
    value["exitCode"] = json!(report.exit_code(strict));
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

/// `validate` 给人看的清单（和 `check` 同一个样子）。
pub fn human_validate(report: &kotone_plugin::bundle::Report, strict: bool) -> String {
    use kotone_plugin::bundle::Level as V;
    let standard = kotone_plugin::STANDARD;
    let mut out = if report.plugin.is_empty() {
        format!("按插件标准 {standard} 检查 {}\n", report.target)
    } else {
        format!(
            "按插件标准 {standard} 检查 {}（{}）\n",
            report.plugin, report.target
        )
    };
    for section in &report.sections {
        out.push_str(&format!("\n{}\n", section.title));
        for line in &section.lines {
            out.push_str(&format!("  {} {}\n", line.level.mark(), line.text));
        }
    }
    out.push_str(&verdict_line(
        report.count(V::Ok),
        report.count(V::Warn),
        report.count(V::Fail),
        strict,
    ));
    out
}

/// `${input:名字}` 从哪个环境变量读。
pub fn input_env(name: &str) -> String {
    let tail: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("KOTONE_INPUT_{tail}")
}

fn pairs(items: &[String], what: &str) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for item in items {
        let (name, value) = item
            .split_once('=')
            .filter(|(n, _)| !n.trim().is_empty())
            .ok_or_else(|| format!("{what} 要写成 NAME=值：{item}"))?;
        out.insert(name.trim().to_string(), json!(value));
    }
    Ok(out)
}

/// 参数 → 插件 id（没写是 None）和 `mcpServers` 里的一条（读法和宿主一样：[`ServerSpec::parse`]）。
fn spec_of(args: &ServerArgs) -> Result<(Option<String>, ServerSpec), String> {
    if args.given() != 1 {
        return Err("用 --command、--url、--config 里的一个给出怎么起它".into());
    }
    let (id, entry) = if let Some(path) = &args.config {
        let file = McpFile::load(path)?;
        let ids = file.ids();
        let id = match &args.id {
            Some(id) => id.clone(),
            None if ids.len() == 1 => ids[0].clone(),
            None => {
                return Err(format!(
                    "{} 里有 {} 个服务器，用 --id 选一个：{}",
                    path.display(),
                    ids.len(),
                    ids.join("、")
                ))
            }
        };
        let entry = file.entry(&id).cloned().ok_or_else(|| {
            format!(
                "{} 的 mcpServers 里没有 {id}（有：{}）",
                path.display(),
                ids.join("、")
            )
        })?;
        (Some(id), entry)
    } else if let Some(command) = &args.command {
        let mut entry = json!({"command": command, "args": args.args});
        let env = pairs(&args.env, "--env")?;
        if !env.is_empty() {
            entry["env"] = Value::Object(env);
        }
        if let Some(cwd) = &args.cwd {
            entry["cwd"] = json!(cwd);
        }
        (args.id.clone(), entry)
    } else {
        let url = args.url.clone().unwrap_or_default();
        let mut entry = json!({"type": "http", "url": url});
        let headers = pairs(&args.header, "--header")?;
        if !headers.is_empty() {
            entry["headers"] = Value::Object(headers);
        }
        (args.id.clone(), entry)
    };
    if let Some(id) = &id {
        check_id(id)?;
    }
    let spec = ServerSpec::parse(&entry)?;
    Ok((id, spec))
}

/// `validate --run`（和 `check`）：真起服务器检查。
async fn cmd_run(args: &ServerArgs, json_out: bool, strict: bool) -> i32 {
    let (id, spec) = match spec_of(args) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if let Err(missing) = spec.resolve(&|name: &str| std::env::var(input_env(name)).ok()) {
        let vars: Vec<String> = missing.iter().map(|n| input_env(n)).collect();
        eprintln!(
            "配置里要填 Key：{}。检查不读 Kotone 的凭据库，先设环境变量再跑：{}",
            missing.join("、"),
            vars.join("、")
        );
        return 2;
    }
    // 填进去的 Key 不出现在输出里（连不上时的错误可能带着网址、参数）：输出常被贴进 CI 日志、issue
    let secrets: Vec<String> = spec
        .keys()
        .iter()
        .filter_map(|n| std::env::var(input_env(n)).ok())
        .filter(|v| v.trim().chars().count() >= 4)
        .collect();
    let mut report = probe::run(&probe::Options {
        id,
        spec,
        secret: Arc::new(|name: &str| std::env::var(input_env(name)).ok()),
        kotone_version: desktop_version(),
    })
    .await;
    if report.plugin.is_empty() {
        report.plugin = DEFAULT_ID.into();
    }
    for line in report.sections.iter_mut().flat_map(|s| s.lines.iter_mut()) {
        for secret in &secrets {
            line.text = line.text.replace(secret.as_str(), "***");
        }
    }
    if json_out {
        println!("{}", validate_json(&report, strict));
    } else {
        print!("{}", human_validate(&report, strict));
    }
    report.exit_code(strict)
}

fn print_progress(p: MarketProgress) {
    if let Some(pct) = p.percent {
        eprintln!("[{pct:>3}%] {}", p.message);
    } else {
        eprintln!("{}", p.message);
    }
}

/// 随桌面分发的 CLI 使用同一发布版本判断插件兼容性。CLI crate、协议和桌面各有版本。
fn desktop_version() -> String {
    #[derive(serde::Deserialize)]
    struct DesktopPackage {
        version: String,
    }
    serde_json::from_str::<DesktopPackage>(include_str!("../../../apps/desktop/package.json"))
        .expect("桌面版本元数据")
        .version
}

/// CLI 不改桌面端的配置。原内置插件有设置却没写开关时，旧默认是关，外置默认是开。
/// 这种情况交给桌面端首次安装时写入 enabled=false，并同步正在运行的插件。
fn check_legacy_switch(home: &Path, id: &str) -> Result<(), String> {
    if !market::is_migrated_plugin(id) {
        return Ok(());
    }
    let package = home.join("plugins").join(id).join(package::PACKAGE_DIR);
    if package.is_dir() && market::read_install_record(home, id).is_some_and(|r| r.id == id) {
        return Ok(());
    }
    let use_desktop = || format!("为保留 {id} 的旧开关，请在 Kotone 桌面端的「插件」页安装。");
    let bytes = match std::fs::read(home.join("config.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(use_desktop()),
    };
    let config: Map<String, Value> = serde_json::from_slice(&bytes).map_err(|_| use_desktop())?;
    if let Some(plugins) = config.get("plugins") {
        let plugins = plugins.as_object().ok_or_else(use_desktop)?;
        if let Some(row) = plugins.get(id) {
            if row.get("enabled").and_then(Value::as_bool).is_none() {
                return Err(use_desktop());
            }
        }
    }
    Ok(())
}

/// 本地文件、npm 和 Git 来源只有在解包后才能知道真正的插件 id。
fn commit_install(
    home: &Path,
    prepared: market::PreparedInstall,
    expected: Option<&str>,
) -> Result<market::MarketInstallOutcome, String> {
    let id = &prepared.manifest.id;
    if let Some(target) = expected {
        if id != target {
            return Err(format!("要安装的是 {target}，下载到的却是 {id}"));
        }
    }
    check_legacy_switch(home, id)?;
    market::commit_prepared(home, prepared, Some(&print_progress))
}

/// `install`：自动识别本地文件夹/.zip、npm 包、GitHub 仓库；写 `install.json` 与 `mcp.json`。
async fn cmd_install(args: &InstallArgs) -> i32 {
    let home = kotone_core::settings::kotone_dir();
    let opts = MarketOptions {
        kotone_version: Some(desktop_version()),
        registry: args.registry.clone(),
        github_mirror: args.mirror.clone(),
        command: args.command.clone(),
        args: args.args.clone(),
        sha256: args.sha256.clone(),
        ..Default::default()
    };
    let source = market::detect_source_kind(&args.source);
    let result = match &source {
        DetectedSource::Market(id) => {
            market::prepare_from_market(id, &opts, Some(&print_progress)).await
        }
        DetectedSource::Local(path) => market::prepare_local(path, &opts, Some(&print_progress)),
        DetectedSource::Npm(pkg) => market::prepare_npm(pkg, &opts, Some(&print_progress)).await,
        DetectedSource::Git(repo) => market::prepare_git(repo, &opts, Some(&print_progress)).await,
    }
    .and_then(|prepared| {
        let expected = match &source {
            DetectedSource::Market(id) => Some(id.as_str()),
            _ => None,
        };
        commit_install(&home, prepared, expected)
    });
    let outcome = match result {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    println!(
        "{}：{} {}（{}）{}",
        if outcome.upgraded {
            "更新好了"
        } else {
            "装好了"
        },
        outcome.id,
        outcome.version,
        outcome.dir.display(),
        outcome
            .sha256
            .as_deref()
            .map(|s| format!("，sha256 {s}"))
            .unwrap_or_default()
    );
    if let Some(cmd) = &outcome.command {
        println!(
            "mcp.json 里写好了 \"{}\"（{}）。Kotone 开着的话，在插件页点“重新读 mcp.json”",
            outcome.id,
            if outcome.args.is_empty() {
                cmd.clone()
            } else {
                format!("{cmd} {}", outcome.args.join(" "))
            }
        );
    } else {
        println!(
            "没写 --command 且未自动识别到启动程序：怎么起它要在 mcp.json 里的 \"{}\" 一条写（command 可以写包里的程序）",
            outcome.id
        );
    }
    0
}

/// `pack`：校验文件夹 -> 生成/更新 npm `package.json` -> 打成 `<id>-<version>.zip` + `.zip.sha256`。
fn cmd_pack(args: &PackArgs) -> i32 {
    let report = match kotone_plugin::bundle::validate_path(
        &args.dir,
        &kotone_plugin::Rules { builtin: false },
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if report.count(kotone_plugin::bundle::Level::Fail) > 0 {
        eprint!("{}", human_validate(&report, false));
        return 1;
    }
    let Some(manifest) = report.manifest else {
        eprintln!("读不到 plugin.toml");
        return 1;
    };
    if let Err(e) = market::ensure_npm_package_json(
        &args.dir,
        &manifest,
        &args.npm_scope,
        args.command.as_deref(),
    ) {
        eprintln!("{e}");
        return 1;
    }
    let out_dir = args.out.clone().unwrap_or_else(|| PathBuf::from("."));
    let packed = match package::pack_dir(&args.dir, &out_dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    println!(
        "打包完成：{} {}（{} 个文件）\n  zip：{}\n  sha256：{}（{}）\n  npm package.json：{}/package.json",
        packed.manifest.id,
        packed.manifest.version,
        packed.file_count,
        packed.zip_path.display(),
        packed.sha256_path.display(),
        packed.sha256,
        args.dir.display()
    );
    0
}

async fn cmd_market(args: MarketArgs) -> i32 {
    match args.action {
        MarketCommand::List { registry, json } => {
            let home = kotone_core::settings::kotone_dir();
            let opts = MarketOptions {
                kotone_version: Some(desktop_version()),
                registry,
                ..Default::default()
            };
            let res = match market::list_market(&home, &opts).await {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
                return 0;
            }
            println!(
                "插件市场（源：{}，共 {} 个插件）",
                res.registry,
                res.plugins.len()
            );
            for p in &res.plugins {
                let state = if p.update_available {
                    format!(
                        "可更新 {} → {}",
                        p.installed_version.as_deref().unwrap_or("?"),
                        p.version
                    )
                } else if p.installed {
                    format!("已安装 {}", p.installed_version.as_deref().unwrap_or(""))
                } else {
                    "未安装".into()
                };
                println!(
                    "  {} ({})  v{}  [{}] — {}",
                    p.name, p.id, p.version, state, p.description
                );
            }
            0
        }
    }
}

async fn cmd_update(args: &UpdateArgs) -> i32 {
    let home = kotone_core::settings::kotone_dir();
    let opts = MarketOptions {
        kotone_version: Some(desktop_version()),
        registry: args.registry.clone(),
        github_mirror: args.mirror.clone(),
        ..Default::default()
    };
    let result = market::prepare_upgrade(&home, &args.id, &opts, Some(&print_progress))
        .await
        .and_then(|prepared| commit_install(&home, prepared, Some(&args.id)));
    match result {
        Ok(o) => {
            println!(
                "更新好了：{} {} → {}（{}）",
                o.id,
                o.previous_version.as_deref().unwrap_or("未知"),
                o.version,
                o.dir.display()
            );
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn uninstall_in(home: &Path, id: &str) -> Result<(), String> {
    if market::is_migrated_plugin(id) {
        return Err(format!(
            "请在 Kotone 桌面端的「插件」页卸载 {id}，以便先还原游戏或 BetterGI 配置。"
        ));
    }
    market::uninstall_plugin(home, id)
}

fn cmd_uninstall(args: &UninstallArgs) -> i32 {
    let home = kotone_core::settings::kotone_dir();
    match uninstall_in(&home, &args.id) {
        Ok(()) => {
            println!("已卸载：{}", args.id);
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// 最后一行：几个 ✓ / ! / ✗ 和结论（`check`、`validate` 共用）。
fn verdict_line(ok: usize, warn: usize, fail: usize, strict: bool) -> String {
    let verdict = if fail > 0 {
        "有 ✗：先改好再发布"
    } else if warn > 0 && strict {
        "没有 ✗，但 --strict 下 ! 也算没过"
    } else if warn > 0 {
        "没有 ✗，可以发布；! 是提醒，看一眼"
    } else {
        "都没问题，可以发布"
    };
    format!("\n✓ {ok}  ! {warn}  ✗ {fail}：{verdict}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: PluginCommand,
    }

    fn parse(args: &[&str]) -> ServerArgs {
        let mut all = vec!["x", "check"];
        all.extend_from_slice(args);
        match Cli::try_parse_from(all).unwrap().command {
            PluginCommand::Check(args) => args.server,
            other => panic!("{other:?}"),
        }
    }

    fn parse_validate(args: &[&str]) -> Result<ValidateArgs, clap::Error> {
        let mut all = vec!["x", "validate"];
        all.extend_from_slice(args);
        Cli::try_parse_from(all).map(|cli| match cli.command {
            PluginCommand::Validate(args) => args,
            other => panic!("{other:?}"),
        })
    }

    /// 一个最小的 0.2 插件文件夹。
    fn plugin_dir(manifest: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plugin.toml"), manifest).unwrap();
        dir
    }

    const MINIMAL: &str = "manifest_version = 2\nkotone = \">=0.2\"\nbridge_api = 1\nid = \"farm\"\nname = \"农场\"\nversion = \"0.2.0\"\n";

    #[test]
    fn validate_takes_one_path_and_flags() {
        let args = parse_validate(&["some/dir"]).unwrap();
        assert_eq!(args.path, Some(PathBuf::from("some/dir")));
        assert!(!args.json && !args.strict && !args.builtin && !args.run);
        let args = parse_validate(&["plugin.toml", "--json", "--strict", "--builtin"]).unwrap();
        assert!(args.json && args.strict && args.builtin);
        assert_eq!(
            cmd_validate(&parse_validate(&[]).unwrap()),
            2,
            "要给一个路径"
        );
        assert!(parse_validate(&["a", "b"]).is_err(), "只给一个路径");
        // --run：真起服务器，和 check 的参数一样
        let args = parse_validate(&["--run", "--command", "node", "--", "server.js"]).unwrap();
        assert!(args.run && args.path.is_none());
        assert_eq!(args.server.command.as_deref(), Some("node"));
        assert_eq!(args.server.args, ["server.js"]);
        // 静态检查不收服务器参数
        assert_eq!(
            cmd_validate(&parse_validate(&["dir", "--url", "http://x/mcp"]).unwrap()),
            2
        );
    }

    /// ADR 065 第 5 期：`plugin check` 是 `validate --run` 的旧名字（参数一样，先在 stderr 说一句换名了）。
    #[tokio::test]
    async fn check_is_the_old_name_of_validate_run() {
        assert!(CHECK_RENAMED.contains("plugin validate --run"));
        // 参数不对时两个名字一样回 2
        let check =
            Cli::try_parse_from(["x", "check", "--url", "http://x/mcp", "--command", "y"]).unwrap();
        assert_eq!(run(check.command).await, 2);
        let validate = Cli::try_parse_from([
            "x",
            "validate",
            "--run",
            "--url",
            "http://x/mcp",
            "--command",
            "y",
        ])
        .unwrap();
        assert_eq!(run(validate.command).await, 2);
        let with_path =
            Cli::try_parse_from(["x", "validate", "dir", "--run", "--command", "y"]).unwrap();
        assert_eq!(run(with_path.command).await, 2);
        // 旧参数 --no-modern 照收
        assert!(Cli::try_parse_from(["x", "check", "--command", "y", "--no-modern"]).is_ok());
    }

    #[test]
    fn validate_reports_like_check() {
        let dir = plugin_dir(MINIMAL);
        let path = dir.path().to_string_lossy().into_owned();
        let args = parse_validate(&[&path]).unwrap();
        let report = kotone_plugin::bundle::validate_path(
            args.path.as_ref().unwrap(),
            &kotone_plugin::Rules::default(),
        )
        .unwrap();
        let text = human_validate(&report, false);
        assert!(text.starts_with("按插件标准 0.2 检查 farm（"), "{text}");
        assert!(
            text.contains("\n清单\n  ✓ plugin.toml 读得懂：farm 0.2.0"),
            "{text}"
        );
        assert!(
            text.ends_with("✓ 2  ! 0  ✗ 0：都没问题，可以发布\n"),
            "{text}"
        );
        assert_eq!(cmd_validate(&args), 0);

        let json: Value = serde_json::from_str(&validate_json(&report, false)).unwrap();
        assert_eq!(json["plugin"], "farm");
        assert_eq!(json["counts"], json!({"ok": 2, "warn": 0, "fail": 0}));
        assert_eq!(json["exitCode"], 0);
        assert_eq!(json["sections"][0]["lines"][0]["level"], "ok");
    }

    #[test]
    fn validate_exit_codes() {
        // ✗：第三方插件用了内置插件的 id
        let dir = plugin_dir(&MINIMAL.replace("id = \"farm\"", "id = \"lol\""));
        let path = dir.path().to_string_lossy().into_owned();
        assert_eq!(cmd_validate(&parse_validate(&[&path]).unwrap()), 1);
        assert_eq!(
            cmd_validate(&parse_validate(&[&path, "--builtin"]).unwrap()),
            0
        );
        let report =
            kotone_plugin::bundle::validate_path(dir.path(), &kotone_plugin::Rules::default())
                .unwrap();
        assert!(
            human_validate(&report, false).contains("✗ id：插件 id “lol” 是 Kotone 内置插件的 id")
        );

        // !：只有提醒时 0，--strict 时 1
        let dir = plugin_dir(&format!(
            "{MINIMAL}[[events]]\nname = \"farm.ripe\"\nlabel = \"地熟了\"\nschema = {{ type = \"object\" }}\n"
        ));
        let path = dir.path().to_string_lossy().into_owned();
        assert_eq!(cmd_validate(&parse_validate(&[&path]).unwrap()), 0);
        assert_eq!(
            cmd_validate(&parse_validate(&[&path, "--strict"]).unwrap()),
            1
        );

        // 路径不对：2
        let missing = dir.path().join("nope").to_string_lossy().into_owned();
        assert_eq!(cmd_validate(&parse_validate(&[&missing]).unwrap()), 2);

        // 0.1 的清单：✗，告诉作者升级
        let dir = plugin_dir("id = \"farm\"\nname = \"农场\"\n");
        let report =
            kotone_plugin::bundle::validate_path(dir.path(), &kotone_plugin::Rules::default())
                .unwrap();
        let text = human_validate(&report, false);
        assert!(
            text.starts_with(&format!("按插件标准 0.2 检查 {}\n", dir.path().display())),
            "清单没读进来时只写路径：{text}"
        );
        assert!(text.contains("manifest_version"), "{text}");
        assert_eq!(report.exit_code(false), 1);
    }

    #[test]
    fn inputs_come_from_kotone_input_env_vars() {
        assert_eq!(input_env("token"), "KOTONE_INPUT_TOKEN");
        assert_eq!(input_env("api.key-2"), "KOTONE_INPUT_API_KEY_2");
    }

    #[test]
    fn command_url_and_config_become_one_mcp_servers_entry() {
        let (id, spec) = spec_of(&parse(&[
            "--command",
            "node",
            "--env",
            "A=1",
            "--",
            "server.js",
            "--port",
            "3",
        ]))
        .unwrap();
        assert_eq!(id, None, "没写 id：用它清单里的");
        assert_eq!(
            spec.to_entry(),
            json!({"command": "node", "args": ["server.js", "--port", "3"], "env": {"A": "1"}})
        );
        let (id, spec) = spec_of(&parse(&[
            "--url",
            "http://127.0.0.1:3000/mcp",
            "--id",
            "farm",
            "--header",
            "Authorization=Bearer ${input:token}",
        ]))
        .unwrap();
        assert_eq!(id.as_deref(), Some("farm"));
        assert!(spec.is_local());
        assert_eq!(spec.keys(), ["token"]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(
            &path,
            r#"{"mcpServers": {"steam": {"command": "steam.exe"}, "farm": {"url": "https://x.example.com/mcp"}}}"#,
        )
        .unwrap();
        let p = path.to_string_lossy().into_owned();
        assert!(spec_of(&parse(&["--config", &p]))
            .unwrap_err()
            .contains("--id"));
        let (id, spec) = spec_of(&parse(&["--config", &p, "--id", "steam"])).unwrap();
        assert_eq!(
            (id.as_deref(), spec.summary()),
            (Some("steam"), "steam.exe".into())
        );
        assert!(spec_of(&parse(&["--config", &p, "--id", "nope"])).is_err());
        assert!(
            spec_of(&parse(&["--command", "x", "--id", "Bad Id"])).is_err(),
            "插件 id 照宿主的规矩"
        );
        assert!(spec_of(&parse(&["--command", "x", "--id", "plugin"])).is_err());
        assert!(spec_of(&parse(&[])).is_err(), "要给一个服务器");
    }

    #[test]
    fn human_output_ends_with_a_verdict() {
        let report = kotone_plugin::bundle::Report {
            plugin: "farm".into(),
            target: "farm.exe".into(),
            sections: Vec::new(),
            manifest: None,
        };
        assert!(human_validate(&report, false).contains("✓ 0  ! 0  ✗ 0：都没问题"));
    }

    /// `plugin install`：从 zip 装要 sha256；装到 KOTONE_HOME/plugins/<id>/package（这里只查参数，装的规矩在 kotone-plugin）。
    #[test]
    fn install_takes_a_path_a_sha256_and_a_command() {
        let cli = Cli::try_parse_from([
            "x",
            "install",
            "farm.zip",
            "--sha256",
            "ab",
            "--command",
            "bin/farm.exe",
            "--registry",
            "https://registry.npmjs.org",
            "--",
            "--stdio",
        ])
        .unwrap();
        let PluginCommand::Install(args) = cli.command else {
            panic!()
        };
        assert_eq!(args.source, "farm.zip");
        assert_eq!(args.sha256.as_deref(), Some("ab"));
        assert_eq!(args.command.as_deref(), Some("bin/farm.exe"));
        assert_eq!(args.registry.as_deref(), Some("https://registry.npmjs.org"));
        assert_eq!(args.args, ["--stdio"]);
    }

    #[test]
    fn cli_preserves_explicit_switches_and_defers_implicit_legacy_defaults() {
        for id in ["cs2", "genshin"] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let path = home.join("config.json");
            check_legacy_switch(home, id).unwrap();
            for enabled in [true, false] {
                let config = json!({"plugins": {(id): {"enabled": enabled}}}).to_string();
                std::fs::write(&path, &config).unwrap();
                check_legacy_switch(home, id).unwrap();
                assert_eq!(std::fs::read_to_string(&path).unwrap(), config);
            }
            std::fs::write(&path, "{").unwrap();
            assert!(check_legacy_switch(home, id).is_err());
            check_legacy_switch(home, "farm").unwrap();
            let config = json!({"plugins": {(id): {"settings": {"path": "keep"}}}}).to_string();
            std::fs::write(&path, &config).unwrap();
            let root = home.join("plugins").join(id);
            std::fs::create_dir_all(root.join("package")).unwrap();
            assert!(check_legacy_switch(home, id)
                .unwrap_err()
                .contains("桌面端"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), config);

            // 已正常安装的外置插件升级时，空开关继续沿用外置默认。
            let record = json!({"id": id, "source": "local", "version": "0.2.0", "installedAt": "2026-01-01"});
            std::fs::write(root.join("install.json"), record.to_string()).unwrap();
            check_legacy_switch(home, id).unwrap();
        }
    }

    #[test]
    fn cli_defers_game_cleanup_without_deleting_anything() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        for id in ["cs2", "genshin"] {
            let package = home.join("plugins").join(id).join("package");
            std::fs::create_dir_all(&package).unwrap();
            assert!(uninstall_in(home, id).unwrap_err().contains("桌面端"));
            assert!(package.is_dir());
        }
    }

    #[test]
    fn cli_normal_local_install_update_and_uninstall_still_work() {
        let dir = plugin_dir(MINIMAL);
        std::fs::write(dir.path().join("farm.exe"), b"bin").unwrap();
        let home = tempfile::tempdir().unwrap();
        let prepare =
            || market::prepare_local(dir.path(), &MarketOptions::default(), None).unwrap();
        assert!(commit_install(home.path(), prepare(), Some("other")).is_err());
        let installed = commit_install(home.path(), prepare(), None).unwrap();
        assert!(!installed.upgraded);
        let updated = commit_install(home.path(), prepare(), Some("farm")).unwrap();
        assert!(updated.upgraded);
        uninstall_in(home.path(), "farm").unwrap();
        assert!(!updated.dir.exists());
    }

    #[test]
    fn pack_market_update_and_uninstall_parse_and_pack_valid_dir() {
        let dir = plugin_dir(MINIMAL);
        std::fs::write(dir.path().join("farm.exe"), b"bin").unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let cli = Cli::try_parse_from([
            "x",
            "pack",
            &dir.path().to_string_lossy(),
            "--out",
            &out_dir.path().to_string_lossy(),
            "--npm-scope",
            "@kotone-plugins",
            "--command",
            "farm.exe",
        ])
        .unwrap();
        let PluginCommand::Pack(pack_args) = cli.command else {
            panic!()
        };
        assert_eq!(cmd_pack(&pack_args), 0);
        let zip_path = out_dir.path().join("farm-0.2.0.zip");
        let sha_path = out_dir.path().join("farm-0.2.0.zip.sha256");
        assert!(zip_path.is_file());
        assert!(sha_path.is_file());
        let pkg_json: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("package.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(pkg_json["name"], "@kotone-plugins/farm");
        assert_eq!(pkg_json["version"], "0.2.0");
        assert_eq!(pkg_json["kotone"]["command"], "farm.exe");

        assert!(Cli::try_parse_from(["x", "market", "list", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["x", "update", "farm"]).is_ok());
        assert!(Cli::try_parse_from(["x", "uninstall", "farm"]).is_ok());
    }

    /// 插件标准（`kotone-plugin`，不依赖 `kotone-core`）和本体的叫法对拍（ADR 065 第 1 期审查 M2 / L8）：
    ///
    /// - 能力目录（地基、工具服务、电脑操作、输出、伙伴）和总线事件目录里每个名字的第一段，要么在保留表
    ///   `RESERVED_IDS` 里，要么是内置插件的 id——第三方插件不能拿它当 id，免得 `<id>.<名字>` 撞上本体的能力或事件；
    /// - 清单里的 `effect`、`visible_to`（`page` 除外，能力目录没有“页面”这个出口）、入口、场景，和本体的序列化逐字一致。
    #[test]
    fn plugin_standard_names_match_the_body() {
        use kotone_core::catalog::{Effect as CoreEffect, Exit as CoreExit};
        use kotone_core::output::method::{self, Scene as CoreScene};
        use kotone_plugin::naming::{valid_id, BUILTIN_PLUGIN_IDS, RESERVED_IDS};
        use kotone_plugin::{Audience, Effect, Entry, Scene};

        let mut names: Vec<String> = Vec::new();
        let caps = kotone_tools::catalog::capabilities(&kotone_tools::ServiceLimits::default())
            .into_iter()
            .chain(kotone_core::catalog::output::all())
            .chain(kotone_core::catalog::output::overlay())
            .chain(kotone_core::computer::catalog::capabilities())
            .chain(kotone_core::catalog::state::capabilities())
            .chain(kotone_agent::catalog::capabilities());
        names.extend(caps.map(|c| c.name));
        let events: Vec<String> = kotone_core::catalog::generic_events()
            .into_iter()
            .chain(kotone_core::catalog::kotone_events())
            .map(|e| e.kind)
            .collect();
        assert!(names.len() > 50 && !events.is_empty());
        names.extend(events);
        let mut missing: Vec<String> = names
            .iter()
            .map(|n| n.split('.').next().unwrap_or_default().to_string())
            // 带下划线的（game_chat、voice_chat）本来就不是合法的插件 id，撞不上
            .filter(|first| valid_id(first))
            .filter(|first| {
                !RESERVED_IDS.contains(&first.as_str())
                    && !BUILTIN_PLUGIN_IDS.contains(&first.as_str())
            })
            .collect();
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "这些本体的名字前缀没进 kotone_plugin::naming::RESERVED_IDS：{missing:?}"
        );

        let word = |v: Value| v.as_str().unwrap().to_string();
        for (ours, core) in [
            (Effect::Read, CoreEffect::Read),
            (Effect::Local, CoreEffect::Local),
            (Effect::Game, CoreEffect::Game),
            (Effect::External, CoreEffect::External),
        ] {
            assert_eq!(ours.as_str(), core.as_str());
            assert_eq!(word(json!(ours)), word(json!(core)));
        }
        for (ours, core) in [
            (Audience::Companion, CoreExit::Companion),
            (Audience::Automation, CoreExit::Automation),
            (Audience::External, CoreExit::External),
        ] {
            assert_eq!(word(json!(ours)), word(json!(core)));
            assert_eq!(ours.as_str(), word(json!(core)));
        }
        for (ours, core) in [
            (Entry::GameChatSend, method::GAME_CHAT_SEND),
            (Entry::GameChatRead, method::GAME_CHAT_READ),
            (Entry::GameVoiceSay, method::GAME_VOICE_SAY),
        ] {
            assert_eq!(ours.as_str(), core);
            assert_eq!(word(json!(ours)), core);
        }
        for (ours, core) in [
            (Scene::ChampSelect, CoreScene::ChampSelect),
            (Scene::InGame, CoreScene::InGame),
        ] {
            assert_eq!(word(json!(ours)), word(json!(core)));
        }
    }
}
