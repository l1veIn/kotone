//! 升级到 0.2.0（ADR 072）：0.2.0 是一次性断点，改了名的不留旧名，升级时按对照表把玩家存下的东西改写成新名字。
//!
//! - **入口**（ADR 072“什么时候跑、跑之前做什么”，第 4 步 10b）：读配置以前 [`backup_before_reading`]——0.2 以前的配置
//!   （`configVersion` 小于 [`CONFIG_VERSION`]）先整份备份（[`backup`]；读配置这一步就会写盘：读不懂的配置改名 `.bad`、旧的“当前
//!   游戏配置”记进 `last-game.json`），读完 [`to_0_2`] 跑设置那几样迁移、写 `configVersion: 2`；读配置时的旧写法迁移
//!   一个入口 [`read_file_json`] / [`read_settings`]（以前在 `settings.rs` 里的那些挪进了 [`old_config`]）；给“0.2.0 变了什么”
//!   那一页记的几笔怎么存在 [`notes`]。
//! - 对照表（ADR 058 第 2 期：能力合并、改名；ADR 061 第 2 期：自动化程序里的输出函数改名），和用到它的几处改写。
//!
//! - **她的工具名**（[`RENAMED_TOOLS`]）：伙伴的 `speak` 改名 `say`；`companion.read_chat` 改名 `game_chat.read`（ADR 061 第 4 期：
//!   读游戏聊天成了地基输出的入口，外部 Agent 也用新名字）；游戏语音的 `voice_chat.*` 改名 `game-voice.*`、`voice_chat.say` 成了
//!   入口 `game_voice.say`（第 4 步 3b，ADR 068）；网易云音乐的 `music` 改名 `music.player`（第 4 步 4a）。热键表里绑的读配置时改（[`rename_hotkey_tools`]），玩家存下的程序里的
//!   `tool("旧名", …)` 和程序一起改写（`kotone_script::upgrade::program_source`，标“已按新名字改写”）。（外部 Agent 的 `agent.reply` 也并进了 `say`，但它只在
//!   工具服务里、玩家这边没存过它，不用改写）。存下来的对话里她以前的 `speak` 调用（界面照它画“她说出口的话”、模型照它
//!   接着聊）、她的权限表里玩家给 `speak` 设的规则（[`settings`]，072 之前不能让规则失效），读的时候改成新名字。
//! - **自动化程序里的函数名**（[`RENAMED_LUA_FUNCTIONS`]，ADR 061 第 2 期）：`toast` → `danmaku`、`push` → `line`；`say` 的选项
//!   `toast = true`（语音和弹幕同时出现）跟着叫 `danmaku = true`（[`RENAMED_LUA_OPTIONS`]）。`push(text)` 以前只收一句话，
//!   `line(text)` 也是，参数的样子没变（`card{…}` 是新加的）。玩家存下的自动化（`automations.json`）和执行记录里的程序
//!   （提醒、排着的、历史）读的时候改写（`kotone_script::upgrade::program_source`），改写过的存回去；调的工具不变，玩家的确认照留。“那条标‘已按新
//!   名字改写’”是 072 那一页的事。
//!
//! - **挪了位置的设置**（[`MOVED_SETTINGS`]，ADR 061 第 5 期）：输出的设置（回答方式、弹幕的样子、悬浮窗）从 `assistant.*`
//!   挪到 `output.*`。读配置时照旧位置的值迁过来（[`move_output_settings`]，玩家看到的不变），旧位置的去掉；新位置已经有的
//!   照新位置。只为旧版本能读留着的 `assistant.danmakuDurationMs`（滚动早就按距离和速度算）不再要，读的时候丢掉
//!   （[`DROPPED_SETTINGS`]）。她和外部 Agent 的 `settings.update` 写旧路径时不收，告诉新路径（[`moved_setting_in_patch`]）。
//!
//! **留给 ADR 072 的备忘**：ADR 072 的搬迁表说输出的样子、气泡、弹幕这几项升级到 0.2.0 时恢复默认。ADR 061 第 5 期没做 072，
//! 先照旧位置的值迁过来（[`move_output_settings`]）；072 实现升级入口时在这里决定：要恢复默认就在升级那一次不迁（把
//! [`MOVED_SETTINGS`] 里的旧值直接丢掉），并在“变了什么”那一页列出来。
//!
//! **又一条给 ADR 072 的备忘**：玩家存的自动化 / 热键里 `tool("settings.update", {patch={assistant={…}}})` 写了旧输出路径
//! （[`MOVED_SETTINGS`]）或不再用的路径（[`DROPPED_SETTINGS`]）的，现在运行时被拒（报错里有新路径，[`stale_setting_in_patch`]）；
//! 072 改写玩家源码时要不要顺手把这些路径改成新的，到时候定。

#[path = "upgrade_backup.rs"]
pub mod backup;
#[path = "upgrade_notes.rs"]
pub mod notes;
#[path = "upgrade_old_config.rs"]
pub mod old_config;

// ---------- 入口（ADR 072“什么时候跑、跑之前做什么”） ----------

/// 0.2.0 起配置的版本（`Settings::config_version`、`config.json` 的 `configVersion`）。没有这一项（读进来是 0）、或者比它小的
/// 是 0.2 以前的配置。
pub const CONFIG_VERSION: u32 = 2;

/// `Settings::config_version` 的默认（新装、设置里没写这一项时）：[`CONFIG_VERSION`]。
pub fn current_config_version() -> u32 {
    CONFIG_VERSION
}

/// 是 0.2 以前的配置（`configVersion` 小于 [`CONFIG_VERSION`]）：存盘时不写这一项（升级以前存一次照样认得出）。
pub fn is_before_0_2(version: &u32) -> bool {
    *version < CONFIG_VERSION
}

/// 读配置文件里的 JSON（合并默认值以前）：没写 `configVersion` 的记成 0（0.2 以前的配置），再跑读旧写新的那几样迁移
/// （[`old_config`]，为什么每次读都跑见那里）和挪了位置的输出设置（[`move_output_settings`]）。顺序就是以前 `settings.rs` 里的顺序。
pub fn read_file_json(user: &mut serde_json::Value) {
    if let Some(object) = user.as_object_mut() {
        object
            .entry(CONFIG_VERSION_KEY)
            .or_insert_with(|| serde_json::Value::from(0));
    }
    old_config::park_retired_voice_input_json(user);
    old_config::migrate_legacy_upgrade_json(user);
    old_config::migrate_call_hotkey_json(user);
    old_config::migrate_call_idle_json(user);
    old_config::migrate_call_mode_json(user);
    old_config::migrate_plugins_json(user);
    // 热键表的迁移留在 `hotkey_bindings`（要用它自己那几个镜像字段的规矩，测试也在那边），从这里调
    crate::hotkey_bindings::migrate_hotkeys_json(user);
    // 输出设置从 `assistant.*` 挪到 `output.*`（ADR 061 第 5 期）：旧位置的值迁过来
    move_output_settings(user);
}

/// 读进设置以后（合并了默认值）：旧的引擎 id 换成现在的（[`old_config::migrate_legacy_engine_ids`]），改了名的工具跟到新名字上
/// （[`settings`]）。
pub fn read_settings(settings: &mut crate::settings::Settings) {
    old_config::migrate_legacy_engine_ids(settings);
    self::settings(settings);
}

/// 启动时设置这一步的结果（[`to_0_2`]）。
#[derive(Debug)]
pub struct Upgraded {
    /// 升级以前的备份（[`backup_before_reading`] 做的，原样带回来）；不是 0.2 升级（新装、已经升过）时是 None。
    pub backup: Option<backup::Backup>,
    /// 改设置的那几样给“变了什么”的几笔（存上了才有）。
    pub notes: Vec<notes::Said>,
    /// 迁移本身出错了（`migrate` 返回 Err，例如崩了被接住）：设置一点没动、没写版本号、没存，下次启动再跑。
    pub migrate_error: Option<String>,
    /// 存不上：为什么（这次不记，下次启动再试）。
    pub save_error: Option<String>,
}

/// 启动时、**读配置以前**（ADR 072“跑之前先备份”）：`config`（`<KOTONE_HOME>/config.json`）是 0.2 以前写的（文件里的 `configVersion`
/// 没写或小于 [`CONFIG_VERSION`]）就把 `KOTONE_HOME` 整份备份进 `backup-before-0.2/`（模型和缓存除外，已经有了就不覆盖，复制不成
/// 记着、照样往下走；盘上地方不够就不备份，[`backup::before_0_2`]，`free` 是盘上还剩多少）。没有配置（新装）、已经是 0.2 的：
/// 不备份，None。在读配置以前做，是因为读配置这一步就会写盘（读不懂的改名 `.corrupt`、写默认配置，旧的“当前游戏配置”记进
/// `last-game.json`）。上一次复制完了没改成名的，不管哪一版都只重试改名（[`backup::retry_rename`]）。
pub fn backup_before_reading(
    config: &std::path::Path,
    free: backup::Space<'_>,
) -> Option<backup::Backup> {
    let home = config.parent()?;
    // 上一次复制完了、只是没改成名的：不管配置是哪一版，只重试改名
    if let Some(renamed) = backup::retry_rename(home) {
        return Some(renamed);
    }
    let text = std::fs::read_to_string(config).ok()?;
    let version = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(raw) => raw
            .get(CONFIG_VERSION_KEY)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        // JSON 读不懂（读配置时会改名 `.corrupt`、照默认、写上 2，以后再也不会备份）：原文里写着 `configVersion` 的当是 0.2 写的，
        // 没写的当 0.2 以前的（备份里有这份坏的配置和别的数据）
        Err(_) if text.contains(&format!("\"{CONFIG_VERSION_KEY}\"")) => u64::from(CONFIG_VERSION),
        Err(_) => 0,
    };
    (version < u64::from(CONFIG_VERSION)).then(|| backup::before_0_2(home, free))
}

