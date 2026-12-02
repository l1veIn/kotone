//! 共享世界状态表（ADR 075 第 1 期）：“此刻世界长什么样”（State，电平），和事件总线（ADR 057，Event，边沿）是对偶的两条轨。
//!
//! - [`store`]：[`StateStore`]——按命名空间隔离的内存表。每个命名空间只有一个拥有者（[`Owner`]）：`kotone` 归地基，
//!   `<插件 id>` 归那个插件；写别人的命名空间被拒。`put`（整块覆盖）、`patch`（JSON Merge Patch，RFC 7386）、`get`（可带
//!   点分路径）、`clear`。单个命名空间的快照最多 256 KB、只收 JSON 对象；对外的“帧”（版本号 + 给订阅方的通知）每秒最多
//!   10 帧，超了的合并成下一个空档的一帧（只留最新的那份，不丢最新态）。**写入不上事件总线。**
//! - [`schema`]：命名空间的字段说明（JSON Schema，字段含义和单位）。地基的 `kotone` 命名空间在这里登记自己的那一份；插件
//!   清单的 `[state]` 第 2 期接进来。
//! - [`eval`]：`on.when` 的只读条件求值器的**接口**（第 3 期用）。实现在 `kotone-script`（Luau 沙盒），地基不依赖 mlua。
//!
//! 进程里只有一张表（[`global`]），第一次用时建好：登记 `kotone` 命名空间的说明、放进它的初始样子（`kotone.state` 的
//! `playing`、`hearing`、`working`、`plugins`，[`crate::catalog::state`] 维护）。插件桥（第 2 期）和自动化的 `on.when`
//! （第 3 期）都接在这一张上。

pub mod eval;
pub mod schema;
pub mod store;

#[cfg(test)]
mod tests;

use std::sync::OnceLock;

pub use eval::{EvalError, EvalLimits, Evaluator, MAX_CONDITION_LEN};
pub use schema::{Field, NamespaceSchema};
pub use store::{
    merge_patch, parse_path, split_path, Change, ChangeKind, Frame, Limits, Snapshot, StateError,
    StateStore, StateSubscription, StateWaker, UpdateError, Written, MAX_BYTES, MAX_FRAMES_PER_SEC,
};

/// 地基自己的命名空间。
pub const KOTONE: &str = "kotone";

/// 命名空间最长几个字（和插件 id 一样，插件标准 0.2“命名”）。
pub const MAX_NAMESPACE_LEN: usize = 32;

/// 谁在写。命名空间 `kotone` 只有地基能写，`<插件 id>` 只有那个插件能写（宿主替它写观察项的结果时也用它的身份）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Owner {
    /// 地基。
    Kotone,
    /// 某个插件（`id` 是插件 id）。
    Plugin(String),
}

impl Owner {
    pub fn plugin(id: impl Into<String>) -> Self {
        Owner::Plugin(id.into())
    }

    /// 能不能写这个命名空间：只能写自己的。
    pub fn may_write(&self, namespace: &str) -> bool {
        match self {
            Owner::Kotone => namespace == KOTONE,
            Owner::Plugin(id) => id == namespace && namespace != KOTONE,
        }
    }

    /// 给人看、给模型看的写法：`kotone` / `plugin:<id>`。
    pub fn label(&self) -> String {
        match self {
            Owner::Kotone => KOTONE.to_string(),
            Owner::Plugin(id) => format!("plugin:{id}"),
        }
    }
}

/// 命名空间的名字对不对：和插件 id 同一个规矩（小写字母、数字、连字符，1 到 [`MAX_NAMESPACE_LEN`] 个字，不以连字符开头
/// 或结尾）。没有点：路径 `<命名空间>.<字段>` 里第一个点前面就是命名空间。
pub fn valid_namespace(namespace: &str) -> bool {
    !namespace.is_empty()
        && namespace.len() <= MAX_NAMESPACE_LEN
        && !namespace.starts_with('-')
        && !namespace.ends_with('-')
        && namespace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 命名空间的拥有者怎么写（给人看、给模型看：`kotone` / `plugin:<id>`）。只给标签、不给 [`Owner`]：写的时候的身份由
/// 调用方给（地基自己、插件桥按连接），不能从命名空间反推。
pub(crate) fn owner_label(namespace: &str) -> String {
    if namespace == KOTONE {
        KOTONE.to_string()
    } else {
        format!("plugin:{namespace}")
    }
}

/// 进程里那一张表（第一次用时建好，登记 `kotone` 命名空间的说明、放进它的初始样子）。
pub fn global() -> &'static StateStore {
    static STORE: OnceLock<StateStore> = OnceLock::new();
    STORE.get_or_init(|| {
        let store = StateStore::new();
        crate::catalog::state::install(&store);
        store
    })
}
