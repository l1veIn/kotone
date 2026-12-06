//! 配置目录解析、原子读写、事务仓库、损坏恢复与 JSON 合并。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use super::Settings;

pub(crate) fn merge_json_objects(base: &mut serde_json::Value, extra: &serde_json::Value) {
    match (base.as_object_mut(), extra.as_object()) {
        (Some(dst), Some(src)) => {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        (None, Some(_)) => *base = extra.clone(),
        _ => {}
    }
}

/// Kotone 用户数据目录：~/.kotone/
/// 环境变量：覆盖 Kotone 数据目录（默认 `~/.kotone`）。供 Agent 隔离运行与自动化测试使用；
/// 桌面端、CLI 与工具服务的描述文件目录都随之切换。
pub const HOME_ENV: &str = "KOTONE_HOME";

/// Kotone 数据目录：`KOTONE_HOME`，没设时是 `~/.kotone`。
///
/// 测试程序永远拿不到玩家真实的 `~/.kotone`：没设 `KOTONE_HOME` 的测试进程用自己的临时目录
/// （[`isolated_home`]）。以前一个夹具忘了关历史，每跑一次 `cargo test` 就往玩家的语音输入历史里
/// 追加一条“提醒”（2026-11-26 试玩讨论第九节）；这里兜底，哪个 crate 的测试都写不进去。
pub fn kotone_dir() -> PathBuf {
    isolated_home().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".kotone")
    })
}

/// 隔离的数据目录：设了 `KOTONE_HOME`（非空）就是它；没设但当前进程是测试程序，就是这个测试进程
/// 自己的临时目录；都不是时为 `None`（玩家真实的 `~/.kotone`）。凭据库的服务名也按它区分
/// （kotone-ai `secrets`），测试同样碰不到玩家存的 Key。
pub fn isolated_home() -> Option<PathBuf> {
    match std::env::var_os(HOME_ENV) {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => test_process_home().cloned(),
    }
}

/// 测试进程的数据目录：`<target>/tmp/kotone-test-home/<进程号>`（doctest 在系统临时目录下）。
/// 不是测试程序时为 `None`。整个进程只算一次，第一次用到时在 stderr 说一句。
///
/// 为什么看 exe 的位置：`cfg!(test)` 只在被测的那个 crate 里成立，管不到集成测试和别的 crate 的测试；
/// cargo feature 会合进 `cargo test` 顺手编出来的 `target/debug/kotone.exe`；`.cargo/config.toml` 的
/// `[env]` 连 `cargo run`（`pnpm dev`）也会改。cargo 的测试程序名字总带 16 位哈希，放在固定的地方
/// （nextest 跑的是同一批程序），`pnpm dev`、真机脚本跑的 `target/debug/kotone.exe` 和安装版都不在这些地方。
pub(super) fn test_process_home() -> Option<&'static PathBuf> {
    static HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    HOME.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let tmp = test_binary_tmp(&exe, &std::env::temp_dir())?;
        let home = tmp
            .join("kotone-test-home")
            .join(std::process::id().to_string());
        // 进程号会被复用：先清掉上一个同号测试进程留下的，每次都从空目录开始（和 CI 上一样）。
        let _ = std::fs::remove_dir_all(&home);
        eprintln!(
            "kotone: 测试程序没设 {HOME_ENV}，数据目录用 {}（不碰真实的 ~/.kotone）",
            home.display()
        );
        Some(home)
    })
    .as_ref()
}

/// 认出 cargo 的测试程序，返回放测试数据的目录；不是测试程序返回 `None`。
/// - 旧布局：`<target>/<profile>/deps/<名字>-<16 位哈希>.exe` → `<target>/tmp`
/// - Cargo 1.100 起（build-dir 新布局，cargo#17354）：
///   `<target>/<profile>/build/<包>/<哈希>/out/<名字>-<哈希>.exe` → `<target>/tmp`
/// - doctest：rustdoc 编到 `<系统临时目录>/rustdoctest<随机>/` 里 → 系统临时目录
pub(super) fn test_binary_tmp(exe: &Path, temp_dir: &Path) -> Option<PathBuf> {
    let parent = exe.parent()?;
    let parent_name = parent.file_name()?.to_str()?;
    if parent_name.starts_with("rustdoctest") {
        return Some(temp_dir.to_path_buf());
    }
    let stem = exe.file_stem()?.to_str()?;
    let (_, hash) = stem.rsplit_once('-')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let profile = match parent_name {
        "deps" => parent.parent()?,
        "out" => {
            let hash_dir = parent.parent()?;
            let build = hash_dir.parent()?.parent()?;
            if hash_dir.file_name()? != hash || build.file_name()? != "build" {
                return None;
            }
            build.parent()?
        }
        _ => return None,
    };
    Some(profile.parent()?.join("tmp"))
}

