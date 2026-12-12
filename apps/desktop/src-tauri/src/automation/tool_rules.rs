//! 程序里调工具的权限与状态判定（ADR 046 D1–D3、D9）。

use std::collections::BTreeMap;

use kotone_agent::catalog::{Catalog, ToolEntry};
use kotone_agent::permissions::{program_callable, program_standing, Standing};
use kotone_core::catalog::Caller;
use kotone_core::settings::Settings;
use kotone_script::library::{self, Automation};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::grants;

/// 确认：工具 → 确认时它的副作用（[`Automation::confirmed`]）。
pub(super) type Confirmed = BTreeMap<String, Vec<String>>;

/// 程序里调的一个工具现在怎么样。界面上“会调用：…”那一行、安排时的检查、每次 `tool()` 用同一个判断（[`ToolRules`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ToolState {
    /// 能调。
    Ready,
    /// 要玩家在「自动化」页点“允许”（保存的自动化）：这个工具会做什么（权限的原因）。
    Confirm(String),
    /// 插件带的自动化（ADR 067 第 3 期）：要玩家在插件页或「设置 → 权限」里确认（原因里写着去哪）。
    PluginConfirm(String),
    /// 插件或它要的数据开关关着：说要打开哪个。
    Off(String),
    /// 调不了：不在程序能调的范围（D2）、权限里禁止、只读模式、找不到、临时程序遇到要确认的。
    Blocked(String),
}

impl ToolState {
    /// 给界面的 `state`。
    pub(super) fn word(&self) -> &'static str {
        match self {
            ToolState::Ready => "ready",
            ToolState::Confirm(_) | ToolState::PluginConfirm(_) => "confirm",
            ToolState::Off(_) => "off",
            ToolState::Blocked(_) => "blocked",
        }
    }

    /// 给界面的 `reason`（能调的是空的）。
    pub(super) fn reason(&self) -> &str {
        match self {
            ToolState::Ready => "",
            ToolState::Confirm(r)
            | ToolState::PluginConfirm(r)
            | ToolState::Off(r)
            | ToolState::Blocked(r) => r,
        }
    }

    /// 不运行 / 调不了时交给发起方的一句（带上是哪个工具）。
    pub(crate) fn refusal(&self, tool: &str) -> String {
        match self {
            ToolState::Ready => String::new(),
            ToolState::Confirm(reason) => {
                format!("要先在「自动化」页点“允许”，才能调用 {tool}（{reason}）")
            }
            ToolState::PluginConfirm(reason) => format!("{tool}：{reason}"),
            ToolState::Off(reason) | ToolState::Blocked(reason) if reason.contains(tool) => {
                reason.clone()
            }
            ToolState::Off(reason) | ToolState::Blocked(reason) => format!("{tool}：{reason}"),
        }
    }
}

/// 判断程序里调的工具用的那一刻的规则：玩家的权限（含整体模式）、插件和数据开关、能绑的工具目录（和热键同一份，
/// [`crate::foundation::hotkey_bind::catalog`]）。一次判断建一个（只读内存）。
pub(crate) struct ToolRules {
    pub(super) settings: Settings,
    catalog: Catalog,
    /// 插件带的自动化（ADR 067 第 3 期）：按那个插件的一行判（插件 id、这一刻的权限表），不借她那一行。None = 别的作者。
    plugin: Option<(String, kotone_core::permissions::Table)>,
    /// 来自已登记实例或真实运行者，不能从工具参数、程序文本或实例的显示名推断。
    instance_id: Option<String>,
}

impl ToolRules {
    pub(crate) fn of(settings: Settings) -> Self {
        let catalog = crate::foundation::hotkey_bind::catalog(&settings);
        Self::from_parts(settings, catalog)
    }

    /// 已经有设置和工具目录时（热键表一行一行算，`hotkeys::automation_state`）。
    pub(crate) fn from_parts(settings: Settings, catalog: Catalog) -> Self {
        Self {
            settings,
            catalog,
            plugin: None,
            instance_id: None,
        }
    }

    /// 这段程序是插件带的（调用方的作者是插件）：照这一刻存着的权限表里那个插件的一行判（[`Self::for_plugin`]）。别的照旧。
    pub(crate) fn for_caller(self, caller: &Caller) -> Self {
        if grants::plugin_of(caller).is_none() {
            return self;
        }
        self.for_caller_in(caller, &kotone_core::permissions::store::table())
    }

    pub(super) fn for_caller_in(
        self,
        caller: &Caller,
        table: &kotone_core::permissions::Table,
    ) -> Self {
        if let (Caller::Automation { id, .. }, Some(plugin)) = (caller, grants::plugin_of(caller)) {
            self.for_instance(plugin, id, table.clone())
        } else {
            self
        }
    }

