//! 地基设置的说明表（`kotone.*` 的注册源，ADR 073 第 1 期从 `settings_guide.rs` 迁进配置目录）：给伙伴和外部 Agent 看的
//! “每个配置是什么、能填什么、在哪、怎么生效”。
//!
//! 设置是一个嵌套的 JSON 对象（camelCase，`config.json`）。这里按点分路径（如 `assistant.callMode`）列出玩家能改的项；
//! 不给 Agent 改、或要用专用工具改的项列在 [`INTERNAL`] 里。配置目录（[`super::registry`]）把这张表的每一行登记成一个
//! `kotone.<路径的 snake_case>` 键；地基各模块自己的项（例如说话队列 `kotone.output.speech.*`）由模块自己登记，不在这张表
//! 里（它们不在设置页上，`settings.describe` 也照以前不列）。
//!
//! 测试保证默认设置里的每个叶子路径要么在配置目录里、要么在 `INTERNAL` 里，新增设置忘了写说明会直接失败；有可选值的项，
//! 每个可选值都能被设置反序列化接受；`FIELDS` 与 `AGENT_SETTABLE` 均通过当前 0.2.0 配置目录契约测试校验。

use serde::Serialize;
use serde_json::Value;

pub use super::spec::Effect;

/// 一个设置项。`path` 以 `.*` 结尾表示一组同类的键（映射）。
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub path: &'static str,
    pub label: &'static str,
    /// 设置页里的位置。
    pub page: &'static str,
    pub description: &'static str,
    /// 可选值：(值, 含义)。空 = 不是枚举（见 description 里的范围）。
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub values: &'static [(&'static str, &'static str)],
    pub effect: Effect,
}

const fn f(
    path: &'static str,
    label: &'static str,
    page: &'static str,
    description: &'static str,
    values: &'static [(&'static str, &'static str)],
    effect: Effect,
) -> Field {
    Field {
        path,
        label,
        page,
        description,
        values,
        effect,
    }
}

impl Field {
    /// 这一行现在的说明：`plugins.*` 带上外壳交来的“现有插件”那一段（[`set_plugins`]），别的就是 [`Self::description`]。
    pub fn text(&self) -> &'static str {
        if self.path == PLUGINS {
            if let Some(guide) = *PLUGINS_GUIDE.read().unwrap_or_else(|p| p.into_inner()) {
                return guide;
            }
        }
        self.description
    }

    /// 这一行在配置目录里的样子（`kotone.*`）。种类按默认设置里这个路径的值推：开关、数、有可选值的文字是选一项、
    /// 文字；映射（`.*`）、数组、对象、缺省是 null 的是结构化的值（由设置自己的校验管）。默认值就是默认设置里的值。
    /// 这张表上的都在设置页上，算常用。
    pub fn entry(&self, defaults: &Value) -> super::registry::Entry {
        use super::spec::{FieldKind, FieldSpec};
        let default = self
            .path
            .trim_end_matches(".*")
            .split('.')
            .try_fold(defaults, |node, part| node.get(part))
            .cloned();
        let kind = match &default {
            _ if self.path.ends_with(".*") => FieldKind::Json,
            Some(Value::Bool(_)) => FieldKind::Boolean,
            Some(Value::Number(_)) => FieldKind::Number,
            Some(Value::String(_)) if !self.values.is_empty() => FieldKind::Enum,
            Some(Value::String(_)) => FieldKind::String,
            _ => FieldKind::Json,
        };
        let except = NOT_IN_KOTONE
            .iter()
            .find(|(path, _)| *path == self.path)
            .map_or(&[][..], |(_, fields)| *fields);
        // 不含哪几个成员是给伙伴看的（`ops::describe` 的 `agentNote`），不拼进玩家看得到的说明
        let description = self.text().to_string();
        let range = RANGES
            .iter()
            .find(|(path, _, _)| kind == FieldKind::Number && *path == self.path);
        let options = if kind == FieldKind::Enum {
            self.values.iter().map(|(v, _)| (*v).to_string()).collect()
        } else {
            Vec::new()
        };
        let tags: Vec<String> = TAGS
            .iter()
            .find(|(path, _)| *path == self.path)
            .map(|(_, list)| list.iter().map(|t| (*t).to_string()).collect())
            .unwrap_or_default();
        super::registry::Entry::settings(
            self.path,
            FieldSpec {
                key: super::registry::settings_key(self.path),
                kind,
                label: self.label.into(),
                description,
                options,
                default,
                required: false,
                min: range.map(|(_, min, _)| *min),
                max: range.map(|(_, _, max)| *max),
                show_if: None,
                group: None,
                common: true,
                tags,
                effect: self.effect,
            },
            Some(self.page),
        )
        .except(except)
    }
}

/// 整组映射里不归 `kotone.*` 管的字段（[`super::registry::Entry::except`]）：插件自己的设置（`plugins.<id>.settings`）可能有
/// 秘密（令牌、密钥），只归 `plugin.<id>.*`（ADR 073 第 3 期，那里有 `secret` 脱敏），不能从 `kotone.plugins.*` 整份读出去；
/// 它的格式版本（`settingsVersion`，宿主迁格式用）也跟着它走。`kotone.plugins.*` 只剩插件的开关这一类（开关、数据开关，以前的
/// 推送开关（只给升级读），加上“风险和许可”看过第几版）。
const NOT_IN_KOTONE: &[(&str, &[&str])] = &[("plugins.*", &["settings", "settingsVersion"])];

/// 说明表每一行在配置目录里的样子（[`Field::entry`]），给 [`super::registry::kotone`]。
pub fn entries() -> Vec<super::registry::Entry> {
    let defaults =
        serde_json::to_value(crate::settings::Settings::default()).unwrap_or(Value::Null);
    FIELDS.iter().map(|field| field.entry(&defaults)).collect()
}

/// 她的设置说明 `plugins.*` 的开头（“现有插件”那一段以前）。第 4 步 9e-2 起“现有插件”那一段照插件清单生成（[`set_plugins`]），
/// 不再写在这里。
macro_rules! plugins_intro {
    () => {
        "插件在左侧栏的“插件”里：每个插件一张卡片（一个独立的 App），卡片上有开关，点开是它自己的界面。按插件 id 一份：enabled（插件开关，true / false；没写按插件的默认）、sources.<开关 id>（插件里的数据开关，没写按默认）、settings（插件自己的设置）。插件在游戏里自己放的卡片、一行字、说的话都是它自带的自动化，在「自动化」页开关、调参数（用 automation.list 看有哪些）。"
    };
}

/// 她的设置说明 `plugins.*` 的结尾（“现有插件”那一段以后）。
macro_rules! plugins_outro {
    () => {
        "关掉插件或它的数据开关，它的页面、给你的工具、它的游戏事件都跟着没了；你的工具清单从下一段对话起变。"
    };
}

/// 她的设置说明 `plugins.*` 里“现有插件”那一段的一个插件（第 4 步 9e-2，ADR 068 收尾：以前逐个手写内置插件，漏了游戏库和
/// 语音输入）。外壳启动时照内置插件的清单交过来（[`set_plugins`]），`crates/` 不依赖插件。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginGuide {
    /// 插件 id（设置在 `plugins.<id>`）。
    pub id: String,
    /// 给玩家看的名字。
    pub name: String,
    /// 玩家没动过开关时开不开。
    pub enabled_by_default: bool,
    /// 清单里的一句话：这个插件能做什么。
    pub description: String,
    /// 数据开关（清单的 `[[sources]]`）。
    pub sources: Vec<SourceGuide>,
    /// 插件自己的设置的短名（清单的 `[settings]`，配置目录里是 `plugin.<id>.<短名>`）。
    pub settings: Vec<String>,
}

/// [`PluginGuide`] 里的一个数据开关。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceGuide {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled_by_default: bool,
    /// 有没有风险说明（原文在插件页的“风险和许可”里，不抄进来）。
    pub risky: bool,
}

/// 插件那一组设置的路径。
pub const PLUGINS: &str = "plugins.*";

/// 照插件清单生成的整段说明（[`set_plugins`] 存的；没交过时是 None，用说明表里不带“现有插件”的那一段）。
static PLUGINS_GUIDE: std::sync::RwLock<Option<&'static str>> = std::sync::RwLock::new(None);

/// 外壳交来内置插件（启动时一次）：之后 `plugins.*` 的说明（[`describe`]、配置目录 `kotone.plugins.*`）带上“现有插件”那一段。
pub fn set_plugins(plugins: &[PluginGuide]) {
    let text = plugins_description(plugins);
    let mut guide = PLUGINS_GUIDE.write().unwrap_or_else(|p| p.into_inner());
    if guide.is_some_and(|now| now == text) {
        return;
    }
    // 进程里只交一次（测试里各自交的也是同一份）：留着给 `&'static` 的说明表用
    *guide = Some(Box::leak(text.into_boxed_str()));
}

/// `plugins.*` 的整段说明：开头、“现有插件：”逐个插件、结尾。每个插件写成 `<id>（<名字>，默认开 / 关：<清单的一句话>；数据开关
/// sources.<id>“<名字>”：<说明>（默认开 / 关，有风险说明的写一句在哪看）；它的设置在 plugin.<id>.*（<短名>…））`——她照
/// `<id>（<名字>` 认插件、写 `plugins.<id>.enabled`。
pub fn plugins_description(plugins: &[PluginGuide]) -> String {
    let on = |yes: bool| if yes { "默认开" } else { "默认关" };
    let listed: Vec<String> = plugins
        .iter()
        .map(|p| {
            let mut parts = vec![p.description.trim().trim_end_matches('。').to_string()];
            if !p.sources.is_empty() {
                let sources: Vec<String> = p
                    .sources
                    .iter()
                    .map(|s| {
                        let mut text = format!("sources.{}“{}”", s.id, s.name);
                        let description = s.description.trim().trim_end_matches('。');
                        if !description.is_empty() {
                            text.push_str(&format!("：{description}"));
                        }
                        text.push_str(&format!("（{}", on(s.enabled_by_default)));
                        if s.risky {
                            text.push_str(
                                "；有风险说明，在插件页的“风险和许可”里，开不开由玩家决定",
                            );
                        }
                        text.push('）');
                        text
                    })
                    .collect();
                parts.push(format!("数据开关 {}", sources.join("，")));
            }
            if !p.settings.is_empty() {
                parts.push(format!(
                    "它的设置在 plugin.{}.*（{}）",
                    p.id,
                    p.settings.join("、")
                ));
            }
            format!(
                "{}（{}，{}：{}）",
                p.id,
                p.name,
                on(p.enabled_by_default),
                parts.join("；")
            )
        })
        .collect();
    if listed.is_empty() {
        return concat!(plugins_intro!(), plugins_outro!()).to_string();
    }
    format!(
        "{}现有插件：{}。{}",
        plugins_intro!(),
        listed.join("；"),
        plugins_outro!()
    )
}

