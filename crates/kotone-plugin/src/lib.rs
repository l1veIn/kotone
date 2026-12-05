//! Kotone 插件桥（ADR 065）：插件只有一种——照 Kotone 插件标准（`docs/plugin-standard.md`，0.2）写的 MCP 服务器。
//! 这个 crate 是标准的官方 Rust 实现，第 4 步替掉了老插件契约（ADR 068 收尾第 9d 期删了那个 crate）；原来的 `kotone-remote-plugin` 第 5 期并进了
//! `host::third_party`（玩家 `mcp.json` 里的第三方插件由新宿主起）。
//!
//! 现在（ADR 065 第 1 期）只有**标准里的类型**（默认特性）：
//!
//! - [`Manifest`]：清单 `plugin.toml`（`manifest_version = 2`）的类型，`plugin.toml` 和 `kotone://manifest`（JSON）读进
//!   同一份类型（[`Manifest::from_toml`]、[`Manifest::from_json`]）；
//! - [`Manifest::validate`]：命名空间、引用、取值范围的检查（[`validate`]）；
//! - [`naming`]：插件 id、全名、`ui://` 地址的规矩和保留名；
//! - [`manifest_schema`]：给插件作者用的清单 JSON Schema（仓库里的 `schema/plugin-manifest-0.2.schema.json` 就是它生成的）；
//! - [`bundle::validate_path`]：检查整个插件文件夹（`kotone-cli plugin validate` 用它）。
//!
//! 第 2 期加了：
//!
//! - [`sdk`]：写插件用的 SDK（MCP 服务器骨架、调桥的 [`sdk::Bridge`]），默认特性；
//! - [`bridge`]：桥的线上格式（方法名、参数、错误码），SDK 和宿主共用，写进 `docs/plugin-standard.md` 第 5 节；
//! - [`json_schema`]：拿清单里的 Schema 校验数据；[`json`]：JSON Merge Patch 和脱敏；
//! - `host`（`host` 特性，只有外壳打开它）：Kotone 这边的宿主——进程内和 stdio 两种传输、宿主服务、生命周期、时限、日志。
//!
//! 第 4 期加了：
//!
//! - [`testing`]（`testing` 特性）：假宿主测试框架，插件自己的测试用它，不用起 Kotone；
//! - SDK 能给页面、卡片的 `ui://` 资源（[`sdk::PluginServer::app`]），宿主能读（`host::PluginHost::read_resource`）；
//! - 跑通桥的小插件 `examples/hello/`（独立的 package `hello`）。
//!
//! 第 5 期加了（`host` 特性）：
//!
//! - `host::third_party`：玩家 `mcp.json` 里的第三方插件由新宿主起——0.2 清单的完整走桥，0.1 清单的只给工具、提示升级，
//!   没有清单的只给工具；`plugin validate --run` 用的 `host::third_party::probe`；
//! - `host::watch`：清单 `[[watches]]` 由宿主替插件定时调只读工具、变了发事件、结果写进状态快照；
//! - `host::package`：从文件夹或 zip 装插件（校验 sha256）。
//!
//! **默认特性和 `testing` 不依赖 `kotone-core`**（锚点文件夹规矩 2：插件只依赖插件桥）：`tests/boundaries.rs` 锁住。

pub mod assets;
pub mod bridge;
pub mod bundle;
#[cfg(any(feature = "host", feature = "testing"))]
mod elevation_tickets;
#[cfg(feature = "host")]
pub mod host;
pub mod i18n;
pub mod json;
pub mod json_schema;
pub mod manifest;
pub mod naming;
pub mod schema_check;
pub mod sdk;
#[cfg(any(feature = "host", feature = "testing"))]
mod state_writes;
#[cfg(feature = "testing")]
pub mod testing;
pub mod upgrade_note;
pub mod validate;

pub use manifest::{
    Activation, ActivationMode, ActivationTable, Audience, Card, ChatChannel, Compare, Declares,
    Effect, Entry, Event, FieldGroup, FieldKind, FieldSpec, I18n, KeySequence, Manifest, Method,
    Notice, Page, ReadError, Resource, ResourceKind, Scene, Settings, SettingsLogin, SettingsPage,
    SettingsTest, ShowIf, Sidebar, Signal, Source, Space, Start, State, Tool, Ui, Watch,
};
pub use validate::{check_fields, Problem, Rules, Severity};

