//! 自动化库的升级迁移：退役旧内置项、改写事件名、只读扫描与收编升级产物。

use crate::schedule::{MAX_NAME_CHARS, MAX_SOURCE_CHARS};

use super::analyze::tools_called;
use super::types::{
    is_automation_tool, Adopted, Automation, EventRenames, Migration, Retire, Retired, Scanned,
    MAX_AUTOMATIONS, MAX_DESCRIPTION_CHARS,
};
use super::AutomationLibrary;

impl AutomationLibrary {
    /// 以前装进玩家库里的本体 / 内置插件自带的自动化（存盘文件的 `builtin` 里记着的那几个 id，ADR 067 第 5 期：本体不再内置任何
    /// 自动化）一条一条交给 `decide` 定怎么办（[`Retire`]；规矩在 [`crate::upgrade::retire_builtin`]，ADR 072 搬迁表那一行），
    /// 玩家删过的（库里已经没有这一条）也问一次（`None`）。全部改完一起存盘，并清掉 `builtin` 那一列（[`Retire::Later`] 的留着，下次
    /// 启动再问；全是 `Later` 时什么都不写，返回 None）：**只做一次**，再调什么都不做
    /// （返回 None）。返回每一条（id，原来的样子，怎么办的）。只有存盘失败才是 Err（那就一条都没改，下次启动再来）。
    pub fn retire_builtins(
        &self,
        decide: &dyn Fn(&str, Option<&Automation>) -> Retire,
    ) -> Result<Option<Vec<Retired>>, String> {
        let mut state = self.state.lock().unwrap();
        if state.builtin.is_empty() {
            return Ok(None);
        }
        let mut next = state.clone();
        let mut done = Vec::new();
        for id in std::mem::take(&mut next.builtin) {
            let at = next.automations.iter().position(|a| a.id == id);
            let before = at.map(|i| next.automations[i].clone());
            let what = decide(&id, before.as_ref());
            match (&what, at) {
                (Retire::Later, _) => {
                    next.builtin.push(id);
                    continue;
                }
                (Retire::KeepBeside(kept, instance), at) => {
                    match at {
                        Some(i) => next.automations[i] = (**kept).clone(),
                        None => next.automations.push((**kept).clone()),
                    }
                    next.instances.retain(|x| {
                        !(x.plugin == instance.plugin && x.automation == instance.automation)
                    });
                    next.instances.push((**instance).clone());
                }
                (Retire::KeepAs(kept), Some(i)) => next.automations[i] = (**kept).clone(),
                (Retire::Drop, Some(i)) => {
                    next.automations.remove(i);
                }
                (Retire::Move(instance), at) => {
                    if let Some(i) = at {
                        next.automations.remove(i);
                    }
                    next.instances.retain(|x| {
                        !(x.plugin == instance.plugin && x.automation == instance.automation)
                    });
                    next.instances.push((**instance).clone());
                }
                _ => {}
            }
            done.push(Retired { id, before, what });
        }
        // 全都要等下次（插件这次没读到）：什么都没变，不写盘
        if done.is_empty() {
            return Ok(None);
        }
        self.persist(&next)?;
        *state = next;
        Ok(Some(done))
    }

    /// 升级时改写触发里改了名的事件（ADR 072；对照表由宿主给，本体不写插件的事件名——游戏中心的 `game.*` 换成游戏库的，ADR 069
    /// 第 4 期）。玩家库里每条自动化的事件触发（`on.event`）：写着 `renames` 里的旧名字的换成新名字，标 `renamedIn`（界面写“已按
    /// 新名字改写”）；写着 `gone` 认的（不会再发生、也没有一一对应的新名字）不改，列出来。插件带的自动化的实例不在玩家库里，不动。
    /// **只做一次**（做过记在存盘文件里，再调返回 None）；改过才存盘（只有存盘失败是 Err，那就一条都没改，下次启动再来）。
    /// 是 ADR 069 第 4 期那一次搬迁（[`Self::migrate`] 的 `kotone_core::upgrade::MIGRATION_069_4`）。
    pub fn rename_events(
        &self,
        renames: &[(&str, &str)],
        gone: &dyn Fn(&str) -> bool,
    ) -> Result<Option<EventRenames>, String> {
        self.migrate(&Migration {
            id: kotone_core::upgrade::MIGRATION_069_4,
            renames,
            gone,
            widened: &|_| false,
        })
    }