use Effect::{Immediate as NOW, NextLaunch as NEXT, RestartApp as APP, RestartVoice as VOICE};

const NONE: &[(&str, &str)] = &[];
const EFFORTS: &[(&str, &str)] = &[
    ("", "服务商默认"),
    ("none", "不思考"),
    ("low", "低"),
    ("high", "高"),
    ("max", "最高"),
];
/// 游戏里（语音入口）的思考强度：空 = 不思考（ADR 029），其余同 [`EFFORTS`]。
const GAME_EFFORTS: &[(&str, &str)] = &[
    ("", "不思考（默认）"),
    ("none", "不思考"),
    ("low", "低"),
    ("high", "高"),
    ("max", "最高"),
];
const RECORD_SOUNDS: &[(&str, &str)] = &[
    ("rise", "上扬"),
    ("ding-up", "叮（升）"),
    ("chirp-up", "啁啾（升）"),
    ("fall", "下落"),
    ("knock", "敲击"),
    ("ding-down", "叮（降）"),
];
const CHAT_STREAM_FOLDS: &[(&str, &str)] = &[
    (
        "live",
        "实时收纳：连续的轻流水自动折叠，最底部仅露最新 2 条（默认）",
    ),
    (
        "after_turn",
        "稍后收纳：当前最底部的流水保持展开，出现新对话或大卡片后自动折叠之前的连续轻流水",
    ),
    ("expand", "全部展开：不自动折叠"),
    (
        "hide",
        "隐藏轻流水：主聊天流隐藏轻流水提醒，仅保留对话、大卡片与带操作按钮的卡片",
    ),
];
const BUBBLE_CARD_MODES: &[(&str, &str)] = &[
    ("full", "完整内容：小窗里正常渲染插件卡片的紧凑视图（默认）"),
    (
        "summary",
        "仅显示摘要：小窗里不放卡片内容，只显示一句摘要，最省内存",
    ),
];

