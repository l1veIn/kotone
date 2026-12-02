//! `on.when` 的只读条件求值器（ADR 075 第 1 期）：地基的接口 [`kotone_core::state::Evaluator`] 的 Luau 实现。
//!
//! ADR 风险一节：条件“直接复用极简只读 Luau 表达式沙盒”，伙伴写 `when` 和写自动化本体用同一种语法。地基不依赖 mlua，所以
//! 接口和上限在 `kotone-core::state::eval`，实现在这里（自动化这一块本来就有 Luau 沙盒）。第 3 期 `on.when` 接进触发器时用它。
//!
//! - 一条条件是一个 Luau **表达式**：包成 `return (…)` 编译，语句（`x = 1`、`while … end`）在这一层就是语法错。结果照 Luau 的
//!   真假（nil、false 是假）。
//! - 快照的顶层字段是条件里的全局名字，整份是**只读**的表（改快照、改全局都报错）。全局里另外只有纯函数：`math`、`string`、
//!   `type`、`tonumber`、`tostring`、`pairs`、`ipairs`、`next`、`select`、`rawequal`、`rawlen`、`rawget`（同名时快照的字段
//!   优先）。**没有任何有副作用的函数**——不是先装上再拿掉，是条件的环境里本来就只有这几样：`print`、`say`、`tool`、`os`、
//!   `io`、`require`、`loadstring`、`getfenv`、`setmetatable`、`collectgarbage` 都是 nil，调了就是运行错。
//! - 步数上限（Luau 的中断回调：每次函数调用、每圈循环算一步）、时间上限、内存上限：死循环、无限递归、拼超长字符串被中止
//!   （[`EvalError::Budget`]）。正常的条件不进循环，单条是微秒级。
//! - 同一份快照的一批条件只注入一次（[`LuauConditions::eval_all`]）；每批一个新的虚拟机，批和批之间、条件和条件之间互不影响。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kotone_core::state::{EvalError, EvalLimits, Evaluator, MAX_CONDITION_LEN};
use mlua::{Lua, LuaOptions, StdLib, Table, Value, VmState};

/// 快照最多几层（对象、数组各算一层）。
const MAX_SNAPSHOT_DEPTH: usize = 32;

/// 条件的环境里除了快照字段之外的全部名字（都是纯函数）。
pub const PURE_GLOBALS: &[&str] = &[
    "math", "string", "type", "tonumber", "tostring", "pairs", "ipairs", "next", "select",
    "rawequal", "rawlen", "rawget",
];

/// Luau 写的只读条件求值器。
#[derive(Debug, Clone, Default)]
pub struct LuauConditions {
    limits: EvalLimits,
}

impl LuauConditions {
    pub fn new(limits: EvalLimits) -> Self {
        Self { limits }
    }

    pub fn limits(&self) -> EvalLimits {
        self.limits
    }
}

/// 包成表达式：前后各换一行，免得条件末尾的 `--` 注释把右括号注释掉。
fn wrap(condition: &str) -> String {
    format!("return (\n{condition}\n)")
}

fn first_line(error: &mlua::Error) -> String {
    let text = match error {
        mlua::Error::CallbackError { cause, .. } => cause.to_string(),
        other => other.to_string(),
    };
    text.lines().next().unwrap_or("出错了").trim().to_string()
}

fn check_text(condition: &str) -> Result<(), EvalError> {
    if condition.trim().is_empty() {
        return Err(EvalError::Syntax("条件是空的".into()));
    }
    if condition.len() > MAX_CONDITION_LEN {
        return Err(EvalError::Syntax(format!(
            "条件 {} 个字节，最多 {MAX_CONDITION_LEN}",
            condition.len()
        )));
    }
    Ok(())
}

/// 一批条件共用的虚拟机：快照已经注入、只读，中断回调按条件重置步数和时限。
struct Sandbox {
    lua: Lua,
    env: Table,
    steps: Arc<AtomicU64>,
    deadline: Arc<Mutex<Instant>>,
    exceeded: Arc<AtomicBool>,
    limits: EvalLimits,
}