    fn for_instance(self, plugin: &str, id: &str, table: kotone_core::permissions::Table) -> Self {
        let mut rules = self.for_plugin(plugin, table);
        rules.instance_id = Some(id.to_owned());
        rules
    }

    /// 这条自动化是插件带的（实例）：照那个插件的一行判（这一刻存着的表）。别的照旧。
    pub(crate) fn for_automation(self, automation: &Automation) -> Self {
        match &automation.instance {
            Some(instance) => self.for_instance(
                &instance.plugin,
                &automation.id,
                kotone_core::permissions::store::table().into_table(),
            ),
            None => self,
        }
    }

    /// 按插件带的自动化那一行判（`table` 是那一刻的权限表；测试直接给）。
    pub(crate) fn for_plugin(
        mut self,
        plugin: &str,
        table: kotone_core::permissions::Table,
    ) -> Self {
        self.plugin = Some((plugin.to_string(), table));
        self.instance_id = None;
        self
    }

    #[cfg(test)]
    pub(crate) fn for_plugin_table_for_test(&self) -> kotone_core::permissions::Table {
        self.plugin
            .as_ref()
            .map(|(_, t)| t.clone())
            .unwrap_or_default()
    }

    /// 能调的工具目录里的这一条（和程序里 `tool()` 同一份）。
    pub(crate) fn catalog_entry(&self, tool: &str) -> Option<&ToolEntry> {
        self.catalog.get(tool)
    }

    /// 工具的显示名（[`Self::title`]）。
    pub(crate) fn title_of(&self, tool: &str) -> String {
        self.title(tool)
    }

    /// [`Self::of`]，照给定的能力目录（测试：删掉目录里一条，程序里就找不到它）。
    #[cfg(test)]
    pub(crate) fn with_catalog(
        settings: Settings,
        capabilities: &kotone_core::catalog::CapabilityCatalog,
    ) -> Self {
        let catalog = crate::foundation::hotkey_bind::catalog_from(&settings, capabilities);
        Self::from_parts(settings, catalog)
    }

    pub(crate) fn now(app: &AppHandle) -> Self {
        Self::of(
            app.state::<crate::SharedState>()
                .settings
                .read()
                .unwrap()
                .clone(),
        )
    }

    /// 这个工具现在能不能调：能调交回它的条目，不能调交回为什么（[`ToolState`]，不会是 `Ready`）。
    /// `confirmed`：保存的自动化是 `Some(它的确认)`，临时程序是 None（只能调不用确认的，D3）。
    pub(crate) fn entry(
        &self,
        tool: &str,
        confirmed: Option<&Confirmed>,
    ) -> Result<&ToolEntry, ToolState> {
        let plugin = self
            .plugin
            .as_ref()
            .map(|(p, t)| (p.as_str(), t, self.instance_id.as_deref()));
        self.entry_as(tool, confirmed, plugin)
    }

    pub(super) fn program_view(
        &self,
        entry: &ToolEntry,
    ) -> Option<crate::plugins::host::builtin::ProgramView> {
        let (plugin, table) = self.plugin.as_ref()?;
        own_program_view(entry, plugin, table, self.instance_id.as_deref())
    }

    /// [`Self::entry`]，插件带的自动化照 `plugin`（插件 id、权限表）判。
    fn entry_as(
        &self,
        tool: &str,
        confirmed: Option<&Confirmed>,
        plugin: Option<(&str, &kotone_core::permissions::Table, Option<&str>)>,
    ) -> Result<&ToolEntry, ToolState> {
        let Some(entry) = self.catalog.get(tool) else {
            return Err(self.missing(tool));
        };
        if let Some((plugin, table, id)) = plugin {
            let projected = own_program_view(entry, plugin, table, id).is_some();
            return plugin_tool_state(plugin, table, entry, projected).map(|()| entry);
        }
        program_callable(entry).map_err(ToolState::Blocked)?;
        let policy = &self.settings.agent.permissions;
        let seen: Option<Vec<&str>> = confirmed
            .and_then(|map| map.get(tool))
            .map(|effects| effects.iter().map(String::as_str).collect());
        match program_standing(policy, entry, seen.as_deref(), confirmed.is_some()) {
            Standing::Run => Ok(entry),
            Standing::Confirm { reason } => Err(ToolState::Confirm(reason)),
            // 临时程序遇到要确认的：program_standing 已经说清楚了（先存起来让玩家允许）
            Standing::Refused { reason }
                if confirmed.is_none()
                    && matches!(
                        program_standing(policy, entry, None, true),
                        Standing::Confirm { .. }
                    ) =>
            {
                Err(ToolState::Blocked(reason))
            }
            Standing::Refused { reason } => Err(ToolState::Blocked(format!(
                "{reason}：去「设置 → 权限」里改"
            ))),
        }
    }

