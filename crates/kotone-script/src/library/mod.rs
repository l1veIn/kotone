//! 已保存的自动化（定义，ADR 013 §2）：名字、说明、入参声明、程序、创建者。存在
//! `~/.kotone/automations.json`。运行时先按声明校验入参（[`validate_args`]），再由调度器生成
//! 执行记录；执行记录保存源码快照，之后修改或删除定义不影响已安排的执行。
//!
//! 动作只有程序（ADR 045 D1）：说一句、弹幕、推送、交给她都是程序里的函数。旧写法（“播报”“让她做”）
//! 由私有类型读进来、转成等价的程序（[`AutomationLibrary::open`] 转完存盘；工具 `automation.save`
//! 收到的旧写法在解析 [`AutomationDraft`] 时就转好）。
//!
//! ADR 067 第 1 期从 `kotone-core` 搬来。第 5 期起本体不再内置任何自动化：以前装进玩家库里的那几条升级时由
//! [`AutomationLibrary::retire_builtins`] 处理一次（规矩在 [`crate::upgrade::retire_builtin`]），按键连点这类常用程序变成新建时选的
//! 样子（[`templates`]，`templates/*.luau`）。

mod analyze;
mod lexer;
mod migrations;
mod params;
mod templates;
mod types;

use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};

use serde_json::{Map, Value};

use kotone_core::catalog::EventCatalog;
use kotone_core::clock::now_ms;

use crate::bundled::{param_spec, Bundled, ForkedFrom, Instance, InstanceView, PluginBundle};
use crate::schedule::write_atomic;

pub use analyze::{
    is_tool_name, outputs_used, presses_keys, tools_called, trigger_hints, ProgramUses,
    INPUT_FUNCTIONS, PLAIN_FUNCTIONS, STATE_FUNCTION, WINDOW_FUNCTIONS,
};
pub(crate) use lexer::called_globals;
pub use lexer::{calls, rename_functions, rename_tools};
pub(crate) use params::snake;
pub use params::{delay_ms, event_args, instance_event_args, validate_args};
pub use templates::{template_file, templates, Template, ONEDRAGON_PRESET};
pub(crate) use types::lua_string;
pub use types::{
    is_automation_tool, is_image_id, Adopted, Automation, AutomationBody, AutomationDraft,
    CreatedBy, EventRenames, Migration, ParamKind, ParamSpec, ProgramBody, Retire, Retired,
    Scanned, Schedule, DELAY_PARAM, MAX_AUTOMATIONS, MAX_PARAMS,
};
use types::{StoredAutomation, STORE_VERSION};

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredAutomations {
    version: u32,
    next_id: u64,
    automations: Vec<Automation>,
    /// 0.2.0 以前装过的本体 / 内置插件自带的自动化（删了也记着）。ADR 067 第 5 期起不再装：升级时
    /// [`AutomationLibrary::retire_builtins`] 处理一次就清空，之后不再写。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    builtin: Vec<String>,
    /// 插件自带自动化的实例（ADR 067 第 2 期）：只记参数和开关，源码运行时从插件取。没有时不写（没装带自动化的插件的玩家，
    /// 文件和以前逐字节一样）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    instances: Vec<Instance>,
    /// 升级时改写过触发里改了名的事件（[`AutomationLibrary::rename_events`]，ADR 069 第 4 期 / ADR 072）：记的是哪个版本做的。
    /// 第 4 步 6c 起每一次搬迁各记一个标识（[`Self::migrations`]），这个照旧写（069 那一次做过），读的时候当作做过 069 那一次。
    /// 没做过时不写（文件和以前逐字节一样）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    events_renamed_in: Option<String>,
    /// 做过的升级搬迁（[`AutomationLibrary::migrate`]，`kotone_core::upgrade::MIGRATION_*`），各做一次。没做过时不写。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    migrations: Vec<String>,
}

/// 存盘文件（读）：自动化可能还是旧写法。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredAutomationsFile {
    version: u32,
    next_id: u64,
    automations: Vec<StoredAutomation>,
    #[serde(default)]
    builtin: Vec<String>,
    #[serde(default)]
    instances: Vec<Instance>,
    #[serde(default)]
    events_renamed_in: Option<String>,
    #[serde(default)]
    migrations: Vec<String>,
}