    /// 升级时的一次搬迁（ADR 072；`migration.id` 是 `kotone_core::upgrade::MIGRATION_*`）：玩家库里每条自动化的事件触发照
    /// [`Self::rename_events`] 的规矩改名、列出不会再发生的；还列出写着通配（例如 `interpreter.*`）、这一次起会多匹配到新事件的
    /// （`widened`，不改）；程序里调了这一次删掉的工具的（`kotone_core::upgrade::removed_in`）；069 那一次还列出读了
    /// `elapsedSeconds` 的。每一次各做一次（做过的标识记在存盘文件里），跑过前一次的库照样补后一次。
    pub fn migrate(&self, migration: &Migration) -> Result<Option<EventRenames>, String> {
        let id = migration.id;
        let first = id == kotone_core::upgrade::MIGRATION_069_4;
        let mut state = self.state.lock().unwrap();
        if state.migrations.iter().any(|m| m == id) {
            return Ok(None);
        }
        let mut next = state.clone();
        next.migrations.push(id.to_string());
        if first {
            next.events_renamed_in = Some(kotone_core::upgrade::RENAMED_IN.to_string());
        }
        let (renames, gone) = (migration.renames, migration.gone);
        let mut out = EventRenames::default();
        for automation in &mut next.automations {
            let source = automation.action.source();
            let removed: Vec<String> = tools_called(source)
                .unwrap_or_default()
                .into_iter()
                .filter(|t| kotone_core::upgrade::removed_in(t) == Some(id))
                .collect();
            if !removed.is_empty() {
                out.tools_gone.push((automation.name.clone(), removed));
            }
            if first && (source.contains("elapsedSeconds") || source.contains("elapsed_seconds")) {
                out.reads_elapsed.push(automation.name.clone());
            }
            let Some(crate::triggers::Trigger::Event(trigger)) = automation.on.as_mut() else {
                continue;
            };
            let mut renamed = Vec::new();
            let mut lost = Vec::new();
            let mut wider = Vec::new();
            for event in &mut trigger.event {
                if let Some((_, new)) = renames.iter().find(|(old, _)| old == event) {
                    renamed.push((event.clone(), new.to_string()));
                    *event = new.to_string();
                } else if gone(event) {
                    lost.push(event.clone());
                } else if (migration.widened)(event) {
                    wider.push(event.clone());
                }
            }
            if !wider.is_empty() {
                out.widened.push((automation.name.clone(), wider));
            }
            if !renamed.is_empty() {
                automation.renamed_in = Some(kotone_core::upgrade::RENAMED_IN.to_string());
                out.renamed.push((automation.name.clone(), renamed));
            }
            if !lost.is_empty() {
                out.gone.push((automation.name.clone(), lost));
            }
        }
        self.persist(&next)?;
        *state = next;
        Ok(Some(out))
    }

    /// 升级时只看不改的一次检查（ADR 072，第 4 步 10c；`id` 是 `kotone_core::upgrade::MIGRATION_*`，和 [`Self::migrate`] 记在同一张
    /// “做过了”的表里，只做一次）：玩家库里每条自动化的程序交给 `scan`，返回说了话的那几条（名字，`scan` 说的几项）。程序一个字
    /// 不改；插件带的自动化的实例不在玩家库里，不看。做过了返回 None；只有存盘失败是 Err（下次启动再来）。
    pub fn scan_once(
        &self,
        id: &str,
        scan: &dyn Fn(&str) -> Vec<String>,
    ) -> Result<Option<Scanned>, String> {
        let mut state = self.state.lock().unwrap();
        if state.migrations.iter().any(|m| m == id) {
            return Ok(None);
        }
        let mut next = state.clone();
        next.migrations.push(id.to_string());
        let found = next
            .automations
            .iter()
            .filter_map(|a| {
                let said = scan(a.action.source());
                (!said.is_empty()).then(|| (a.name.clone(), said))
            })
            .collect();
        self.persist(&next)?;
        *state = next;
        Ok(Some(found))
    }

    /// 升级时生成的玩家写的自动化（ADR 063 第 2 期：以前的“调一个工具”“打开一个页面”热键，`crate::upgrade::two_kinds_of_hotkeys`）
    /// 收进来——**只给升级用**。已经有这个 id 的不动（上一次搬到一半，算收了）。每一条照存的规矩查（名字、说明、程序的长度，
    /// 工具名要直接写、不能调自动化自己的工具，最多 [`MAX_AUTOMATIONS`] 个）：一条过不了只跳过那一条（交回 id 和原因），
    /// 其余照收。返回（收了的 id，跳过的 (id, 原因)）。只有存盘失败才是 Err（那就一条都没收）。
    pub fn adopt_upgraded(&self, automations: Vec<Automation>) -> Result<Adopted, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let mut adopted = Vec::new();
        let mut skipped = Vec::new();
        let mut added = false;
        for automation in automations {
            if next.automations.iter().any(|a| a.id == automation.id) {
                adopted.push(automation.id);
                continue;
            }
            let problem = if next.automations.len() >= MAX_AUTOMATIONS {
                Some(format!("最多保存 {MAX_AUTOMATIONS} 个自动化"))
            } else if automation.name.trim().is_empty()
                || automation.name.chars().count() > MAX_NAME_CHARS
            {
                Some(format!("名字要 1 到 {MAX_NAME_CHARS} 字"))
            } else if automation.description.chars().count() > MAX_DESCRIPTION_CHARS {
                Some(format!("说明最多 {MAX_DESCRIPTION_CHARS} 字"))
            } else {
                let chars = automation.action.source().trim().chars().count();
                if chars == 0 || chars > MAX_SOURCE_CHARS {
                    Some(format!("程序为空或超过 {MAX_SOURCE_CHARS} 字"))
                } else {
                    match tools_called(automation.action.source()) {
                        Err(why) => Some(why),
                        Ok(tools) => tools
                            .iter()
                            .find(|t| is_automation_tool(t))
                            .map(|tool| format!("程序里不能调自动化自己的工具（{tool}）")),
                    }
                }
            };
            if let Some(why) = problem {
                skipped.push((automation.id, why));
                continue;
            }
            adopted.push(automation.id.clone());
            next.automations.push(automation);
            added = true;
        }
        if added {
            self.persist(&next)?;
            *state = next;
        }
        Ok((adopted, skipped))
    }
}