    /// 目录里没有：分清插件关着、数据开关关着、第三方插件没连上、根本没有（和热键同一套说法）。
    fn missing(&self, tool: &str) -> ToolState {
        // 删掉了、不会再回来的（`kotone_core::upgrade::REMOVED_TOOLS`，例如第 4 步 6c 的 `interpreter.show`）：说清楚没了、现在用
        // 什么（和热键同一句，`hotkey_bind::custom_state`）
        if let Some(note) = kotone_core::upgrade::removed_tool_note(tool) {
            return ToolState::Blocked(note);
        }
        let page_only = crate::plugins::plugins::owner(tool)
            .and_then(|p| p.tools().into_iter().find(|t| t.name == tool))
            .is_some_and(|spec| !spec.for_model());
        if page_only {
            return ToolState::Blocked(format!("{tool} 只给插件的页面用，程序里调不了"));
        }
        // 走插件桥的内置插件：清单 `visible_to` 里没有 automation 的
        if !crate::plugins::host::builtin::audiences()
            .sees(tool, kotone_plugin::manifest::Audience::Automation)
        {
            return ToolState::Blocked(format!("{tool} 不给自动化用，程序里调不了"));
        }
        if let Some(reason) = crate::foundation::hotkey_bind::sources_off(&self.settings, tool) {
            return ToolState::Off(reason);
        }
        match crate::foundation::hotkey_bind::owner_of(&self.settings, tool) {
            Some((name, false)) => ToolState::Off(format!(
                "「{name}」插件关着（在左侧栏的「插件」里可以打开）"
            )),
            Some((name, true)) => ToolState::Blocked(format!(
                "「{name}」现在没有 {tool} 这个工具（第三方插件还没连上，或者更新以后去掉了）"
            )),
            None => ToolState::Blocked(format!(
                "找不到工具 {tool}（插件没装或被删了，或者名字写错了）"
            )),
        }
    }

    pub(crate) fn state(&self, tool: &str, confirmed: Option<&Confirmed>) -> ToolState {
        self.entry(tool, confirmed)
            .map_or_else(|state| state, |_| ToolState::Ready)
    }

    /// 显示名：工具说明的第一句（和「设置 → 热键」的“加一个”同一个；插件关着时照插件登记的说明），没有就用名字。
    fn title(&self, tool: &str) -> String {
        let description = self
            .catalog
            .get(tool)
            .map(|e| e.description.clone())
            .or_else(|| {
                crate::plugins::plugins::owner(tool)
                    .and_then(|p| p.tools().into_iter().find(|t| t.name == tool))
                    .map(|t| t.description)
            })
            .unwrap_or_default();
        let title = crate::foundation::hotkey_bind::title_of(&description);
        if title.is_empty() {
            tool.to_string()
        } else {
            title
        }
    }

    /// 界面上“会调用：…”那一行（D9）：程序里每个工具（按出现的先后）现在怎么样。
    /// 插件带的自动化（实例）照那个插件的一行（ADR 067 第 3 期：要确认的去插件页或「设置 → 权限」）。
    pub(crate) fn lines(&self, automation: &Automation) -> Vec<ToolLine> {
        if let (None, Some(instance)) = (&self.plugin, &automation.instance) {
            let table = kotone_core::permissions::store::table().into_table();
            return library::tools_called(automation.action.source())
                .unwrap_or_default()
                .into_iter()
                .map(|name| ToolLine {
                    title: self.title(&name),
                    state: self
                        .entry_as(
                            &name,
                            Some(&automation.confirmed),
                            Some((&instance.plugin, &table, Some(&automation.id))),
                        )
                        .map_or_else(|state| state, |_| ToolState::Ready),
                    name,
                })
                .collect();
        }
        self.lines_of(automation.action.source(), &automation.confirmed)
            .unwrap_or_default()
    }

    /// 一段程序（保存的自动化的确认是 `confirmed`）里每个工具现在怎么样；工具名不是直接写的返回原因。
    pub(super) fn lines_of(
        &self,
        source: &str,
        confirmed: &Confirmed,
    ) -> Result<Vec<ToolLine>, String> {
        Ok(library::tools_called(source)?
            .into_iter()
            .map(|name| ToolLine {
                title: self.title(&name),
                state: self.state(&name, Some(confirmed)),
                name,
            })
            .collect())
    }