impl Default for StoredAutomations {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            next_id: 1,
            automations: vec![],
            builtin: vec![],
            instances: vec![],
            events_renamed_in: None,
            migrations: vec![],
        }
    }
}

/// 已保存自动化的存储（原子写入；每次修改整份落盘）。
pub struct AutomationLibrary {
    path: PathBuf,
    state: Mutex<StoredAutomations>,
    /// 宿主交来的、现在装着的插件带的自动化（[`AutomationLibrary::set_bundles`]；不存盘）。锁的先后：先 `state` 再它。
    bundles: Mutex<Vec<PluginBundle>>,
}

impl AutomationLibrary {
    /// 打开。旧写法（播报、让她做）在这里转成程序并存盘（ADR 045 D1）；`version` 还是 1（rc.13 认得
    /// `program`，读新文件不出错）。存盘失败只记日志：内存里已经转好，下次保存时一起写。
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let (stored, upgraded) = match std::fs::read(&path) {
            Ok(bytes) => {
                if bytes.len() > 8 * 1024 * 1024 {
                    return Err("自动化文件超过大小上限".into());
                }
                let file: StoredAutomationsFile = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("自动化文件无法读取，已保留原文件：{e}"))?;
                if file.version != STORE_VERSION {
                    return Err("自动化文件版本暂不支持，已保留原文件".into());
                }
                let mut upgraded = false;
                let automations = file
                    .automations
                    .into_iter()
                    .map(|stored| {
                        let (automation, changed) = stored.upgrade();
                        upgraded |= changed;
                        automation
                    })
                    .collect();
                let stored = StoredAutomations {
                    version: file.version,
                    next_id: file.next_id,
                    automations,
                    builtin: file.builtin,
                    instances: file.instances,
                    // 以前只记“改写过一次”：那就是 069 那一次（读成做过它，后面的照样补）
                    migrations: {
                        let mut done = file.migrations;
                        let done_069 = kotone_core::upgrade::MIGRATION_069_4;
                        if file.events_renamed_in.is_some() && !done.iter().any(|m| m == done_069) {
                            done.insert(0, done_069.to_string());
                        }
                        done
                    },
                    events_renamed_in: file.events_renamed_in,
                };
                (stored, upgraded)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (StoredAutomations::default(), false)
            }
            Err(e) => return Err(format!("读取自动化文件失败：{e}")),
        };
        let library = Self {
            path,
            state: Mutex::new(stored),
            bundles: Mutex::new(Vec::new()),
        };
        if upgraded {
            if let Err(e) = library.persist(&library.state.lock().unwrap()) {
                kotone_core::log::log(&format!("automation library: upgraded but not saved: {e}"));
            }
        }
        Ok(library)
    }

    /// 全部定义，按名字排序：玩家库里的普通自动化，加上现在装着的插件带的自动化的实例（[`Automation::instance`]，ADR 067
    /// 第 2 期；实例关着、插件关着、要等授权的，触发和定时的 `enabled` 是 false）。
    pub fn list(&self) -> Vec<Automation> {
        let state = self.state.lock().unwrap();
        let mut list = state.automations.clone();
        let bundles = self.bundles.lock().unwrap();
        list.extend(materialize_all(&state, &bundles));
        list.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        list
    }

    pub fn get(&self, id: &str) -> Option<Automation> {
        let state = self.state.lock().unwrap();
        if let Some(found) = state.automations.iter().find(|a| a.id == id) {
            return Some(found.clone());
        }
        let bundles = self.bundles.lock().unwrap();
        let (bundle, bundled) = find_bundled(&bundles, id)?;
        let instance = instance_in(&state, &bundle.plugin, &bundled.id)?;
        Some(materialize(bundle, bundled, instance))
    }

    /// 这个 id 是不是现在装着的插件带的自动化的实例。
    pub fn is_instance(&self, id: &str) -> bool {
        let state = self.state.lock().unwrap();
        !state.automations.iter().any(|a| a.id == id)
            && find_bundled(&self.bundles.lock().unwrap(), id).is_some()
    }

    /// 上一次交来的插件带的自动化（[`Self::set_bundles`]）：宿主这会儿不在时，外壳只换内置插件那部分、别的照这一份留着。
    pub fn bundles(&self) -> Vec<PluginBundle> {
        self.bundles.lock().unwrap().clone()
    }

    /// 宿主交来现在装着的插件带的自动化（ADR 067 第 2 期：启动时、插件装上 / 卸掉 / 开关 / 升级以后）。每条对上一个实例：没有的
    /// 新建（参数全是默认值，开不开照说明的 `default_enabled`）；有的按名字迁移参数（[`Instance::migrate`]：类型变了的重置并记一行
    /// 字）。没交来的插件的实例照留着（插件只是这会儿没装上，参数不丢；卸载时 [`AutomationLibrary::remove_plugin`] 才清掉），但
    /// 它们不出现在列表里、不跑。返回实例有没有变（变了已经存盘）。
    pub fn set_bundles(&self, bundles: Vec<PluginBundle>) -> Result<bool, String> {
        self.set_bundles_created(bundles)
            .map(|(changed, _)| changed)
    }

    /// 同 [`Self::set_bundles`]，另外交回这一次新建的实例 id（`<插件>.<自动化>`）：宿主给其中写了 `hotkey.default_key` 的绑默认键
    /// （ADR 070 第 2 期：只在第一次装上、实例新建时绑，玩家删了不再绑回来）。
    pub fn set_bundles_created(
        &self,
        bundles: Vec<PluginBundle>,
    ) -> Result<(bool, Vec<String>), String> {
        let mut created = Vec::new();
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let mut changed = false;
        for bundle in &bundles {
            for bundled in &bundle.automations {
                match next
                    .instances
                    .iter_mut()
                    .find(|i| i.plugin == bundle.plugin && i.automation == bundled.id)
                {
                    Some(instance) => changed |= instance.migrate(&bundle.version, bundled),
                    None => {
                        let instance = Instance::new(&bundle.plugin, &bundle.version, bundled);
                        created.push(instance.id());
                        next.instances.push(instance);
                        changed = true;
                    }
                }
            }
        }
        *self.bundles.lock().unwrap() = bundles;
        if changed {
            self.persist(&next)?;
            *state = next;
        }
        Ok((changed, created))
    }

    /// 开关一个实例、改它的参数（`params`：短名 → 值，null = 恢复默认；放不进的整份不改）。玩家在「自动化」页、插件页，伙伴经
    /// `automation.set_params`。返回改好的样子。
    pub fn set_instance(
        &self,
        id: &str,
        enabled: Option<bool>,
        params: Option<&Map<String, Value>>,
    ) -> Result<Automation, String> {
        let mut state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let (bundle, bundled) = instance_target(&state, &bundles, id)?;
        let mut next = state.clone();
        let at = match next
            .instances
            .iter()
            .position(|i| i.plugin == bundle.plugin && i.automation == bundled.id)
        {
            Some(at) => at,
            None => {
                next.instances
                    .push(Instance::new(&bundle.plugin, &bundle.version, bundled));
                next.instances.len() - 1
            }
        };
        let instance = &mut next.instances[at];
        if let Some(params) = params {
            instance.set_params(bundled, params)?;
        }
        if let Some(enabled) = enabled {
            instance.enabled = enabled;
        }
        let view = materialize(bundle, bundled, instance);
        self.persist(&next)?;
        *state = next;
        Ok(view)
    }

    /// 这个 id 是不是现在装着的插件带的自动化（能调参数、能开关）：不是的说为什么（和 [`Self::set_instance`] 一样的话）。
    pub fn check_instance(&self, id: &str) -> Result<(), String> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        instance_target(&state, &bundles, id).map(|_| ())
    }

    /// 配置目录里自动化的参数（ADR 073 第 3 期）：现在装着的插件带的每条自动化的每个参数一项
    /// （[`crate::bundled::config_entries`]）。插件装上 / 卸载 / 升级（[`Self::set_bundles`]、[`Self::remove_plugin`]）以后跟着变。
    pub fn config_entries(&self) -> Vec<kotone_core::config::registry::Entry> {
        crate::bundled::config_entries(&self.bundles.lock().unwrap())
    }

    /// 现在装着的插件带的每个实例改过的参数（实例 id → 短名 → 值；没改过的不在里面）：配置目录读“现在的值”用
    /// （`kotone_core::config::registry::PARAMS` 那一块）。
    pub fn changed_params(&self) -> Map<String, Value> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let mut out = Map::new();
        for bundle in bundles.iter() {
            for bundled in &bundle.automations {
                if let Some(instance) = instance_in(&state, &bundle.plugin, &bundled.id) {
                    if !instance.params.is_empty() {
                        out.insert(instance.id(), Value::Object(instance.params.clone()));
                    }
                }
            }
        }
        out
    }

    /// 现在装着的插件带的每条自动化开不开（实例 id → true/false；还没有实例的照说明的 `default_enabled`）：配置目录读开关
    /// “现在的值”用（收尾小修 11c，`kotone_core::config::registry::SWITCHES` 那一块）。
    pub fn switches(&self) -> Map<String, Value> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let mut out = Map::new();
        for bundle in bundles.iter() {
            for bundled in &bundle.automations {
                let enabled = instance_in(&state, &bundle.plugin, &bundled.id)
                    .map_or(bundled.default_enabled, |i| i.enabled);
                out.insert(
                    crate::bundled::instance_id(&bundle.plugin, &bundled.id),
                    Value::Bool(enabled),
                );
            }
        }
        out
    }

    /// 每个现在装着的插件带的每条自动化“在不在用”（插件 id → 文件名 → 开着；收尾小修 11f，插件桥的自带自动化开关通知）：
    /// 实例开着（还没有实例的照说明的 `default_enabled`，和 [`Self::switches`] 一样），**或者**玩家从它复制出来的普通自动化
    /// 还开着（触发或定时开着；两样都没有的——只靠热键、▶ 跑的——也算开着：拿不准就照旧采集）。没装着的插件不在里面。
    pub fn plugin_switches(&self) -> BTreeMap<String, BTreeMap<String, bool>> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let mut out: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
        for bundle in bundles.iter() {
            let own = out.entry(bundle.plugin.clone()).or_default();
            for bundled in &bundle.automations {
                let instance = instance_in(&state, &bundle.plugin, &bundled.id)
                    .map_or(bundled.default_enabled, |i| i.enabled);
                let copy = state.automations.iter().any(|a| {
                    a.forked_from
                        .as_ref()
                        .is_some_and(|f| f.plugin == bundle.plugin && f.automation == bundled.id)
                        && copy_in_use(a)
                });
                own.insert(bundled.id.clone(), instance || copy);
            }
        }
        out
    }

    /// 卸载插件（ADR 067 第 2 期）：它的实例全部去掉（不再跑；参数不留）。`drop_copies`：玩家选了“不留”时，连从它的实例复制出来的
    /// 普通自动化也删（默认留：它们已经是玩家自己的了）。返回删掉的复制品 id。
    pub fn remove_plugin(&self, plugin: &str, drop_copies: bool) -> Result<Vec<String>, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        next.instances.retain(|i| i.plugin != plugin);
        let mut dropped = Vec::new();
        if drop_copies {
            next.automations.retain(|a| {
                let copy = a.forked_from.as_ref().is_some_and(|f| f.plugin == plugin);
                if copy {
                    dropped.push(a.id.clone());
                }
                !copy
            });
        }
        self.bundles.lock().unwrap().retain(|b| b.plugin != plugin);
        if next.instances.len() != state.instances.len() || !dropped.is_empty() {
            self.persist(&next)?;
            *state = next;
        }
        Ok(dropped)
    }

    /// 从这个插件的实例复制出来的普通自动化（卸载时问玩家留不留）。
    pub fn copies_of(&self, plugin: &str) -> Vec<Automation> {
        self.state
            .lock()
            .unwrap()
            .automations
            .iter()
            .filter(|a| a.forked_from.as_ref().is_some_and(|f| f.plugin == plugin))
            .cloned()
            .collect()
    }

    /// 新建（`draft.id` 为空）或覆盖已有定义。覆盖时保留创建者与创建时间；程序变了，玩家对它调工具的确认清掉
    /// （ADR 046 D3：谁改的都算；只改名字、参数、触发不动它）。程序里的工具名要直接写、不能调自动化自己的工具。
    /// `events`：合并后的事件目录（宿主按插件开关算好），游戏事件触发按它校验。
    pub fn save(
        &self,
        draft: AutomationDraft,
        by: CreatedBy,
        events: &EventCatalog,
    ) -> Result<Automation, String> {
        let draft = draft.normalized(events)?;
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let now = now_ms();
        let id = draft.id.as_deref().filter(|id| !id.is_empty());
        // 插件带的自动化的实例（ADR 067 第 2 期）：一改源码就复制成一条普通自动化（作者是改的那一方），原来的实例关掉
        if let Some(id) = id.filter(|id| !next.automations.iter().any(|a| a.id == *id)) {
            let bundles = self.bundles.lock().unwrap();
            if let Some((bundle, bundled)) = find_bundled(&bundles, id) {
                if draft.action.source().trim() == bundled.body.trim() {
                    return Err(format!(
                        "「{}」是插件带的自动化：开关、调参数在「自动化」页或用 automation.set_params；改了程序才会复制成一条自己的自动化（不再跟着插件更新）",
                        bundled.name
                    ));
                }
                if next.automations.len() >= MAX_AUTOMATIONS {
                    return Err(format!("最多保存 {MAX_AUTOMATIONS} 个自动化，请先删除一些"));
                }
                let copy_id = format!("auto-{}", next.next_id);
                next.next_id = next.next_id.checked_add(1).ok_or("自动化编号超出范围")?;
                // 复制出来的触发、定时开不开照实例自己开没开（插件关着、要等权限这些“挡住”的状态不带过去）
                let was_enabled = instance_in(&next, &bundle.plugin, &bundled.id)
                    .map_or(bundled.default_enabled, |i| i.enabled);
                let copy = Automation {
                    id: copy_id,
                    name: draft.name,
                    description: draft.description,
                    params: draft.params,
                    action: draft.action,
                    created_by: by,
                    created_at_ms: now,
                    updated_at_ms: now,
                    schedule: draft.schedule.map(|mut schedule| {
                        schedule.enabled = was_enabled;
                        schedule
                    }),
                    on: draft.on.map(|mut on| {
                        on.set_enabled(was_enabled);
                        on
                    }),
                    confirmed: BTreeMap::new(),
                    renamed_in: None,
                    forked_from: Some(ForkedFrom {
                        plugin: bundle.plugin.clone(),
                        automation: bundled.id.clone(),
                        plugin_version: bundle.version.clone(),
                    }),
                    instance: None,
                };
                match next
                    .instances
                    .iter_mut()
                    .find(|i| i.plugin == bundle.plugin && i.automation == bundled.id)
                {
                    Some(instance) => instance.enabled = false,
                    None => {
                        let mut instance = Instance::new(&bundle.plugin, &bundle.version, bundled);
                        instance.enabled = false;
                        next.instances.push(instance);
                    }
                }
                next.automations.push(copy.clone());
                drop(bundles);
                self.persist(&next)?;
                *state = next;
                return Ok(copy);
            }
        }
        let saved = match id {
            Some(id) => {
                let existing = next
                    .automations
                    .iter_mut()
                    .find(|a| a.id == id)
                    .ok_or_else(|| format!("找不到自动化 {id}"))?;
                if existing.action.source().trim() != draft.action.source() {
                    existing.confirmed.clear();
                    existing.renamed_in = None;
                }
                existing.name = draft.name;
                existing.description = draft.description;
                existing.params = draft.params;
                existing.action = draft.action;
                existing.schedule = draft.schedule;
                existing.on = draft.on;
                existing.updated_at_ms = now;
                existing.clone()
            }
            None => {
                if next.automations.len() >= MAX_AUTOMATIONS {
                    return Err(format!("最多保存 {MAX_AUTOMATIONS} 个自动化，请先删除一些"));
                }
                let id = format!("auto-{}", next.next_id);
                next.next_id = next.next_id.checked_add(1).ok_or("自动化编号超出范围")?;
                let automation = Automation {
                    id,
                    name: draft.name,
                    description: draft.description,
                    params: draft.params,
                    action: draft.action,
                    created_by: by,
                    created_at_ms: now,
                    updated_at_ms: now,
                    schedule: draft.schedule,
                    on: draft.on,
                    confirmed: BTreeMap::new(),
                    renamed_in: None,
                    forked_from: None,
                    instance: None,
                };
                next.automations.push(automation.clone());
                automation
            }
        };
        self.persist(&next)?;
        *state = next;
        Ok(saved)
    }

    /// 玩家在「自动化」页点“允许”（编辑器里是“允许并保存”，ADR 046 D3）：记下这段程序可以调这些工具，`map` 是
    /// 工具 → 这时它的副作用（宿主先按权限算好哪些要确认）。**只给 Kotone 窗口的命令用**，工具服务里没有这条路。
    /// `source_seen` 是玩家看到的那份程序：和现在存的不一样（这期间被她、外部 Agent 或另一个窗口改了）就不认。
    /// 和以前的确认合在一起；程序里已经不调的工具去掉。不改 `updated_at_ms`（确认不是修改）。
    pub fn confirm(
        &self,
        id: &str,
        source_seen: &str,
        map: BTreeMap<String, Vec<String>>,
    ) -> Result<Automation, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let automation = next
            .automations
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or_else(|| format!("找不到自动化 {id}"))?;
        if automation.action.source().trim() != source_seen.trim() {
            return Err("这段程序刚被改过：刷新一下，看过现在的程序再允许".into());
        }
        let called = tools_called(automation.action.source())?;
        for (tool, mut effects) in map {
            if !called.contains(&tool) {
                return Err(format!("程序里没有调用 {tool}，不用允许"));
            }
            effects.sort();
            effects.dedup();
            automation.confirmed.insert(tool, effects);
        }
        automation.confirmed.retain(|tool, _| called.contains(tool));
        let confirmed = automation.clone();
        self.persist(&next)?;
        *state = next;
        Ok(confirmed)
    }

    /// 清掉以 `prefix` 开头的工具的确认（第三方插件的配置变了，确认的就不是现在这个服务器的工具了；照热键的
    /// `Settings::forget_confirmations`）。返回有没有清掉什么。
    pub fn forget_confirmations(&self, prefix: &str) -> Result<bool, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let mut changed = false;
        for automation in &mut next.automations {
            let before = automation.confirmed.len();
            automation
                .confirmed
                .retain(|tool, _| !tool.starts_with(prefix));
            changed |= automation.confirmed.len() != before;
        }
        if !changed {
            return Ok(false);
        }
        self.persist(&next)?;
        *state = next;
        Ok(true)
    }

    /// 删除；返回是否存在。已安排的执行保存了快照，不受影响。
    pub fn delete(&self, id: &str) -> Result<bool, String> {
        let mut state = self.state.lock().unwrap();
        if !state.automations.iter().any(|a| a.id == id) {
            return Ok(false);
        }
        let mut next = state.clone();
        next.automations.retain(|a| a.id != id);
        self.persist(&next)?;
        *state = next;
        Ok(true)
    }

    fn persist(&self, stored: &StoredAutomations) -> Result<(), String> {
        let bytes = serde_json::to_vec(stored).map_err(|e| e.to_string())?;
        write_atomic(&self.path, &bytes, "自动化")
    }
}

