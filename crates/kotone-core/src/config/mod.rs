//! 配置目录（ADR 073）：地基设置、插件 `[settings]`、插件自带自动化的 `[[params]]` 收进同一份带描述的目录。
//!
//! - [`spec`]：唯一的字段定义 [`FieldSpec`]（ADR 066 第 2 期先建，073 第 1 期补 `effect`、`rect_list`）；
//! - [`registry`]：目录本身，三个命名空间 `kotone.*`、`plugin.<id>.*`、`automation.<id>.*`（第 1 期只登记 `kotone.*`）；
//! - [`foundation`]：地基设置的说明表（以前的 `settings_guide.rs`），`kotone.*` 的注册源，也是 `settings.describe` /
//!   `settings.update` 给出去的说明和“只有玩家能改”的规矩；
//! - [`overrides`]：`config.json` 只存相对默认值的覆写（`crate::settings::save_to` 用）；
//! - [`history`]：变更历史 `<KOTONE_HOME>/config-history.jsonl`（`config.set` / `config.revert` 写）；
//! - [`ops`]：`config.search` / `set` / `diff` / `revert` 的纯逻辑（第 2 期；登记在能力目录 `catalog::host::foundation`，
//!   桌面端 `foundation/config_cmd.rs` 执行）。第五个能力 `output.recent` 读 `crate::output::recent`。
//!
//! 插件设置、自动化参数接进来是第 3 期。

pub mod foundation;
pub mod history;
pub mod ops;
pub mod overrides;
pub mod registry;
pub mod spec;

pub use spec::{effective_values, visible, Effect, FieldGroup, FieldKind, FieldSpec, ShowIf};