    /// 安排之前查一遍（D1、D3）：工具名要直接写（临时程序也是）；等你确认的、调不了的都不运行（免得只做一半：
    /// 话说了、歌没放），原因交给发起方。
    ///
    /// 特例（`uses` 软依赖）：插件自带的自动化若同时带有非语音输出（如 `chat()`），其清单 `uses` 里声明的可选依赖插件关着时
    /// （`ToolState::Off`），不在安排时整条拦住，推迟到真正调到那个工具时再由 `DesktopHost::tool` 拒绝（免得默认关着的
    /// 「开黑语音」挡住默认走 `chat` 模式的「我的发言同传」）。
    pub(crate) fn check(&self, source: &str, confirmed: Option<&Confirmed>) -> Result<(), String> {
        let problems: Vec<String> = library::tools_called(source)?
            .iter()
            .filter_map(|tool| {
                self.entry(tool, confirmed)
                    .err()
                    .filter(|state| !self.is_optional_deferred_tool(source, tool, state))
                    .map(|state| state.refusal(tool))
            })
            .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("；"))
        }
    }

    fn is_optional_deferred_tool(&self, source: &str, tool: &str, state: &ToolState) -> bool {
        let ToolState::Off(_) = state else {
            return false;
        };
        let Some((plugin_id, _)) = &self.plugin else {
            return false;
        };
        let Some(dep) = tool.split('.').next().filter(|p| *p != tool) else {
            return false;
        };
        if library::outputs_used(source).is_empty() {
            return false;
        }
        plugin_uses(plugin_id).iter().any(|u| u == dep)
    }

    /// 玩家点“允许”时记下的（D3）：程序里现在要确认的工具 → 它这时的副作用。不用确认的、调不了的不记。
    pub(crate) fn to_confirm(&self, source: &str) -> Confirmed {
        let policy = &self.settings.agent.permissions;
        library::tools_called(source)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|tool| {
                let entry = self.catalog.get(&tool)?;
                matches!(
                    program_standing(policy, entry, None, true),
                    Standing::Confirm { .. }
                )
                .then(|| (tool, entry.side_effects.clone()))
            })
            .collect()
    }
}

fn plugin_uses(plugin: &str) -> Vec<String> {
    if let Some(manifest) = crate::plugins::host::host().and_then(|h| h.manifest(plugin)) {
        return manifest.uses;
    }
    if let Some(builtin) = crate::plugins::host::builtin::find(plugin) {
        if let Ok(manifest) = kotone_plugin::Manifest::from_toml(builtin.manifest) {
            return manifest.uses;
        }
    }
    Vec::new()
}

/// 只接受内置实例读取同一插件的工具。调用者、工具和投影函数三者都必须匹配。
fn own_program_view(
    entry: &ToolEntry,
    plugin: &str,
    table: &kotone_core::permissions::Table,
    automation: Option<&str>,
) -> Option<crate::plugins::host::builtin::ProgramView> {
    let kotone_agent::catalog::Source::Plugin { plugin: owner } = &entry.source else {
        return None;
    };
    if !entry.untrusted || owner != plugin || !table.plugin_automations.get(plugin)?.builtin {
        return None;
    }
    crate::plugins::host::builtin::program_view(plugin, automation?, &entry.name)
}

/// 插件带的自动化调这个工具（ADR 067 第 3 期）：照那个插件的一行——只读的、内置插件的直接调；第三方动本机 / 动游戏 / 对外的要玩家
/// 在插件页或「设置 → 权限」里确认过（确认记在那一行，副作用多了要重新确认）；没点过“好”的什么都调不了。
fn plugin_tool_state(
    plugin: &str,
    table: &kotone_core::permissions::Table,
    entry: &ToolEntry,
    projected: bool,
) -> Result<(), ToolState> {
    let caller = Caller::automation(
        format!("{plugin}.tool"),
        kotone_core::catalog::Author::Plugin {
            id: plugin.to_string(),
        },
    );
    let empty = Value::Object(Default::default());
    // program_standing 仍做完整的 program_callable 和权限检查；只把这次看到的结果按投影后的数据判断。
    // 目录条目本身始终保留 untrusted，调用失败也仍然拿不到原始错误文本。
    let mut request = kotone_agent::permissions::request(entry, &empty);
    if projected {
        request.untrusted = false;
    }
    let seen = table.plugin_confirmed(plugin, &entry.name);
    match table.program_standing(&caller, &request, seen.as_deref(), true) {
        Standing::Run => Ok(()),
        Standing::Confirm { reason } => Err(ToolState::PluginConfirm(reason)),
        Standing::Refused { reason } => Err(ToolState::Blocked(reason)),
    }
}

/// 程序里调的一个工具在界面上的一行（D9）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolLine {
    pub name: String,
    pub title: String,
    pub state: ToolState,
}

impl ToolLine {
    pub(super) fn json(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "state": self.state.word(),
            "reason": self.state.reason(),
        })
    }
}
