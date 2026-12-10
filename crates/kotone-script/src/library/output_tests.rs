//! 能力目录里输出的 Lua 简写都是脚本引擎的白名单函数（[`super::PLAIN_FUNCTIONS`] / [`super::WINDOW_FUNCTIONS`]）。ADR 067 第 1 期
//! 自动化库搬进 `kotone-script`，这两条测试从 `kotone_core::catalog::output` 的测试跟着搬来（测试名和断言不变）。

use kotone_core::catalog::capability::Effect;
use kotone_core::catalog::output::{all, overlay, OVERLAY_CLEAR, OVERLAY_DRAW, OVERLAY_LIST};

/// 程序里的简写（`say`、`danmaku`、`card` / `line`、`chat`、`ask`、`ask_player`）都是脚本引擎的白名单函数，一个函数只简写
/// 一个输出；旧名字（`toast`、`push`）不在了。
#[test]
fn lua_shorthands_are_real_functions() {
    use crate::library::{PLAIN_FUNCTIONS, WINDOW_FUNCTIONS};
    let mut seen = std::collections::BTreeSet::new();
    for cap in all() {
        for function in &cap.lua {
            assert!(seen.insert(function.clone()), "{function} 简写了两个输出");
            assert!(
                PLAIN_FUNCTIONS.contains(&function.as_str())
                    || WINDOW_FUNCTIONS.contains(&function.as_str()),
                "{function}"
            );
        }
    }
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        [
            "ask",
            "ask_player",
            "card",
            "chat",
            "danmaku",
            "line",
            "say"
        ]
    );
    for (old, _) in kotone_core::upgrade::RENAMED_LUA_FUNCTIONS {
        assert!(!PLAIN_FUNCTIONS.contains(old) && !WINDOW_FUNCTIONS.contains(old));
    }
}

/// ADR 074 第 2 期：屏幕标注两条，动本机（第一档输出，和弹幕一样），四出口（伙伴、外部 Agent、插件桥标上；程序里 `draw` /
/// `clear`，`tool()` 调不了）；`overlay.media` 只留名字、不登记。
#[test]
fn overlay_draw_and_clear_are_on_all_four_exits() {
    let caps = overlay();
    let names: Vec<&str> = caps.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, [OVERLAY_DRAW, OVERLAY_CLEAR, OVERLAY_LIST]);
    for cap in &caps {
        let expected_effect = if cap.name == OVERLAY_LIST {
            Effect::Read
        } else {
            Effect::Local
        };
        assert_eq!(cap.effect, expected_effect, "{}", cap.name);
        assert!(cap.exits.companion, "{}", cap.name);
        assert!(cap.exits.external && cap.exits.plugin, "{}", cap.name);
        assert!(
            !cap.exits.automation,
            "{}：程序用 draw / clear / has_drawing，不经 tool()",
            cap.name
        );
        assert!(kotone_core::permissions::FIRST_TIER_OUTPUTS.contains(&cap.name.as_str()));
    }
    assert_eq!(caps[0].lua, ["draw"]);
    assert_eq!(caps[1].lua, ["clear"]);
    assert_eq!(caps[2].lua, ["has_drawing"]);
    use crate::library::PLAIN_FUNCTIONS;
    assert!(
        PLAIN_FUNCTIONS.contains(&"draw")
            && PLAIN_FUNCTIONS.contains(&"clear")
            && PLAIN_FUNCTIONS.contains(&"has_drawing")
    );
    assert_eq!(
        caps[0].input["properties"]["shapes"]["maxItems"],
        kotone_core::overlay::limits::TRUSTED_MAX_SHAPES
    );
    assert_eq!(
        caps[0].input["properties"]["ttl_ms"]["maximum"],
        kotone_core::overlay::limits::TRUSTED_MAX_TTL_MS
    );
    let mut all = all();
    all.extend(caps);
    let catalog = kotone_core::catalog::CapabilityCatalog::new(all).unwrap();
    assert!(
        catalog.get(kotone_core::overlay::MEDIA).is_none(),
        "overlay.media 只留名字"
    );
}