/// 配置文件里写版本的那一项。
pub const CONFIG_VERSION_KEY: &str = "configVersion";

/// 启动时的升级入口（ADR 072）：`config` 是 `<KOTONE_HOME>/config.json`，`settings` 是刚读进来的设置，`backup` 是读配置以前
/// [`backup_before_reading`] 做的备份。每次启动都跑（各步自己记着搬过没有，插件这次没读进来的下次启动再搬，版本号不挡它们）。
///
/// - 跑 [`upgrade_on_start`]：设置那几样迁移（`migrate`），写上 `configVersion: 2`，有改动只存一次；
/// - **迁移在一份拷贝上做**（第 4 步 10b 审查）：`migrate` 返回 Err（崩了被接住）时 `settings` 一点不动、不写版本号、不存，下次
///   启动整个再跑；成功了才换回来。存不上时内存里的已经是迁移以后的（这次不记，下次启动再试）。
pub fn to_0_2(
    config: &std::path::Path,
    settings: &mut crate::settings::Settings,
    backup: Option<backup::Backup>,
    migrate: impl FnOnce(&mut crate::settings::Settings) -> Result<(bool, Vec<notes::Said>), String>,
) -> Upgraded {
    let mut next = settings.clone();
    let mut migrate_error = None;
    let result = upgrade_on_start_checked(config, &mut next, |s| {
        migrate(s).inspect_err(|error| migrate_error = Some(error.clone()))
    });
    let (notes, save_error) = match result {
        Ok(notes) => (notes, None),
        // 迁移出错：拷贝丢掉
        Err(_) if migrate_error.is_some() => (Vec::new(), None),
        Err(error) => (Vec::new(), Some(error)),
    };
    if migrate_error.is_none() {
        *settings = next;
    }
    Upgraded {
        backup,
        notes,
        migrate_error,
        save_error,
    }
}

/// 挪了位置的设置（ADR 061 第 5 期）：（旧路径，新路径），点分、camelCase（和 `config::foundation` 的说明表一样）。
pub const MOVED_SETTINGS: &[(&str, &str)] = &[
    ("assistant.defaultDelivery", "output.defaultDelivery"),
    (
        "assistant.danmakuSpeedPxPerSec",
        "output.danmaku.speedPxPerSec",
    ),
    ("assistant.danmakuFontSize", "output.danmaku.fontSize"),
    ("assistant.danmakuTopOffsetPx", "output.danmaku.topOffsetPx"),
    ("assistant.danmakuColor", "output.danmaku.color"),
    ("assistant.danmakuEmote", "output.danmaku.emote"),
    ("assistant.bubble", "output.bubble"),
];

/// 不再要的设置（读的时候丢掉）。`agent.matchRecap`（对局复盘的开关）：ADR 069 第 3 期复盘成了游戏库自带的自动化，开关就是
/// 那条自动化的开关；玩家关过的，升级时恢复默认（开），“变了什么”那一页记一笔（[`match_recap_note`]）。`activeProfileId`（“当前
/// 游戏配置”）：ADR 069 第 4 期游戏配置删了，“当前在玩哪个游戏”由游戏库的状态回答（前台认得的游戏，没有就最早开的那个），
/// 不用搬、不记“变了什么”（玩家原来改它只为切热词、聊天键，现在跟着游戏自动切）。`agent.autoCards.enabled`（旧的“自动卡片”
/// 总开关）：ADR 068 收尾（第 4 步 9b）删了插件的推送，插件的卡片都成了它自带的自动化（默认开）；玩家关过的，升级时恢复默认，
/// “变了什么”那一页记一笔（[`auto_cards_note`]），不替玩家关自动化。
pub const DROPPED_SETTINGS: &[&str] = &[
    "assistant.danmakuDurationMs",
    MATCH_RECAP,
    ACTIVE_PROFILE,
    AUTO_CARDS_ENABLED,
];

/// 旧的“自动卡片”总开关（ADR 039 D3；ADR 068 收尾删掉）。
pub const AUTO_CARDS_ENABLED: &str = "agent.autoCards.enabled";

/// 当前游戏配置以前的设置（ADR 069 第 4 期删掉）。
pub const ACTIVE_PROFILE: &str = "activeProfileId";

/// 对局复盘以前的开关（ADR 069 第 3 期删掉）。
pub const MATCH_RECAP: &str = "agent.matchRecap";

/// 升级（ADR 072，ADR 069 第 3 期）：配置文件原文（读进来的设置里已经丢掉了这一项）里存过对局复盘的开关 `agent.matchRecap`
/// 就返回 `Some`（存盘以后就没了，所以只记一次）：里面是给“0.2.0 变了什么”那一页的一笔（玩家关过它才有，开着的恢复默认
/// 看不出变化），没关过是 `Some(None)`。没存过是 None。
pub fn match_recap_note(raw_config: &serde_json::Value) -> Option<Option<notes::Said>> {
    let value = get_path(raw_config, MATCH_RECAP)?;
    Some((value == &serde_json::Value::Bool(false)).then(|| {
        notes::Said::reset("对局复盘的开关恢复了默认（开）：复盘现在是游戏库自带的自动化“游戏关了就整理这一局”，不想要在游戏库的插件页或「自动化」页关掉它")
    }))
}

/// 旧的“自动卡片”总开关关过的那一笔（[`auto_cards_note`]）。这个开关只在 0.2.0-rc.8、rc.9 的「角色 → 交互」里有（叫“发自动卡片”），
/// rc.10 起界面上没了、旧值只管插件那排开关的默认；“0.2.0 变了什么”那一页“恢复了默认的”那一条照同一个说法写（第 4 步 10c 审查）。
/// 引用的是玩家认得的旧名字（术语表“交互”那一行也这么写），terminology 的扫描放行这一句。
pub const AUTO_CARDS_OFF_NOTE: &str = "你以前关过“自动卡片”（0.2.0-rc.8、rc.9 在「角色 → 交互」里的那个开关）：插件的卡片现在是它自带的自动化，默认开，不想要可以在「自动化」页关掉";

/// 升级（ADR 072，ADR 068 收尾）：配置文件原文里存过旧的“自动卡片”总开关 `agent.autoCards.enabled` 就返回 `Some`（存盘以后
/// 就没了，所以只记一次）：玩家关过（false）时里面是给“0.2.0 变了什么”那一页的一笔——以前它关着时内置插件只有卡片的那些推送
/// 都算关着，现在它们是插件自带的自动化、默认开；开着的恢复默认看不出变化，是 `Some(None)`。没存过是 None。
pub fn auto_cards_note(raw_config: &serde_json::Value) -> Option<Option<notes::Said>> {
    let value = get_path(raw_config, AUTO_CARDS_ENABLED)?;
    Some(
        (value == &serde_json::Value::Bool(false)).then(|| notes::Said::reset(AUTO_CARDS_OFF_NOTE)),
    )
}

/// 启动时的设置升级（ADR 072）：读进设置以后、任何一次存盘以前调（[`to_0_2`] 在它前面先备份）。先读配置文件原文（对局复盘的旧开关
/// 只在原文里，读进来的设置已经丢掉了它、存一次就没了，[`match_recap_note`]），再跑 `migrate`（别的几样迁移：改了设置返回 true，
/// 带上给“变了什么”那一页的几笔），0.2 以前的配置写上 `configVersion: 2`（[`CONFIG_VERSION`]），有改动就只存一次。存好了返回那几笔
/// （调用方记进“变了什么”）；存不上返回 Err（这次不记，下次启动再试）。
pub fn upgrade_on_start(
    config: &std::path::Path,
    settings: &mut crate::settings::Settings,
    migrate: impl FnOnce(&mut crate::settings::Settings) -> (bool, Vec<notes::Said>),
) -> Result<Vec<notes::Said>, String> {
    upgrade_on_start_checked(config, settings, |s| Ok(migrate(s)))
}

/// [`upgrade_on_start`]，`migrate` 可能出错：出错时到此为止（不写版本号、不存），返回那个错。
fn upgrade_on_start_checked(
    config: &std::path::Path,
    settings: &mut crate::settings::Settings,
    migrate: impl FnOnce(&mut crate::settings::Settings) -> Result<(bool, Vec<notes::Said>), String>,
) -> Result<Vec<notes::Said>, String> {
    let raw = std::fs::read(config)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let recap = raw.as_ref().and_then(match_recap_note);
    let auto_cards = raw.as_ref().and_then(auto_cards_note);
    let (changed, mut notes) = migrate(settings)?;
    let versioned = is_before_0_2(&settings.config_version);
    settings.config_version = CONFIG_VERSION;
    if !changed && !versioned && recap.is_none() && auto_cards.is_none() {
        return Ok(notes);
    }
    crate::settings::save_to(config, settings)?;
    notes.extend(recap.flatten());
    notes.extend(auto_cards.flatten());
    Ok(notes)
}

/// 读配置（`settings::load_from`，合并默认值以前）：[`MOVED_SETTINGS`] 旧位置的值迁到新位置（新位置已经有的照新位置），
/// 旧位置的去掉；[`DROPPED_SETTINGS`] 去掉。
pub fn move_output_settings(user: &mut serde_json::Value) {
    for (old, new) in MOVED_SETTINGS {
        if let Some(value) = take_path(user, old) {
            if get_path(user, new).is_none() {
                set_path(user, new, value);
            }
        }
    }
    for old in DROPPED_SETTINGS {
        take_path(user, old);
    }
}