/// 配置文件（`~/.kotone/config.json`）。
pub fn config_path() -> PathBuf {
    kotone_dir().join("config.json")
}

/// 配置加载结果。损坏配置会被移动到 `.corrupt` 备份，并通过 `warning`
/// 交给桌面端显示；调用方不能再无声地用默认值覆盖原文件。
#[derive(Debug)]
pub struct SettingsLoadResult {
    pub settings: Settings,
    pub warning: Option<String>,
}

/// 串行化单进程内的配置修改，并保证磁盘写入、外部资源切换与内存发布按事务执行。
///
/// 外部资源（例如全局热键）无法和文件系统组成真正的原子事务，因此失败时会同时
/// 尝试恢复旧资源和旧配置；内存快照只会在全部步骤成功后发布。
pub struct SettingsRepository {
    current: Arc<RwLock<Settings>>,
    path: PathBuf,
    transaction: Mutex<()>,
}

impl SettingsRepository {
    pub fn new(current: Arc<RwLock<Settings>>) -> Self {
        Self::new_at(current, config_path())
    }

    pub fn new_at(current: Arc<RwLock<Settings>>, path: PathBuf) -> Self {
        Self {
            current,
            path,
            transaction: Mutex::new(()),
        }
    }

    pub fn snapshot(&self) -> Settings {
        self.current
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 仅修改配置的常用事务。
    pub fn update<M>(&self, mutate: M) -> Result<Settings, String>
    where
        M: FnOnce(&mut Settings) -> Result<(), String>,
    {
        self.update_with(mutate, |_, _| Ok(()), |_, _| Ok(()))
            .map(|(_, next, ())| next)
    }

    /// 带外部资源切换的配置事务。
    ///
    /// 顺序为：从最新内存快照构造 next → 写盘 next → apply → 发布 next。
    /// apply 失败时调用 rollback，并把磁盘恢复为 old；返回值同时携带 old/next，
    /// 便于调用方在提交后更新窗口等非关键 UI 副作用。
    pub fn update_with<M, A, R, T>(
        &self,
        mutate: M,
        apply: A,
        rollback: R,
    ) -> Result<(Settings, Settings, T), String>
    where
        M: FnOnce(&mut Settings) -> Result<(), String>,
        A: FnOnce(&Settings, &Settings) -> Result<T, String>,
        R: FnOnce(&Settings, &Settings) -> Result<(), String>,
    {
        // 锁中毒（上一次事务里 `mutate` / `apply` 崩了）照样往下用：事务出错只回到改之前，不能让以后每次存设置都崩（第 4 步
        // 10b 审查：升级的几步崩了被 `startup::upgrade::guarded` 接住以后还要存设置）
        let _transaction = self
            .transaction
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let old = self.snapshot();
        let mut next = old.clone();
        mutate(&mut next)?;
        // 热键：改了旧字段（旧写法）就改表，最后把旧字段照表写回（ADR 040 D8）
        next.reconcile_hotkeys(&old);
        save_to(&self.path, &next)?;

        let applied = match apply(&old, &next) {
            Ok(value) => value,
            Err(apply_error) => {
                let rollback_resource_error = rollback(&old, &next).err();
                let rollback_file_error = save_to(&self.path, &old).err();
                let mut message = format!("应用配置失败，已回滚: {apply_error}");
                if let Some(error) = rollback_resource_error {
                    message.push_str(&format!("；恢复外部资源失败: {error}"));
                }
                if let Some(error) = rollback_file_error {
                    message.push_str(&format!("；恢复配置文件失败: {error}"));
                }
                return Err(message);
            }
        };

        *self
            .current
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = next.clone();
        // 她的权限存在这里（「设置 → 权限」页改的就是它）：写回权限表文件里的副本（ADR 059，`permissions::store`）
        if old.agent.permissions != next.agent.permissions && self.path == config_path() {
            crate::permissions::store::sync_companion(&next.agent.permissions);
        }
        Ok((old, next, applied))
    }
}

/// 读取配置：文件不存在时生成默认配置并落盘（首次运行）；
/// 已存在时按默认值合并缺失字段（老版本配置向前兼容）。
pub fn load() -> Settings {
    load_with_diagnostic().settings
}

/// 启动前提权判断要的两项（ADR 044 D1）：（`runAsAdminOnStart`，`adminPromptRevision`）。**只读配置原文、不写盘**：提权判断在
/// 升级前的备份（ADR 072）之前，而 [`load`] 读配置这一步会写盘（读不懂的改名 `.corrupt` 再写一份默认配置、旧的“当前游戏配置”
/// 记进 `last-game.json`），备份就收不到原样的数据了（第 4 步 10b 审查）。没有文件、JSON 读不懂、这一项没写或类型不对的照默认
/// （和 `load` 读不懂时照默认一样）；这两项没有旧写法要迁。
pub fn peek_elevation(path: &Path) -> (bool, u32) {
    let defaults = Settings::default();
    let raw: serde_json::Value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let run_as_admin = raw
        .get("runAsAdminOnStart")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(defaults.run_as_admin_on_start);
    let revision = raw
        .get("adminPromptRevision")
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(defaults.admin_prompt_revision);
    (run_as_admin, revision)
}

/// 桌面端启动使用：除配置外返回可直接展示给用户的恢复诊断。
pub fn load_with_diagnostic() -> SettingsLoadResult {
    load_from_with_diagnostic(&config_path())
}

/// 保存配置（原子写入：先写临时文件再重命名）
pub fn save(settings: &Settings) -> Result<(), String> {
    save_to(&config_path(), settings)
}

/// 从指定路径读取配置（测试可用临时目录）
pub fn load_from(path: &Path) -> Settings {
    load_from_with_diagnostic(path).settings
}

pub fn load_from_with_diagnostic(path: &Path) -> SettingsLoadResult {
    if !path.exists() {
        let defaults = Settings::default();
        // 首次运行落盘默认配置；失败不致命，下次启动再试
        let _ = save_to(path, &defaults);
        return SettingsLoadResult {
            settings: defaults,
            warning: None,
        };
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(error) => return recover_invalid_config(path, format!("读取失败: {error}")),
    };
    let user = match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(user) => user,
        Err(error) => return recover_invalid_config(path, format!("JSON 解析失败: {error}")),
    };
    remember_old_active_game(path, &user);
    match settings_from_file_json(user) {
        Ok(settings) => SettingsLoadResult {
            settings,
            warning: None,
        },
        Err(error) => recover_invalid_config(path, error),
    }
}