pub const FIELDS: &[Field] = &[
    // ---- 听（语音识别）和热键；语音输入跟着 ADR 056 第 2 期删了，ADR 070 重写 ----
    f("vadSilenceMs", "停顿多久算说完", "设置 → 调参", "毫秒，自动结束收音的静音时长。常用 500–1500。", NONE, NOW),
    f("vad.threshold", "人声检测灵敏度", "设置 → 调参", "0–1，越大越不容易把噪声当人声。", NONE, NOW),
    f("vad.minSpeechMs", "最短语音", "设置 → 调参", "毫秒，短于它的声音不算说话。", NONE, NOW),
    f("vad.minSilenceMs", "最短静音", "设置 → 调参", "毫秒，人声检测内部的最短静音段。", NONE, NOW),
    f("audioDeviceId", "麦克风", "设置 → 声音", "设备 ID，用 audio.devices 查；空或 default = 系统默认。呼叫她、唤醒词共用这一个麦克风。", NONE, NOW),
    f("lowerSpeakerVolumeWhileListening", "录音时降低扬声器音量", "设置 → 声音", "默认关闭。开启后，下次按键录音或琴音开始倾听时暂时降低 Windows 默认播放设备的音量，采集结束后恢复。", NONE, NOW),
    f("sttEngine", "语音识别引擎", "设置 → 模型 → 语音识别", "引擎 ID，用 stt.engines 查。一般用 models.activate 同时选引擎和模型。", NONE, VOICE),
    f("activeModelId", "语音识别模型", "设置 → 模型 → 语音识别", "用 models.activate 选择（会同时校验模型已下载）。", NONE, VOICE),
    f("engineOptions.*", "引擎选项", "设置 → 模型", "各引擎的附加选项，如 sherpa-streaming 的 provider（cpu）。", NONE, VOICE),
    f("hotwordsScore", "热词加权", "设置 → 调参", "游戏配置里热词的识别加权，常用 1–5。", NONE, VOICE),
    f("automationStopHotkey", "停下热键", "设置 → 热键", "停下：立刻停止她正在做的事（操作游戏、后台的事）和所有自动化，按住的键一起松开。也可以按 Esc（她操作游戏时）、说“停下”或用托盘菜单「停下」。空 = 不用（托盘仍能停）。", NONE, NOW),
    f("hotkeys.holdMs", "自动里按住多久算按住说话", "设置 → 热键", "毫秒，150–1000，缺省 300。呼叫键选了“自动”时：按下松开短于它 = 点了一下（说一句就走，说完自动停）；按住超过它 = 按住说话（松开就交出去）。", NONE, NOW),
    f("hotkeyBackend", "热键实现方式", "设置 → 系统", "游戏里热键不灵时可以换。", &[("auto", "自动"), ("llhook", "低层键盘钩子"), ("register", "系统热键注册")], NOW),
    f("hotkeys.bindings", "热键表", "设置 → 热键", "全部热键存在这里：数组。玩家能绑的只有两种（0.2.0 起）：叫她（kotone.call）和运行一条自动化。命令的一条 {key, command}：kotone.call 呼叫、kotone.stop 停下（固定的系统键，能改键、不能删）；插件带的、按热键触发的自动化（默认没有键的要玩家绑）用 automation.list 查 id，绑法和别的自动化一样 {key, automation: \"<id>\", press: \"tap\" | \"hold\"}（按一下还是按住看它的说明）。玩家自己加的带 id（不写会补上）和可选的 label（名字）：快捷指令（叫她带一句话）{key, command: \"kotone.call\", say: \"帮我看看队友说了什么\", id, label}；运行一条已保存的自动化 {key, automation: \"自动化 id\", args: {…}, press: \"tap\" | \"hold\", id, label}（press 不写是按一下；hold 是按住：按下时开始跑，松开时程序里的 wait_release() 返回）。“调一个工具”“打开一个页面”不能再加了：要做的事先写成一条自动化（tool(\"名字\", 参数) / tool(\"ui.open\", {page = \"…\"})），再绑它；以前加的升级时已经变成了自动化。运行自动化照她的权限里 automation.run 的规则：允许的写进来就生效，设成每次问、禁止的按不了（热键上没法问）；自动化调的工具要问的，玩家在「自动化」页允许。同一个命令可以有几条（第一条是 assistant.hotkey、automationStopHotkey 这些字段的镜像；第二条起在「设置 → 热键」里行 id 是 <命令>~2）。每条可选 when：不写或 always = 一直管用；game = 认得的游戏窗口在最前面时才管用（不在游戏里时这个键原样给别的程序，鼠标侧键在桌面上照样是“后退”）；game:<游戏 id>（游戏库里的游戏 id）= 只在这个游戏里。呼叫键（kotone.call）的一条可选 mode：auto 自动（点一下 = 说一句就走，按住超过 hotkeys.holdMs = 按住说话）、hold 按住说话（按住说，松开交出去）、one-shot 说一句就走、dictation 录音笔、continuous 一直听（接通通话）；不写就用全局的 assistant.callMode。玩家说“把呼叫键改成侧键，按住说话”：加一条 {key: \"Mouse5\", command: \"kotone.call\", mode: \"hold\", when: \"game\"}（侧键只在游戏里管用，原来的 Ctrl+~ 留着），或者把第一条的 key 换成 Mouse5、写 mode 和 when；只说“按住说话”就改 assistant.callMode。整组替换；只改一个键时照旧写 assistant.hotkey、automationStopHotkey 这些字段也行，会改进表里（改的是第一条）。改成和别的热键、Esc、游戏配置的聊天键一样的键会被拒绝（已经冲突着、这次没动的不拦）。看全部热键和冲突用 hotkeys.status，改之前用 hotkeys.conflicts 查。", NONE, NOW),
    // ---- 声音 ----
    f("soundFeedback.record.enabled", "开始录音提示音", "设置 → 声音", "true（默认）：开始听玩家说一句话时（呼叫以后开始收音）放一声提示音，全屏游戏里没开悬浮窗也知道她在听；false = 不放。音量、声音见 soundFeedback.record.volume / soundFeedback.record.soundId。", NONE, NOW),
    f("soundFeedback.record.volume", "开始录音提示音音量", "设置 → 声音", "0–100。", NONE, NOW),
    f("soundFeedback.record.soundId", "开始录音提示音", "设置 → 声音", "开始听时放哪一声（内置音效的 id），缺省 rise（上扬）。", RECORD_SOUNDS, NOW),
    f("soundFeedback.send.enabled", "发送提示音", "设置 → 声音", "发到游戏聊天的话发出去时放的提示音（谁发的都算：语音输入、她、自动化、外部 Agent、一键喊话）：true（默认）= 放，false = 不放。音量、声音见 soundFeedback.send.volume / soundFeedback.send.soundId。", NONE, NOW),
    f("soundFeedback.send.volume", "发送提示音音量", "设置 → 声音", "0–100。", NONE, NOW),
    f("soundFeedback.send.soundId", "发送提示音", "设置 → 声音", "发送提示音放哪一声（内置音效的 id），缺省 fall（下落）。", RECORD_SOUNDS, NOW),
    // ---- 游戏陪玩（角色 / Agent）：呼叫 = 呼叫键、唤醒词、聊天页的呼叫按钮 ----
    f("assistant.hotkey", "呼叫键", "设置 → 热键", "呼叫键，新用户默认 Ctrl+Backquote（Ctrl + ~；单独的 ~ 是英雄联盟的“只攻击英雄”键，别设成它）：在游戏里按一下，她就在悬浮窗里听你说（怎么听看 assistant.callMode，新装是自动：点一下说完自动交给她，按住就是按住说话）。可以再加几个呼叫键、只在游戏里管用（鼠标侧键），见 hotkeys.bindings。空 = 不用。", NONE, NOW),
    f("assistant.connectionId", "API 连接", "聊天页 → 她用的模型", "她用哪条连接（连接 ID，用 connections.list 查）。", NONE, NOW),
    f("assistant.callMode", "呼叫以后怎么听", "琴音 → 唤醒", "按呼叫键、喊唤醒词、点聊天页的呼叫按钮、按快捷指令以后怎么听（第一个呼叫键的方式；别的呼叫键在 hotkeys.bindings 那一条写 mode）。新装是 auto，老配置没写过的是 one-shot。说一句就走、录音笔、自动、按住说话里她答完就安静，只有她这次最后一句是问句（以“？”结尾）才再听一会儿（assistant.followUpSeconds）。从这里改会去掉第一个呼叫键上的 mode。", &[("auto", "自动（新装的缺省）：点一下呼叫键 = 说一句就走；按住超过 hotkeys.holdMs 毫秒 = 按住说话，松开交给她；唤醒词、呼叫按钮、快捷指令照说一句就走"), ("hold", "按住说话：按住呼叫键说，松开交给她；唤醒词、呼叫按钮、快捷指令照说一句就走"), ("one-shot", "说一句就走：听你说一句，说完自动交给她；再按呼叫键可以提前结束"), ("dictation", "录音笔：按一下呼叫键开始听，再按一下结束、交给她；唤醒词、呼叫按钮、快捷指令照说一句就走"), ("call", "一直听：接通通话，一直在听，开口就是下一句；说“退下”、再按呼叫键或 assistant.callIdleSeconds 秒没人说话就挂断")], NOW),
    f("assistant.followUpSeconds", "她问了一句以后再听几秒", "琴音 → 唤醒", "秒，0–30，缺省 8。说一句就走和录音笔里，她这次最后一句以问号结尾时，答完再听这么久，你直接回答就行；0 = 问了也不再听。通话里一直在听，不看这一项。", NONE, NOW),
    f("assistant.callIdleSeconds", "通话多久没人说话挂断", "琴音 → 唤醒", "秒，0–600，缺省 30。只在 assistant.callMode 是 call（通话）时有用：通话里她一直在听，开口就是下一句，不用再按键或喊唤醒词；说“退下 / 安静 / 挂了 / 没事了 / 拜拜”、再按一次呼叫键、或这么久没人说话（她在说、在做、在等确认时不算）就挂断。0 = 不通话（旧的写法），按说一句就走。", NONE, NOW),
    f("assistant.echoCancellation", "开着音箱也能打断她（回声消除）", "琴音 → 唤醒", "true（缺省）时通话里消掉音箱放出来的声音（她的声音、游戏声），玩家直接开口就能打断她；false 时她说话时不听，要打断就按呼叫键。戴耳机开着也没坏处。", NONE, NOW),
    f("assistant.route", "呼叫交给谁", "琴音 → 唤醒", "呼叫（呼叫键、唤醒词、呼叫按钮）和快捷指令说的那一句交给谁：她自己（默认），或者原文转交玩家接进来的外部 Agent（要开着工具服务 toolService.enabled，没开时转交不了）。", &[("reminders", "她（内置的琴音）"), ("agent", "转交外部 Agent（需开启工具服务）")], NOW),
    f("output.defaultDelivery", "回答方式", "琴音 → 交互 → 声音与弹幕", "数组，元素 voice（语音）/ danmaku（弹幕），1–2 个不重复。", NONE, NOW),
    f("assistant.speechEngine", "本地语音合成", "琴音 → 交互 → 声音与弹幕", "assistant.ttsModelId 为空时使用。", &[("system", "Windows 系统语音"), ("kokoro", "Kokoro 本地中文语音（需下载）")], NOW),
    f("assistant.ttsModelId", "她的声音用哪家", "琴音 → 交互 → 声音与弹幕", "空 = 自动（默认）：跟着她用的模型走——她的 API 连接是 DeepSeek / MiniMax / 阿里云百炼、那家有 Key 时用那家的声音，否则用本地的 assistant.speechEngine。在线声音按字数计费，怎么计费见 speech.status。Key 不写在这里：DeepSeek、MiniMax、百炼的声音自动用同一家 API 连接的 Key，其余请玩家在声音与弹幕页填。声音、模型写 modelConfigs.<ID>.voice / model。一般用 models.activate {category: tts}。", &[("", "自动（默认）"), ("local", "本地（assistant.speechEngine）"), ("deepseek-tts", "DeepSeek（在线）"), ("minimax-tts", "MiniMax（在线）"), ("dashscope-tts", "阿里云百炼（在线）"), ("siliconflow-tts", "硅基流动（在线）"), ("volcano-tts", "火山引擎（在线）"), ("openai-compat-tts", "自定义（OpenAI 兼容接口，在线；地址、模型、声音名要自己填）")], NOW),
    f("assistant.voiceId", "系统语音音色", "琴音 → 交互 → 声音与弹幕", "Windows 系统语音的音色 ID；空 = 默认。", NONE, NOW),
    f("assistant.kokoroVoiceId", "Kokoro 音色", "琴音 → 交互 → 声音与弹幕", "如 kokoro:zf_001。", NONE, NOW),
    f("assistant.speechVolume", "语音音量", "琴音 → 交互 → 声音与弹幕", "0–100。", NONE, NOW),
    f("assistant.speechRate", "语速", "琴音 → 交互 → 声音与弹幕", "-10–10，0 为正常。", NONE, NOW),
    f("output.danmaku.speedPxPerSec", "弹幕速度", "琴音 → 交互 → 声音与弹幕", "像素/秒，40–600。", NONE, NOW),
    f("output.danmaku.fontSize", "弹幕字号", "琴音 → 交互 → 声音与弹幕", "16–72。", NONE, NOW),
    f("output.danmaku.topOffsetPx", "弹幕距顶部", "琴音 → 交互 → 声音与弹幕", "像素，0–2160。", NONE, NOW),
    f("output.danmaku.color", "弹幕颜色", "琴音 → 交互 → 声音与弹幕", "#RRGGBB。", NONE, NOW),
    f("output.danmaku.emote", "弹幕琴音表情", "琴音 → 交互 → 声音与弹幕", "弹幕前面带不带她的表情、带哪一个；none（默认）= 不带。", &[("none", "不显示"), ("hello", "打招呼"), ("cheering", "加油"), ("pointing", "指"), ("amazed", "惊讶")], NOW),
    f("assistant.companion.autoSend", "替你打字后直接发送", "琴音 → 唤醒 → 快捷指令", "false 时只把字打进聊天框，由你按回车。", NONE, NOW),
    f("assistant.companion.quickMessages", "快捷指令", "设置 → 热键", "旧写法（热键表 hotkeys.bindings 前 8 条“跟她说一句 / 运行自动化”的镜像）：数组，每条 {id, label, text, hotkey} 或 {id, label, hotkey, automationId, args}，最多 8 条。整组替换，会按 id 改进热键表（加、删、改）；第 9 条以后请直接写 hotkeys.bindings。", NONE, NOW),
    f(
        "agent.progressSpeech",
        "执行中先接一句",
        "琴音 → 权限",
        "1.5 秒还没出声，先用语音说一句“好，我看看”。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.enabled",
        "显示悬浮窗",
        "琴音 → 交互 → 悬浮窗",
        "游戏所在屏幕上的悬浮窗（ADR 043 D6）：角上是她的头像；简单的（她在听、在想、说了一句短话，卡片的一行字——最多放最新的 3 行，和她那一句放在一起）是头像旁边的气泡，复杂的（弹出的卡片、她用了工具、长回答、她答了不止一轮）是聊天小窗——就是聊天里这段对话最近的几条。头像外面一圈进度条走完就收起（气泡 output.bubble.bubbleSeconds、聊天小窗 output.bubble.miniSeconds，默认 3 秒、5 秒，从最后一次变化算；鼠标停在上面、她在听 / 在想 / 在说时不走）。不抢游戏的焦点，能关（×）、能拖，拖到哪里下次就在哪里；游戏独占全屏时不显示。false = 关掉悬浮窗：只用语音和弹幕回答，卡片和一行字照样记进聊天；不会借用语音输入的输入条。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.corner",
        "悬浮窗在哪个角",
        "琴音 → 交互 → 悬浮窗",
        "没拖过时放在游戏所在屏幕的哪个角（拖过就用 output.bubble.position）。",
        &[("bottom-right", "右下角"), ("bottom-left", "左下角"), ("top-right", "右上角"), ("top-left", "左上角")],
        NOW,
    ),
    f(
        "output.bubble.offsetY",
        "悬浮窗离边缘的距离",
        "琴音 → 交互 → 悬浮窗",
        "逻辑像素，0–800；没拖过时往屏幕中间挪开一点，避开小地图等。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.position",
        "悬浮窗拖到的位置",
        "琴音 → 交互 → 悬浮窗",
        "玩家拖动悬浮窗后记下的位置：{corner, x, y}，窗口的 corner 那个角贴在工作区的 (x, y)，x / y 是工作区宽 / 高的万分之一（0–10000），换一块屏幕照样用。null（缺省）= 没拖过，摆在 corner 上；“位置还原”就是改回 null。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.alsoDanmaku",
        "回答同时用弹幕",
        "琴音 → 交互 → 悬浮窗",
        "默认只在悬浮窗的气泡里显示回答；打开后同时滚动弹幕。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.bubbleSeconds",
        "气泡停留",
        "琴音 → 交互 → 悬浮窗",
        "秒，1–60，缺省 3（设置页可选 2 / 3 / 5 / 8 / 10 / 15）。悬浮窗头像旁边是气泡（她的一句、一行字）时，最后一次变化以后停留多久，头像外面那一圈走完就收起；鼠标停在上面、她在听 / 在想 / 在说时不走。玩家说“气泡多留一会儿”“气泡 2 秒就行”就改这里。不想要悬浮窗是关 output.bubble.enabled。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.miniSeconds",
        "小窗停留",
        "琴音 → 交互 → 悬浮窗",
        "秒，1–60，缺省 5（设置页可选 3 / 5 / 8 / 10 / 15 / 30）。悬浮窗头像旁边是聊天小窗（卡片、她用了工具、长回答）时，最后一次变化以后停留多久；鼠标停在上面、她在听 / 在想 / 在说时不走。玩家说“小窗只显示 3 秒”就改这里。不想要来卡片时弹小窗是关 agent.autoCards.popup。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.miniWidth",
        "小窗宽度",
        "琴音 → 交互 → 悬浮窗",
        "逻辑像素，280–640，缺省 360（设置页可选 320 / 360 / 420 / 480 / 540）。聊天小窗多宽（不算头像），里面的卡片跟着变宽。玩家说“小窗太窄了”“小窗宽一点”就改这里；改了马上生效，屏幕放不下时自动收窄。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.miniMaxHeightPercent",
        "小窗最高",
        "琴音 → 交互 → 悬浮窗",
        "百分比，30–95，缺省 75（设置页可选 40 / 55 / 75 / 90）。聊天小窗最高占游戏所在屏幕高度（去掉任务栏）的百分之几；内容少时照样只有内容那么高，卡片比这还高时底部渐隐、点“在 Kotone 里看完整的”。连同头像和边距不会超出屏幕。玩家说“小窗太高了挡视野”“卡片总是显示不全”就改这里；改了马上生效。",
        NONE,
        NOW,
    ),
    f(
        "output.bubble.cardMode",
        "小窗卡片显示模式",
        "设置 → 聊天 → 悬浮窗",
        "悬浮窗聊天小窗里插件卡片怎么显示，缺省 full（完整内容）。full = 完整内容，小窗里正常渲染插件卡片的紧凑视图；summary = 仅显示摘要，小窗里不放卡片内容，只显示一句摘要，最省内存（点卡片照样可以打开 Kotone 看完整的）。玩家说“小窗改成只显示摘要”“小窗省点内存”“小窗显示完整卡片”就改这里；改了马上生效。",
        BUBBLE_CARD_MODES,
        NOW,
    ),
    f(
        "output.chatStreamFold",
        "聊天轻流水收纳方式",
        "设置 → 聊天",
        "主聊天页里局内轻流水（连续的一行字、小字提醒）怎么收纳，缺省 live（实时收纳）。live = 实时收纳，聊天流里连续的轻流水自动折叠、最底部仅露最新 2 条；after_turn = 稍后收纳，当前最底部的流水保持展开，出现新对话或大卡片后自动折叠之前的连续轻流水；expand = 全部展开，不自动折叠；hide = 隐藏轻流水，主聊天流隐藏轻流水提醒，仅保留对话、大卡片与带操作按钮的卡片。玩家说“聊天流水全部展开”“把轻流水收起来”“别在聊天里刷轻流水”就改这里；改了马上生效。",
        CHAT_STREAM_FOLDS,
        NOW,
    ),
    f(
        "output.overlay.hideFromCapture",
        "防录屏隐藏覆盖层",
        "设置 → 回复与提示 → 覆盖层",
        "false（默认）：允许 OBS 等录屏/直播软件捕捉弹幕、贴图遮罩与悬浮窗（琴音自己看屏识别时仍会自动避开覆盖层）。true：对录屏软件隐藏覆盖层与悬浮窗（WDA_EXCLUDEFROMCAPTURE），不进直播与录屏画面。改了马上生效。",
        NONE,
        NOW,
    ),
    f(
        "output.overlay.monitor",
        "覆盖层显示屏幕",
        "设置 → 回复与提示 → 覆盖层",
        "空或 auto（默认）：自动跟随当前前台窗口所在显示器；primary = 始终固定在主显示器；也可以填具体显示器设备 ID（例如 \\\\.\\DISPLAY1）。固定到某块屏后，切副屏回消息不会清空游戏屏上的遮罩和标注。改了马上生效。",
        NONE,
        NOW,
    ),
    f(
        "agent.autoCards.popup",
        "来卡片时弹出小窗",
        "琴音 → 交互 → 悬浮窗",
        "true（默认）：来了新卡片时，悬浮窗弹出聊天小窗，里面是这段对话最近的几条（和聊天里同一种卡片和消息，新的在下面，滚轮往回翻），点卡片上面那一行打开 Kotone、定位到它；不抢焦点，没有新消息 output.bubble.miniSeconds 秒（默认 5 秒）后收起（鼠标停在上面时不收）；游戏独占全屏、Kotone 窗口在前台时不弹。要先开着 output.bubble.enabled（显示悬浮窗）。false = 来卡片时不弹小窗：卡片照样记进聊天，一行字照样在气泡里。插件的卡片由它自带的自动化放，在「自动化」页开关。",
        NONE,
        NOW,
    ),
    f(
        "assistant.wake.enabled",
        "语音唤醒",
        "琴音 → 唤醒 → 语音唤醒",
        "喊唤醒词叫醒她，接着说要做的事。开启后常开麦克风（只在本机检测，不上传），需要先下载约 5 MB 的唤醒模型（wake.model.download）。建议戴耳机。用本地语音识别时，本地识别启动后才开始听；在线识别打开 Kotone 就开始听。",
        NONE,
        NOW,
    ),
    f(
        "assistant.wake.phrase",
        "唤醒词",
        "琴音 → 唤醒 → 语音唤醒",
        "喊哪一句叫醒她（要先开 assistant.wake.enabled），缺省“你好琴音”。",
        &[("nihao-qinyin", "你好琴音"), ("qinyin-qinyin", "琴音琴音")],
        NOW,
    ),
    f(
        "assistant.wake.sensitivity",
        "唤醒灵敏度",
        "琴音 → 唤醒 → 语音唤醒",
        "越高越容易叫醒她，也越容易被别的声音误叫醒；缺省 normal（中）。常被误叫醒就调低，喊了没反应就调高。",
        &[("low", "低：不容易误唤醒"), ("normal", "中"), ("high", "高：更容易唤醒，也更容易误触发")],
        NOW,
    ),
    f(
        "assistant.wake.ack",
        "唤醒后的应答",
        "琴音 → 唤醒 → 语音唤醒",
        "连着往下说时不应答。",
        &[("voice", "说“嗯？”/“我在”"), ("tone", "提示音"), ("none", "不提示")],
        NOW,
    ),
    f(
        "assistant.wake.noSpeechTimeoutMs",
        "唤醒后等多久",
        "琴音 → 唤醒 → 语音唤醒",
        "毫秒，2000–15000；唤醒后一直不说话就安静结束。",
        NONE,
        NOW,
    ),
    f(
        "assistant.wake.channelShare.enabled",
        "频道共享唤醒",
        "琴音 → 唤醒 → 频道共享",
        "监听所选开黑语音程序里队友说话，听到唤醒词后响应并可把她的声音同步播放到虚拟播放设备；只在本机检测唤醒词，不上传。",
        NONE,
        NOW,
    ),
    f(
        "assistant.wake.channelShare.processes",
        "监听的语音软件",
        "琴音 → 唤醒 → 频道共享",
        "要监听唤醒词的语音软件可执行文件名列表（如 KOOK.exe、Discord.exe、YY.exe）。",
        NONE,
        NOW,
    ),
    f(
        "assistant.wake.channelShare.mirrorOutputDevice",
        "镜像输出设备",
        "琴音 → 唤醒 → 频道共享",
        "频道共享唤醒后把她的回答同时送到哪个播放设备：空 = 自动优先挑选 CABLE Input；none = 仅自己耳机播放；或填写指定播放设备名。",
        NONE,
        NOW,
    ),
    f(
        "assistant.wake.channelShare.permissionMode",
        "队友呼叫权限",
        "琴音 → 唤醒 → 频道共享",
        "开黑队友喊醒她以后能做什么，缺省 full（全权模式）。",
        &[
            ("full", "全权模式：照你的正常权限回答与执行"),
            ("chat-only", "安全档：仅对话查询，不操作电脑、不发游戏聊天"),
        ],
        NOW,
    ),
    f("agent.hiddenAutomations", "不交给琴音的自动化", "自动化", "已保存自动化的 ID 数组。", NONE, NOW),
    f("search.activeModelId", "联网搜索", "设置 → 模型 → 联网搜索", "琴音的 web.search / web.fetch 用哪个后端：deepseek-search（DeepSeek 搜索与抓取接口，每次成功 0.005 元）或 off（不联网）；空 = 自动（有 DeepSeek 连接就用 DeepSeek）。用 models.activate {category: search} 选择。", NONE, NOW),
    f("ocr.activeModelId", "文字识别模型", "设置 → 模型 → 文字识别", "看游戏聊天用。用 models.activate {category: ocr} 选择。", NONE, NOW),
    // ---- 系统与其他 ----
    f("diagnostics.recording", "记录诊断信息", "设置 → 系统", "出问题时导出诊断用（diagnostics.export）。", NONE, NOW),
    f("download.source", "模型下载源", "设置 → 模型", "下载模型从哪里下：auto（默认）先用镜像（大模型用魔搭，其余用 hf-mirror / GitHub 代理），不行再回退官方；official 只用官方（huggingface.co / github.com）；mirror 只用镜像、不回退。下载慢或失败时可以换。", &[("auto", "自动（魔搭优先，回退官方）"), ("official", "官方"), ("mirror", "镜像")], NOW),
    f("download.ghProxy", "GitHub 下载代理", "设置 → 模型", "形如 https://ghfast.top/ 的前缀；空 = 不用。", NONE, NOW),
    f("runAsAdminOnStart", "启动时以管理员身份运行", "设置 → 系统", "默认开：英雄联盟这类游戏是以管理员身份运行的，Kotone 不是管理员时，游戏在前面时呼叫键、说话键、Esc 停下、快捷指令、一键喊话和往游戏里打字都用不了。每次打开 Kotone 时 Windows 会问一次。现在就要管理员身份用 elevation.restart。", NONE, NEXT),
    f("ui.autoStart", "打开 Kotone 时自动启动本地语音识别", "设置 → 模型 → 语音识别", "只对本地语音识别有意义：true 时每次打开 Kotone 就把本地模型加载进内存，呼叫键和唤醒词马上能用；false 时要先手动启动（启动热键、标题栏、设置 → 模型 → 语音识别或托盘）。在线识别打开 Kotone 就能用，不看这一项；换成在线识别时值保留。这不是开机自启：开机自启是系统启动项，用 autostart.status / autostart.set。", NONE, NEXT),
    f("ui.updatePromptDisabled", "不再提醒升级", "关于", "true：启动时不再自动检查升级，也就不弹升级提示（关于页照样能手动检查）；false（默认）= 照常。玩家在升级提示里点“不再提醒”就是设成 true。", NONE, NOW),
    f("agent.identity.name", "琴音的名字", "琴音 → 角色", "空 = 默认“琴音”（或工作区 IDENTITY.md 里的名字）。改了以后她会用新名字介绍自己，界面上也跟着变；唤醒词要在语音唤醒里另外设。", NONE, NOW),
    f("agent.safetyCheck", "DeepSeek 内容审核", "琴音 → 权限", "true（默认）：用 DeepSeek 时请求带 safety_check，审核没通过的回答会撤回并说明；审核不另收费。只对 DeepSeek 生效。", NONE, NOW),
    f("agent.gameEffort", "通话里的思考强度", "琴音 → 权限", "只对 DeepSeek 生效。通话里空 = 不思考（ADR 029：开着思考实测一句回答要多等十几秒）；玩家明确选了 low / high / max 才思考。", GAME_EFFORTS, NOW),
    f("agent.chatEffort", "聊天窗口里的思考强度", "琴音 → 权限", "只对 DeepSeek 生效。空 = 服务商默认（high）。", EFFORTS, NOW),
    f("plugins.*", "插件", "插件", concat!(plugins_intro!(), plugins_outro!()), NONE, NOW),
    f("ui.sidebar.order", "左侧栏页面的顺序", "左侧栏 → ⋯", "页面 id 的顺序，各自在自己的分组里排：游戏陪玩组 assistant（琴音）、game（游戏）、automation（自动化）、plugins（插件：每个插件一张卡片）。单个插件不在左侧栏，从“插件”的卡片点开（音乐在放的时候左侧栏底部有小播放条）。空 = 默认；没写到的页面按默认位置。玩家说“把自动化放到最上面”就改这里。", NONE, NOW),
    f("ui.sidebar.hidden", "左侧栏隐藏的页面", "左侧栏 → ⋯", "不在左侧栏显示的页面 id（同上）；隐藏了的还能从“⋯ → 全部页面”打开。advanced（设置）不能隐藏。玩家说“别显示自动化”就把 automation 加进来。", NONE, NOW),
    f("ui.sidebarApp", "左侧栏底部放哪个插件的小页面", "插件", "插件可以在左侧栏底部放一个很小的页面（插件清单里的 [sidebar]），同一时间只给一个插件。这里是插件 id；空 = 给先开的那个。玩家在那个插件的设置里点“放到左侧栏底部”就改这里。内置插件的老样子（例如网易云在放歌时的小播放条）不受影响，照旧在它上面。", NONE, NOW),
    f("agent.compactAtTokens", "对话多长时整理成摘要", "琴音 → 用量", "一段对话估到这么多 token 时，琴音把较早的部分整理成摘要、之后只看摘要和最近几轮（整理那一次多花一点，之后又能命中缓存）。默认 64000；0 = 不整理。", NONE, NOW),
    f("agent.subagents.model", "后台的事用的模型", "聊天页 → 她用的模型", "交给后台的事（例如同传）用的模型 id；空 = 和琴音同一个模型。建议填同一家服务商更快更便宜的模型。", NONE, NOW),
    f("toolService.enabled", "对外工具服务", "设置 → 系统", "开启后外部 Agent（命令行 / MCP / 插件）可以连接本机 Kotone；只监听本机。", NONE, APP),
    f("browser.enabled", "内置浏览器", "设置 → 浏览器", "true（默认）：聊天页右侧栏有“网页”，玩家自己能上网，她在后台的事里能打开网页、替玩家操作（browser.*）。false：右侧栏不再显示“网页”，开着的网页都关掉；她不能在右侧栏打开网页，后台的事里没有 browser.*，她的工具清单从下一段对话起变。再打开就都回来（登录过的账号和扩展都还在）。扩展、清除浏览器登录也在“设置 → 浏览器”，只能由玩家自己动。", NONE, NOW),
    // ---- 快捷轮盘（ADR 076）----
    f("radialMenu.enabled", "启用快捷轮盘", "设置 → 热键", "是否启用快捷轮盘：开启后按住呼出键在鼠标位置展开扇区轮盘，松开触发选中的操作。", NONE, NOW),
    f("radialMenu.hotkey", "轮盘呼出热键", "设置 → 热键", "按住展开快捷轮盘、松开触发选中扇区的按键组合；空 = 不绑定。", NONE, NOW),
    f("radialMenu.soundEnabled", "轮盘音效", "设置 → 热键", "true（默认）：呼出、悬停切换与确认操作时播放反馈提示音；false = 静音。", NONE, NOW),
    f("radialMenu.soundVolume", "轮盘音效音量", "设置 → 热键", "0–100，默认 55。", NONE, NOW),
    f("radialMenu.deadzonePx", "轮盘死区半径", "设置 → 热键", "逻辑像素，20–80，默认 38；指针留在中心死区内松开可取消触发。", NONE, NOW),
    f("radialMenu.defaultSet", "全局轮盘配置", "设置 → 热键", "默认轮盘布局（名称、4/6/8 扇区数与各槽位动作：运行自动化、调工具、向琴音提问或一层子轮盘）。", NONE, NOW),
    f("radialMenu.gameSets.*", "按游戏轮盘配置", "设置 → 热键", "按游戏 ID 覆盖的轮盘布局，前台匹配对应游戏时优先使用，否则回退全局轮盘。", NONE, NOW),
];