/// `settings.update` 的补丁写了挪走的旧路径或不再用的路径：拒绝的说法（挪走的告诉新路径，不再用的说已不再使用）。都没写是
/// None。以前插件的推送开关 `plugins.<id>.pushes`（ADR 068 收尾删了推送；字段只给升级读）也不收：写了照收却什么都不变，
/// 告诉去看插件自带的自动化。
pub fn stale_setting_in_patch(patch: &serde_json::Value) -> Option<String> {
    if let Some((old, new)) = moved_setting_in_patch(patch) {
        return Some(format!("{old} 已挪到 {new}（Kotone 0.2.0），请改写 {new}"));
    }
    if let Some(id) = patch
        .get("plugins")
        .and_then(|p| p.as_object())
        .and_then(|plugins| plugins.iter().find(|(_, v)| v.get("pushes").is_some()))
        .map(|(id, _)| id)
    {
        return Some(format!(
            "plugins.{id}.pushes 已不再使用（Kotone 0.2.0，插件以前的这排开关删了）：插件的卡片和提醒是它自带的自动化，\
             用 automation.list 看有哪些、开着没有，参数用 config.search automation.{id}.* 查、config.set 调；\
             整条不要了请玩家在「自动化」页关掉，或交给后台用 automation.delete 关（插件带的只会关掉、不会删）"
        ));
    }
    DROPPED_SETTINGS
        .iter()
        .find(|old| get_path(patch, old).is_some())
        .map(|old| format!("{old} 已不再使用（Kotone 0.2.0），请去掉这一项"))
}

/// 第 4 步 10c：玩家存的自动化程序里用 `settings.update` 写 0.2.0 不再认的设置（[`stale_settings_in_source`]）的那一次检查，
/// 只看不改（`kotone_script::library::AutomationLibrary::scan_once`；做过的记在自动化库的存盘文件里，只做一次）。
pub const MIGRATION_072_STALE_SETTINGS: &str = "072-stale-settings";

/// 改设置的那个工具的名字（[`stale_settings_in_source`] 认它）。
pub const SETTINGS_UPDATE: &str = crate::catalog::host::foundation::TOOL_SETTINGS_UPDATE;

/// 补丁里写到的 0.2.0 不再认的设置，每一项一句“写了什么、该怎么改”（[`MOVED_SETTINGS`]、[`DROPPED_SETTINGS`]、插件以前的
/// `plugins.<id>.pushes`；[`stale_setting_in_patch`] 只说第一项、给她和外部 Agent 看，这里全列、给“0.2.0 变了什么”那一页）。
pub fn stale_settings_in_patch(patch: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    for (old, new) in MOVED_SETTINGS {
        if get_path(patch, old).is_some() {
            out.push(format!("{old} 改成 {new}"));
        }
    }
    for old in DROPPED_SETTINGS {
        if get_path(patch, old).is_some() {
            out.push(format!("{old} 不再使用，去掉"));
        }
    }
    if let Some(plugins) = patch.get("plugins").and_then(|p| p.as_object()) {
        for (id, value) in plugins {
            if value.get("pushes").is_some() {
                out.push(format!("plugins.{id}.pushes {PUSHES_GONE}"));
            }
        }
    }
    out
}

/// 插件以前的推送开关那一项怎么改。
const PUSHES_GONE: &str =
    "不再使用，去掉（插件的卡片和提醒现在是它自带的自动化，在「自动化」页开关、调参数）";

/// 一段程序（玩家存的自动化）里调 `settings.update` 写 0.2.0 不再认的设置的，每一项一句“写了什么、该怎么改”。只看程序的字、
/// 不跑（补丁可能是算出来的）：程序里调了 `settings.update`，又写着旧路径最后那一段的名字（和它上面那一段，例如 `assistant`
/// 和 `danmakuFontSize`；点分的字符串也算）。宁可多说一句——这一笔只是提醒玩家去看，程序不改。
pub fn stale_settings_in_source(source: &str) -> Vec<String> {
    if !source.contains(SETTINGS_UPDATE) {
        return Vec::new();
    }
    let word = |name: &str| has_word(source, name);
    // 旧路径看最后两段（结尾是 `enabled` 的去掉它再看：`agent.autoCards.enabled` 看 `agent`、`autoCards`）
    let mentions = |path: &str| {
        let mut parts: Vec<&str> = path.split('.').collect();
        if parts.len() > 1 && parts.last() == Some(&"enabled") {
            parts.pop();
        }
        parts[parts.len().saturating_sub(2)..]
            .iter()
            .all(|part| word(part))
    };
    let mut out = Vec::new();
    for (old, new) in MOVED_SETTINGS {
        if mentions(old) {
            out.push(format!("{old} 改成 {new}"));
        }
    }
    for old in DROPPED_SETTINGS {
        if mentions(old) {
            out.push(format!("{old} 不再使用，去掉"));
        }
    }
    if word("plugins") && word("pushes") {
        out.push(format!("plugins.<插件>.pushes {PUSHES_GONE}"));
    }
    out
}

/// `name` 在 `text` 里作为一个完整的名字出现（前后不是字母、数字、下划线）。
fn has_word(text: &str, name: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

/// 自动化的程序里写了不再认的设置：去哪改（[`stale_settings_note`]）。
pub const STALE_FIX_IN_AUTOMATION: &str = "程序没改，去「自动化」页照着改";
/// 留着的旧“调工具”热键（参数在界面上改不了）写了不再认的设置：怎么办（[`stale_settings_note`]）。
pub const STALE_FIX_IN_HOTKEY: &str =
    "这条热键的参数在界面上改不了：去「设置 → 热键」删掉它，照着写一条自动化再绑上";

/// 用 `settings.update` 写了不再认的设置的那一条（`owner`，例如“自动化「…」”）给“0.2.0 变了什么”的一笔：哪几项、该怎么改，
/// `fix` 是去哪改（[`STALE_FIX_IN_AUTOMATION`] / [`STALE_FIX_IN_HOTKEY`]）。算“别的变化”：没改写，玩家照着改一下才照旧。
pub fn stale_settings_note(owner: &str, fixes: &[String], fix: &str) -> notes::Said {
    notes::Said::changed(format!(
        "{owner}用 settings.update 写的设置 0.2.0 不认了，跑到那一句会被拒：{}。{fix}",
        fixes.join("；")
    ))
}

/// `settings.update` 的补丁写了挪走的旧路径：（旧路径，新路径）。没写是 None。
pub fn moved_setting_in_patch(patch: &serde_json::Value) -> Option<(&'static str, &'static str)> {
    MOVED_SETTINGS
        .iter()
        .find(|(old, _)| get_path(patch, old).is_some())
        .copied()
}

fn get_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    path.split('.').try_fold(value, |v, key| v.get(key))
}

fn take_path(value: &mut serde_json::Value, path: &str) -> Option<serde_json::Value> {
    let (parent, last) = match path.rsplit_once('.') {
        Some((parent, last)) => (
            parent.split('.').try_fold(value, |v, key| v.get_mut(key))?,
            last,
        ),
        None => (value, path),
    };
    parent.as_object_mut()?.remove(last)
}

fn set_path(value: &mut serde_json::Value, path: &str, new: serde_json::Value) {
    let mut keys = path.split('.').peekable();
    let mut at = value;
    while let Some(key) = keys.next() {
        let Some(object) = at.as_object_mut() else {
            return;
        };
        if keys.peek().is_none() {
            object.insert(key.to_string(), new);
            return;
        }
        at = object
            .entry(key.to_string())
            .or_insert_with(|| serde_json::json!({}));
    }
}

/// 她改了名的工具：（旧名，新名）。
pub const RENAMED_TOOLS: &[(&str, &str)] = &[
    ("speak", "say"),
    // ADR 061 第 4 期：读游戏聊天成了地基输出的入口
    ("companion.read_chat", "game_chat.read"),
    // 开黑语音搬上插件桥并去掉 [[methods]]：工具统一为 game-voice.*（含 game-voice.say）。参数前后一样
    // （say `{text}`、default_mic `{use}`，别的不带参数），热键、程序、权限规则照对照表改写
    ("voice_chat.say", "game-voice.say"),
    ("game_voice.say", "game-voice.say"),
    ("voice_chat.status", "game-voice.status"),
    ("voice_chat.install", "game-voice.install"),
    ("voice_chat.default_mic", "game-voice.default_mic"),
    ("voice_chat.test", "game-voice.test"),
    // 第 4 步 4a（ADR 068）：网易云音乐搬上插件桥，她放歌的工具 music 改叫 music.player（参数一样：action、query、from、
    // playlist、value），热键、程序、权限规则照对照表改写。音乐页的 music.* 名字没变
    ("music", "music.player"),
    // 第 4 步 6c（ADR 071“删掉的”）：伙伴的“开始听某个程序”并进地基的 hearing.listen_app（能力目录，伙伴和插件两个出口）。
    // 参数照旧能用（app、languages；新加的 stop 可以不写），热键、程序、权限规则、存下的对话照对照表改写
    ("voice.listen.start", "hearing.listen_app"),
];

/// 删掉了、不会再回来的本体工具（ADR 069 第 4 期：游戏中心的 `game.*`、游戏配置的 `profiles.*`；ADR 070 第 1 期：识别记录的
/// `history.*`、文字处理的 `postprocess.*`，搬进了语音输入插件；ADR 071 第 3 期：伙伴的“不听了”、同传显示一句的旧工具）：
/// （旧名，现在去哪儿）。
/// 和插件关着、第三方插件还没连上不一样（那些下次启动可能就有了）：绑了它们的热键升级时去掉、记一笔“这个工具没了”
/// （`kotone_script::upgrade::two_kinds_of_hotkeys`），玩家存下的程序里调它们的记一笔（`AutomationLibrary::rename_events`）。
/// 参数和结果都不一样，不自动改成新工具。
pub const REMOVED_TOOLS: &[(&str, &str)] = &[
    ("game.list", "游戏库插件的 game-library.state"),
    ("game.state", "游戏库插件的 game-library.state"),
    ("game.focus", "游戏库插件的 game-library.focus"),
    ("game.launch", "游戏库插件的 game-library.launch"),
    ("game.close", "游戏库插件的 game-library.close"),
    ("game.installed", "游戏库插件的 game-library.find"),
    ("profiles.list", "游戏库插件（左侧栏「游戏库」）"),
    ("profiles.save", "游戏库插件（左侧栏「游戏库」）"),
    ("profiles.delete", "游戏库插件（左侧栏「游戏库」）"),
    ("history.list", "语音输入插件的 voice-input.records"),
    (
        "history.delete",
        "语音输入插件的 voice-input.records.delete",
    ),
    ("history.clear", "语音输入插件的 voice-input.records.clear"),
    (
        "postprocess.processors",
        "语音输入插件的 voice-input.status",
    ),
    ("postprocess.test", "语音输入插件的 voice-input.try"),
    // 第 4 步 6c（ADR 071“删掉的”）：伙伴的“不听了”并进 hearing.listen_app（参数不一样：要写 stop = true，不自动改）；同传显示
    // 一句的旧工具删了，显示是地基的输出（她用 card，程序里 card{} / line()）
    (
        "voice.listen.stop",
        "地基的 hearing.listen_app（写 stop = true）",
    ),
    (
        "interpreter.show",
        "地基的输出：card（“这局的同传”卡片）、line（悬浮窗的一行），程序里是 card{} / line()",
    ),
];

