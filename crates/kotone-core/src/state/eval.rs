//! `on.when` 的只读条件求值器的**接口**（ADR 075；第 3 期自动化接 `on.when` 时用）。
//!
//! ADR 风险一节要求条件“直接复用极简只读 Luau 表达式沙盒”，伙伴写 `when` 和写自动化本体用同一种语法。Luau 沙盒在自动化
//! 这一块（`kotone-script`，它有 mlua），地基不依赖 mlua：所以这里只放接口和上限，实现是 `kotone_script::when::LuauConditions`。
//!
//! 实现要做到：
//! - 一条条件是一个 Luau **表达式**（不是语句；`me.gold >= 3000 and me.alive`），结果按 Luau 的真假算（nil、false 是假）；
//! - 快照的顶层字段就是条件里的全局名字（`state = "farm"` 时 `me.gold` 读的是 `farm` 命名空间的 `me.gold`），**只读**：
//!   改快照、改全局都报错；
//! - 没有任何有副作用的全局函数（没有 `print`、`say`、`tool`、`os`、`io`、`require`、`loadstring`……），只有纯函数
//!   （`math`、`string`、`type`、`tonumber`、`tostring`、`pairs`、`ipairs`、`next`、`select`）；
//! - 严格的步数上限和时间上限（死循环、无限递归被中止，[`EvalError::Budget`]），内存有上限；正常的条件单条是微秒级；
//! - 同一份快照的一批条件只注入一次（[`Evaluator::eval_all`]），条件之间互不影响。

use std::time::Duration;

/// 一条条件最长几个字（字节）。
pub const MAX_CONDITION_LEN: usize = 500;

/// 求值的上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvalLimits {
    /// 一条条件最多走几步（Luau 的中断回调：每次函数调用、每圈循环算一步）。
    pub max_steps: u64,
    /// 一条条件最多跑多久。
    pub max_time: Duration,
    /// 快照注入以后，条件自己最多再用多少内存（字节）。
    pub memory_bytes: usize,
}

impl Default for EvalLimits {
    fn default() -> Self {
        Self {
            max_steps: 10_000,
            max_time: Duration::from_millis(5),
            memory_bytes: 4 * 1024 * 1024,
        }
    }
}

/// 求值出的错。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    /// 不是一个表达式、语法不对、太长了。
    Syntax(String),
    /// 快照放不进求值器（嵌套太深之类）。
    Snapshot(String),
    /// 跑的时候出错：读了不存在的字段的下一层、调了没有的函数（想调有副作用的函数就是这种）、想改只读的快照……
    Runtime(String),
    /// 超过步数、时间或内存上限（死循环之类），被中止了。
    Budget(String),
}

impl std::fmt::Display for EvalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EvalError::Syntax(why) => write!(f, "条件写得不对：{why}"),
            EvalError::Snapshot(why) => write!(f, "状态快照放不进条件里：{why}"),
            EvalError::Runtime(why) => write!(f, "条件求值出错：{why}"),
            EvalError::Budget(why) => write!(f, "条件求值被中止：{why}"),
        }
    }
}

impl std::error::Error for EvalError {}

/// 只读条件求值器。
pub trait Evaluator: Send + Sync {
    /// 查一条条件写得对不对（是不是一个表达式、语法、长度），不求值。保存自动化时用。
    fn check(&self, condition: &str) -> Result<(), EvalError>;

    /// 拿同一份快照（顶层是对象）把一批条件各求一次值，结果和 `conditions` 一一对应。
    fn eval_all(
        &self,
        snapshot: &serde_json::Value,
        conditions: &[&str],
    ) -> Vec<Result<bool, EvalError>>;

    /// 求一条。
    fn eval(&self, snapshot: &serde_json::Value, condition: &str) -> Result<bool, EvalError> {
        self.eval_all(snapshot, &[condition])
            .pop()
            .unwrap_or_else(|| Err(EvalError::Runtime("求值器没有给结果".into())))
    }
}