/// 不给 Agent 改，或要用专用工具改的设置（前缀匹配）。
pub const INTERNAL: &[(&str, &str)] = &[
    (
        "connections",
        "用 connections.upsert / connections.delete；Key 只能由用户在连接页粘贴",
    ),
    ("models.dir", "用 models.dir.set（会迁移已有模型）"),
    (
        "gameMethods",
        "玩家按游戏改的方法（ADR 061）：只有数据，界面位置 ADR 069 定；只能由玩家自己改",
    ),
    (
        "output.overlay.avoidZones",
        "覆盖层的全局避让区（ADR 074）：每块 {id, space: screen|game, rect: [左, 上, 右, 下]（0–1）, label}；悬浮窗贴角时、弹幕那条道会让开",
    ),
    (
        "output.overlay.gameAvoidZones",
        "覆盖层的按游戏避让区（ADR 074）：gameAvoidZones.<游戏配置 id>，每块 {id, space: screen|game, rect: [左, 上, 右, 下]（0–1）, label}",
    ),
    ("modelConfigs", "用 models.activate"),
    ("agent.permissions", "琴音的权限只能由用户在设置页修改"),
    ("agent.identity.avatar", "头像要在设置页上传图片"),
    (
        "agent.roleId",
        "换角色用 roles.switch（会同时换名字、头像，开一段新对话）",
    ),
    (
        "assistant.callHotkeyDefaulted",
        "迁移标记：老配置补过默认呼叫键",
    ),
    (
        "assistant.callHotkeyRevision",
        "迁移标记：默认呼叫键改成 Ctrl+` 时，老配置里的旧默认跟着改过",
    ),
    (
        "assistant.companion.check",
        "测试连接的结果，由“测试连接”写入（只用于显示）",
    ),
    ("language", "识别语言，目前只有中文"),
    ("toolService.ocr", "旧字段，保留兼容"),
    ("ui.firstRunCompleted", "首次向导是否完成"),
    (
        "ui.callKeyChosen",
        "界面提示状态：聊天页“准备好了吗”里玩家点过“就用这个键”（ADR 054），呼叫键要玩家自己定",
    ),
    (
        "assistant.interactionMode",
        "0.1.x 提醒助手热键的说话方式；提醒助手退掉了（ADR 052），只为旧版本能读保留",
    ),
    ("adminPromptDismissed", "界面提示状态"),
    ("autoAdminPromptDismissed", "界面提示状态"),
    ("adminPromptRevision", "界面提示状态：管理员身份的说明问过没有（ADR 044）"),
    (
        "plugins.*.riskSeen",
        "界面提示状态：插件的“风险和许可”弹窗看过哪一版（ADR 043 D8），弹出来时界面自己记",
    ),
    ("evalRecording", "开发评测用"),
    (
        "browser.extensions",
        "扩展只能由玩家在「设置 → 浏览器」里加、删、开关（ADR 031）",
    ),
    (
        "browser.pendingUninstall",
        "浏览器没开时删掉的扩展，下次打开浏览器时卸掉（内部记录）",
    ),
    (
        "configVersion",
        "配置是哪一版写的（ADR 072 升级用，0.2.0 起是 2）：Kotone 自己写，谁都不改",
    ),
];