/// 升级时改写玩家的自动化、记删掉的工具的那几次（`kotone_script::library::AutomationLibrary::migrate`），每一次一个标识，做过的
/// 记在自动化库的存盘文件里，各做一次：ADR 069 第 4 期（游戏中心的 `game.*` 事件、删掉的 `game.*` / `profiles.*` 等工具）；
/// ADR 071 第 3 期（第 4 步 6c：同传删掉的事件、伙伴的“不听了”、同传显示一句的旧工具）。以前只记“做过一次”（`eventsRenamedIn`），
/// 读成做过 069 那一次——跑过 069 的库照样补上 071 这一次。
pub const MIGRATION_069_4: &str = "069-4";
pub const MIGRATION_071_3: &str = "071-3";
/// 第 4 步 8b-1（ADR 068 英雄联盟第 2 小期）：英雄联盟的等级、装备两种事件 8a 起报得更多了（队友到关键等级、对面每一级、双方每件
/// 成装；哪两种由插件的 `WIDENED_EVENTS` 说），订阅它们的玩家自动化记一笔、附上照以前范围的做法（先加哪几个参数、再在程序开头加哪一句判断；触发条件写不出“或”，不改）。
/// 没有改名、删掉的事件和工具。
pub const MIGRATION_068_8B: &str = "068-8b";

/// [`REMOVED_TOOLS`] 里第 4 步 6c（[`MIGRATION_071_3`]）删的那几个；别的归 [`MIGRATION_069_4`] 那一次记。
pub const REMOVED_IN_071_3: &[&str] = &["voice.listen.stop", "interpreter.show"];

/// 这个删掉的工具归哪一次搬迁记（不是删掉的工具是 None）。
pub fn removed_in(name: &str) -> Option<&'static str> {
    removed_tool(name)?;
    Some(if REMOVED_IN_071_3.contains(&name) {
        MIGRATION_071_3
    } else {
        MIGRATION_069_4
    })
}

/// 这个工具删掉了的话，现在去哪儿（[`REMOVED_TOOLS`]）。
pub fn removed_tool(name: &str) -> Option<&'static str> {
    REMOVED_TOOLS
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, now)| *now)
}

/// 删掉了的工具那一笔怎么说（热键表里的、程序里的都用它）。
pub fn removed_tool_note(name: &str) -> Option<String> {
    removed_tool(name).map(|now| {
        let why = if name.starts_with("history.") || name.starts_with("postprocess.") {
            "把文字处理和识别记录挪进了语音输入插件"
        } else if name.starts_with("voice.listen.") {
            "把伙伴听某个程序的工具并进了地基的“听”"
        } else if name.starts_with("interpreter.") {
            "重做了同传：译文由她用地基的输出显示"
        } else {
            "删了游戏中心和游戏配置"
        };
        format!("{name} 这个工具没了（Kotone 0.2.0 {why}；现在是{now}）")
    })
}

/// 热键表里绑了删掉的工具（[`REMOVED_TOOLS`]）的那几条，升级时各记一笔（宿主在改写自动化触发的那一次记，只记一次）。热键不删，
/// 留在表里、不登记，热键页写原因“这个工具没了”。
pub fn removed_tool_hotkey_notes(bindings: &[crate::hotkey_bindings::Binding]) -> Vec<notes::Said> {
    hotkey_notes(bindings, &|_| true)
}

/// [`removed_tool_hotkey_notes`] 里归 `migration` 那一次记的（[`removed_in`]）：每次搬迁只记自己删的，跑过前一次的库补记后一次的
/// 不重复。
pub fn removed_tool_hotkey_notes_in(
    bindings: &[crate::hotkey_bindings::Binding],
    migration: &str,
) -> Vec<notes::Said> {
    hotkey_notes(bindings, &|tool| removed_in(tool) == Some(migration))
}

fn hotkey_notes(
    bindings: &[crate::hotkey_bindings::Binding],
    wanted: &dyn Fn(&str) -> bool,
) -> Vec<notes::Said> {
    bindings
        .iter()
        .filter_map(|binding| {
            let object = binding.0.as_object()?;
            if object.contains_key("command") || object.contains_key("page") {
                return None;
            }
            let tool = object.get("tool")?.as_str()?;
            if !wanted(tool) {
                return None;
            }
            let note = removed_tool_note(tool)?;
            let key = match binding.key().trim() {
                "" => "没设键".to_string(),
                key => key.to_string(),
            };
            // 工具没了：这条热键按不了（恢复默认那一类：去掉了的）
            Some(notes::Said::reset(format!(
                "热键「{key}」调的 {note}：这条热键还在，但按不了（不登记）；去「设置 → 热键」换一个或删掉"
            )))
        })
        .collect()
}

/// 改了名的自动化 Lua 函数：（旧名，新名）。ADR 061 第 2 期：弹幕、一行字和能力目录用同一个名字。
pub const RENAMED_LUA_FUNCTIONS: &[(&str, &str)] = &[("toast", "danmaku"), ("push", "line")];

/// 这一次改写记成哪个版本（存下的自动化的 `renamedIn`，ADR 072 那一页照它标“已按新名字改写”）。
pub const RENAMED_IN: &str = "0.2.0";

/// 改了名的 Lua 函数选项：（函数，旧键，新键）。`say(x, { toast = true })` → `say(x, { danmaku = true })`。
pub const RENAMED_LUA_OPTIONS: &[(&str, &str, &str)] = &[("say", "toast", "danmaku")];

/// 外部调用方（工具服务、MCP、命令行）还认的旧名字（ADR 061 第 4 期审查后）：（旧名，新名）。照旧能调，解析到新名字，结果里
/// 带一句已经改名（[`deprecation_note`]）；标了已废弃，ADR 072 那一页写明，以后去掉。
pub const DEPRECATED_EXTERNAL_NAMES: &[(&str, &str)] = &[("companion.read_chat", "game_chat.read")];

/// 外部调用方用的这个旧名字现在叫什么（不是旧名字的是 None）。
pub fn deprecated_external(name: &str) -> Option<&'static str> {
    DEPRECATED_EXTERNAL_NAMES
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, new)| *new)
}

/// 用旧名字调了时结果里带的那句话。
pub fn deprecation_note(old: &str, new: &str) -> String {
    format!("{old} 已改名 {new}（Kotone 0.2.0），旧名字已废弃、以后会去掉：请改用 {new}")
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
    rename_hotkey_tools(&mut settings.hotkeys.bindings);
    // ADR 063 第 2 期：快捷指令、运行自动化改成新写法；调工具、打开页面要看工具目录，宿主启动时搬（`kotone_script::upgrade::two_kinds_of_hotkeys`）
    custom_hotkey_forms(&mut settings.hotkeys.bindings);
}

