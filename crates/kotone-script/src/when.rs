//! `on.when` 的只读条件求值器（ADR 075 第 1 期，第 3 期接进触发器、加编译缓存）：地基的接口 [`kotone_core::state::Evaluator`]
//! 的 Luau 实现。
//!
//! ADR 风险一节：条件“直接复用极简只读 Luau 表达式沙盒”，伙伴写 `when` 和写自动化本体用同一种语法。地基不依赖 mlua，所以
//! 接口和上限在 `kotone-core::state::eval`，实现在这里（自动化这一块本来就有 Luau 沙盒）。
//!
//! - 一条条件是一个 Luau **表达式**：包成 `return (…)` 编译，语句（`x = 1`、`while … end`）在这一层就是语法错。结果照 Luau 的
//!   真假（nil、false 是假）。
//! - 快照的顶层字段是条件里的全局名字，整份是**只读**的表（改快照、改全局都报错）。全局里另外只有纯函数：`math`、`string`、
//!   `type`、`tonumber`、`tostring`、`pairs`、`ipairs`、`next`、`select`、`rawequal`、`rawlen`、`rawget`（同名时快照的字段
//!   优先）。**没有任何有副作用的函数**——不是先装上再拿掉，是条件的环境里本来就只有这几样：`print`、`say`、`tool`、`os`、
//!   `io`、`require`、`loadstring`、`getfenv`、`setmetatable`、`collectgarbage` 都是 nil，调了就是运行错。
//! - 保存时（[`LuauConditions::check`]）再挡一道：条件里调了纯函数以外的全局函数（`say(…)`、`tool(…)`……）直接报错；拿空快照
//!   试跑一次被中止的（死循环）也报错。
//! - 步数上限（Luau 的中断回调：每次函数调用、每圈循环算一步）、时间上限、内存上限：死循环、无限递归、拼超长字符串被中止
//!   （[`EvalError::Budget`]）。正常的条件不进循环，单条是微秒级。一批有总时限（`EvalLimits::batch_time`）：到了以后这一批
//!   剩下的条件这一次不算（[`EvalError::Skipped`]：不是它们自己的错）。拿空快照试跑查不出“有数据才死循环”的条件
//!   （`(function() if me then while true do end end return false end)()`）：运行时连续超时的由触发那一层先停掉
//!   （`triggers::state` 的 `MAX_OVERRUNS`），超时过的排到一批的最后。
//! - **快**（第 1 期审查：每批新建虚拟机、整份注入快照，约 180 KB 的快照一批要 4 毫秒）：
//!   - 条件只编译一次：字节码按条件原文缓存（[`MAX_COMPILED`] 条，满了清掉重来），每批照字节码加载；
//!   - 虚拟机跨批复用（纯函数的库表只读，条件改不了留给下一批；出了内存错就扔掉重建）；
//!   - 快照按顶层字段**懒注入**：条件读到 `me` 才把 `me` 那一块转成只读的表（同一批里只转一次），没读到的字段不转。注入的那一块
//!     不算进条件自己的内存上限，**转的那段时间也不算进条件的时间上限和这一批的总时限**（第 4 步 9e-2：转多久看快照多大、机器
//!     忙不忙，不是条件的错；以前算进去，读整个 `players` 的条件在机器忙时被当成死循环中止，满负载下测试挂过）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kotone_core::state::{EvalError, EvalLimits, Evaluator, MAX_CONDITION_LEN};
use mlua::{ChunkMode, Compiler, Lua, LuaOptions, StdLib, Table, Value, VmState};

/// 快照最多几层（对象、数组各算一层）。
const MAX_SNAPSHOT_DEPTH: usize = 32;

/// 编译缓存最多记几条条件（满了清掉重来；正常几十条）。
pub const MAX_COMPILED: usize = 512;

/// 条件的环境里除了快照字段之外的全部名字（都是纯函数）。
pub const PURE_GLOBALS: &[&str] = &[
    "math", "string", "type", "tonumber", "tostring", "pairs", "ipairs", "next", "select",
    "rawequal", "rawlen", "rawget",
];

/// Luau 写的只读条件求值器。克隆的共用同一份编译缓存和虚拟机。
#[derive(Clone)]
pub struct LuauConditions {
    limits: EvalLimits,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for LuauConditions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LuauConditions")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl Default for LuauConditions {
    fn default() -> Self {
        Self::new(EvalLimits::default())
    }
}