/// 复制出来的普通自动化还在不在用（[`AutomationLibrary::plugin_switches`]）：触发或定时有一个开着；两样都没有（只靠热键、▶）算在用。
fn copy_in_use(automation: &Automation) -> bool {
    match (&automation.on, &automation.schedule) {
        (None, None) => true,
        (on, schedule) => {
            on.as_ref().is_some_and(|t| t.enabled()) || schedule.as_ref().is_some_and(|s| s.enabled)
        }
    }
}

/// 实例 id 对上的那个插件和它的那条自动化（插件现在装着、那个文件读得进来）。
/// 能开关、调参数的实例（[`AutomationLibrary::set_instance`]、[`AutomationLibrary::check_instance`]）：普通自动化、没装上的插件的
/// 说为什么。
fn instance_target<'a>(
    state: &StoredAutomations,
    bundles: &'a [PluginBundle],
    id: &str,
) -> Result<(&'a PluginBundle, &'a Bundled), String> {
    if state.automations.iter().any(|a| a.id == id) {
        return Err(format!(
            "{id} 是普通自动化，不是插件带的：改它的参数用 automation.save"
        ));
    }
    find_bundled(bundles, id).ok_or_else(|| format!("找不到插件带的自动化 {id}（插件可能没装上）"))
}

fn find_bundled<'a>(
    bundles: &'a [PluginBundle],
    id: &str,
) -> Option<(&'a PluginBundle, &'a Bundled)> {
    let (plugin, automation) = crate::bundled::split_instance_id(id)?;
    let bundle = bundles.iter().find(|b| b.plugin == plugin)?;
    let bundled = bundle.automations.iter().find(|a| a.id == automation)?;
    Some((bundle, bundled))
}

