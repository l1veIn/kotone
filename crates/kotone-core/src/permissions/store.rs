//! 权限表存在哪（ADR 059 第 1 期）：`<KOTONE_HOME>/permissions.json`。
//!
//! - **读旧的、写新的、旧文件不删**：新表文件没有（或读不懂）时，从原来的地方导入——她的权限（config.json 的
//!   `agent.permissions`，第三方插件工具的“总是允许”就是里面的一条“允许”）、旧游戏配置的“允许自动化输入”“让她操作”、
//!   浏览器同意过的网站（`browser-sites.json`）——写成新表；原来的文件一个都不删、不改。
//! - **以新表为准**（第 3 期：「设置 → 权限」页）：按游戏的两个开关、同意过的网站、外部 Agent 的完全信任都只在新表里改
//!   （[`set_game`]、[`revoke_site`]、[`set_external_trust`]）。旧游戏配置里的两个字段（`allowAutomationInput`、`computerUse`）
//!   只在第一次建表时导入一次（[`OLD_PROFILES_DIR`]），文件里留着不删（降级回旧版本还读得到）。表里的游戏照游戏库认得的刷新名字、
//!   补上新游戏（[`Table::with_games`]，游戏库关着时读它的数据退路，`crate::known_games::games_or_library`）。
//! - 伙伴那一行（模式、按工具的规则）的存放处还是 config.json 的 `agent.permissions`：「设置 → 权限」页改的就是它
//!   （`agent_set_permissions`），每次取表（[`current`]）照它刷新、写回新表——新表里这一行是跟着走的副本。
//! - 同意过的网站只记在新表里（[`approve_site`]）：旧的 `browser-sites.json` 只在第一次导入时读，以后不再写。
//! - 0.2.0 升级时恢复默认是 ADR 072 的事，不在这里。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::Value;

use super::{Policy, ScopedTable, Table};
use crate::known_games::KnownGame;

/// 新表的文件名。
pub const FILE: &str = "permissions.json";

/// 旧的“浏览器同意过的网站”（ADR 031，`{"sites": [...]}`）：第一次导入时读，留着不删。
pub const OLD_SITES_FILE: &str = "browser-sites.json";

/// 每个目录最后一次写进文件的表（不重复写）。
static WRITTEN: Mutex<BTreeMap<PathBuf, Table>> = Mutex::new(BTreeMap::new());

/// 只在这次运行里有效的完全信任（ADR 059 第 2 期）：凭证是进程随机生成的连接（`kotone.exe mcp` 默认这样），进程没了这条连接
/// 就再也不会来，信任不写盘。取表时叠在存着的表上（[`update_in`]）。按目录（`KOTONE_HOME`）分开记，和 [`WRITTEN`] 一样：
/// 一个目录的会话信任不会叠到别的目录的表上。
type SessionTrust = BTreeMap<String, super::ExternalAgentRow>;
static SESSION_TRUST: Mutex<BTreeMap<PathBuf, SessionTrust>> = Mutex::new(BTreeMap::new());

pub fn path() -> PathBuf {
    path_in(&crate::settings::kotone_dir())
}

fn path_in(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// 旧的游戏配置目录（rc.17 及以前，`<KOTONE_HOME>/profiles/*.json`）：第一次建表时读里面的“允许自动化输入”“让她操作”，留着不删。
/// 游戏配置 ADR 069 第 4 期删了，这里只认这两个旧字段（和 id、名字），别的不读。
pub const OLD_PROFILES_DIR: &str = "profiles";

/// 从原来的地方导入（读旧的）：她的权限、旧游戏配置里的两个开关、旧的同意过的网站；再装上认得的游戏（[`Table::with_games`]）。
pub fn import(
    companion: &Policy,
    games: &[KnownGame],
    old_sites: &Path,
    old_profiles: &Path,
) -> ScopedTable {
    Table::with_companion(companion.clone())
        .with_sites(read_old_sites(old_sites))
        .import_games(&read_old_profiles(old_profiles))
        .into_table()
        .with_games(games)
}

/// 旧游戏配置目录里每个 `*.json` 的两个旧字段（读不懂的跳过；按文件名排）。
pub fn read_old_profiles(dir: &Path) -> Vec<(String, super::GameRules)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
        .filter_map(|v| super::GameRules::from_old_profile(&v))
        .collect()
}