/// 只有玩家自己能改的设置路径（ADR 059：权限表本身、插件的信任、外部 Agent 的完全信任，除了玩家谁都改不了）。伙伴、
/// 自动化、热键、插件、外部 Agent 调 `settings.update` 碰到这几项一律拒绝（[`player_only_violation`]）；玩家在页面上改走
/// 设置页自己的保存，不经 `settings.update`。
/// - `agent.permissions`：权限表里伙伴那一行（模式、每个工具的规则，含第三方工具的“总是允许”；存在这里，「设置 → 权限」页改的
///   就是它。表的其余部分在 `permissions.json`，不在设置里，`settings.update` 本来就碰不到——外部 Agent 的完全信任也在那里）；
/// - `plugins.*.settings.trusted`：第三方插件的信任（记的是玩家信任时那份配置的指纹，MCP 方案第 2 期）。
///   信任以后它说只读的工具就不再问，只能由玩家在「插件」里点（审查后加的，2026-11-25）。
///
/// 中间的 `*` 是任意一段（插件 id 里没有点）。
pub const PLAYER_ONLY: &[&str] = &["agent.permissions", "plugins.*.settings.trusted"];

/// 配置目录里有、但不能经 `config.set` / `config.revert` 改的地基设置（ADR 073“玩家定的”第一条：权限表本身、凭据、提权开关
/// 一律不能经 `config.set` 改；凭据是 `secret` 种类、权限表是 [`PLAYER_ONLY`]，由 `super::ops::refusal` 另外查）。（路径，
/// 为什么）。`settings.update` 照旧能改它们（她改要先问玩家，外部 Agent 也先问）。
/// - `runAsAdminOnStart`：提权开关；
/// - `toolService`：对外工具服务开不开，管外部 Agent 能不能连进来，和权限一类（ADR 073 没点名，选保守的）。
pub const NOT_VIA_CONFIG_SET: &[(&str, &str)] = &[
    (
        "runAsAdminOnStart",
        "提权开关（启动时以管理员身份运行）不能经 config.set 改：只能由玩家在「设置 → 系统」里改",
    ),
    (
        "toolService",
        "对外工具服务管外部 Agent 能不能连进来，和权限一类，不能经 config.set 改：只能由玩家在「设置 → 系统」里改",
    ),
];

/// 伙伴、外部 Agent、自动化能经 `config.set` / `config.revert` **直接**改的配置（ADR 073 第 2 期审查后从黑名单改成白名单，最保守，
/// 待玩家定）：只放明确不敏感、不花钱、不涉安全 / 对外 / 热键 / 她自己权限的外观、音量、语速、提醒合并这一类。不在这里的一律
/// 拒绝，指她用 `settings.update`（她调要先问玩家，外部 Agent 也先问）。**新加的设置默认不在这里**：要放进来得在这张表上写一行，
/// `config::ops` 的测试把能直接改的键整张锁住。数值项都要有范围（[`RANGES`]、说话队列自己登记的范围），测试查。
pub const AGENT_SETTABLE: &[&str] = &[
    // 说话队列（提醒怎么排、怎么合并；ADR 073 的场景本身）
    "kotone.output.speech.interrupt_min_urgency",
    "kotone.output.speech.merge_window_ms",
    "kotone.output.speech.merge_max_items",
    "kotone.output.speech.queue_max_len",
    // 她说话的音量、语速
    "kotone.assistant.speech_volume",
    "kotone.assistant.speech_rate",
    // 弹幕的样子
    "kotone.output.danmaku.speed_px_per_sec",
    "kotone.output.danmaku.font_size",
    "kotone.output.danmaku.top_offset_px",
    "kotone.output.danmaku.color",
    "kotone.output.danmaku.emote",
    // 开始录音的提示音（开关、音量、哪一声）
    "kotone.sound_feedback.record.enabled",
    "kotone.sound_feedback.record.volume",
    "kotone.sound_feedback.record.sound_id",
    // 主聊天页轻流水收纳与悬浮窗小窗卡片显示模式
    "kotone.output.chat_stream_fold",
    "kotone.output.bubble.card_mode",
    // 快捷轮盘（开关、音效与死区半径；热键与槽位布局仅玩家或 settings.update 修改）
    "kotone.radial_menu.enabled",
    "kotone.radial_menu.sound_enabled",
    "kotone.radial_menu.sound_volume",
    "kotone.radial_menu.deadzone_px",
];

