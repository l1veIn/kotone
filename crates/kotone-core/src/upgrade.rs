//! 升级到 0.2.0（ADR 072）：0.2.0 是一次性断点，改了名的不留旧名，升级时按对照表把玩家存下的东西改写成新名字。
//!
//! 这一版只有对照表（ADR 058 第 2 期：能力合并、改名；ADR 061 第 2 期：自动化程序里的输出函数改名），和用到它的几处改写；
//! ADR 072 实现整个升级入口时（`upgrade::to_0_2`、`configVersion`、备份、“变了什么”那一页）接着往这里加。
//!
//! - **她的工具名**（[`RENAMED_TOOLS`]）：伙伴的 `speak` 改名 `say`（外部 Agent 的 `agent.reply` 也并进了 `say`，但它只在
//!   工具服务里、玩家这边没存过它，不用改写）。存下来的对话里她以前的 `speak` 调用（界面照它画“她说出口的话”、模型照它
//!   接着聊）、她的权限表里玩家给 `speak` 设的规则（[`settings`]，072 之前不能让规则失效），读的时候改成新名字。
//! - **自动化程序里的函数名**（[`RENAMED_LUA_FUNCTIONS`]，ADR 061 第 2 期）：`toast` → `danmaku`、`push` → `line`；`say` 的选项
//!   `toast = true`（语音和弹幕同时出现）跟着叫 `danmaku = true`（[`RENAMED_LUA_OPTIONS`]）。`push(text)` 以前只收一句话，
//!   `line(text)` 也是，参数的样子没变（`card{…}` 是新加的）。玩家存下的自动化（`automations.json`）和执行记录里的程序
//!   （提醒、排着的、历史）读的时候改写（[`program_source`]），改写过的存回去；调的工具不变，玩家的确认照留。“那条标‘已按新
//!   名字改写’”是 072 那一页的事。
//!
//! **留给 ADR 072 的备忘**：ADR 061 第 5 期把输出设置从 `assistant.*` 挪到 `output.*` 时照旧位置的值迁过来（玩家看到的不变）；
//! ADR 072 的搬迁表说这几项升级时恢复默认，到时候在这里决定。

/// 她改了名的工具：（旧名，新名）。
pub const RENAMED_TOOLS: &[(&str, &str)] = &[("speak", "say")];

/// 改了名的自动化 Lua 函数：（旧名，新名）。ADR 061 第 2 期：弹幕、一行字和能力目录用同一个名字。
pub const RENAMED_LUA_FUNCTIONS: &[(&str, &str)] = &[("toast", "danmaku"), ("push", "line")];

/// 这一次改写记成哪个版本（存下的自动化的 `renamedIn`，ADR 072 那一页照它标“已按新名字改写”）。
pub const RENAMED_IN: &str = "0.2.0";

/// 改了名的 Lua 函数选项：（函数，旧键，新键）。`say(x, { toast = true })` → `say(x, { danmaku = true })`。
pub const RENAMED_LUA_OPTIONS: &[(&str, &str, &str)] = &[("say", "toast", "danmaku")];

/// 一段存下来的程序按 [`RENAMED_LUA_FUNCTIONS`] / [`RENAMED_LUA_OPTIONS`] 改写（注释、字符串、字段、自己定义的同名东西不动，
/// `crate::automation::library::rename_functions`）。没有旧名字返回 None。
pub fn program_source(source: &str) -> Option<String> {
    crate::automation::library::rename_functions(source, RENAMED_LUA_FUNCTIONS, RENAMED_LUA_OPTIONS)
}

/// 这个工具名改成了什么（没改名的是 None）。
pub fn renamed_tool(name: &str) -> Option<&'static str> {
    RENAMED_TOOLS
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, new)| *new)
}

/// 读设置时的改写（这一期唯一的入口，`settings::load_from` 调它）：她的权限表里旧名字的规则跟到新名字上。
pub fn settings(settings: &mut crate::settings::Settings) {
    rename_tool_rules(&mut settings.agent.permissions.rules);
}