impl Sandbox {
    fn new(snapshot: &serde_json::Value, limits: EvalLimits) -> Result<Self, EvalError> {
        let runtime = |e: mlua::Error| EvalError::Runtime(first_line(&e));
        let lua =
            Lua::new_with(StdLib::STRING | StdLib::MATH, LuaOptions::default()).map_err(runtime)?;
        let globals = lua.globals();
        // 纯函数：照名字从标准库拿（库的表设成只读，条件改不了 math.pi 留给下一条）
        let pure = lua.create_table().map_err(runtime)?;
        for name in PURE_GLOBALS {
            let value: Value = globals.get(*name).map_err(runtime)?;
            if let Value::Table(t) = &value {
                t.set_readonly(true);
            }
            pure.set(*name, value).map_err(runtime)?;
        }
        pure.set_readonly(true);
        // 快照：顶层字段是全局名字；没有的再到纯函数里找
        let env = lua.create_table().map_err(runtime)?;
        match snapshot {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    let value = crate::lua_value(&lua, value, 1, MAX_SNAPSHOT_DEPTH)
                        .map_err(|e| EvalError::Snapshot(first_line(&e)))?;
                    env.set(key.as_str(), value).map_err(runtime)?;
                }
            }
            // 清空了的命名空间：空快照
            serde_json::Value::Null => {}
            _ => return Err(EvalError::Snapshot("快照的顶层要是一个对象".into())),
        }
        let meta = lua.create_table().map_err(runtime)?;
        meta.set("__index", pure).map_err(runtime)?;
        meta.set_readonly(true);
        env.set_metatable(Some(meta));
        env.set_readonly(true);
        lua.set_memory_limit(lua.used_memory() + limits.memory_bytes)
            .map_err(runtime)?;
        let steps = Arc::new(AtomicU64::new(0));
        let deadline = Arc::new(Mutex::new(Instant::now() + limits.max_time));
        let exceeded = Arc::new(AtomicBool::new(false));
        let (s, d, x, max_steps) = (
            steps.clone(),
            deadline.clone(),
            exceeded.clone(),
            limits.max_steps,
        );
        lua.set_interrupt(move |_| {
            let over_steps = s.fetch_add(1, Ordering::Relaxed) >= max_steps;
            let over_time = Instant::now() > *d.lock().unwrap_or_else(|p| p.into_inner());
            if over_steps || over_time {
                x.store(true, Ordering::SeqCst);
                return Err(mlua::Error::runtime(if over_steps {
                    "步数超过上限（可能是死循环）"
                } else {
                    "时间超过上限（可能是死循环）"
                }));
            }
            Ok(VmState::Continue)
        });
        Ok(Self {
            lua,
            env,
            steps,
            deadline,
            exceeded,
            limits,
        })
    }

    fn eval(&self, condition: &str) -> Result<bool, EvalError> {
        check_text(condition)?;
        let function = self
            .lua
            .load(wrap(condition))
            .set_name("when")
            .set_environment(self.env.clone())
            .into_function()
            .map_err(|e| EvalError::Syntax(first_line(&e)))?;
        self.steps.store(0, Ordering::Relaxed);
        self.exceeded.store(false, Ordering::SeqCst);
        *self.deadline.lock().unwrap_or_else(|p| p.into_inner()) =
            Instant::now() + self.limits.max_time;
        match function.call::<Value>(()) {
            Ok(value) => Ok(!matches!(value, Value::Nil | Value::Boolean(false))),
            Err(mlua::Error::MemoryError(_)) => Err(EvalError::Budget("内存超过上限".into())),
            Err(error) if self.exceeded.load(Ordering::SeqCst) => {
                Err(EvalError::Budget(first_line(&error)))
            }
            Err(error) => Err(EvalError::Runtime(first_line(&error))),
        }
    }
}

impl Evaluator for LuauConditions {
    fn check(&self, condition: &str) -> Result<(), EvalError> {
        check_text(condition)?;
        let lua = Lua::new_with(StdLib::NONE, LuaOptions::default())
            .map_err(|e| EvalError::Runtime(first_line(&e)))?;
        lua.load(wrap(condition))
            .set_name("when")
            .into_function()
            .map(|_| ())
            .map_err(|e| EvalError::Syntax(first_line(&e)))
    }