fn read_old_sites(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| {
            v.get("sites").and_then(Value::as_array).map(|sites| {
                sites
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// 她的权限现在存在哪：这个目录的 config.json 的 `agent.permissions`（只读，不像 `settings::load` 那样没有就生成配置）。
fn read_old_companion(dir: &Path) -> Policy {
    std::fs::read_to_string(dir.join("config.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.get("agent")?.get("permissions").cloned())
        .and_then(|p| serde_json::from_value(p).ok())
        .unwrap_or_default()
}

/// 读这个目录的新表（按游戏的规则是上次写进去的）；没有或读不懂就从旧的位置导入（`companion` 是她这一刻的权限，没给就读
/// config.json），写成新表。读不懂的旧表先改名成 `permissions.json.bad`（已经有了就 `.bad.1`、`.bad.2`……），不覆盖。
pub fn load_in(dir: &Path, companion: Option<&Policy>, games: &[KnownGame]) -> ScopedTable {
    let mut written = WRITTEN.lock().unwrap();
    ScopedTable(read_or_import(&mut written, dir, companion, games))
}

fn read_or_import(
    written: &mut BTreeMap<PathBuf, Table>,
    dir: &Path,
    companion: Option<&Policy>,
    games: &[KnownGame],
) -> Table {
    let path = path_in(dir);
    if let Ok(text) = std::fs::read_to_string(&path) {
        match serde_json::from_str::<Table>(&text) {
            Ok(table) => {
                written.insert(dir.to_path_buf(), table.clone());
                return table;
            }
            Err(e) => set_aside(&path, &e.to_string()),
        }
    }
    let companion = companion
        .cloned()
        .unwrap_or_else(|| read_old_companion(dir));
    let table = import(
        &companion,
        games,
        &dir.join(OLD_SITES_FILE),
        &dir.join(OLD_PROFILES_DIR),
    )
    .into_table();
    // 文件没了或刚改了名：不管上次写过什么，都写一份
    written.remove(dir);
    write(written, dir, &table);
    table
}

/// 读不懂的新表留一份（改名成 `.bad`，已经有了就加序号），再从旧的位置重新导入。
fn set_aside(path: &Path, why: &str) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or(FILE);
    let target = (0..)
        .map(|n| match n {
            0 => path.with_file_name(format!("{name}.bad")),
            n => path.with_file_name(format!("{name}.bad.{n}")),
        })
        .find(|p| !p.exists())
        .expect("总有一个没用过的名字");
    match std::fs::rename(path, &target) {
        Ok(()) => crate::log::log(&format!(
            "permissions: 权限表读不懂（{why}），留在 {}，从原来的地方重新导入",
            target.display()
        )),
        Err(e) => crate::log::log(&format!(
            "permissions: 权限表读不懂（{why}），也没能改名留下（{e}），从原来的地方重新导入"
        )),
    }
}

/// 写进新表（先写临时文件再改名），和上次写的一样就不写。写不进去只记日志：判断照内存里的走。
fn write(written: &mut BTreeMap<PathBuf, Table>, dir: &Path, table: &Table) {
    if written.get(dir) == Some(table) {
        return;
    }
    let path = path_in(dir);
    let result = (|| -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(table).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    })();
    match result {
        Ok(()) => {
            written.insert(dir.to_path_buf(), table.clone());
        }
        Err(e) => crate::log::log(&format!(
            "permissions: 写不进权限表 {}：{e}",
            path.display()
        )),
    }
}

/// 在这个目录的表上改一下（读、改、写在同一把锁里，不会把同时同意的网站冲掉），再装上这一刻游戏配置的规则。
/// `companion`：新表还没有时导入用的她的权限（没给就读 config.json）。
fn update_in(
    dir: &Path,
    companion: Option<&Policy>,
    games: &[KnownGame],
    change: impl FnOnce(&mut Table),
) -> ScopedTable {
    let mut written = WRITTEN.lock().unwrap();
    let mut table = match written.get(dir) {
        Some(table) => table.clone(),
        None => read_or_import(&mut written, dir, companion, games),
    };
    change(&mut table);
    let mut scoped = table.with_games(games);
    write(&mut written, dir, &scoped);
    // 只在这次运行里有效的完全信任叠在上面（不写盘）
    if let Some(session) = SESSION_TRUST.lock().unwrap().get(dir) {
        for (connection, row) in session {
            scoped
                .table_mut()
                .external_agents
                .insert(connection.clone(), row.clone());
        }
    }
    scoped
}

/// 这个目录的表：新表（第一次从旧的导入），她那一行照 config.json 刷新（页面改的就是它），变了写回新表。
pub fn current_in(dir: &Path, companion: &Policy, games: &[KnownGame]) -> ScopedTable {
    update_in(dir, Some(companion), games, |table| {
        table.companion = companion.clone();
    })
}

/// 带范围规则的表：`companion` 是她这一刻的权限（设置里的），`games` 是这一刻认得的游戏。
pub fn current(companion: &Policy, games: &[KnownGame]) -> ScopedTable {
    current_in(&crate::settings::kotone_dir(), companion, games)
}

/// 照存着的她那一行（设置保存时刷新，[`sync_companion`]）和这一刻的游戏配置（地基自己的检查：真按之前、浏览器第一次打开
/// 某个网站）。
pub fn table() -> ScopedTable {
    let games = crate::known_games::games_or_library();
    update_in(&crate::settings::kotone_dir(), None, &games, |_| {})
}

/// 她的权限在设置里改了（「设置 → 权限」页改的就是它）：写回新表里的副本。
pub fn sync_companion(companion: &Policy) {
    current(companion, &crate::known_games::games_or_library());
}

/// 玩家在「设置 → 权限」里改一个游戏的两个开关（只写新表，ADR 059 第 3 期）。
pub fn set_game(id: &str, name: &str, automation_input: bool, act: super::Rule) {
    set_game_in(
        &crate::settings::kotone_dir(),
        id,
        name,
        automation_input,
        act,
        &crate::known_games::games_or_library(),
    );
}

/// [`set_game`]，改这个目录的新表（测试用临时目录）。
pub fn set_game_in(
    dir: &Path,
    id: &str,
    name: &str,
    automation_input: bool,
    act: super::Rule,
    games: &[KnownGame],
) {
    update_in(dir, None, games, |table| {
        table.set_game(id, name, automation_input, act)
    });
}

/// 玩家在「设置 → 权限」里撤销一个同意过的网站。
pub fn revoke_site(site: &str) {
    update_in(
        &crate::settings::kotone_dir(),
        None,
        &crate::known_games::games_or_library(),
        |table| {
            table.revoke_site(site);
        },
    );
}

/// 玩家在页面上把一条外部 Agent 的连接设成（或取消）完全信任，只在这次运行里有效（凭证是进程随机生成的连接：进程没了它就不会
/// 再来，不写盘）。取消时也从存着的表里去掉。
pub fn set_session_trust(connection: &str, agent: &str, trusted: bool) {
    set_session_trust_in(&crate::settings::kotone_dir(), connection, agent, trusted);
}

/// [`set_session_trust`]，记在这个目录的会话信任里（测试用临时目录）。
pub fn set_session_trust_in(dir: &Path, connection: &str, agent: &str, trusted: bool) {
    let mut all = SESSION_TRUST.lock().unwrap();
    let session = all.entry(dir.to_path_buf()).or_default();
    if trusted {
        session.insert(
            connection.to_string(),
            super::ExternalAgentRow {
                name: agent.to_string(),
                full_trust: true,
            },
        );
    } else {
        session.remove(connection);
    }
}

/// 玩家在页面上把一条外部 Agent 的连接设成（或取消）完全信任，写进权限表（ADR 059 第 2 期）：凭证是客户端记着、下次还会用的
/// 连接（`KOTONE_AGENT_CONNECTION`）。只有界面的命令调它，工具服务、`settings.update` 都碰不到（它不在设置里）。
pub fn set_external_trust(connection: &str, agent: &str, trusted: bool) {
    set_external_trust_in(
        &crate::settings::kotone_dir(),
        connection,
        agent,
        trusted,
        &crate::known_games::games_or_library(),
    );
}

/// [`set_external_trust`]，记在这个目录的新表里（测试用临时目录）。
pub fn set_external_trust_in(
    dir: &Path,
    connection: &str,
    agent: &str,
    trusted: bool,
    games: &[KnownGame],
) {
    update_in(dir, None, games, |table| {
        if trusted {
            table.external_agents.insert(
                connection.to_string(),
                super::ExternalAgentRow {
                    name: agent.to_string(),
                    full_trust: true,
                },
            );
        } else {
            table.external_agents.remove(connection);
        }
    });
}

/// 宿主刷新插件时登记一个插件那一行（ADR 067）：名字、是不是 Kotone 自己带的、清单里声明的工具。玩家改的（点没点过“好”、
/// 第二档、上限、确认过的工具、接管入口方法）不动；和上次一样就不写。
pub fn note_plugin(id: &str, name: &str, builtin: bool, declared_tools: Vec<String>) {
    note_plugin_in(
        &crate::settings::kotone_dir(),
        id,
        name,
        builtin,
        declared_tools,
        &crate::known_games::games_or_library(),
    );
}

/// [`note_plugin`]，记在这个目录的新表里（测试用临时目录）。
pub fn note_plugin_in(
    dir: &Path,
    id: &str,
    name: &str,
    builtin: bool,
    declared_tools: Vec<String>,
    games: &[KnownGame],
) {
    update_in(dir, None, games, |table| {
        let row = table.plugin_automations.entry(id.to_string()).or_default();
        row.name = name.to_string();
        row.builtin = builtin;
        row.declared_tools = declared_tools;
    });
}

/// 卸载第三方插件时去掉它那一行（点过的“好”、第二档、上限、确认过的工具、接管入口方法一起去掉）：同名再装回来要重新点“好”。
pub fn forget_plugin(id: &str) {
    forget_plugin_in(
        &crate::settings::kotone_dir(),
        id,
        &crate::known_games::games_or_library(),
    );
}

/// [`forget_plugin`]，改这个目录的新表（测试用临时目录）。
pub fn forget_plugin_in(dir: &Path, id: &str, games: &[KnownGame]) {
    update_in(dir, None, games, |table| {
        table.plugin_automations.remove(id);
    });
}

/// 玩家在插件的弹窗或「设置 → 权限」里改插件带的自动化那一行（ADR 067）。只有界面的命令调它：它不在设置里，`settings.update`
/// 碰不到（ADR 059“这张权限表本身谁都改不了”）。**先在副本上改**，改成了才写（不会只写一半）；表里没有这个插件（宿主没登记过）
/// 直接报错，不建这一行。返回改完的那一行。
pub fn set_plugin_automations(
    id: &str,
    change: impl FnOnce(&mut super::PluginAutomations) -> Result<(), String>,
) -> Result<super::PluginAutomations, String> {
    set_plugin_automations_in(
        &crate::settings::kotone_dir(),
        id,
        change,
        &crate::known_games::games_or_library(),
    )
}

/// [`set_plugin_automations`]，改这个目录的新表（测试用临时目录）。
pub fn set_plugin_automations_in(
    dir: &Path,
    id: &str,
    change: impl FnOnce(&mut super::PluginAutomations) -> Result<(), String>,
    games: &[KnownGame],
) -> Result<super::PluginAutomations, String> {
    let mut result = Err(format!("没有插件 {id}"));
    update_in(dir, None, games, |table| {
        let Some(row) = table.plugin_automations.get(id) else {
            return;
        };
        let mut copy = row.clone();
        result = change(&mut copy).map(|()| copy.clone());
        if result.is_ok() {
            table.plugin_automations.insert(id.to_string(), copy);
        }
    });
    result
}

/// 同意一个网站（玩家自己打开的、她问过玩家同意的）：只记在新表里。
pub fn approve_site(site: &str) {
    approve_site_in(
        &crate::settings::kotone_dir(),
        site,
        &crate::known_games::games_or_library(),
    );
}

/// [`approve_site`]，记在这个目录的新表里（测试用临时目录）。
pub fn approve_site_in(dir: &Path, site: &str, games: &[KnownGame]) {
    update_in(dir, None, games, |table| table.approve_site(site));
}