/// 热键表里玩家自己加的“调一个工具”（`{"key", "tool", "args"}`）用了旧名字的，改成新名字（ADR 061 第 4 期：`companion.read_chat`
/// 以前热键能绑）。返回改了几条。
fn rename_hotkey_tools(bindings: &mut [crate::hotkey_bindings::Binding]) -> usize {
    let mut renamed = 0;
    for binding in bindings {
        let Some(object) = binding.0.as_object_mut() else {
            continue;
        };
        if let Some(new) = object
            .get("tool")
            .and_then(serde_json::Value::as_str)
            .and_then(renamed_tool)
        {
            object.insert("tool".into(), serde_json::Value::String(new.into()));
            renamed += 1;
        }
    }
    renamed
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

// ---------- 热键只剩两种（ADR 063 第 2 期；ADR 072 搬迁表的第一版） ----------
//
// 生成自动化的那一步（`two_kinds_of_hotkeys`、`HotkeyUpgrade`）和程序里的函数改名（`program_source`）要用自动化库的类型，
// ADR 067 第 1 期随自动化搬进 `kotone-script` 的 `upgrade`；对照表、热键的新写法、写 Luau 字面量这些不碰自动化的留在这里。

/// 升级生成的自动化的 id 前缀：`hotkey-<热键条目 id>`。
pub const HOTKEY_AUTOMATION_PREFIX: &str = "hotkey-";

/// 旧写法的自己加的热键 → 0.2.0 的写法，不用生成自动化的那两种（ADR 063）：`{say}`（不带 `command`）→ 叫伙伴带一句话
/// `{command: "kotone.call", say}`；`{tool: "automation.run", args: {id, args?}}` → 运行一条自动化 `{automation: id, args?}`。
/// 热键那一行的 `confirmed` 去掉（ADR 063：热键不再单独确认）。别的（已经是新写法的、命令、调工具、打开页面）为 None。
pub fn custom_hotkey_form(
    binding: &crate::hotkey_bindings::Binding,
) -> Option<crate::hotkey_bindings::Binding> {
    use crate::hotkey_custom::{AUTOMATION_FIELD, TOOL_AUTOMATION_RUN};
    use serde_json::Value;
    let object = binding.0.as_object()?;
    let mut out = object.clone();
    if object.contains_key("say") && !object.contains_key("command") {
        out.insert("command".into(), crate::hotkey_bindings::CMD_CALL.into());
    } else if object.get("tool").and_then(Value::as_str) == Some(TOOL_AUTOMATION_RUN)
        && !object.contains_key("command")
    {
        let call = object.get("args").and_then(Value::as_object);
        let id = call
            .and_then(|c| c.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())?;
        if call.is_some_and(|c| c.keys().any(|k| k != "id" && k != "args")) {
            return None;
        }
        let inner = call.and_then(|c| c.get("args")).cloned();
        out.remove("tool");
        out.remove("args");
        out.insert(AUTOMATION_FIELD.into(), id.into());
        if let Some(inner) = inner {
            out.insert("args".into(), inner);
        }
    } else if !object.contains_key("confirmed")
        || object.contains_key("page")
        || (object.contains_key("tool") && !object.contains_key("command"))
    {
        return None;
    }
    out.remove("confirmed");
    Some(crate::hotkey_bindings::Binding(Value::Object(out)))
}

/// 读配置时（[`settings`]）和每次修改（`Settings::reconcile_hotkeys`：她和外部 Agent 照旧写法写进来的）：旧写法的快捷指令、
/// 运行自动化改成新写法（[`custom_hotkey_form`]）。返回改了几条。
pub(crate) fn custom_hotkey_forms(bindings: &mut [crate::hotkey_bindings::Binding]) -> usize {
    let mut changed = 0;
    for binding in bindings {
        if let Some(new) = custom_hotkey_form(binding) {
            *binding = new;
            changed += 1;
        }
    }
    changed
}

/// 一个 JSON 值写成 Luau 的字面量（生成的程序里 `tool()` 的参数）：对象是 `{key = 值}`（键不是名字的写 `["键"] = 值`），
/// 数组是 `{值, …}`，`null` 是 `nil`（对象里的直接不写）。字符串里的引号、反斜杠、换行、控制字符都转义。
pub fn lua_literal(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::Null => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(text) => lua_string(text),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(lua_literal).collect();
            format!("{{{}}}", items.join(", "))
        }
        Value::Object(map) => {
            let fields: Vec<String> = map
                .iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| {
                    if is_lua_name(k) {
                        format!("{k} = {}", lua_literal(v))
                    } else {
                        format!("[{}] = {}", lua_string(k), lua_literal(v))
                    }
                })
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

fn lua_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_lua_name(key: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "and", "break", "continue", "do", "else", "elseif", "end", "false", "for", "function",
        "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until",
        "while",
    ];
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&key)
}

/// 调一个工具的程序：`tool("<工具>", <参数>)`（参数是空对象或没有时不写）。
pub fn tool_program(tool: &str, args: Option<&serde_json::Value>) -> String {
    match args.filter(|a| a.as_object().map_or(true, |m| !m.is_empty()) && !a.is_null()) {
        Some(args) => format!("tool({}, {})", lua_string(tool), lua_literal(args)),
        None => format!("tool({})", lua_string(tool)),
    }
}

/// 一个工具在保存的自动化的程序里调得了调不了（宿主照工具目录、`program_callable`、权限算；`kotone_script::upgrade::two_kinds_of_hotkeys` 用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolInProgram {
    /// 这一次启动工具目录里没有（插件关着、第三方插件还没连上……）：说不准，热键原样留着（连确认），下次启动再看。
    Unknown,
    /// 程序里不能调（往游戏里打字按键的、结果是别人写的字的、自动化自己的……）。
    Refused,
    /// 能调，不用问。
    Runs,
    /// 能调，要玩家在「自动化」页点“允许”。
    NeedsAllow,
}