/// 这一版照的插件标准。
pub const STANDARD: &str = "0.2";
/// 清单格式（`manifest_version`）。
pub const MANIFEST_VERSION: u32 = 2;
/// 插件桥的级别（`bridge_api`）。
pub const BRIDGE_API: u32 = 1;
/// 插件文件夹里的清单文件。
pub const MANIFEST_FILE: &str = "plugin.toml";
/// 第三方 MCP 服务器给清单用的资源（内容是清单的 JSON）。
pub const MANIFEST_URI: &str = "kotone://manifest";
/// `compare = "changed"` 的观察项发的事件里总有的两个字段：之前的值、现在的值。
pub const CHANGED_FIELDS: [&str; 2] = ["from", "to"];
/// 观察项不写间隔时多久查一次（秒）。
pub const WATCH_DEFAULT_EVERY: u64 = 60;

/// 这个版本的 Kotone 满不满足清单里的 `kotone` 版本要求（例如 `">=0.2"`）。
///
/// 比较前**去掉 Kotone 版本号的预发布部分和构建号**：`0.2.0-rc.17` 当 `0.2.0` 算，所以满足 `">=0.2"`
/// （semver 本来的规矩是预发布版不满足不带预发布号的要求，那样所有 rc 都装不上插件）。
/// `Err` = 版本要求或版本号写得不对。
pub fn kotone_satisfies(requirement: &str, kotone_version: &str) -> Result<bool, String> {
    let req = semver::VersionReq::parse(requirement)
        .map_err(|e| format!("“{requirement}” 不是版本要求：{e}"))?;
    let mut version = semver::Version::parse(kotone_version.trim_start_matches('v'))
        .map_err(|e| format!("“{kotone_version}” 不是版本号：{e}"))?;
    version.pre = semver::Prerelease::EMPTY;
    version.build = semver::BuildMetadata::EMPTY;
    Ok(req.matches(&version))
}

/// 清单的 JSON Schema（draft 2020-12），从 [`Manifest`] 的类型生成。只管结构（字段、类型、必填、不许多写字段）；
/// 命名、引用、取值范围由 [`Manifest::validate`] 查。
pub fn manifest_schema() -> serde_json::Value {
    let mut schema =
        serde_json::to_value(schemars::schema_for!(Manifest)).expect("JSON Schema 能转成 JSON");
    if let Some(object) = schema.as_object_mut() {
        object.insert("$id".into(), serde_json::Value::String(SCHEMA_ID.into()));
    }
    schema
}

/// 清单 Schema 的 `$id`（仓库里的文件位置）。
pub const SCHEMA_ID: &str =
    "https://raw.githubusercontent.com/l1veIn/kotone/main/crates/kotone-plugin/schema/plugin-manifest-0.2.schema.json";

/// 仓库里的清单 Schema 文件（`schema/plugin-manifest-0.2.schema.json`，测试保证它和 [`manifest_schema`] 一样）。
pub const SCHEMA_FILE: &str = include_str!("../schema/plugin-manifest-0.2.schema.json");

#[cfg(test)]
mod tests {
    use super::kotone_satisfies;

    #[test]
    fn release_candidates_satisfy_their_release() {
        for (req, version, ok) in [
            (">=0.2", "0.2.0", true),
            (">=0.2", "0.2.0-rc.17", true),
            (">=0.2", "v0.2.0-rc.1", true),
            (">=0.2", "0.2.3+build.5", true),
            (">=0.2", "0.1.99", false),
            (">=0.2", "0.1.0-rc.17", false),
            (">=0.3", "0.2.0-rc.17", false),
            (">=0.2, <0.3", "0.2.9-beta.1", true),
            ("^0.2", "0.3.0-rc.1", false),
            ("*", "0.2.0-rc.1", true),
        ] {
            assert_eq!(kotone_satisfies(req, version), Ok(ok), "{req} / {version}");
        }
        assert!(kotone_satisfies("latest", "0.2.0").is_err());
        assert!(kotone_satisfies(">=0.2", "0.2").is_err());
    }
}
