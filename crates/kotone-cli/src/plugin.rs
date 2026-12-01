//! `kotone-cli plugin check`：插件作者发布前自己跑的检查（插件标准 0.1，0.1 标准见 git tag docs-before-reset 的 docs/plugin-standard.md；ADR 047 D4 第 7 条；
//! 照 Cortico 的 `pnpm check:extension`、MCP Inspector）。
//!
//! 输入和 `mcp.json` 里的一条一样：`--command <程序> [-- 参数…]`（子进程）、`--url <网址>`（Streamable HTTP），或者
//! `--config <文件> [--id <名字>]` 读 `mcpServers` 里的一条。`--id` 是插件 id（事件全名的前缀，缺省 `plugin`）。
//! 检查本身在 `kotone_remote_plugin::check`（和宿主同一份代码），这里只管参数和输出。
//!
//! - 不碰凭据库、不读 `~/.kotone`：配置里的 `${input:名字}` 只从环境变量 `KOTONE_INPUT_<名字>` 读
//!   （名字转大写，字母数字以外的换成 `_`），读不到就报错说明。
//! - 输出：给人看的 ✓ / ! / ✗ 清单；`--json` 给机器。
//! - 退出码：有 ✗ 是 1；只有 ! 是 0（`--strict` 时 ! 也算 1）；参数、配置不对是 2。
//!
//! `kotone-cli plugin validate <文件夹或 plugin.toml>`：照插件标准 0.2（`docs/plugin-standard.md`，ADR 065 第 1 期）做静态
//! 检查——清单、Schema、命名空间，`skills/`、`automations/`、`messages/` 的基本格式。不连服务器、不跑代码，检查本身在
//! `kotone_plugin::bundle`（宿主装插件时用同一份）。输出、`--json`、`--strict`、退出码和 `check` 一样。`check` 留到
//! ADR 065 第 5 期并掉 `kotone-remote-plugin` 时再换掉。

use std::path::PathBuf;

use clap::{Args, Subcommand};
use kotone_core::profile::GameProfile;
use kotone_remote_plugin::check::{self, Level, Report};
use kotone_remote_plugin::{check_id, McpFile, ServerSpec};
use serde_json::{json, Map, Value};

/// 不写 `--id` 时事件全名的前缀（占位）。
const DEFAULT_ID: &str = "plugin";

#[derive(Subcommand, Debug)]
pub enum PluginCommand {
    /// 发布前检查一个第三方插件（MCP 服务器）：连上、读 Kotone 清单、看工具和页面、每个观察项真调一次
    Check(CheckArgs),
    /// 照插件标准 0.2 静态检查一个插件文件夹（或 plugin.toml、JSON 清单）：清单、Schema、命名空间、技能和自带自动化的格式
    Validate(ValidateArgs),
}

#[derive(Args, Debug)]
pub struct ValidateArgs {
    /// 插件文件夹（里面有 plugin.toml），或者 plugin.toml、kotone://manifest 的 JSON 文件
    path: PathBuf,
    /// 输出 JSON（给脚本、CI）
    #[arg(long)]
    json: bool,
    /// ! 也算没过（退出码 1）
    #[arg(long)]
    strict: bool,
    /// 检查的是 Kotone 自己带的内置插件（可以用内置插件的 id）
    #[arg(long)]
    builtin: bool,
}

#[derive(Args, Debug)]
#[command(group(clap::ArgGroup::new("server").required(true).args(["command", "url", "config"])))]
pub struct CheckArgs {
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
    /// 插件 id：玩家在 mcp.json 里给的短名，事件全名是 <id>.<名字>（缺省 plugin，只是占位）
    #[arg(long)]
    id: Option<String>,
    /// 输出 JSON（给脚本、CI）
    #[arg(long)]
    json: bool,
    /// ! 也算没过（退出码 1）
    #[arg(long)]
    strict: bool,
    /// 不再用 2026-07-28（server/discover）连一次
    #[arg(long)]
    no_modern: bool,
}

pub async fn run(command: PluginCommand) -> i32 {
    match command {
        PluginCommand::Check(args) => cmd_check(args).await,
        PluginCommand::Validate(args) => cmd_validate(&args),
    }
}