/// 这个参数写成 Luau（[`lua_literal`]）再经 `tool()` 交给工具时，能不能原样回来（kotone-script 的 `tool_args`：空表变 `{}`、
/// 数组里不能有 `nil`、整数超过 9e15 丢精度、`1.0` 回来是 `1`、最多 8 层、4 KB 以内）。不能原样回来的不生成程序。
pub fn lua_round_trips(args: &serde_json::Value) -> bool {
    fn ok(value: &serde_json::Value, depth: usize) -> bool {
        use serde_json::Value;
        match value {
            Value::Null => false,
            Value::Bool(_) | Value::String(_) => true,
            Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
                (Some(i), _, _) => i.unsigned_abs() < 9_000_000_000_000_000,
                (None, Some(_), _) => false,
                (None, None, Some(f)) => f.is_finite() && f.fract() != 0.0,
                _ => false,
            },
            Value::Array(items) => {
                depth < 8 && !items.is_empty() && items.iter().all(|v| ok(v, depth + 1))
            }
            Value::Object(map) => depth < 8 && map.values().all(|v| ok(v, depth + 1)),
        }
    }
    args.is_object() && ok(args, 1) && serde_json::to_vec(args).is_ok_and(|b| b.len() <= 4_096)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 第 4 步 10c：`settings.update` 写旧路径的，补丁里每一项都列出来、说该怎么改；程序里照字认（调了 settings.update、写着旧路径
    /// 最后两段的名字），别的程序、只写了一半名字的不算。
    #[test]
    fn stale_settings_are_listed_with_what_to_write_instead() {
        let patch = serde_json::json!({
            "assistant": {"danmakuFontSize": 20, "bubble": {}},
            "agent": {"autoCards": {"enabled": false}},
            "plugins": {"lol": {"pushes": {"a": false}}, "cs2": {"enabled": true}},
            "output": {"bubble": {}}
        });
        assert_eq!(
            stale_settings_in_patch(&patch),
            [
                "assistant.danmakuFontSize 改成 output.danmaku.fontSize",
                "assistant.bubble 改成 output.bubble",
                "agent.autoCards.enabled 不再使用，去掉",
                format!("plugins.lol.pushes {PUSHES_GONE}").as_str(),
            ]
        );
        assert!(stale_settings_in_patch(&serde_json::json!({"output": {"bubble": {}}})).is_empty());
        // 列出来的每一项运行时都会被拒（[`stale_setting_in_patch`]），反过来也一样
        let single = |path: &str| {
            let mut patch = serde_json::json!(1);
            for part in path.rsplit('.') {
                patch = serde_json::json!({ part: patch });
            }
            patch
        };
        for path in MOVED_SETTINGS
            .iter()
            .map(|(old, _)| *old)
            .chain(DROPPED_SETTINGS.iter().copied())
            .chain(["plugins.lol.pushes"])
        {
            let patch = single(path);
            assert!(stale_setting_in_patch(&patch).is_some(), "{path}");
            let listed = stale_settings_in_patch(&patch);
            assert_eq!(listed.len(), 1, "{path}");
            assert!(listed[0].starts_with(path), "{path}：{listed:?}");
        }

        let source = r#"tool("settings.update", {patch = {assistant = {danmakuFontSize = 24}, agent = {matchRecap = false}}})"#;
        assert_eq!(
            stale_settings_in_source(source),
            [
                "assistant.danmakuFontSize 改成 output.danmaku.fontSize",
                "agent.matchRecap 不再使用，去掉"
            ]
        );
        let pushes =
            r#"tool("settings.update", {patch = {plugins = {lol = {pushes = {x = false}}}}})"#;
        assert_eq!(stale_settings_in_source(pushes).len(), 1);
        // 没调 settings.update；写的是新路径；名字只是更长的名字的一截
        assert!(stale_settings_in_source("say('assistant danmakuFontSize')").is_empty());
        assert!(stale_settings_in_source(
            r#"tool("settings.update", {patch = {output = {danmaku = {fontSize = 24}}}})"#
        )
        .is_empty());
        assert!(stale_settings_in_source(
            r#"tool("settings.update", {patch = {assistant2 = {danmakuFontSizeX = 1}}})"#
        )
        .is_empty());
        let note = stale_settings_note(
            "自动化「调字号」",
            &stale_settings_in_source(source),
            STALE_FIX_IN_AUTOMATION,
        );
        assert_eq!(note.kind, notes::Kind::Changed);
        assert!(
            note.contains("自动化「调字号」用 settings.update"),
            "{note}"
        );
        assert!(
            note.contains("assistant.danmakuFontSize 改成 output.danmaku.fontSize"),
            "{note}"
        );
    }

    /// ADR 072 入口（第 4 步 10b）：新装（`KOTONE_HOME` 里还没有配置）读配置时直接写出 `configVersion: 2`——不备份、不记、不存第二次。
    #[test]
    fn a_fresh_install_is_version_2_without_a_backup() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.json");
        let backup = backup_before_reading(&config, &|_| None);
        assert_eq!(backup, None, "没有配置：不备份");
        let mut settings = crate::settings::load_from(&config);
        assert_eq!(settings.config_version, CONFIG_VERSION);
        let written = std::fs::read(&config).unwrap();
        let mut migrated = 0;
        let up = to_0_2(&config, &mut settings, backup, |_| {
            migrated += 1;
            Ok((false, Vec::new()))
        });
        assert_eq!(migrated, 1, "各步照跑（自己记着搬过没有）");
        assert_eq!(up.backup, None);
        assert!(up.notes.is_empty() && up.save_error.is_none());
        assert!(!home.path().join(backup::DIR).exists());
        assert_eq!(std::fs::read(&config).unwrap(), written, "不再存");
        let raw: serde_json::Value = serde_json::from_slice(&written).unwrap();
        assert_eq!(raw["configVersion"], CONFIG_VERSION);
    }

    /// 0.2 以前的配置（文件里没有 `configVersion`）：读进来是 0；第一次启动先备份（备份里的配置和升级前逐字节一样）、再跑、写上 2、
    /// 只存一次；升级以前哪里存了一次也照样认得出（是 0 时不写）。再启动一次：是 2，不备份、不存。
    #[test]
    fn an_old_config_is_backed_up_once_then_marked_version_2() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.json");
        let old = br#"{"hotkey": {"key": "CapsLock"}, "assistant": {"hotkey": "F9"}}"#;
        std::fs::write(&config, old).unwrap();
        let settings = crate::settings::load_from(&config);
        assert_eq!(settings.config_version, 0, "没写的是 0.2 以前的");
        // 升级以前存一次（例如命令行改了一项）：照样是以前的配置
        crate::settings::save_to(&config, &settings).unwrap();
        let saved_before: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        assert!(
            saved_before.get("configVersion").is_none(),
            "{saved_before}"
        );
        assert_eq!(crate::settings::load_from(&config).config_version, 0);
        let pristine = std::fs::read(&config).unwrap();
        // 启动：读配置以前先备份
        let backup = backup_before_reading(&config, &|_| None);
        let mut settings = crate::settings::load_from(&config);
        let up = to_0_2(&config, &mut settings, backup, |_| Ok((false, Vec::new())));
        let path = home.path().join(backup::DIR);
        assert_eq!(
            up.backup,
            Some(backup::Backup::Made {
                path: path.clone(),
                files: 1
            })
        );
        assert_eq!(std::fs::read(path.join("config.json")).unwrap(), pristine);
        assert_eq!(settings.config_version, CONFIG_VERSION);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        assert_eq!(raw["configVersion"], CONFIG_VERSION);
        // 再启动
        let after = std::fs::read(&config).unwrap();
        assert_eq!(
            backup_before_reading(&config, &|_| None),
            None,
            "已经是 2：不备份"
        );
        let mut again = crate::settings::load_from(&config);
        assert_eq!(again.config_version, CONFIG_VERSION);
        let up = to_0_2(&config, &mut again, None, |_| Ok((false, Vec::new())));
        assert!(up.backup.is_none() && up.notes.is_empty());
        assert_eq!(std::fs::read(&config).unwrap(), after);
        assert_eq!(std::fs::read(path.join("config.json")).unwrap(), pristine);
    }

    /// 装回 rc.17 又升回来（rc.17 存盘时丢掉了 `configVersion`）：又是一次 0.2 升级，但备份文件夹已经在，不覆盖。
    #[test]
    fn an_upgrade_after_going_back_keeps_the_first_backup() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.json");
        std::fs::write(&config, br#"{"language": "en"}"#).unwrap();
        std::fs::create_dir_all(home.path().join(backup::DIR)).unwrap();
        std::fs::write(
            home.path().join(backup::DIR).join("config.json"),
            "第一次的",
        )
        .unwrap();
        let backup = backup_before_reading(&config, &|_| None);
        let mut settings = crate::settings::load_from(&config);
        let up = to_0_2(&config, &mut settings, backup, |_| Ok((false, Vec::new())));
        assert_eq!(
            up.backup,
            Some(backup::Backup::AlreadyThere {
                path: home.path().join(backup::DIR)
            })
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join(backup::DIR).join("config.json")).unwrap(),
            "第一次的"
        );
        assert_eq!(
            crate::settings::load_from(&config).config_version,
            CONFIG_VERSION
        );
    }

    /// 读不懂的配置（读的时候改名 `.corrupt` 留着、照默认、写上 2，以后再也不会备份）：原文里没写 `configVersion` 的当 0.2 以前的，
    /// 备份（坏的那份配置也在里面）；写着的当 0.2 写的，不备份。
    #[test]
    fn an_unreadable_config_is_backed_up_unless_it_says_it_is_0_2() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.json");
        std::fs::write(&config, r#"{"configVersion": 2, 坏的"#).unwrap();
        assert_eq!(backup_before_reading(&config, &|_| None), None);
        assert!(!home.path().join(backup::DIR).exists());
        std::fs::write(&config, "{坏的").unwrap();
        let made = backup_before_reading(&config, &|_| None);
        assert!(
            matches!(made, Some(backup::Backup::Made { files: 1, .. })),
            "{made:?}"
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join(backup::DIR).join("config.json")).unwrap(),
            "{坏的"
        );
    }

    /// 存不上（配置文件那里是个文件夹，写不进去）：不让启动失败——返回原因，这次不记，内存里的设置已经是升级后的。
    #[test]
    fn a_save_error_is_returned_not_raised() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.json");
        std::fs::write(&config, br#"{"language": "en"}"#).unwrap();
        let mut settings = crate::settings::load_from(&config);
        // 存盘先写 config.json.tmp 再改名：那里占着一个文件夹，写不进去
        std::fs::create_dir_all(home.path().join("config.json.tmp")).unwrap();
        let up = to_0_2(&config, &mut settings, None, |_| {
            Ok((true, vec![notes::Said::carried("一笔")]))
        });
        assert!(up.save_error.is_some(), "{up:?}");
        assert!(up.notes.is_empty());
        assert_eq!(settings.config_version, CONFIG_VERSION);
    }

    /// 迁移出错（崩了被 `startup::upgrade::guarded` 接住，返回 Err）：迁移改了一半的那份丢掉——内存里的设置一点没动、不写版本号、
    /// 不存（配置文件原样），下次启动整个再跑（第 4 步 10b 审查）。
    #[test]
    fn a_failed_migration_leaves_settings_and_the_file_untouched() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.json");
        std::fs::write(&config, br#"{"language": "en"}"#).unwrap();
        let original = std::fs::read(&config).unwrap();
        let mut settings = crate::settings::load_from(&config);
        let before = serde_json::to_value(&settings).unwrap();
        let up = to_0_2(&config, &mut settings, None, |s| {
            s.language = "ja".into();
            s.config_version = CONFIG_VERSION;
            Err("迁移崩了".into())
        });
        assert_eq!(up.migrate_error.as_deref(), Some("迁移崩了"));
        assert!(up.save_error.is_none() && up.notes.is_empty());
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            before,
            "改了一半的丢掉"
        );
        assert_eq!(settings.config_version, 0);
        assert_eq!(std::fs::read(&config).unwrap(), original, "没存");
        // 下次启动再跑：这回成功了
        let mut again = crate::settings::load_from(&config);
        let up = to_0_2(&config, &mut again, None, |_| Ok((false, Vec::new())));
        assert!(up.migrate_error.is_none());
        assert_eq!(
            crate::settings::load_from(&config).config_version,
            CONFIG_VERSION
        );
    }

    /// ADR 061 第 5 期：输出设置从 `assistant.*` 挪到 `output.*`，旧位置的值迁过来（玩家看到的不变），旧位置去掉；
    /// 新位置已经有的照新位置；只为旧版本留着的弹幕显示时间丢掉；别的设置不动。
    #[test]
    fn output_settings_move_from_assistant_and_keep_their_values() {
        let mut user = serde_json::json!({
            "assistant": {
                "hotkey": "F9",
                "voiceId": "v",
                "defaultDelivery": ["danmaku"],
                "danmakuDurationMs": 5000,
                "danmakuSpeedPxPerSec": 240,
                "danmakuFontSize": 40,
                "danmakuTopOffsetPx": 345,
                "danmakuColor": "#00E5FF",
                "danmakuEmote": "cheering",
                "bubble": {"enabled": false, "corner": "top-left", "miniWidth": 480}
            }
        });
        move_output_settings(&mut user);
        assert_eq!(
            user,
            serde_json::json!({
                "assistant": {"hotkey": "F9", "voiceId": "v"},
                "output": {
                    "defaultDelivery": ["danmaku"],
                    "danmaku": {"speedPxPerSec": 240, "fontSize": 40, "topOffsetPx": 345, "color": "#00E5FF", "emote": "cheering"},
                    "bubble": {"enabled": false, "corner": "top-left", "miniWidth": 480}
                }
            })
        );
        // 读进设置：值都在新位置
        let mut merged = serde_json::to_value(crate::settings::Settings::default()).unwrap();
        crate::settings::merge_json(&mut merged, &user);
        let settings: crate::settings::Settings = serde_json::from_value(merged).unwrap();
        assert_eq!(
            settings.output.default_delivery,
            vec![crate::output::DeliveryKind::Danmaku]
        );
        assert_eq!(settings.output.danmaku.top_offset_px, 345);
        assert!(!settings.output.bubble.enabled);
        assert_eq!(settings.output.bubble.mini_width, 480);
        assert_eq!(settings.output.bubble.mini_seconds, 5, "没写的照默认");
        settings.output.validate().unwrap();
        // 新位置已经有的照新位置（装回旧版本又写了旧位置）；再读一遍不再变
        let mut both = serde_json::json!({
            "assistant": {"danmakuColor": "#FF0000", "bubble": {"enabled": false}},
            "output": {"danmaku": {"color": "#00FF00"}, "bubble": {"enabled": true}}
        });
        move_output_settings(&mut both);
        assert_eq!(
            both,
            serde_json::json!({
                "assistant": {},
                "output": {"danmaku": {"color": "#00FF00"}, "bubble": {"enabled": true}}
            })
        );
        let again = both.clone();
        move_output_settings(&mut both);
        assert_eq!(both, again);
        // 没有 assistant 的（新装）不动
        let mut fresh = serde_json::json!({"output": {"defaultDelivery": ["voice"]}});
        move_output_settings(&mut fresh);
        assert_eq!(
            fresh,
            serde_json::json!({"output": {"defaultDelivery": ["voice"]}})
        );
    }

    /// `settings.update` 写挪走的旧路径不收、告诉新路径；写不再用的弹幕显示时间不收、说已不再使用；新路径照收。
    #[test]
    fn a_patch_on_a_stale_path_is_refused_with_a_reason() {
        let moved = stale_setting_in_patch(
            &serde_json::json!({"assistant": {"bubble": {"enabled": false}}}),
        )
        .unwrap();
        assert!(
            moved.contains("assistant.bubble 已挪到 output.bubble"),
            "{moved}"
        );
        let dropped =
            stale_setting_in_patch(&serde_json::json!({"assistant": {"danmakuDurationMs": 5000}}))
                .unwrap();
        assert!(
            dropped.contains("assistant.danmakuDurationMs") && dropped.contains("已不再使用"),
            "{dropped}"
        );
        for fine in [
            serde_json::json!({"output": {"danmaku": {"fontSize": 40}}}),
            serde_json::json!({"assistant": {"speechVolume": 50}}),
        ] {
            assert_eq!(stale_setting_in_patch(&fine), None, "{fine}");
        }
    }

    /// ADR 069 第 3 期 / ADR 072：对局复盘的开关 `agent.matchRecap` 删掉了——读配置时丢掉、读进来的设置照默认（复盘就是游戏库
    /// 自带的那条自动化，默认开）；玩家关过的（存的 false）给“变了什么”那一页记一笔，开着的不记；`settings.update` 写它不收。
    #[test]
    fn the_match_recap_switch_is_dropped_and_noted_once() {
        let off = serde_json::json!({"agent": {"matchRecap": false, "safetyCheck": false}});
        let note = match_recap_note(&off).unwrap().unwrap();
        assert!(note.contains("恢复了默认") && note.contains("游戏关了就整理这一局"));
        assert_eq!(
            match_recap_note(&serde_json::json!({"agent": {"matchRecap": true}})),
            Some(None),
            "开着的看不出变化，不记"
        );
        assert_eq!(
            match_recap_note(&serde_json::json!({"agent": {"safetyCheck": false}})),
            None
        );
        let mut user = off.clone();
        move_output_settings(&mut user);
        assert_eq!(user, serde_json::json!({"agent": {"safetyCheck": false}}));
        // 存回去以后就没有了：下次启动不再记
        assert_eq!(match_recap_note(&user), None);
        let refused =
            stale_setting_in_patch(&serde_json::json!({"agent": {"matchRecap": true}})).unwrap();
        assert!(refused.contains("agent.matchRecap") && refused.contains("已不再使用"));
    }

    /// 第 4 步 9b 审查（ADR 068 收尾，ADR 072“恢复默认，在‘变了什么’那一页列出来”）：旧的“自动卡片”总开关
    /// `agent.autoCards.enabled` 读配置时丢掉；关过的（false）记一笔，开着的、没写的不记；`settings.update` 写它不收。
    #[test]
    fn the_auto_cards_switch_is_dropped_and_noted_once() {
        let off = serde_json::json!({"agent": {"autoCards": {"enabled": false, "popup": false}}});
        let note = auto_cards_note(&off).unwrap().unwrap();
        assert!(
            note.contains("自动卡片")
                && note.contains("自带的自动化")
                && note.contains("「自动化」页"),
            "{note}"
        );
        assert_eq!(
            auto_cards_note(
                &serde_json::json!({"agent": {"autoCards": {"enabled": true, "popup": true}}})
            ),
            Some(None),
            "开着的看不出变化，不记"
        );
        assert_eq!(
            auto_cards_note(&serde_json::json!({"agent": {"autoCards": {"popup": false}}})),
            None
        );
        let mut user = off.clone();
        move_output_settings(&mut user);
        assert_eq!(
            user,
            serde_json::json!({"agent": {"autoCards": {"popup": false}}})
        );
        assert_eq!(
            auto_cards_note(&user),
            None,
            "存回去以后就没有了：下次启动不再记"
        );
        let refused =
            stale_setting_in_patch(&serde_json::json!({"agent": {"autoCards": {"enabled": true}}}))
                .unwrap();
        assert!(refused.contains("agent.autoCards.enabled") && refused.contains("已不再使用"));
        assert_eq!(
            stale_setting_in_patch(&serde_json::json!({"agent": {"autoCards": {"popup": false}}})),
            None,
            "弹小窗的开关照收"
        );
    }

    /// 升级夹具（0.1.13 默认、0.1.13 改过语音输入、rc.17 什么都用，原样）：没写或开着的不记；把 rc.17 的改成关着的，记一笔，
    /// 只记一次（存过一次旧开关就没了）。
    #[test]
    fn upgrade_fixtures_note_the_auto_cards_switch_only_when_it_was_off() {
        let fixtures = [
            include_str!(
                "../../../apps/desktop/src-tauri/tests/fixtures/config-0.1.13-default.json"
            ),
            include_str!(
                "../../../apps/desktop/src-tauri/tests/fixtures/config-0.1.13-voice-input.json"
            ),
            include_str!(
                "../../../apps/desktop/src-tauri/tests/fixtures/config-0.2.0-rc.17-full.json"
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        for fixture in fixtures {
            std::fs::write(&config, fixture).unwrap();
            let mut settings = crate::settings::load_from(&config);
            let notes = upgrade_on_start(&config, &mut settings, |_| (false, Vec::new())).unwrap();
            assert!(notes.iter().all(|n| !n.contains("自动卡片")), "{notes:?}");
        }
        let mut rc17: serde_json::Value = serde_json::from_str(fixtures[2]).unwrap();
        assert_eq!(
            get_path(&rc17, AUTO_CARDS_ENABLED),
            Some(&serde_json::Value::Bool(true))
        );
        rc17["agent"]["autoCards"]["enabled"] = serde_json::Value::Bool(false);
        std::fs::write(&config, serde_json::to_vec_pretty(&rc17).unwrap()).unwrap();
        let mut settings = crate::settings::load_from(&config);
        let notes = upgrade_on_start(&config, &mut settings, |_| (false, Vec::new())).unwrap();
        assert_eq!(
            notes
                .iter()
                .filter(|n| n.contains("你以前关过“自动卡片”"))
                .count(),
            1,
            "{notes:?}"
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        assert_eq!(
            get_path(&saved, AUTO_CARDS_ENABLED),
            None,
            "存过一次，旧开关没了"
        );
        assert!(
            crate::settings::load_from(&config).agent.auto_cards.popup,
            "弹小窗的开关照留"
        );
        let mut again = crate::settings::load_from(&config);
        let notes = upgrade_on_start(&config, &mut again, |_| (false, Vec::new())).unwrap();
        assert!(notes.is_empty(), "再启动不再记：{notes:?}");
    }

    /// 第 4 步 9b 审查：以前插件的推送开关 `plugins.<id>.pushes` 写了照收却什么都不变——不收，告诉去看插件自带的自动化。
    #[test]
    fn a_patch_on_old_push_switches_is_refused() {
        let refused = stale_setting_in_patch(
            &serde_json::json!({"plugins": {"lol": {"pushes": {"opening": false}}}}),
        )
        .unwrap();
        assert!(
            refused.contains("plugins.lol.pushes")
                && refused.contains("已不再使用")
                && refused.contains("automation.list")
                && refused.contains("automation.lol.*"),
            "{refused}"
        );
        for fine in [
            serde_json::json!({"plugins": {"lol": {"enabled": false}}}),
            serde_json::json!({"plugins": {"lol": {"sources": {"client": true}, "settings": {"x": 1}}}}),
        ] {
            assert_eq!(stale_setting_in_patch(&fine), None, "{fine}");
        }
    }

    /// 审查（ADR 069 第 3 期）：玩家关过对局复盘，同一次启动里别的迁移也要存盘——“变了什么”照样记上一笔（原文在存盘以前读），
    /// 只存一次；存过以后再启动不再记。
    #[test]
    fn the_match_recap_note_survives_an_earlier_migration_save() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        std::fs::write(
            &config,
            r#"{"agent": {"matchRecap": false, "safetyCheck": false}}"#,
        )
        .unwrap();
        let mut settings = crate::settings::load_from(&config);
        let mut migrations = 0;
        let notes = upgrade_on_start(&config, &mut settings, |s| {
            migrations += 1;
            // 前面一样迁移改了设置（以前它先存一次，把旧开关从文件里抹掉了）
            s.agent.safety_check = true;
            (true, vec![notes::Said::changed("换掉了旧的发聊天方法")])
        })
        .unwrap();
        assert_eq!(migrations, 1);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert_eq!(notes[0], "换掉了旧的发聊天方法");
        assert!(notes[1].contains("游戏关了就整理这一局"));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        assert_eq!(get_path(&saved, MATCH_RECAP), None, "存过一次，旧开关没了");
        assert!(crate::settings::load_from(&config).agent.safety_check);
        // 再启动：没有要改的，不存、不记
        let before = std::fs::read(&config).unwrap();
        let mut again = crate::settings::load_from(&config);
        let notes = upgrade_on_start(&config, &mut again, |_| (false, Vec::new())).unwrap();
        assert!(notes.is_empty());
        assert_eq!(std::fs::read(&config).unwrap(), before);
    }

    /// `settings.update` 写旧路径：认出来（不收、告诉新路径由调用方做）。
    #[test]
    fn a_patch_on_a_moved_path_is_recognised() {
        assert_eq!(
            moved_setting_in_patch(
                &serde_json::json!({"assistant": {"bubble": {"enabled": false}}})
            ),
            Some(("assistant.bubble", "output.bubble"))
        );
        assert_eq!(
            moved_setting_in_patch(
                &serde_json::json!({"assistant": {"defaultDelivery": ["voice"]}})
            ),
            Some(("assistant.defaultDelivery", "output.defaultDelivery"))
        );
        assert_eq!(
            moved_setting_in_patch(&serde_json::json!({"assistant": {"speechVolume": 50}})),
            None
        );
        assert_eq!(
            moved_setting_in_patch(&serde_json::json!({"output": {"bubble": {"enabled": false}}})),
            None
        );
    }

    /// ADR 061 第 4 期：玩家给 `companion.read_chat` 绑过的热键跟到新名字上；第 4 步 4a：网易云的 `music` 改名 `music.player`
    /// （以前这里拿 `music` 当“没改名的不动”，它改名以后换成 `ui.open`），参数照留；别的条目不动。
    #[test]
    fn hotkeys_bound_to_a_renamed_tool_follow_it() {
        use crate::hotkey_bindings::Binding;
        let mut bindings = vec![
            Binding(serde_json::json!({"key": "F7", "tool": "companion.read_chat"})),
            Binding(serde_json::json!({"key": "F8", "tool": "music", "args": {"action": "pause"}})),
            Binding(
                serde_json::json!({"key": "F10", "tool": "ui.open", "args": {"page": "settings"}}),
            ),
            Binding::command("F9", "call"),
        ];
        let before = bindings.clone();
        assert_eq!(rename_hotkey_tools(&mut bindings), 2);
        assert_eq!(
            bindings[0].0,
            serde_json::json!({"key": "F7", "tool": "game_chat.read"})
        );
        assert_eq!(
            bindings[1].0,
            serde_json::json!({"key": "F8", "tool": "music.player", "args": {"action": "pause"}})
        );
        assert_eq!(&bindings[2..], &before[2..]);
    }

    /// ADR 070 第 1 期：识别记录、文字处理的本体工具删了，绑了它们的热键、程序里调它们的照样记一笔，说去语音输入插件。
    #[test]
    fn voice_input_tools_moved_into_the_plugin_are_removed_tools() {
        for (old, now) in [
            ("history.list", "voice-input.records"),
            ("history.delete", "voice-input.records.delete"),
            ("history.clear", "voice-input.records.clear"),
            ("postprocess.processors", "voice-input.status"),
            ("postprocess.test", "voice-input.try"),
        ] {
            assert!(removed_tool(old).unwrap().ends_with(now), "{old}");
            let note = removed_tool_note(old).unwrap();
            assert!(note.contains("挪进了语音输入插件"), "{note}");
            assert!(!note.contains("游戏中心"), "{note}");
        }
        assert!(removed_tool_note("game.focus")
            .unwrap()
            .contains("删了游戏中心"));
    }

    /// 开黑语音以前的 `voice_chat.*` 和旧入口 `game_voice.say` 是改名（参数前后一样），不是删掉：热键、程序、权限规则照对照表
    /// 改成新名字（`game-voice.say`），不记“这个工具没了”。
    #[test]
    fn game_voice_tools_renamed_on_the_bridge_follow_the_new_names() {
        use crate::hotkey_bindings::Binding;
        for (old, new) in [
            ("voice_chat.status", "game-voice.status"),
            ("voice_chat.install", "game-voice.install"),
            ("voice_chat.default_mic", "game-voice.default_mic"),
            ("voice_chat.say", "game-voice.say"),
            ("game_voice.say", "game-voice.say"),
            ("voice_chat.test", "game-voice.test"),
        ] {
            assert_eq!(renamed_tool(old), Some(new), "{old}");
            assert_eq!(removed_tool(old), None, "{old}");
            assert_eq!(removed_tool_note(old), None, "{old}");
        }
        let mut bindings = vec![
            Binding(
                serde_json::json!({"key": "F6", "tool": "voice_chat.say", "args": {"text": "集合"}}),
            ),
            Binding(
                serde_json::json!({"key": "F7", "tool": "voice_chat.default_mic", "args": {"use": true}}),
            ),
            Binding(
                serde_json::json!({"key": "F8", "tool": "game_voice.say", "args": {"text": "打龙"}}),
            ),
        ];
        assert!(removed_tool_hotkey_notes(&bindings).is_empty());
        assert_eq!(rename_hotkey_tools(&mut bindings), 3);
        assert_eq!(
            bindings[0].0,
            serde_json::json!({"key": "F6", "tool": "game-voice.say", "args": {"text": "集合"}})
        );
        assert_eq!(
            bindings[1].0,
            serde_json::json!({"key": "F7", "tool": "game-voice.default_mic", "args": {"use": true}})
        );
        assert_eq!(
            bindings[2].0,
            serde_json::json!({"key": "F8", "tool": "game-voice.say", "args": {"text": "打龙"}})
        );
        let mut rules =
            std::collections::BTreeMap::from([("voice_chat.install".to_string(), "deny")]);
        assert_eq!(rename_tool_rules(&mut rules), 1);
        assert_eq!(rules.get("game-voice.install"), Some(&"deny"));
    }

    /// 第 4 步 6c（ADR 071“删掉的”）：伙伴的“开始听”参数照旧能用，是改名（热键、权限规则跟到 `hearing.listen_app`）；“不听了”
    /// 要写 `stop = true`（参数不一样）、同传显示一句的旧工具删了，都是删掉（各记一笔，说现在去哪儿、为什么，不说游戏中心）。
    #[test]
    fn the_old_listening_and_interpreter_tools_follow_or_get_a_note() {
        use crate::hotkey_bindings::Binding;
        assert_eq!(
            renamed_tool("voice.listen.start"),
            Some(crate::listen_app::LISTEN_APP)
        );
        assert_eq!(removed_tool("voice.listen.start"), None);
        let mut bindings = vec![Binding(
            serde_json::json!({"key": "F6", "tool": "voice.listen.start", "args": {"app": "Discord.exe"}}),
        )];
        assert_eq!(rename_hotkey_tools(&mut bindings), 1);
        assert_eq!(
            bindings[0].0,
            serde_json::json!({"key": "F6", "tool": "hearing.listen_app", "args": {"app": "Discord.exe"}})
        );
        let mut rules =
            std::collections::BTreeMap::from([("voice.listen.start".to_string(), "deny")]);
        assert_eq!(rename_tool_rules(&mut rules), 1);
        assert_eq!(rules.get("hearing.listen_app"), Some(&"deny"));
        for (old, now, why) in [
            ("voice.listen.stop", "stop = true", "并进了地基的“听”"),
            ("interpreter.show", "card", "重做了同传"),
        ] {
            assert_eq!(renamed_tool(old), None, "{old}");
            assert!(removed_tool(old).unwrap().contains(now), "{old}");
            let note = removed_tool_note(old).unwrap();
            assert!(note.contains(why) && !note.contains("游戏中心"), "{note}");
        }
        let notes = removed_tool_hotkey_notes(&[Binding(
            serde_json::json!({"key": "F7", "tool": "interpreter.show", "args": {"text": "x"}}),
        )]);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].contains("interpreter.show 这个工具没了"),
            "{notes:?}"
        );
    }

    /// 删掉的工具各归一次搬迁记：6c 删的两个归 071 那一次，别的（游戏中心、游戏配置、语音输入挪走的）归 069 那一次；热键那几笔
    /// 按搬迁分开记，两次合起来就是全部、不重复。
    #[test]
    fn each_removed_tool_belongs_to_one_migration() {
        use crate::hotkey_bindings::Binding;
        for (old, _) in REMOVED_TOOLS {
            let expected = if REMOVED_IN_071_3.contains(old) {
                MIGRATION_071_3
            } else {
                MIGRATION_069_4
            };
            assert_eq!(removed_in(old), Some(expected), "{old}");
        }
        for old in REMOVED_IN_071_3 {
            assert!(removed_tool(old).is_some(), "{old}");
        }
        assert_eq!(removed_in("say"), None);
        let bindings = vec![
            Binding(serde_json::json!({"key": "F8", "tool": "game.focus", "args": {}})),
            Binding(serde_json::json!({"key": "F7", "tool": "interpreter.show", "args": {}})),
            Binding(serde_json::json!({"key": "F9", "tool": "say", "args": {}})),
        ];
        let old = removed_tool_hotkey_notes_in(&bindings, MIGRATION_069_4);
        let new = removed_tool_hotkey_notes_in(&bindings, MIGRATION_071_3);
        assert_eq!((old.len(), new.len()), (1, 1));
        assert!(old[0].contains("game.focus") && new[0].contains("interpreter.show"));
        assert_eq!(
            [old, new].concat(),
            removed_tool_hotkey_notes(&bindings),
            "合起来就是全部"
        );
    }

    /// ADR 069 第 4 期（审查 5）：绑了删掉的工具的热键各记一笔“这个工具没了”（键、现在去哪儿、热键还在但按不了）；别的不记。
    #[test]
    fn hotkeys_bound_to_removed_tools_get_a_note() {
        use crate::hotkey_bindings::Binding;
        let bindings = vec![
            Binding(
                serde_json::json!({"key": "F5", "tool": "game.focus", "args": {"game": "lol"}}),
            ),
            Binding(serde_json::json!({"key": "", "tool": "profiles.list"})),
            Binding(serde_json::json!({"key": "F8", "tool": "game.look"})),
            Binding(serde_json::json!({"key": "F9", "tool": "nobody.thing"})),
            Binding::command("F10", "call"),
        ];
        let notes = removed_tool_hotkey_notes(&bindings);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("热键「F5」") && notes[0].contains("game.focus 这个工具没了"));
        assert!(notes[0].contains("game-library.focus") && notes[0].contains("这条热键还在"));
        assert!(
            notes[1].contains("热键「没设键」") && notes[1].contains("profiles.list 这个工具没了")
        );
    }

    /// 外部调用方的旧名字解析到新名字，带一句已改名；别的名字不动。
    #[test]
    fn external_callers_old_names_resolve_to_the_new_ones() {
        assert_eq!(
            deprecated_external("companion.read_chat"),
            Some("game_chat.read")
        );
        assert_eq!(deprecated_external("game_chat.read"), None);
        assert_eq!(
            deprecated_external("speak"),
            None,
            "外部调用方从来没有 speak"
        );
        let note = deprecation_note("companion.read_chat", "game_chat.read");
        assert!(note.contains("已改名 game_chat.read") && note.contains("废弃"));
    }

    #[test]
    fn old_tool_names_map_to_the_merged_one() {
        assert_eq!(renamed_tool("speak"), Some("say"));
        assert_eq!(renamed_tool("companion.read_chat"), Some("game_chat.read"));
        // 外部 Agent 的 agent.reply 只在工具服务里，玩家这边没存过它：不改写，也不套进她的权限表
        assert_eq!(renamed_tool("agent.reply"), None);
        assert_eq!(renamed_tool("say"), None);
        assert_eq!(renamed_tool("game.state"), None);
        assert_eq!(
            RENAMED_LUA_FUNCTIONS,
            [("toast", "danmaku"), ("push", "line")]
        );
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

#[cfg(test)]
#[path = "upgrade_hotkey_tests.rs"]
mod hotkey_tests;