/// 权限规则（`agent.permissions.rules`，工具名 → 允许 / 询问 / 禁止）里旧名字的规则改成新名字；新名字已经有规则的，
/// 照新名字的（玩家后来设的）。返回改了几条。
fn rename_tool_rules<V>(rules: &mut std::collections::BTreeMap<String, V>) -> usize {
    let mut renamed = 0;
    for (old, new) in RENAMED_TOOLS {
        if let Some(rule) = rules.remove(*old) {
            renamed += 1;
            rules.entry((*new).to_string()).or_insert(rule);
        }
    }
    renamed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_tool_names_map_to_the_merged_one() {
        assert_eq!(renamed_tool("speak"), Some("say"));
        // 外部 Agent 的 agent.reply 只在工具服务里，玩家这边没存过它：不改写，也不套进她的权限表
        assert_eq!(renamed_tool("agent.reply"), None);
        assert_eq!(renamed_tool("say"), None);
        assert_eq!(renamed_tool("game.state"), None);
        assert_eq!(
            RENAMED_LUA_FUNCTIONS,
            [("toast", "danmaku"), ("push", "line")]
        );
    }

    /// ADR 061 第 2 期 + ADR 072：存下来的程序里的旧函数名改成新名字；注释、字符串、字段、表键、自己定义的同名东西不动。
    #[test]
    fn saved_programs_are_rewritten_to_the_new_names() {
        for (old, new) in [
            ("toast(\"喝水\")", "danmaku(\"喝水\")"),
            ("push(args.text)", "line(args.text)"),
            (
                "say(args.text, { toast = true })",
                "say(args.text, { danmaku = true })",
            ),
            (
                "if args.to == \"failed\" then
  push(\"出错了\")
else
  toast 'x'
end",
                "if args.to == \"failed\" then
  line(\"出错了\")
else
  danmaku 'x'
end",
            ),
            ("local f = toast f('x')", "local f = danmaku f('x')"),
            ("_G.push('x')", "_G.line('x')"),
            (
                "say(tostring(n) .. \" 秒\", { toast = true }) push(\"push('x') -- toast\")",
                "say(tostring(n) .. \" 秒\", { danmaku = true }) line(\"push('x') -- toast\")",
            ),
            // 程序自己占了新名字（循环变量、local、全局函数、参数）：改成 `_G.新名字`，玩家的同名东西挡不住本体的函数
            (
                "for _, line in ipairs({ 'a', 'b' }) do push(line) end",
                "for _, line in ipairs({ 'a', 'b' }) do _G.line(line) end",
            ),
            (
                "local line = 'x' push(line)",
                "local line = 'x' _G.line(line)",
            ),
            (
                "function line(x) log(x) end push('a')",
                "function line(x) log(x) end _G.line('a')",
            ),
            (
                "local function f(danmaku) toast(danmaku) end f('a')",
                "local function f(danmaku) _G.danmaku(danmaku) end f('a')",
            ),
            ("_G.push('x') local line = 1", "_G.line('x') local line = 1"),
            // 反引号字符串：插值里的是代码，改；字面的字不改
            ("log(`push {push('x')}`)", "log(`push {line('x')}`)"),
        ] {
            assert_eq!(program_source(old).as_deref(), Some(new), "{old}");
        }
        for unchanged in [
            "say(\"toast\")",
            "-- push('x')
say('a')",
            "local t = { toast = 1, push = 2 } say(tostring(t.toast))",
            "t:push(1)",
            "local function push(x) log(x) end push('a')",
            "local toast = 1 say(tostring(toast))",
            "key({ toast = true })",
            "say('x') danmaku('y') line('z')",
            // 玩家自己定义了旧名字（全局赋值、全局函数、参数、循环变量）：那是玩家自己的东西
            "push = function(x) log(x) end push('a')",
            "function toast(x) log(x) end toast('a')",
            "local function f(push) push('a') end f(log)",
            "for _, toast in ipairs({}) do toast() end",
            "log(`push 了 {1}`)",
        ] {
            assert_eq!(program_source(unchanged), None, "{unchanged}");
        }
        // 改写以后再读一遍不再改（不会改两次）
        let once = program_source("toast('a') push('b')").unwrap();
        assert_eq!(program_source(&once), None);
    }

    #[test]
    fn permission_rules_follow_the_new_name() {
        let mut rules = std::collections::BTreeMap::from([
            ("speak".to_string(), "deny"),
            ("web.search".to_string(), "ask"),
        ]);
        assert_eq!(rename_tool_rules(&mut rules), 1);
        assert_eq!(rules.get("say"), Some(&"deny"));
        assert!(!rules.contains_key("speak"));
        assert_eq!(rules.get("web.search"), Some(&"ask"));
        // 新名字已经有的照新的
        let mut both = std::collections::BTreeMap::from([
            ("speak".to_string(), "deny"),
            ("say".to_string(), "allow"),
        ]);
        rename_tool_rules(&mut both);
        assert_eq!(
            both,
            std::collections::BTreeMap::from([("say".to_string(), "allow")])
        );
    }
}
