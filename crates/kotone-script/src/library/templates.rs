//! 新建自动化时选的模板（样子，ADR 045 D9 / ADR 067 第 5 期）。

use serde_json::{Map, Value};

use crate::triggers::EventTrigger;

use super::types::{ParamKind, ParamSpec};

/// 新建自动化时选的模板（界面上叫“样子”）。选了才生成一条玩家写的自动化，模板本身不装进库、不在列表里（ADR 067 第 5 期）。
/// 由测试保证能编译、只填缺省值就能跑；界面按 `id` 取文案。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub name: String,
    pub description: String,
    pub params: Vec<ParamSpec>,
    pub source: String,
    /// 带好的游戏事件触发（没有 = 不带，新建时玩家自己选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<EventTrigger>,
    /// 要哪个第三方插件（ADR 047 第 2 期）：Kotone 预设的 id（`zzz-onedragon`）。触发里的事件名以 `<它>.` 开头；
    /// 第三方插件的 id 是玩家起的，界面换成用着这份预设的那个插件的 id，没有这样的插件时不列这个模板。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

/// 绝区零一条龙的预设建议的插件 id（`kotone-plugin` 的 `presets/zzz-onedragon.json`，Kotone 带的适配清单）。
pub const ONEDRAGON_PRESET: &str = "zzz-onedragon";

/// “一条龙跑完放一行字”的程序（ADR 045：通知是函数，写了才有）。`args.to` 由事件填（事件 `data.to`：`success` / `failed`）。
/// 不把它说的原话拼进推送：别人的服务器给的字可能很长、带换行，推送最多 40 字，超了这一次就推不出去。
const ONEDRAGON_SOURCE: &str = r#"
-- 绝区零一条龙跑完 / 出错时放一行字（args.to 由事件自动填上：success 或 failed）
if args.to == "failed" then
  line("绝区零一条龙出错了，去看看")
else
  line("绝区零一条龙跑完了")
end
"#;

/// `templates/*.luau`：以前本体装进玩家库里的“X 秒之后提醒我”和七条按键连点类程序（ADR 067 第 5 期改成样子；按键连点类的名字、
/// 说明、参数、程序和以前装的一字不差，[`crate::upgrade`] 照它认“没碰过”）。编译进来，按这个先后列在“空白程序”后面。
const TEMPLATE_FILES: &[(&str, &str)] = &[
    (
        "remind-later",
        include_str!("../../templates/remind-later.luau"),
    ),
    (
        "key-repeat",
        include_str!("../../templates/key-repeat.luau"),
    ),
    (
        "auto-click",
        include_str!("../../templates/auto-click.luau"),
    ),
    ("hold-key", include_str!("../../templates/hold-key.luau")),
    (
        "key-sequence",
        include_str!("../../templates/key-sequence.luau"),
    ),
    (
        "chat-repeat",
        include_str!("../../templates/chat-repeat.luau"),
    ),
    (
        "text-then-key",
        include_str!("../../templates/text-then-key.luau"),
    ),
    (
        "color-then-key",
        include_str!("../../templates/color-then-key.luau"),
    ),
];

/// 样子文件开头的说明（`--[[kotone … ]]`，和插件自带的自动化同一种写法，[`crate::bundled::split`]）：参数照玩家库里的入参声明
/// （[`ParamSpec`]：按键、区域、颜色这些插件参数没有的类型样子要用）。
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateHeader {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    params: Vec<ParamSpec>,
}

/// 读一个样子文件（`stem` 是文件名）。写错了说为什么（测试抓）。
pub fn template_file(stem: &str, text: &str) -> Result<Template, String> {
    let (header, body) = crate::bundled::split(text)?;
    let header: toml::Value =
        toml::from_str(&header).map_err(|e| format!("样子 {stem} 的说明不是合法的 TOML：{e}"))?;
    let header: TemplateHeader = serde_json::to_value(header)
        .and_then(serde_json::from_value)
        .map_err(|e| format!("样子 {stem} 的说明写法不对：{e}"))?;
    if header.id != stem {
        return Err(format!("样子 {stem} 的 id 要和文件名同名"));
    }
    if body.trim().is_empty() {
        return Err(format!("样子 {stem} 说明后面没有程序"));
    }
    Ok(Template {
        id: header.id,
        name: header.name,
        description: header.description,
        params: header.params,
        source: body.trim().to_string() + "\n",
        on: None,
        preset: None,
    })
}

/// 模板：说一句、放一行字（以前叫“推送一条”，第 9b 期改名）、让她做、空白程序，`templates/*.luau` 里的提醒和按键连点类（[`TEMPLATE_FILES`]），和“一条龙跑完放一行字”
/// （要先加绝区零一条龙插件）。“说一句”用 `args.text`，不再支持 `{参数}` 写法；要用事件里的字，让她写或改程序。
pub fn templates() -> Vec<Template> {
    let text = |name: &str, label: &str, max_length: u32, default: &str| ParamSpec {
        name: name.into(),
        label: label.into(),
        description: String::new(),
        kind: ParamKind::Text { max_length },
        default: Some(Value::from(default)),
    };
    let template = |id: &str, name: &str, description: &str, params, source: &str| Template {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        params,
        source: source.trim().to_string() + "\n",
        on: None,
        preset: None,
    };
    vec![
        template(
            "say",
            "说一句",
            "她开口说一句话。想同时弹幕就写 say(args.text, { danmaku = true })。",
            vec![text("text", "说什么", 200, "该看小地图了")],
            "say(args.text)",
        ),
        template(
            "push",
            "放一行字",
            "在 Kotone 聊天里记一条、悬浮窗显示一行；不出声，不调用 AI。最多 40 字。",
            vec![text("text", "显示什么", 40, "记得买真眼")],
            "line(args.text)",
        ),
        template(
            "ask",
            "让她做",
            "把一句话交给她，她看着办（查战绩、说话、调工具都行）。每次花一次 AI 调用；按游戏事件触发时每局最多 3 次。",
            vec![text(
                "request",
                "让她做什么",
                200,
                "看看现在的情况，用一句话告诉我该注意什么",
            )],
            "ask(args.request)",
        ),
        template(
            "blank",
            "空白程序",
            "自己写一段程序。要通知就写 say / danmaku / line，不写就安静；按键、连点这类可以先选对应的样子再改。",
            vec![],
            "-- 在这里写程序，例如：\n-- say(\"该买眼了\")",
        ),
    ]
    .into_iter()
    .chain(TEMPLATE_FILES.iter().map(|(stem, text)| {
        template_file(stem, text).unwrap_or_else(|e| panic!("templates/{stem}.luau：{e}"))
    }))
    .chain([Template {
        on: Some(EventTrigger {
                event: vec![
                    format!("{ONEDRAGON_PRESET}.run_finished"),
                    format!("{ONEDRAGON_PRESET}.run_failed"),
                ],
                game: Some("zzz".into()),
                matches: Map::new(),
                for_seconds: 0,
                mode: crate::triggers::RunMode::Single,
                once_per_match: false,
                cooldown_seconds: 0,
                enabled: true,
            }),
            preset: Some(ONEDRAGON_PRESET.into()),
            ..template(
                "onedragon-push",
                "一条龙跑完放一行字",
                "绝区零一条龙跑完或出错时，在 Kotone 聊天里记一行、悬浮窗显示一行；不出声，不调用 AI。要先加绝区零一条龙插件，并在它的「设置 → 事件」里打开“跑完了”“出错了”。",
                vec![text("to", "现在的状态（事件自动填）", 20, "success")],
                ONEDRAGON_SOURCE,
            )
        }])
    .collect()
}