/// 以前设置里的“当前游戏配置”（`activeProfileId`，ADR 069 第 4 期删了，读的时候丢掉）：还没记过最近在玩的游戏时，照它记一次
/// （`known_games::LAST_PLAYED_FILE`，和配置文件同一个目录）——升级以后没在玩游戏时她照旧知道是哪个游戏（审查 3）。
fn remember_old_active_game(path: &Path, user: &serde_json::Value) {
    let (Some(id), Some(dir)) = (
        user.get(crate::upgrade::ACTIVE_PROFILE)
            .and_then(serde_json::Value::as_str),
        path.parent(),
    ) else {
        return;
    };
    if crate::known_games::last_played_in(dir).is_none() {
        crate::known_games::remember_played_in(dir, id);
    }
}

/// 文件里的 JSON → 设置：先跑读旧写新的迁移，再以默认值为底、文件盖上去（缺的字段用默认，所以只存覆写的文件和旧的完整
/// 文件一样读，ADR 073），最后跑设置上的整理。`save_to` 也用它核对只存覆写的那份读回来一样。
pub(super) fn settings_from_file_json(mut user: serde_json::Value) -> Result<Settings, String> {
    // 以默认值为底、用户配置覆盖，实现缺失字段合并
    let mut merged = serde_json::to_value(Settings::default()).unwrap_or_default();
    // 读旧写新的迁移（ADR 072：都在 `upgrade.rs` 一个入口，为什么读配置时还要跑见那里）
    crate::upgrade::read_file_json(&mut user);
    // 说话队列的参数（ADR 073）手改出了范围：夹回去（不然之后每次存设置都过不了校验）
    let clamped = crate::output::settings::clamp_speech_json(&mut user);
    if !clamped.is_empty() {
        crate::log::log(&format!(
            "settings: output.speech 的 {} 超出范围，读的时候夹回范围了",
            clamped.join("、")
        ));
    }
    merge_json(&mut merged, &user);
    let mut settings: Settings =
        serde_json::from_value(merged).map_err(|error| format!("配置项不合法: {error}"))?;
    settings.assistant.normalize_voices();
    // 旧的引擎 id、改了名的工具（ADR 058 第 2 期，ADR 072 的对照表）……（`upgrade.rs` 一个入口）
    crate::upgrade::read_settings(&mut settings);
    // 快捷指令搬进热键表（ADR 040 第 3 期）：表里没有这个 id 的加进去，有的以表为准；再照表写回旧字段
    settings.adopt_quick_messages_on_load();
    settings.sync_hotkey_mirrors();
    Ok(settings)
}

