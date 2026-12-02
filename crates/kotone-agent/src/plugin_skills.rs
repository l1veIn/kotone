//! 插件带来的技能（锚点原则 5：插件的 `skills/<id>/SKILL.md` 到她那里）：和工作区里的技能一样，她的上下文里只有技能名和一句
//! 说明（`SKILL.md` 开头的 `name`、`description`），要用时 `skill.view` 读全文。
//!
//! 插件的技能不进工作区目录（不能改、不随玩家的技能备份），由外壳按“哪些插件开着”现给：外壳启动时登记一个 [`set_provider`]，
//! 这里每次要时问它（插件开了、关了下一段对话就跟着变）。工作区里有同名技能时以工作区的为准（玩家自己写的优先）。

use std::sync::OnceLock;

use crate::workspace::{parse_skill, SkillInfo};

/// 一个插件带来的技能。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSkill {
    /// 哪个插件的（插件 id）。
    pub plugin: String,
    /// `SKILL.md` 开头的名字和说明。
    pub info: SkillInfo,
    /// `SKILL.md` 全文。
    pub content: String,
}

impl PluginSkill {
    /// 读一份 `SKILL.md`：开头没有合法的 `name`、`description`，或名字不是技能名的样子（小写字母、数字、连字符）时没有。
    pub fn parse(plugin: &str, content: &str) -> Option<Self> {
        let info = parse_skill(content)?;
        (crate::workspace::valid_skill_name(&info.name) && !info.description.trim().is_empty())
            .then(|| Self {
                plugin: plugin.to_string(),
                info,
                content: content.to_string(),
            })
    }
}

type Provider = Box<dyn Fn() -> Vec<PluginSkill> + Send + Sync>;

static PROVIDER: OnceLock<Provider> = OnceLock::new();

/// 外壳登记“现在开着的插件带来的技能”（进程里登记一次；再登记不生效，回 false）。
pub fn set_provider(provider: impl Fn() -> Vec<PluginSkill> + Send + Sync + 'static) -> bool {
    PROVIDER.set(Box::new(provider)).is_ok()
}

/// 现在开着的插件带来的技能（外壳没登记时没有）。
pub fn current() -> Vec<PluginSkill> {
    PROVIDER.get().map(|p| p()).unwrap_or_default()
}
