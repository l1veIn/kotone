//! 当前会话（锚点地基表“当前会话”，ADR 061）：玩家在前台的那个会话（就是对话存储里的 `index.current`）。语音、打字、
//! 卡片都进它；输出用它的角色的声音和头像。
//!
//! 对话归伙伴（存储在伙伴那边），地基不引用伙伴：外壳启动时登记“现在是哪段会话、它的角色是谁”（[`init`]），地基的输出
//! 从这里取角色（声音），不从全局设置取。现在一段会话只属于一个角色（换角色就新开一段，`companion/roles.rs` 的 `switch`），
//! 所以“当前会话的角色”就是当前角色，行为和以前一样；以后一个会话一个角色时只改登记的那一份。

use tauri::{AppHandle, Manager};

/// 会话的角色：名字、头像（工作区里的图片文件名，空 = 没上传）、声音（`提供方/声音`，空 = 跟着全局的语音设置）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Role {
    pub id: String,
    pub name: String,
    pub avatar: String,
    pub voice: String,
}

/// 当前会话：哪一段（还没开口说第一句的新会话是 None）、它的角色。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    pub id: Option<String>,
    pub role: Role,
}

/// 外壳登记的“现在的会话”。
pub type Provider = fn(&AppHandle) -> Session;

/// 当前会话的登记（全进程一份）。
pub struct CurrentSession {
    provider: Provider,
}

/// 登记“现在的会话”（启动时）。
pub fn init(provider: Provider) -> CurrentSession {
    CurrentSession { provider }
}

/// 当前会话（还没登记时是空的：没有会话、角色的声音跟着全局）。
pub fn current(app: &AppHandle) -> Session {
    app.try_state::<CurrentSession>()
        .map(|s| (s.provider)(app))
        .unwrap_or_default()
}

/// 当前会话的角色。
pub fn role(app: &AppHandle) -> Role {
    current(app).role
}

#[cfg(test)]
mod tests {
    /// 地基的当前会话不碰伙伴（和 `foundation/output` 一样）：角色由外壳登记进来。
    #[test]
    fn the_session_does_not_reach_into_the_companion() {
        let text = include_str!("session.rs");
        for needle in [
            concat!("crate::", "companion"),
            concat!("super::super::", "companion"),
        ] {
            assert!(
                !text
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//"))
                    .any(|l| l.contains(needle)),
                "当前会话引用了伙伴（{needle}）"
            );
        }
    }
}