/// 说明表里部分项的附加搜索标签（点分路径，标签列表）：让 `config.search` 对玩家口语说法也能直接命中。
pub const TAGS: &[(&str, &[&str])] = &[
    (
        "output.chatStreamFold",
        &[
            "聊天",
            "流水",
            "轻流水",
            "收纳",
            "折叠",
            "展开",
            "隐藏",
            "刷屏",
            "一行字",
            "提醒",
        ],
    ),
    (
        "output.bubble.cardMode",
        &[
            "小窗",
            "悬浮窗",
            "卡片",
            "摘要",
            "完整",
            "内存",
            "省内存",
            "紧凑",
        ],
    ),
    ("radialMenu.enabled", &["轮盘", "快捷轮盘", "开关"]),
    ("radialMenu.hotkey", &["轮盘", "快捷轮盘", "热键", "呼出"]),
    ("radialMenu.soundEnabled", &["轮盘", "音效", "提示音"]),
    ("radialMenu.soundVolume", &["轮盘", "音效", "音量"]),
    ("radialMenu.deadzonePx", &["轮盘", "死区", "半径"]),
    (
        "radialMenu.defaultSet",
        &["轮盘", "全局轮盘", "槽位", "扇区"],
    ),
    (
        "radialMenu.gameSets.*",
        &["轮盘", "游戏轮盘", "槽位", "扇区"],
    ),
];

/// 说明表里数值项的范围（点分路径，最小，最大）：照说明里写的、也是设置自己校验的范围；配置目录里这几项带 `min` / `max`，
/// `config.set` 照它查。没写的数值项没有范围（不在 [`AGENT_SETTABLE`] 里，经 `config.set` 改不了）。
pub const RANGES: &[(&str, f64, f64)] = &[
    ("vad.threshold", 0.0, 1.0),
    ("hotkeys.holdMs", 150.0, 1000.0),
    ("soundFeedback.record.volume", 0.0, 100.0),
    ("soundFeedback.send.volume", 0.0, 100.0),
    ("assistant.followUpSeconds", 0.0, 30.0),
    ("assistant.callIdleSeconds", 0.0, 600.0),
    ("assistant.speechVolume", 0.0, 100.0),
    ("assistant.speechRate", -10.0, 10.0),
    ("output.danmaku.speedPxPerSec", 40.0, 600.0),
    ("output.danmaku.fontSize", 16.0, 72.0),
    ("output.danmaku.topOffsetPx", 0.0, 2160.0),
    ("radialMenu.soundVolume", 0.0, 100.0),
    ("radialMenu.deadzonePx", 20.0, 80.0),
];

pub(crate) fn path_matches(pattern: &str, path: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix(".*") {
        return path == prefix || path.starts_with(&format!("{prefix}."));
    }
    if pattern.contains('*') {
        // 一段一段比，`*` 是任意一段；路径比规则长（往下的字段）也算
        let wanted: Vec<&str> = pattern.split('.').collect();
        let got: Vec<&str> = path.split('.').collect();
        return got.len() >= wanted.len()
            && wanted.iter().zip(&got).all(|(w, g)| *w == "*" || w == g);
    }
    path == pattern || path.starts_with(&format!("{pattern}."))
}

/// 某个路径对应的说明（映射类按前缀）。
pub fn field_for(path: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| path_matches(f.path, path))
}

pub(crate) fn internal_for(path: &str) -> Option<&'static (&'static str, &'static str)> {
    INTERNAL.iter().find(|(p, _)| path_matches(p, path))
}

/// 按关键词查（匹配路径、名称、位置、说明与可选值；空关键词返回全部）。说明是现在的（[`Field::text`]）。
pub fn describe(query: Option<&str>) -> Vec<Field> {
    let terms: Vec<String> = query
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    FIELDS
        .iter()
        .filter(|f| {
            if terms.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {} {} {} {}",
                f.path,
                f.label,
                f.page,
                f.text(),
                f.values
                    .iter()
                    .map(|(v, l)| format!("{v} {l}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
            .to_lowercase();
            terms.iter().any(|t| hay.contains(t.as_str()))
        })
        .map(|f| Field {
            description: f.text(),
            ..*f
        })
        .collect()
}

/// 两份设置（JSON）之间变化了的叶子路径（数组整体算一个叶子）。
pub fn changed_paths(old: &Value, new: &Value) -> Vec<String> {
    let mut out = Vec::new();
    diff("", old, new, &mut out);
    out
}

fn diff(prefix: &str, old: &Value, new: &Value, out: &mut Vec<String>) {
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                diff(
                    &path,
                    a.get(key).unwrap_or(&Value::Null),
                    b.get(key).unwrap_or(&Value::Null),
                    out,
                );
            }
        }
        _ if old != new => out.push(prefix.to_string()),
        _ => {}
    }
}

/// 一项设置在界面上的名字和位置（如“琴音 → 唤醒 → 呼叫键”）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    pub path: String,
    pub label: String,
    pub page: String,
}

/// 改动的生效方式汇总（`settings.update` 返回给 Agent）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Effects {
    pub changed: Vec<String>,
    /// 改了的设置项在界面上的位置（聊天里的工具卡片据此给出“去看看”的跳转）。
    pub locations: Vec<Location>,
    /// 本地识别加载着，要重新加载（`hearing.load`）才生效。
    pub restart_voice: bool,
    /// 要重启 Kotone（`app.restart`）才生效的项。
    pub restart_app: Vec<String>,
    /// 下次启动生效的项。
    pub next_launch: Vec<String>,
    /// 给用户看的一句话。
    pub summary: String,
}

/// `runtime_restart_needed`：改完后本地识别的实际状态（加载着且配置与加载时不同）。
pub fn effects(changed: Vec<String>, runtime_restart_needed: bool) -> Effects {
    let mut restart_app = Vec::new();
    let mut next_launch = Vec::new();
    for path in &changed {
        match field_for(path).map(|f| f.effect) {
            Some(Effect::RestartApp) => restart_app.push(path.clone()),
            Some(Effect::NextLaunch) => next_launch.push(path.clone()),
            _ => {}
        }
    }
    let summary = if changed.is_empty() {
        "没有改动".to_string()
    } else {
        let mut parts = Vec::new();
        if !restart_app.is_empty() {
            parts.push("需要重启 Kotone 才生效（可以用 app.restart，先问用户）".to_string());
        }
        if runtime_restart_needed {
            parts.push(
                "需要重启语音识别才生效（本地识别用 hearing.load 重新加载，先问用户）".to_string(),
            );
        }
        if !next_launch.is_empty() {
            parts.push("部分改动下次启动 Kotone 时生效".to_string());
        }
        if parts.is_empty() {
            "已保存，立即生效".to_string()
        } else {
            format!("已保存；{}", parts.join("；"))
        }
    };
    let mut locations: Vec<Location> = Vec::new();
    for path in &changed {
        if let Some(field) = field_for(path) {
            if !locations.iter().any(|l| l.label == field.label) {
                locations.push(Location {
                    path: path.clone(),
                    label: field.label.to_string(),
                    page: field.page.to_string(),
                });
            }
        }
    }
    Effects {
        changed,
        locations,
        restart_voice: runtime_restart_needed,
        restart_app,
        next_launch,
        summary,
    }
}

/// 谁调 `settings.update` 改了只有玩家能改的（[`PLAYER_ONLY`]）：玩家自己不拦；伙伴照 [`agent_protected_violation`]（还拦
/// 浏览器扩展）；别的调用方（外部 Agent、自动化、热键、插件）碰到 [`PLAYER_ONLY`] 一律拒绝。有则返回原因。
pub fn player_only_violation(caller: &crate::catalog::Caller, patch: &Value) -> Option<String> {
    use crate::catalog::Caller;
    match caller {
        Caller::Player => None,
        Caller::Companion { .. } => agent_protected_violation(patch),
        other => {
            let who = match other {
                Caller::ExternalAgent { .. } => "外部 Agent",
                Caller::Automation { .. } => "自动化和热键",
                Caller::Plugin { .. } => "插件",
                _ => "Kotone 自己",
            };
            patch_leaves(patch).into_iter().find_map(|path| {
                PLAYER_ONLY
                    .iter()
                    .find(|p| path_matches(p, &path) || ancestor_of(&path, p))
                    .map(|protected| {
                        let gap = if who.ends_with(|c: char| c.is_ascii_alphanumeric()) { " " } else { "" };
                        format!("{protected} 只能由玩家自己在 Kotone 的页面上改，{who}{gap}不能改（权限、插件的信任谁都改不了）")
                    })
            })
        }
    }
}

/// `path` 是 `pattern` 的上一层（把上一层整个写成 null 或别的值，也算碰到了下面的）。`pattern` 里的 `*` 是任意一段。
fn ancestor_of(path: &str, pattern: &str) -> bool {
    let got: Vec<&str> = path.split('.').collect();
    let wanted: Vec<&str> = pattern.split('.').collect();
    got.len() < wanted.len() && got.iter().zip(&wanted).all(|(g, w)| *w == "*" || w == g)
}

/// 补丁里写到的每一个叶子（和空对象）的路径。
fn patch_leaves(patch: &Value) -> Vec<String> {
    fn leaves(prefix: &str, value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) if !map.is_empty() => {
                for (key, child) in map {
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    leaves(&path, child, out);
                }
            }
            _ => out.push(prefix.to_string()),
        }
    }
    let mut paths = Vec::new();
    leaves("", patch, &mut paths);
    paths
}