    fn eval_all(
        &self,
        snapshot: &serde_json::Value,
        conditions: &[&str],
    ) -> Vec<Result<bool, EvalError>> {
        match Sandbox::new(snapshot, self.limits) {
            Ok(sandbox) => conditions.iter().map(|c| sandbox.eval(c)).collect(),
            Err(error) => conditions.iter().map(|_| Err(error.clone())).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> serde_json::Value {
        json!({
            "phase": "in_match",
            "game_time": 612.5,
            "me": {"gold": 3050, "alive": true, "hp": 0.18, "name": "Kotone"},
            "players": [
                {"name": "a", "team": "order", "cs": 120},
                {"name": "b", "team": "chaos", "cs": 155}
            ]
        })
    }

    fn eval(condition: &str) -> Result<bool, EvalError> {
        LuauConditions::default().eval(&snapshot(), condition)
    }

    #[test]
    fn conditions_read_the_snapshot_with_plain_luau() {
        for (condition, want) in [
            ("me.gold >= 3000 and me.alive", true),
            ("me.gold >= 3000 and not me.alive", false),
            ("me.hp < 0.2", true),
            ("phase == \"in_match\" and game_time > 600", true),
            ("#players == 2", true),
            ("players[2].cs > 150", true),
            ("me.missing == nil", true),
            ("math.floor(game_time / 60) == 10", true),
            ("string.find(me.name, \"Koto\") ~= nil", true),
            ("me.name:lower() == \"kotone\"", true),
            ("type(me.gold) == \"number\"", true),
            // 遍历是表达式里的一个函数（不改东西）
            (
                "(function() for _, p in ipairs(players) do if p.team == \"chaos\" and p.cs > 150 then return true end end return false end)()",
                true,
            ),
            // 结果按 Luau 的真假：nil、false 是假，别的是真
            ("me.missing", false),
            ("me.gold", true),
            // 末尾的注释不会把右括号注释掉
            ("me.alive -- 活着", true),
        ] {
            assert_eq!(eval(condition), Ok(want), "{condition}");
        }
    }

    /// ADR 075 验收：`when` 里试图调用副作用被拒绝（环境里没有这些函数，调了就是运行错）。
    #[test]
    fn side_effects_are_not_there() {
        for condition in [
            "print(\"x\")",
            "say{text = \"x\"}",
            "tool(\"say\", {text = \"x\"})",
            "os.exit()",
            "io.open(\"x\")",
            "require(\"x\")",
            "loadstring(\"return 1\")()",
            "getfenv(1)",
            "setmetatable(me, {})",
            "collectgarbage()",
            "danmaku(\"x\")",
            "key(\"Tab\")",
            "ask(\"x\")",
        ] {
            assert!(
                matches!(eval(condition), Err(EvalError::Runtime(_))),
                "{condition}: {:?}",
                eval(condition)
            );
        }
        for name in PURE_GLOBALS {
            assert!(
                ![
                    "print",
                    "os",
                    "io",
                    "require",
                    "loadstring",
                    "getfenv",
                    "setfenv",
                    "setmetatable",
                    "rawset",
                    "collectgarbage"
                ]
                .contains(name),
                "{name}"
            );
        }
    }

    /// 只读：改快照、改全局、改纯函数的库都报错，下一条条件看到的还是原来的。
    #[test]
    fn the_snapshot_and_the_globals_are_read_only() {
        let evaluator = LuauConditions::default();
        let results = evaluator.eval_all(
            &snapshot(),
            &[
                "(function() me.gold = 1 return true end)()",
                "(function() players[1] = nil return true end)()",
                "(function() x = 1 return true end)()",
                "(function() math.pi = 3 return true end)()",
                "(function() rawset(me, \"gold\", 1) return true end)()",
                "(function() table.insert(players, 1) return true end)()",
                "me.gold == 3050 and #players == 2 and x == nil and math.pi > 3.14",
            ],
        );
        for result in &results[..6] {
            assert!(matches!(result, Err(EvalError::Runtime(_))), "{result:?}");
        }
        assert_eq!(results[6], Ok(true));
        // 语句不是条件
        for statement in ["me.gold = 1", "x = 1", "while true do end", "return true"] {
            assert!(
                matches!(eval(statement), Err(EvalError::Syntax(_))),
                "{statement}"
            );
            assert!(evaluator.check(statement).is_err(), "{statement}");
        }
        // 想闭合括号塞语句进去
        assert!(matches!(eval("1) os.exit((1"), Err(EvalError::Syntax(_))));
    }

    /// ADR 075 验收：死循环、无限递归、拼超长字符串被中止（步数、时间、内存上限）。
    #[test]
    fn endless_conditions_are_stopped() {
        for condition in [
            "(function() while true do end end)()",
            "(function() local n = 0 repeat n = n + 1 until false end)()",
            "(function() local function f() return f() end return f() end)()",
            "(function() for i = 1, 1e12 do end return true end)()",
        ] {
            let started = Instant::now();
            assert!(
                matches!(eval(condition), Err(EvalError::Budget(_))),
                "{condition}: {:?}",
                eval(condition)
            );
            assert!(started.elapsed().as_secs() < 5, "{condition} 停得够快");
        }
        let big = eval("#string.rep(\"x\", 1e9) > 0");
        assert!(matches!(big, Err(EvalError::Budget(_))), "{big:?}");
        // 中止的那一条不影响同一批后面的
        let results = LuauConditions::default().eval_all(
            &snapshot(),
            &["(function() while true do end end)()", "me.alive"],
        );
        assert!(matches!(results[0], Err(EvalError::Budget(_))));
        assert_eq!(results[1], Ok(true));
    }

    #[test]
    fn checking_and_snapshot_errors() {
        let evaluator = LuauConditions::default();
        assert!(evaluator.check("me.gold >= 3000").is_ok());
        assert!(matches!(evaluator.check(""), Err(EvalError::Syntax(_))));
        assert!(matches!(
            evaluator.check("me.gold >="),
            Err(EvalError::Syntax(_))
        ));
        let long = format!("me.gold > {}", "1".repeat(MAX_CONDITION_LEN));
        assert!(matches!(evaluator.check(&long), Err(EvalError::Syntax(_))));
        assert!(matches!(eval(&long), Err(EvalError::Syntax(_))));
        // 读了不存在的字段的下一层：运行错（第 3 期当“条件不成立”还是报错由 on.when 定）
        assert!(matches!(
            eval("me.nothing.deeper > 1"),
            Err(EvalError::Runtime(_))
        ));
        // 清空了的命名空间：空快照
        assert_eq!(
            evaluator.eval(&serde_json::Value::Null, "me == nil"),
            Ok(true)
        );
        // 顶层不是对象、嵌套太深
        assert!(matches!(
            evaluator.eval(&json!([1]), "true"),
            Err(EvalError::Snapshot(_))
        ));
        let mut deep = json!(1);
        for _ in 0..40 {
            deep = json!({ "a": deep });
        }
        let results = evaluator.eval_all(&deep, &["true", "a ~= nil"]);
        assert!(results
            .iter()
            .all(|r| matches!(r, Err(EvalError::Snapshot(_)))));
    }

    /// 1Hz 跑几十条条件：一批 50 条（同一份快照只注入一次）的耗时打出来看（ADR：总耗时目标 < 1 毫秒，release 构建）。
    /// 这里只拦住数量级的退化（调试构建、机器忙时也不会误报）。
    #[test]
    fn a_batch_of_conditions_is_cheap() {
        let evaluator = LuauConditions::default();
        let conditions: Vec<String> = (0..50)
            .map(|n| {
                format!(
                    "me.gold >= {} and me.alive and #players > 1",
                    1000 + n * 100
                )
            })
            .collect();
        let refs: Vec<&str> = conditions.iter().map(String::as_str).collect();
        let snapshot = snapshot();
        evaluator.eval_all(&snapshot, &refs);
        let started = Instant::now();
        let rounds = 20;
        for _ in 0..rounds {
            let results = evaluator.eval_all(&snapshot, &refs);
            assert_eq!(results.iter().filter(|r| r == &&Ok(true)).count(), 21);
        }
        let per_batch = started.elapsed() / rounds;
        eprintln!("50 条条件一批：{per_batch:?}");
        assert!(per_batch.as_millis() < 200, "{per_batch:?}");
    }
}