fn cmd_validate(args: &ValidateArgs) -> i32 {
    let rules = kotone_plugin::Rules {
        builtin: args.builtin,
    };
    let report = match kotone_plugin::bundle::validate_path(&args.path, &rules) {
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

/// 参数 → 插件 id 和 `mcpServers` 里的一条（读法和宿主一样：[`ServerSpec::parse`]）。
fn spec_of(args: &CheckArgs) -> Result<(String, ServerSpec), String> {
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
        (id, entry)
    } else if let Some(command) = &args.command {
        let mut entry = json!({"command": command, "args": args.args});
        let env = pairs(&args.env, "--env")?;
        if !env.is_empty() {
            entry["env"] = Value::Object(env);
        }
        if let Some(cwd) = &args.cwd {
            entry["cwd"] = json!(cwd);
        }
        (args.id.clone().unwrap_or_else(|| DEFAULT_ID.into()), entry)
    } else {
        let url = args.url.clone().unwrap_or_default();
        let mut entry = json!({"type": "http", "url": url});
        let headers = pairs(&args.header, "--header")?;
        if !headers.is_empty() {
            entry["headers"] = Value::Object(headers);
        }
        (args.id.clone().unwrap_or_else(|| DEFAULT_ID.into()), entry)
    };
    // 缺省的 plugin 只是占位（它是 Kotone 自己用的名字，玩家起不了）：只查玩家会真的起的名字
    if id != DEFAULT_ID || args.id.is_some() || args.config.is_some() {
        check_id(&id)?;
    }
    let spec = ServerSpec::parse(&entry)?;
    Ok((id, spec))
}

/// 这一版 Kotone 带的游戏（游戏 id；只看内置的，不读 `~/.kotone/profiles`）。
fn known_games() -> Vec<String> {
    [
        GameProfile::builtin_lol(),
        GameProfile::builtin_dota2(),
        GameProfile::builtin_cs2(),
        GameProfile::builtin_genshin(),
        GameProfile::builtin_zzz(),
        GameProfile::builtin_generic(),
    ]
    .into_iter()
    .map(|p| p.id)
    .collect()
}

async fn cmd_check(args: CheckArgs) -> i32 {
    let (id, spec) = match spec_of(&args) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let config = match spec.resolve(&|name: &str| std::env::var(input_env(name)).ok()) {
        Ok(config) => config.client("kotone", env!("CARGO_PKG_VERSION")),
        Err(missing) => {
            let vars: Vec<String> = missing.iter().map(|n| input_env(n)).collect();
            eprintln!(
                "配置里要填 Key：{}。检查命令不读 Kotone 的凭据库，先设环境变量再跑：{}",
                missing.join("、"),
                vars.join("、")
            );
            return 2;
        }
    };
    // 填进去的 Key 不出现在输出里（连不上时的错误可能带着网址、参数）：输出常被贴进 CI 日志、issue
    let secrets: Vec<String> = spec
        .keys()
        .iter()
        .filter_map(|n| std::env::var(input_env(n)).ok())
        .filter(|v| v.trim().chars().count() >= 4)
        .collect();
    let mut report = check::run(&check::Options {
        id,
        spec,
        config,
        known_games: Some(known_games()),
        modern: !args.no_modern,
    })
    .await;
    for line in report.sections.iter_mut().flat_map(|s| s.lines.iter_mut()) {
        for secret in &secrets {
            line.text = line.text.replace(secret.as_str(), "***");
        }
    }
    if args.json {
        let mut value = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
        value["counts"] = json!({
            "ok": report.count(Level::Ok),
            "warn": report.count(Level::Warn),
            "fail": report.count(Level::Fail),
        });
        value["exitCode"] = json!(report.exit_code(args.strict));
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
    } else {
        print!("{}", human(&report, args.strict));
    }
    report.exit_code(args.strict)
}

/// 给人看的清单。
pub fn human(report: &Report, strict: bool) -> String {
    let mut out = format!("检查插件 {}（{}）\n", report.plugin, report.target);
    for section in &report.sections {
        out.push_str(&format!("\n{}\n", section.title));
        for line in &section.lines {
            out.push_str(&format!("  {} {}\n", line.level.mark(), line.text));
        }
    }
    out.push_str(&verdict_line(
        report.count(Level::Ok),
        report.count(Level::Warn),
        report.count(Level::Fail),
        strict,
    ));
    out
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

    fn parse(args: &[&str]) -> CheckArgs {
        let mut all = vec!["x", "check"];
        all.extend_from_slice(args);
        match Cli::try_parse_from(all).unwrap().command {
            PluginCommand::Check(args) => args,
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
        assert_eq!(args.path, PathBuf::from("some/dir"));
        assert!(!args.json && !args.strict && !args.builtin);
        let args = parse_validate(&["plugin.toml", "--json", "--strict", "--builtin"]).unwrap();
        assert!(args.json && args.strict && args.builtin);
        assert!(parse_validate(&[]).is_err(), "要给一个路径");
        assert!(parse_validate(&["a", "b"]).is_err(), "只给一个路径");
    }

    #[test]
    fn validate_reports_like_check() {
        let dir = plugin_dir(MINIMAL);
        let path = dir.path().to_string_lossy().into_owned();
        let args = parse_validate(&[&path]).unwrap();
        let report =
            kotone_plugin::bundle::validate_path(&args.path, &kotone_plugin::Rules::default())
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
        assert_eq!(id, "plugin", "缺省的占位 id 不查保留名");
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
        assert_eq!(id, "farm");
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
        assert_eq!((id.as_str(), spec.summary()), ("steam", "steam.exe".into()));
        assert!(spec_of(&parse(&["--config", &p, "--id", "nope"])).is_err());
        assert!(
            spec_of(&parse(&["--command", "x", "--id", "Bad Id"])).is_err(),
            "插件 id 照宿主的规矩"
        );
        assert!(spec_of(&parse(&["--command", "x", "--id", "plugin"])).is_err());
        assert!(
            Cli::try_parse_from(["x", "check"]).is_err(),
            "要给一个服务器"
        );
    }

    #[test]
    fn human_output_ends_with_a_verdict() {
        let report: Report = Report {
            plugin: "farm".into(),
            target: "farm.exe".into(),
            sections: Vec::new(),
            manifest: None,
        };
        assert!(human(&report, false).contains("✓ 0  ! 0  ✗ 0：都没问题"));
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
            .chain(std::iter::once(kotone_core::catalog::state::capability()))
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