/// 内置 Agent 的设置补丁里不允许出现的路径；有则返回原因。
pub fn agent_protected_violation(patch: &Value) -> Option<String> {
    // 补丁里写到的每一个叶子（和空对象）：`diff` 从空对象比只到第一层（`plugins`），往下的规则对不上
    let paths = patch_leaves(patch);
    for path in paths {
        if let Some(protected) = PLAYER_ONLY
            .iter()
            .find(|p| path_matches(p, &path) || ancestor_of(&path, p))
        {
            if protected.starts_with("plugins.") {
                return Some(format!(
                    "{path}：第三方插件信不信任只能由玩家在左侧栏的「插件」里这个插件的设置里改，琴音不能替玩家信任"
                ));
            }
            return Some(format!(
                "{protected} 只能由用户在「设置 → 权限」里修改，琴音不能改自己的权限"
            ));
        }
    }
    // 扩展能读写浏览器里所有登录过的网站：只能由玩家自己加（ADR 031）。后台能写文件（ADR 030），
    // 不能让它写个扩展再自己登记上。内置浏览器的开关（`browser.enabled`）她可以照玩家的话改。
    if let Some(browser) = patch.get("browser") {
        let only_switch = browser
            .as_object()
            .is_some_and(|b| b.keys().all(|key| key == "enabled"));
        if !only_switch {
            return Some("扩展只能由玩家自己在「设置 → 浏览器」里加、删、开关，她不能改".into());
        }
    }
    // 整个对象写成 {"agent": {"permissions": ...}} 以外的形式（如 null）也不放过
    if patch
        .get("agent")
        .is_some_and(|a| !a.is_object() || a.get("permissions").is_some())
    {
        return Some("agent.permissions 只能由用户修改，琴音不能改自己的权限".into());
    }
    None
}