/// 一条条件编译的结果（字节码，或编不过的原因：编不过的也记着，不每批重编）。
type Compiled = Result<Arc<[u8]>, EvalError>;

#[derive(Default)]
struct Shared {
    /// 条件原文 → 字节码（编不过的记下错，不再编）。
    compiled: Mutex<HashMap<String, Compiled>>,
    /// 跨批复用的虚拟机（没有、出过内存错就新建）。
    vm: Mutex<Option<Vm>>,
}

impl LuauConditions {
    pub fn new(limits: EvalLimits) -> Self {
        Self {
            limits,
            shared: Arc::default(),
        }
    }

    pub fn limits(&self) -> EvalLimits {
        self.limits
    }

    /// 编译缓存里现在有几条（测试看“编一次”）。
    pub fn compiled(&self) -> usize {
        self.shared
            .compiled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    /// 一条条件的字节码（编过的直接拿）。
    fn bytecode(&self, condition: &str) -> Compiled {
        check_text(condition)?;
        let mut compiled = self
            .shared
            .compiled
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(done) = compiled.get(condition) {
            return done.clone();
        }
        let result = Compiler::new()
            .compile(wrap(condition))
            .map(Arc::from)
            .map_err(|e| EvalError::Syntax(first_line(&e)));
        if compiled.len() >= MAX_COMPILED {
            compiled.clear();
        }
        compiled.insert(condition.to_string(), result.clone());
        result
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

/// JSON 有几层（对象、数组各算一层）。
fn depth(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Array(items) => 1 + items.iter().map(depth).max().unwrap_or(0),
        serde_json::Value::Object(map) => 1 + map.values().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

// 测试用：让这个线程上的每次转快照至少花这么久，不靠机器快慢逼出“转得比时限还久”（9e-2 审查）。
#[cfg(test)]
thread_local! {
    static SLOW_CONVERSION: std::cell::Cell<std::time::Duration> =
        const { std::cell::Cell::new(std::time::Duration::ZERO) };
}

/// 跨批复用的虚拟机：纯函数的表（只读）、中断回调按条件重置的步数和时限。
struct Vm {
    lua: Lua,
    pure: Table,
    steps: Arc<AtomicU64>,
    deadline: Arc<Mutex<Instant>>,
    exceeded: Arc<AtomicBool>,
}

impl Vm {
    fn new(max_steps: u64) -> mlua::Result<Self> {
        let lua = Lua::new_with(StdLib::STRING | StdLib::MATH, LuaOptions::default())?;
        let globals = lua.globals();
        // 纯函数：照名字从标准库拿（库的表设成只读，条件改不了 math.pi 留给下一条、下一批）
        let pure = lua.create_table()?;
        for name in PURE_GLOBALS {
            let value: Value = globals.get(*name)?;
            if let Value::Table(t) = &value {
                t.set_readonly(true);
            }
            pure.set(*name, value)?;
        }
        pure.set_readonly(true);
        let steps = Arc::new(AtomicU64::new(0));
        let deadline = Arc::new(Mutex::new(Instant::now()));
        let exceeded = Arc::new(AtomicBool::new(false));
        let (s, d, x) = (steps.clone(), deadline.clone(), exceeded.clone());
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
            pure,
            steps,
            deadline,
            exceeded,
        })
    }
}

/// 一批里一条条件的结果，外加“虚拟机要不要扔掉”（出了内存错）。
struct Outcome {
    result: Result<bool, EvalError>,
    broken: bool,
}

impl LuauConditions {
    /// 拿一份快照（顶层是对象，或者 null = 空快照）把一批条件各求一次值。
    fn run_batch(
        &self,
        vm: &Vm,
        map: Option<&serde_json::Map<String, serde_json::Value>>,
        conditions: &[&str],
    ) -> Result<Vec<Outcome>, mlua::Error> {
        let started = Instant::now();
        let batch_deadline = started + self.limits.batch_time;
        // 这一批里转快照（懒注入）一共花的时间：不算进条件的时间上限和这一批的总时限（两个时限都往后推这么多）
        let injecting = std::cell::Cell::new(std::time::Duration::ZERO);
        let lua = &vm.lua;
        let base = lua.used_memory();
        let _ = lua.set_memory_limit(base + self.limits.memory_bytes);
        let injected = lua.create_table()?;
        let pure = vm.pure.clone();
        let deadline = vm.deadline.clone();
        let injecting = &injecting;
        lua.scope(|scope| {
            // 懒注入：读到哪个顶层字段才把它转成只读的表（同一批只转一次）；快照里没有的到纯函数里找
            let cache = injected.clone();
            let index = scope.create_function(move |lua, (_env, key): (Value, Value)| {
                if let (Value::String(name), Some(map)) = (&key, map) {
                    if let Ok(name) = name.to_str() {
                        let name: &str = &name;
                        let hit: Value = cache.raw_get(name)?;
                        if !hit.is_nil() {
                            return Ok(hit);
                        }
                        if let Some(json) = map.get(name).filter(|v| !v.is_null()) {
                            // 注入的那一块不算进条件自己的内存上限，转的时间也不算进时限
                            let converting = Instant::now();
                            #[cfg(test)]
                            std::thread::sleep(SLOW_CONVERSION.with(std::cell::Cell::get));
                            let before = lua.used_memory();
                            let limit = lua.set_memory_limit(0).unwrap_or(0);
                            let value = crate::lua_value(lua, json, 1, MAX_SNAPSHOT_DEPTH);
                            let grown = lua.used_memory().saturating_sub(before);
                            let _ =
                                lua.set_memory_limit(if limit == 0 { 0 } else { limit + grown });
                            let value = value?;
                            cache.raw_set(name, value.clone())?;
                            let spent = converting.elapsed();
                            injecting.set(injecting.get() + spent);
                            *deadline.lock().unwrap_or_else(|p| p.into_inner()) += spent;
                            return Ok(value);
                        }
                    }
                }
                pure.raw_get::<Value>(key)
            })?;
            let meta = lua.create_table()?;
            meta.set("__index", index)?;
            meta.set_readonly(true);
            let env = lua.create_table()?;
            env.set_metatable(Some(meta));
            env.set_readonly(true);
            let mut out = Vec::with_capacity(conditions.len());
            for condition in conditions {
                let now = Instant::now();
                let batch_deadline = batch_deadline + injecting.get();
                if now >= batch_deadline {
                    out.push(Outcome {
                        result: Err(EvalError::Skipped(format!(
                            "这一批条件一共超过 {} 毫秒，这一条这次不算",
                            self.limits.batch_time.as_millis()
                        ))),
                        broken: false,
                    });
                    continue;
                }
                let bytecode = match self.bytecode(condition) {
                    Ok(bytecode) => bytecode,
                    Err(error) => {
                        out.push(Outcome {
                            result: Err(error),
                            broken: false,
                        });
                        continue;
                    }
                };
                let function = match lua
                    .load(&bytecode[..])
                    .set_mode(ChunkMode::Binary)
                    .set_name("when")
                    .set_environment(env.clone())
                    .into_function()
                {
                    Ok(function) => function,
                    Err(error) => {
                        out.push(Outcome {
                            result: Err(EvalError::Runtime(first_line(&error))),
                            broken: matches!(error, mlua::Error::MemoryError(_)),
                        });
                        continue;
                    }
                };
                vm.steps.store(0, Ordering::Relaxed);
                vm.exceeded.store(false, Ordering::SeqCst);
                *vm.deadline.lock().unwrap_or_else(|p| p.into_inner()) =
                    (now + self.limits.max_time).min(batch_deadline);
                let outcome = match function.call::<Value>(()) {
                    Ok(value) => Outcome {
                        result: Ok(!matches!(value, Value::Nil | Value::Boolean(false))),
                        broken: false,
                    },
                    Err(mlua::Error::MemoryError(_)) => Outcome {
                        result: Err(EvalError::Budget("内存超过上限".into())),
                        broken: true,
                    },
                    Err(error) if vm.exceeded.load(Ordering::SeqCst) => Outcome {
                        result: Err(EvalError::Budget(first_line(&error))),
                        broken: false,
                    },
                    Err(error) => Outcome {
                        result: Err(classify_runtime(&error)),
                        broken: false,
                    },
                };
                out.push(outcome);
            }
            Ok(out)
        })
    }
}

/// 跑的时候出的错：快照太深（懒注入时才发现）算快照的错，别的是运行错。
fn classify_runtime(error: &mlua::Error) -> EvalError {
    let line = first_line(error);
    if line.contains("入参嵌套过深") {
        EvalError::Snapshot(line)
    } else {
        EvalError::Runtime(line)
    }
}

impl Evaluator for LuauConditions {
    fn check(&self, condition: &str) -> Result<(), EvalError> {
        check_text(condition)?;
        self.bytecode(condition)?;
        // 条件里只能调纯函数：调 say / tool / os.exit 这类的写进自动化时就报（运行时它们本来就不在，调了也是错）
        if let Some(name) = crate::library::called_globals(condition)
            .into_iter()
            .find(|name| !PURE_GLOBALS.contains(name))
        {
            return Err(EvalError::Syntax(format!(
                "条件里不能调 {name}：条件只读状态、做比较，不做事；能调的只有 {}",
                PURE_GLOBALS.join("、")
            )));
        }
        // 拿空快照试跑一次：被中止的（死循环、无限递归、拼超长字符串）存不进去；读不到字段的运行错是空快照的正常样子，不算
        match self.eval(&serde_json::Value::Object(Default::default()), condition) {
            Err(error @ EvalError::Budget(_)) => Err(error),
            _ => Ok(()),
        }
    }

    fn eval_all(
        &self,
        snapshot: &serde_json::Value,
        conditions: &[&str],
    ) -> Vec<Result<bool, EvalError>> {
        let all = |error: EvalError| conditions.iter().map(|_| Err(error.clone())).collect();
        let map = match snapshot {
            serde_json::Value::Object(map) => Some(map),
            // 清空了的命名空间：空快照
            serde_json::Value::Null => None,
            _ => return all(EvalError::Snapshot("快照的顶层要是一个对象".into())),
        };
        if depth(snapshot) > MAX_SNAPSHOT_DEPTH {
            return all(EvalError::Snapshot(format!(
                "快照嵌套超过 {MAX_SNAPSHOT_DEPTH} 层"
            )));
        }
        let mut slot = self.shared.vm.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            match Vm::new(self.limits.max_steps) {
                Ok(vm) => *slot = Some(vm),
                Err(error) => return all(EvalError::Runtime(first_line(&error))),
            }
        }
        let Some(vm) = slot.as_ref() else {
            return all(EvalError::Runtime("求值器没有虚拟机".into()));
        };
        match self.run_batch(vm, map, conditions) {
            Ok(outcomes) => {
                if outcomes.iter().any(|o| o.broken) {
                    *slot = None;
                }
                outcomes.into_iter().map(|o| o.result).collect()
            }
            Err(error) => {
                *slot = None;
                all(EvalError::Runtime(first_line(&error)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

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

    /// ADR 075 验收（第 3 期）：`when` 里试图调用副作用，写进自动化时就报（`check`）——条件里只能调纯函数；死循环拿空快照试跑一次
    /// 被中止，也报。运行时照样中止（[`side_effects_are_not_there`]、[`endless_conditions_are_stopped`]）。
    #[test]
    fn saving_a_condition_refuses_side_effects_and_endless_loops() {
        let evaluator = LuauConditions::default();
        for condition in [
            "say{text = \"x\"}",
            "say(\"x\") or true",
            "me.gold > 1 and tool(\"say\", {text = \"x\"})",
            "print(\"x\")",
            "danmaku \"x\"",
            "ask(\"x\")",
            "key(\"Tab\")",
            "require(\"x\")",
            "loadstring(\"return 1\")()",
            "setmetatable(me, {})",
            "collectgarbage()",
            "typeof(me) == \"table\"",
        ] {
            let error = evaluator.check(condition).unwrap_err();
            assert!(
                matches!(&error, EvalError::Syntax(why) if why.contains("不能调")),
                "{condition}: {error:?}"
            );
        }
        // 写进去以后的那几个“看起来像调用”的不算：字段、方法、纯函数、关键字、条件自己定义的函数
        for condition in [
            "me.gold >= 3000 and me.alive",
            "math.floor(game_time / 60) == 10",
            "string.find(me.name, \"x\") ~= nil",
            "me.name:lower() == \"x\"",
            "not (me.alive)",
            "type(me) == \"table\" and tonumber(\"3\") == 3",
            "(function() for _, p in ipairs(players) do if p.cs > 150 then return true end end return false end)()",
            "(function() local function hot(p) return p.cs > 150 end return hot(players[1]) end)()",
        ] {
            assert_eq!(evaluator.check(condition), Ok(()), "{condition}");
        }
        for condition in [
            "(function() while true do end end)()",
            "(function() local function f() return f() end return f() end)()",
            "#string.rep(\"x\", 1e9) > 0",
        ] {
            let started = Instant::now();
            let error = evaluator.check(condition).unwrap_err();
            assert!(
                matches!(error, EvalError::Budget(_)),
                "{condition}: {error:?}"
            );
            assert!(started.elapsed().as_secs() < 5, "{condition} 停得够快");
        }
    }

    /// 编一次：同一条条件跑很多批只编译一次（字节码缓存），批和批之间互不影响（虚拟机复用，改不了留给下一批的东西）。
    #[test]
    fn conditions_are_compiled_once_and_batches_stay_apart() {
        let evaluator = LuauConditions::default();
        let conditions = [
            "me.gold >= 3000",
            "me.alive",
            "(function() x = 1 return true end)()",
        ];
        for gold in [100, 3050, 2999, 4000] {
            let snapshot = json!({"me": {"gold": gold, "alive": gold > 3000}});
            let results = evaluator.eval_all(&snapshot, &conditions);
            assert_eq!(results[0], Ok(gold >= 3000));
            assert_eq!(results[1], Ok(gold > 3000));
            assert!(matches!(results[2], Err(EvalError::Runtime(_))));
        }
        assert_eq!(evaluator.compiled(), 3, "三条，各编一次");
        // 上一批的快照不会留到下一批：这一批没有 me
        assert_eq!(
            evaluator.eval(&json!({"other": 1}), "me == nil and other == 1"),
            Ok(true)
        );
        // 克隆的共用同一份缓存
        let clone = evaluator.clone();
        clone.eval(&snapshot(), "me.gold >= 3000").unwrap();
        assert_eq!(evaluator.compiled(), 4);
        // 编不过的也记下，不再编
        assert!(matches!(
            evaluator.eval(&snapshot(), "me.gold >="),
            Err(EvalError::Syntax(_))
        ));
        assert!(matches!(
            evaluator.eval(&snapshot(), "me.gold >="),
            Err(EvalError::Syntax(_))
        ));
        assert_eq!(evaluator.compiled(), 5);
    }

    /// 一批有总时限（第 1 期审查：单条 5 毫秒 × 50 条最坏 250 毫秒不行）：几条死循环把这一批的时间用完以后，剩下的这次不算
    /// （`Budget`），这一批总共不超过时限太多；下一批照常。
    #[test]
    fn a_batch_has_a_total_time_limit() {
        let limits = EvalLimits {
            max_steps: u64::MAX,
            max_time: Duration::from_millis(5),
            batch_time: Duration::from_millis(12),
            ..EvalLimits::default()
        };
        let evaluator = LuauConditions::new(limits);
        let mut conditions = vec!["(function() while true do end end)()"; 50];
        conditions.push("me.alive");
        let started = Instant::now();
        let results = evaluator.eval_all(&snapshot(), &conditions);
        let took = started.elapsed();
        // 自己超时的是 Budget；总时限到了没轮上的是 Skipped（第 3 期审查：不记它们“超限”）
        assert!(results
            .iter()
            .all(|r| matches!(r, Err(EvalError::Budget(_) | EvalError::Skipped(_)))));
        assert!(took < Duration::from_millis(150), "{took:?}");
        let skipped = results
            .iter()
            .filter(|r| matches!(r, Err(EvalError::Skipped(why)) if why.contains("这一批")))
            .count();
        assert!(skipped >= 45, "{skipped}");
        assert_eq!(
            evaluator.eval(&snapshot(), "me.alive"),
            Ok(true),
            "下一批照常"
        );
    }

    /// 第 4 步 9e-2（满负载偶发的根因）：转快照（懒注入）的时间不算进条件的时间上限和一批的总时限。以前读整个 `players` 的条件
    /// 把转那一大块的时间也算成自己的，机器忙时转得慢就“时间超过上限（可能是死循环）”（`a_batch_on_a_big_snapshot_is_cheap` 满负载
    /// 下挂过）。9e-2 审查：不靠快照大、机器慢——测试钩子让每次转快照都多花 120 毫秒（远超单条 20 毫秒、一批 40 毫秒），每次都
    /// 逼出这一段；条件自己的几步（10 个人）离时限远得很，转完照常跑完。
    #[test]
    fn converting_the_snapshot_is_not_charged_to_the_condition() {
        let limits = EvalLimits {
            max_time: Duration::from_millis(20),
            batch_time: Duration::from_millis(40),
            ..EvalLimits::default()
        };
        let evaluator = LuauConditions::new(limits);
        let snapshot = big_snapshot();
        let condition = "(function() for _, p in ipairs(players) do if p.team == \"chaos\" and p.cs > 150 then return true end end return false end)()";
        SLOW_CONVERSION.with(|slow| slow.set(Duration::from_millis(120)));
        let started = Instant::now();
        let results = evaluator.eval_all(&snapshot, &[condition, "me.alive"]);
        let took = started.elapsed();
        assert!(
            took > limits.batch_time * 2,
            "转快照要比时限长得多才测得到这一段：{took:?}"
        );
        assert_eq!(results, [Ok(true), Ok(true)], "{took:?}");
        // 时限本身照旧：自己转不出去的死循环还是被中止
        assert!(matches!(
            evaluator.eval(
                &snapshot,
                "(function() if players then while true do end end return false end)()"
            ),
            Err(EvalError::Budget(_))
        ));
        SLOW_CONVERSION.with(|slow| slow.set(Duration::ZERO));
    }

    /// 一份约 180 KB 的快照（10 个人、每人一大串装备和技能）。
    fn big_snapshot() -> serde_json::Value {
        let players: Vec<serde_json::Value> = (0..10)
            .map(|p| {
                let items: Vec<serde_json::Value> = (0..60)
                    .map(|i| json!({"id": 1000 + i, "name": format!("item-{p}-{i}"), "count": i % 3, "price": 300 + i * 25, "slot": i % 7, "canUse": i % 2 == 0, "description": "x".repeat(180)}))
                    .collect();
                let skills: Vec<serde_json::Value> = (0..4)
                    .map(|i| json!({"id": format!("skill-{i}"), "level": i, "cooldown": 12.5, "description": "y".repeat(80)}))
                    .collect();
                json!({"name": format!("player-{p}"), "team": if p < 5 { "order" } else { "chaos" }, "level": 11, "cs": 100 + p * 10, "kills": p, "deaths": 1, "items": items, "skills": skills})
            })
            .collect();
        let snapshot = json!({
            "phase": "in_match",
            "game_time": 912.5,
            "me": {"gold": 3050, "alive": true, "hp": 0.18, "name": "Kotone", "level": 12},
            "players": players
        });
        let size = serde_json::to_vec(&snapshot).unwrap().len();
        assert!((150_000..230_000).contains(&size), "{size}");
        snapshot
    }

    fn fifty() -> Vec<String> {
        (0..50)
            .map(|n| {
                format!(
                    "me.gold >= {} and me.alive and phase == \"in_match\" and game_time > {}",
                    1000 + n * 100,
                    n * 10
                )
            })
            .collect()
    }

    /// 1Hz 跑几十条条件（ADR：总耗时 < 1 毫秒）：约 180 KB 的快照、50 条，一批的耗时打出来看（release 构建量的数写进报告）。
    /// 懒注入：条件只读 `me`、`phase`、`game_time`，`players` 那 180 KB 不转。这里只拦住数量级的退化（调试构建、机器忙时也不会
    /// 误报）。
    #[test]
    fn a_batch_on_a_big_snapshot_is_cheap() {
        let evaluator = LuauConditions::default();
        let conditions = fifty();
        let refs: Vec<&str> = conditions.iter().map(String::as_str).collect();
        let snapshot = big_snapshot();
        evaluator.eval_all(&snapshot, &refs);
        let rounds = 20;
        let started = Instant::now();
        for _ in 0..rounds {
            let results = evaluator.eval_all(&snapshot, &refs);
            assert_eq!(results.iter().filter(|r| r == &&Ok(true)).count(), 21);
        }
        let per_batch = started.elapsed() / rounds;
        eprintln!("约 180 KB 快照、50 条条件一批：{per_batch:?}");
        assert!(per_batch.as_millis() < 200, "{per_batch:?}");
        // 也读 players 的那一条（要转那一块）
        let started = Instant::now();
        for _ in 0..rounds {
            let results = evaluator.eval_all(
                &snapshot,
                &["(function() for _, p in ipairs(players) do if p.team == \"chaos\" and p.cs > 150 then return true end end return false end)()"],
            );
            assert_eq!(results[0], Ok(true));
        }
        let per_batch = started.elapsed() / rounds;
        eprintln!("约 180 KB 快照、一条读整个 players 的条件：{per_batch:?}");
        assert!(per_batch.as_millis() < 200, "{per_batch:?}");
    }
}