fn instance_in<'a>(
    state: &'a StoredAutomations,
    plugin: &str,
    automation: &str,
) -> Option<&'a Instance> {
    state
        .instances
        .iter()
        .find(|i| i.plugin == plugin && i.automation == automation)
}

/// 现在装着的插件带的自动化，一条一个实例（和普通自动化同一个形状，[`materialize`]）。
fn materialize_all(state: &StoredAutomations, bundles: &[PluginBundle]) -> Vec<Automation> {
    let mut out = Vec::new();
    for bundle in bundles {
        for bundled in &bundle.automations {
            // 普通自动化里有同名的（不会：普通的 id 里没有点）就让给它
            let id = crate::bundled::instance_id(&bundle.plugin, &bundled.id);
            if state.automations.iter().any(|a| a.id == id) {
                continue;
            }
            if let Some(instance) = instance_in(state, &bundle.plugin, &bundled.id) {
                out.push(materialize(bundle, bundled, instance));
            }
        }
    }
    out
}

/// 一个实例照普通自动化的样子交出去：程序是插件文件里说明后面那段，参数的缺省值是这个实例现在的值（事件、定时、热键触发时程序
/// 拿到的就是它），触发和定时照说明，开不开看实例开没开、插件能不能跑（[`PluginBundle::blocked`]）。创建者记成玩家（这一期插件带的
/// 自动化在权限上和玩家写的一样借她那一行；运行时的调用方是插件，见桌面端的 `caller_of`；ADR 067 第 3 期按两档授权分开）。
fn materialize(bundle: &PluginBundle, bundled: &Bundled, instance: &Instance) -> Automation {
    let values = instance.values(bundled);
    let runs = instance.enabled && bundle.blocked.is_none();
    let mut changed: Vec<String> = instance.params.keys().cloned().collect();
    changed.sort();
    Automation {
        id: instance.id(),
        name: bundled.name.clone(),
        description: bundled.description.clone(),
        params: bundled
            .params
            .iter()
            .map(|f| param_spec(f, values.get(f.short())))
            .collect(),
        action: AutomationBody::Program(ProgramBody {
            source: bundled.body.clone(),
        }),
        created_by: CreatedBy::User,
        created_at_ms: 0,
        updated_at_ms: 0,
        schedule: bundled.schedule.as_ref().map(|cron| Schedule {
            cron: cron.clone(),
            enabled: runs,
            args: Map::new(),
        }),
        on: bundled.on.clone().map(|mut on| {
            on.set_enabled(runs);
            on
        }),
        confirmed: BTreeMap::new(),
        renamed_in: None,
        forked_from: None,
        instance: Some(InstanceView {
            plugin: bundle.plugin.clone(),
            plugin_name: bundle.name.clone(),
            automation: bundled.id.clone(),
            plugin_version: bundle.version.clone(),
            update: bundled.update.clone(),
            enabled: instance.enabled,
            blocked: bundle.blocked.clone(),
            fields: bundled.params.clone(),
            values,
            changed,
            notice: instance.notice.clone(),
            hotkey: bundled.hotkey.clone(),
            default_enabled: bundled.default_enabled,
            dependencies: bundled.dependencies.clone(),
            file: Some(bundled.file.clone()),
        }),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bundled_tests;
#[cfg(test)]
mod output_tests;