/// 配置目录里没有（这张表和地基各模块都没登记）、也不在 INTERNAL 里的路径（测试与诊断用）。
pub fn undocumented(paths: &[String]) -> Vec<String> {
    let registry = super::registry::kotone();
    paths
        .iter()
        .filter(|p| registry.by_path(p).is_none() && internal_for(p).is_none())
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn leaves(v: &Value, prefix: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(m) if !m.is_empty() => {
                for (k, c) in m {
                    let p = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    leaves(c, &p, out);
                }
            }
            _ => out.push(prefix.to_string()),
        }
    }

    fn default_json() -> Value {
        serde_json::to_value(Settings::default()).unwrap()
    }

    #[test]
    fn every_setting_is_documented_or_internal() {
        let mut paths = Vec::new();
        leaves(&default_json(), "", &mut paths);
        assert!(paths.len() > 60);
        assert_eq!(undocumented(&paths), Vec::<String>::new());
    }

    #[test]
    fn documented_paths_exist_and_are_unique() {
        let json = serde_json::to_value(Settings::default()).unwrap();
        let mut seen = std::collections::HashSet::new();
        for field in FIELDS {
            assert!(seen.insert(field.path), "重复的说明 {}", field.path);
            assert!(!field.label.is_empty() && !field.page.is_empty());
            let base = field.path.trim_end_matches(".*");
            let mut node = &json;
            for part in base.split('.') {
                node = node
                    .get(part)
                    .unwrap_or_else(|| panic!("设置里没有 {}", field.path));
            }
        }
    }

    fn set(json: &mut Value, path: &str, value: Value) {
        let mut node = json;
        let parts: Vec<&str> = path.split('.').collect();
        for part in &parts[..parts.len() - 1] {
            node = node.get_mut(*part).unwrap();
        }
        node[parts[parts.len() - 1]] = value;
    }

    #[test]
    fn every_listed_value_is_accepted() {
        for field in FIELDS.iter().filter(|f| !f.values.is_empty()) {
            for (value, _) in field.values {
                let mut json = default_json();
                set(&mut json, field.path, Value::String((*value).into()));
                let parsed: Settings = serde_json::from_value(json)
                    .unwrap_or_else(|e| panic!("{} = {value:?} 不被接受：{e}", field.path));
                parsed
                    .assistant
                    .validate()
                    .unwrap_or_else(|e| panic!("{} = {value:?} 校验失败：{e}", field.path));
            }
        }
    }

    #[test]
    fn describe_matches_labels_values_and_paths() {
        let hits = describe(Some("热键实现"));
        assert!(hits.iter().any(|f| f.path == "hotkeyBackend"));
        assert!(describe(Some("llhook"))
            .iter()
            .any(|f| f.path == "hotkeyBackend"));
        assert!(describe(Some("vadSilenceMs")).len() == 1);
        assert_eq!(describe(None).len(), FIELDS.len());
    }

    #[test]
    fn changed_paths_and_effects() {
        let old = default_json();
        let mut new = old.clone();
        set(&mut new, "hotkeyBackend", "llhook".into());
        set(&mut new, "toolService.enabled", true.into());
        // 默认开（ADR 044），关掉才算改动
        set(&mut new, "runAsAdminOnStart", false.into());
        let changed = changed_paths(&old, &new);
        assert_eq!(
            changed,
            vec!["hotkeyBackend", "runAsAdminOnStart", "toolService.enabled"]
        );
        let e = effects(changed, true);
        assert!(e.restart_voice);
        assert_eq!(e.restart_app, vec!["toolService.enabled"]);
        assert_eq!(e.next_launch, vec!["runAsAdminOnStart"]);
        assert!(e.summary.contains("重启 Kotone") && e.summary.contains("重启语音识别"));
        let quiet = effects(vec!["hotkeyBackend".into()], false);
        assert_eq!(quiet.summary, "已保存，立即生效");
        assert_eq!(effects(Vec::new(), false).summary, "没有改动");
    }

    /// 位置要用 0.2 的界面结构写（ADR 028）：前端按这些写法跳转（navigation.ts parseLocation），
    /// 旧写法（琴音 → 设置、其他热键、音效、交流）不能再出现在说明表里。
    /// 2026-11-25（交接第十一节第 8 条）：原「设置」的陪玩组搬进角色页（琴音 → 唤醒 / 交互 / 权限 / 用量），
    /// 她用的模型在聊天页输入框旁（聊天页 → 她用的模型）；「设置」只剩原来的通用组。
    #[test]
    fn every_page_uses_the_new_ui_structure() {
        const TOP: &[&str] = &[
            "语音输入",
            "琴音",
            "聊天页",
            "设置",
            "游戏库",
            "自动化",
            "音乐",
            "插件",
            "左侧栏",
            "关于",
        ];
        const SECOND: &[(&str, &[&str])] = &[
            (
                "语音输入",
                &["输入", "文字处理", "历史", "输入条", "交互模式"],
            ),
            (
                "琴音",
                &["角色", "记忆", "技能", "唤醒", "交互", "权限", "用量"],
            ),
            ("聊天页", &["她用的模型"]),
            (
                "设置",
                &[
                    "模型",
                    "API 连接",
                    "声音",
                    "调参",
                    "外观",
                    "聊天",
                    "系统",
                    "浏览器",
                    "插件",
                    "热键",
                ],
            ),
        ];
        for field in FIELDS {
            for location in field.page.split("，或") {
                let parts: Vec<&str> = location.split('→').map(str::trim).collect();
                assert!(
                    TOP.contains(&parts[0]),
                    "{}：位置 {location} 的首段不认识",
                    field.path
                );
                if let (Some(second), Some((_, allowed))) = (
                    parts.get(1),
                    SECOND.iter().find(|(top, _)| *top == parts[0]),
                ) {
                    assert!(
                        allowed.contains(second),
                        "{}：位置 {location} 的第二段不认识",
                        field.path
                    );
                }
                for old in [
                    "设置 → 其他热键",
                    "音效",
                    "琴音 → 设置",
                    "交流",
                    "历史记录",
                    "怎么叫她",
                    "她怎么回答",
                    "她是谁",
                    "设置 → 权限",
                    "设置 → 用量",
                ] {
                    assert!(
                        !location.contains(old),
                        "{}：位置 {location} 还是旧写法",
                        field.path
                    );
                }
            }
            for banned in [
                "陪玩热键",
                "启动 Kotone 后生效",
                "右上角「启动」",
                "琴音陪玩",
            ] {
                assert!(
                    !field.label.contains(banned) && !field.description.contains(banned),
                    "{}：说明里还有“{banned}”",
                    field.path
                );
            }
        }
        assert!(
            agent_protected_violation(&serde_json::json!({"agent": {"permissions": {}}}))
                .is_some_and(|reason| !reason.contains("琴音陪玩"))
        );
    }

    #[test]
    fn engine_options_map_is_covered_by_prefix() {
        assert_eq!(
            field_for("engineOptions.sherpa-streaming.provider").map(|f| f.path),
            Some("engineOptions.*")
        );
        assert!(internal_for("connections").is_some());
    }

    #[test]
    fn agent_cannot_touch_its_own_permissions() {
        use serde_json::json;
        assert!(agent_protected_violation(&json!({"hotkeyBackend": "llhook"})).is_none());
        assert!(agent_protected_violation(&json!({"agent": {"progressSpeech": false}})).is_none());
        assert!(agent_protected_violation(
            &json!({"agent": {"permissions": {"mode": "allow-all"}}})
        )
        .is_some());
        assert!(
            agent_protected_violation(&json!({"agent": {"permissions": {"rules": {}}}})).is_some()
        );
        assert!(agent_protected_violation(&json!({"agent": null})).is_some());
        // 扩展只能由玩家加；内置浏览器的开关她可以照玩家的话改
        assert!(
            agent_protected_violation(&json!({"browser": {"extensions": [{"path": "C:/x"}]}}))
                .is_some()
        );
        assert!(
            agent_protected_violation(&json!({"browser": {"pendingUninstall": ["x"]}})).is_some()
        );
        assert!(agent_protected_violation(
            &json!({"browser": {"enabled": true, "extensions": []}})
        )
        .is_some());
        assert!(agent_protected_violation(&json!({"browser": null})).is_some());
        assert!(agent_protected_violation(&json!({"browser": {"enabled": false}})).is_none());
    }

    /// 第三方插件的信任（MCP 方案第 2 期）她不能自己写；插件别的设置、开关照旧能改。
    /// ADR 059 第 2 期：权限、插件信任只放行玩家——外部 Agent、自动化 / 热键、插件、伙伴调 `settings.update` 碰到都拒绝。
    #[test]
    fn only_the_player_may_change_permissions_and_trust() {
        use crate::catalog::Caller;
        use serde_json::json;
        let touches = [
            json!({"agent": {"permissions": {"mode": "allow-all"}}}),
            json!({"agent": {"permissions": {"rules": {"game.act": "allow"}}}}),
            json!({"plugins": {"srv": {"settings": {"trusted": "abc"}}}}),
            json!({"agent": null}),
            json!({"plugins": {"srv": null}}),
        ];
        let others = [
            Caller::companion(),
            Caller::Companion { background: true },
            Caller::external_connection("claude", "c-1"),
            Caller::tool_service(),
            Caller::hotkey(),
            Caller::plugin("lol"),
            Caller::Kotone,
        ];
        for patch in &touches {
            assert!(
                player_only_violation(&Caller::Player, patch).is_none(),
                "{patch}"
            );
            for caller in &others {
                assert!(
                    player_only_violation(caller, patch).is_some(),
                    "{caller:?} {patch}"
                );
            }
        }
        let fine =
            json!({"agent": {"progressSpeech": false}, "plugins": {"lol": {"enabled": true}}});
        for caller in &others {
            assert!(player_only_violation(caller, &fine).is_none(), "{caller:?}");
        }
        assert!(player_only_violation(&Caller::tool_service(), &touches[0])
            .unwrap()
            .contains("外部 Agent"));
    }

    #[test]
    fn agent_cannot_trust_third_party_plugins() {
        use serde_json::json;
        let trust = agent_protected_violation(
            &json!({"plugins": {"everything": {"settings": {"trusted": "0123456789abcdef"}}}}),
        )
        .expect("信任不能由她写");
        assert!(trust.contains("「插件」"), "{trust}");
        assert!(agent_protected_violation(
            &json!({"plugins": {"files": {"enabled": true, "settings": {"trusted": {"x": 1}}}}})
        )
        .is_some());
        assert!(
            agent_protected_violation(&json!({"plugins": {"everything": {"enabled": false}}}))
                .is_none()
        );
        assert!(agent_protected_violation(
            &json!({"plugins": {"music": {"settings": {"quality": "standard", "volume": 50}}}})
        )
        .is_none());
        assert!(path_matches(
            "plugins.*.settings.trusted",
            "plugins.a-b.settings.trusted"
        ));
        assert!(!path_matches(
            "plugins.*.settings.trusted",
            "plugins.a.settings.trustedness"
        ));
        assert!(!path_matches(
            "plugins.*.settings.trusted",
            "plugins.a.settings"
        ));
        // 原来的写法不变
        assert_eq!(
            field_for("plugins.lol.enabled").map(|f| f.path),
            Some("plugins.*")
        );
    }

    /// 内置浏览器的开关有说明、在“设置 → 浏览器”；扩展和待卸载的记录不给她改（ADR 038）。
    #[test]
    fn browser_switch_is_documented_and_extensions_stay_internal() {
        let field = field_for("browser.enabled").expect("browser.enabled 要有说明");
        assert_eq!(field.path, "browser.enabled");
        assert_eq!(field.page, "设置 → 浏览器");
        assert!(
            field.description.contains("browser.*") && field.description.contains("下一段对话")
        );
        assert!(field_for("browser.extensions").is_none());
        assert!(internal_for("browser.extensions").is_some());
        assert!(internal_for("browser.pendingUninstall").is_some());
        assert!(internal_for("browser.enabled").is_none());
        let e = effects(vec!["browser.enabled".into()], false);
        assert_eq!(e.summary, "已保存，立即生效");
        assert_eq!(e.locations[0].page, "设置 → 浏览器");
        for (_, reason) in INTERNAL.iter().filter(|(p, _)| p.starts_with("browser")) {
            assert!(
                reason.contains("扩展") && !reason.contains("插件"),
                "{reason}"
            );
        }
    }

    /// ADR 073 验收的完备性：默认设置的每个不在 INTERNAL 里的叶子都在配置目录（`kotone.*`）里，目录里每一项的说明都不空。
    #[test]
    fn every_leaf_is_in_the_registry_with_a_description() {
        let registry = super::super::registry::kotone();
        let mut paths = Vec::new();
        leaves(&default_json(), "", &mut paths);
        for path in &paths {
            if internal_for(path).is_some() {
                continue;
            }
            let entry = registry
                .by_path(path)
                .unwrap_or_else(|| panic!("{path} 不在配置目录里"));
            assert!(
                !entry.spec.description.trim().is_empty(),
                "{} 的说明是空的",
                entry.key()
            );
        }
        for entry in registry.entries() {
            assert!(!entry.spec.description.trim().is_empty(), "{}", entry.key());
            assert!(!entry.spec.label.trim().is_empty(), "{}", entry.key());
        }
        // 说明表里每一行都登记了，键是 kotone. + 路径的 snake_case，种类、生效方式、位置照这一行
        for field in FIELDS {
            let entry = registry.by_path(field.path).expect(field.path);
            assert_eq!(entry.settings_path(), Some(field.path));
            assert_eq!(
                entry.key(),
                super::super::registry::settings_key(field.path)
            );
            assert_eq!(entry.spec.effect, field.effect, "{}", field.path);
            assert_eq!(entry.page.as_deref(), Some(field.page));
            assert!(entry.spec.common, "说明表上的都在设置页上");
            if !field.values.is_empty() && entry.spec.kind == super::super::FieldKind::Enum {
                let options: Vec<&str> = field.values.iter().map(|(v, _)| *v).collect();
                assert_eq!(entry.spec.options, options, "{}", field.path);
            }
        }
        assert_eq!(
            registry.get("kotone.hotkey_backend").unwrap().spec.kind,
            super::super::FieldKind::Enum
        );
        assert_eq!(
            registry.get("kotone.vad_silence_ms").unwrap().spec.kind,
            super::super::FieldKind::Number
        );
        assert_eq!(
            registry
                .get("kotone.tool_service.enabled")
                .unwrap()
                .spec
                .effect,
            Effect::RestartApp
        );
        assert_eq!(
            registry.get("kotone.hotkeys.bindings").unwrap().spec.kind,
            super::super::FieldKind::Json
        );
    }

    /// 当前 0.2.0 配置目录契约：`FIELDS`、`INTERNAL`、`PLAYER_ONLY` 与 `AGENT_SETTABLE` 无重复键、字段完整且类型安全。
    #[test]
    fn fields_and_agent_settable_satisfy_current_contract() {
        use super::super::FieldKind;
        use std::collections::BTreeSet;

        let registry = super::super::registry::kotone();

        let mut field_paths = BTreeSet::new();
        for field in FIELDS {
            assert!(!field.path.trim().is_empty(), "FIELDS 路径不能为空");
            assert!(
                field_paths.insert(field.path),
                "FIELDS 存在重复路径：{}",
                field.path
            );
            assert!(!field.label.trim().is_empty(), "{} 缺少 label", field.path);
            assert!(
                !field.description.trim().is_empty(),
                "{} 缺少 description",
                field.path
            );
            assert!(
                !field.page.trim().is_empty(),
                "{} 缺少位置 page",
                field.path
            );
        }

        let mut internal_paths = BTreeSet::new();
        for (path, how) in INTERNAL {
            assert!(!path.trim().is_empty(), "INTERNAL 路径不能为空");
            assert!(internal_paths.insert(*path), "INTERNAL 重复路径：{path}");
            assert!(!how.trim().is_empty(), "INTERNAL {path} 缺少说明");
            assert!(
                !field_paths.contains(path),
                "{path} 同时出现在 FIELDS 和 INTERNAL"
            );
        }

        let mut player_only_paths = BTreeSet::new();
        for path in PLAYER_ONLY {
            assert!(!path.trim().is_empty());
            assert!(
                player_only_paths.insert(*path),
                "PLAYER_ONLY 重复路径：{path}"
            );
        }

        let mut settable_keys = BTreeSet::new();
        for key in AGENT_SETTABLE {
            assert!(
                settable_keys.insert(*key),
                "AGENT_SETTABLE 存在重复键：{key}"
            );
            let entry = registry
                .get(key)
                .unwrap_or_else(|| panic!("AGENT_SETTABLE 中的 {key} 不在配置目录里"));
            assert!(!entry.spec.label.trim().is_empty(), "{key} 缺少 label");
            assert!(
                !entry.spec.description.trim().is_empty(),
                "{key} 缺少 description"
            );
            assert!(
                !matches!(
                    entry.spec.kind,
                    FieldKind::Directory | FieldKind::File | FieldKind::Secret | FieldKind::Json
                ),
                "AGENT_SETTABLE 中的 {key} 类型不安全：{:?}",
                entry.spec.kind
            );
            if entry.spec.kind == FieldKind::Number {
                assert!(
                    entry.spec.min.is_some() && entry.spec.max.is_some(),
                    "AGENT_SETTABLE 数值项 {key} 必须有上下限"
                );
            }
            if let Some(path) = entry.settings_path() {
                if entry.spec.common {
                    assert!(
                        field_paths.contains(path),
                        "AGENT_SETTABLE 设置页项 {key} ({path}) 不在 FIELDS 中"
                    );
                }
                assert!(
                    !PLAYER_ONLY.iter().any(|p| path_matches(p, path)),
                    "AGENT_SETTABLE 不得包含 PLAYER_ONLY 项：{key}"
                );
                assert!(
                    internal_for(path).is_none(),
                    "AGENT_SETTABLE 不得包含 INTERNAL 项：{key}"
                );
            }
        }

        // 说话队列模块自注册项不在设置页上，`settings.describe` 不列它们
        assert!(describe(Some("合并"))
            .iter()
            .all(|f| !f.path.starts_with("output.speech")));
    }

    /// 第 4 步 9e-2：“现有插件”那一段照交来的清单生成，每个插件写成 `<id>（<名字>`（她照它认、写 `plugins.<id>.enabled`），带默认开关、
    /// 清单的一句话、数据开关（有风险说明的只写在哪看，不抄原文）、设置的短名；没交时没有这一段，和说明表里的一样。
    #[test]
    fn the_plugin_list_follows_the_manifests() {
        let empty = plugins_description(&[]);
        assert_eq!(
            empty,
            FIELDS
                .iter()
                .find(|f| f.path == PLUGINS)
                .unwrap()
                .description
        );
        assert!(!empty.contains("现有插件"));
        let plugins = [
            PluginGuide {
                id: "alpha".into(),
                name: "甲".into(),
                enabled_by_default: true,
                description: "做甲的事。".into(),
                sources: vec![
                    SourceGuide {
                        id: "net".into(),
                        name: "联网".into(),
                        description: "查网上的数据".into(),
                        enabled_by_default: false,
                        risky: true,
                    },
                    SourceGuide {
                        id: "local".into(),
                        name: "读本机".into(),
                        description: String::new(),
                        enabled_by_default: true,
                        risky: false,
                    },
                ],
                settings: vec!["path".into(), "volume".into()],
            },
            PluginGuide {
                id: "beta".into(),
                name: "乙".into(),
                enabled_by_default: false,
                description: "做乙的事".into(),
                ..PluginGuide::default()
            },
        ];
        let text = plugins_description(&plugins);
        assert_eq!(
            text,
            format!(
                "{}现有插件：alpha（甲，默认开：做甲的事；数据开关 sources.net“联网”：查网上的数据（默认关；有风险说明，在插件页的“风险和许可”里，开不开由玩家决定），sources.local“读本机”（默认开）；它的设置在 plugin.alpha.*（path、volume））；beta（乙，默认关：做乙的事）。{}",
                plugins_intro!(),
                plugins_outro!()
            )
        );
        // 去掉“现有插件”那一段就是说明表里的
        let start = text.find("现有插件：").unwrap();
        let end = text.find("。关掉插件").unwrap();
        assert_eq!(
            format!("{}{}", &text[..start], &text[end + "。".len()..]),
            empty
        );
    }
}