fn recover_invalid_config(path: &Path, reason: String) -> SettingsLoadResult {
    let backup = next_corrupt_path(path);
    let defaults = Settings::default();
    let warning = match std::fs::rename(path, &backup) {
        Ok(()) => {
            let save_note = save_to(path, &defaults)
                .err()
                .map(|error| format!("；默认配置写入失败: {error}"))
                .unwrap_or_default();
            format!(
                "配置文件损坏，已恢复默认配置。原文件已保留为 {}（{reason}）{save_note}",
                backup.display()
            )
        }
        Err(backup_error) => format!(
            "配置文件无法读取，已在本次运行中使用默认配置，但未覆盖原文件（{reason}；备份失败: {backup_error}）"
        ),
    };
    crate::log::log(&format!("settings recovery: {warning}"));
    SettingsLoadResult {
        settings: defaults,
        warning: Some(warning),
    }
}

fn next_corrupt_path(path: &Path) -> PathBuf {
    let first = path.with_extension("json.corrupt");
    if !first.exists() {
        return first;
    }
    for index in 1..=9999 {
        let candidate = path.with_extension(format!("json.corrupt.{index}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    path.with_extension(format!("json.corrupt.{}", std::process::id()))
}

/// 写入指定路径（原子写入）
pub fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    let save_lock = settings_file_lock(path);
    let _save = save_lock.lock().unwrap();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }
    // 热键的旧字段是表的镜像：有代码直接改了旧字段（没经过 reconcile）时，先算进表里（ADR 040 D8）
    let fixed = crate::hotkey_bindings::with_direct_edits(settings);
    let settings = fixed.as_ref().unwrap_or(settings);
    let value = file_json(settings)?;
    let json = serde_json::to_string_pretty(&value).map_err(|e| format!("序列化配置失败: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("写入配置失败: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("落盘配置失败: {e}"))?;
    Ok(())
}

/// 写进 `config.json` 的样子：只有相对默认值的覆写（ADR 073，[`crate::config::overrides`]）。兜底：只存覆写的那份照读配置的路子读回来，和完整的那份读回来不一样（读配置时有迁移看
/// “有没有这一项”，没列进 `PINNED` 的），就整份照旧写，记一笔日志——玩家下次打开看到的一定和现在一样。
pub(super) fn file_json(settings: &Settings) -> Result<serde_json::Value, String> {
    file_json_with(settings, crate::config::overrides::prune)
}

pub(super) fn file_json_with(
    settings: &Settings,
    prune: impl Fn(&serde_json::Value, &serde_json::Value) -> serde_json::Value,
) -> Result<serde_json::Value, String> {
    let full = serde_json::to_value(settings).map_err(|e| format!("序列化配置失败: {e}"))?;
    let defaults =
        serde_json::to_value(Settings::default()).map_err(|e| format!("序列化配置失败: {e}"))?;
    let pruned = prune(&full, &defaults);
    let whole = full;
    let read_back = |value: &serde_json::Value| {
        settings_from_file_json(value.clone())
            .ok()
            .and_then(|s| serde_json::to_value(s).ok())
            .map(comparable)
    };
    let expected = read_back(&whole);
    if expected.is_some() && read_back(&pruned) == expected {
        return Ok(pruned);
    }
    crate::log::log(
        "settings: only-overrides copy would read back differently; writing the whole file",
    );
    Ok(whole)
}

/// 比较两份读回来的设置时不算的差别：空的插件条目（`plugins.<id>` 什么都没写，和没有这一条一样）。
pub(super) fn comparable(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(plugins) = value
        .get_mut("plugins")
        .and_then(serde_json::Value::as_object_mut)
    {
        plugins.retain(|_, entry| entry.as_object().map_or(true, |e| !e.is_empty()));
    }
    value
}

fn settings_file_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let locks = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    locks
        .lock()
        .unwrap()
        .entry(path.to_path_buf())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// 浅层递归合并：patch 中的对象键覆盖 base，其余类型整体替换
pub fn merge_json(base: &mut serde_json::Value, patch: &serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(b), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(slot) => merge_json(slot, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}
