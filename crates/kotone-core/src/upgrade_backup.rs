//! 升级到 0.2 以前的备份（ADR 072“跑之前把 `KOTONE_HOME` 里除了模型和缓存以外的文件整份复制到 `KOTONE_HOME/backup-before-0.2/`”）。
//!
//! - 只备份一次：`backup-before-0.2/` 已经在（以前升过一次、装回 rc.17 又升回来）就不碰它、不覆盖；
//! - 先估算要复制多少（和备份文件夹所在的盘还剩多少比，[`Space`]）：不够就不备份，记一笔出错（升级照跑）；
//! - 先复制进 `backup-before-0.2.partial/`，复制完在里面写一个“复制完了”的标记（[`COMPLETE`]），再改名成 `backup-before-0.2/`、
//!   去掉标记。上一次复制到一半就退出了的 `.partial`（没有标记）是这里自己的，删掉重来；有标记的（复制完了、只是没改成名）不删，
//!   下次启动只重试改名（不管配置是哪一版，[`retry_rename`]）；
//! - 开始、结束各记一行日志（几个文件、多少字节、用了多久）；
//! - 有的文件复制不成（被占着、没权限……）：其余的照样复制，最后照样改名（有一份是一份），哪几个没复制成记下来——升级照跑；
//! - 不备份的是模型和缓存（照代码里真实的目录名，[`SKIPPED_AT_HOME`]、[`SKIPPED_IN`]）：能重新下载 / 重新生成，又大。

use std::path::{Path, PathBuf};

/// 备份文件夹（`KOTONE_HOME` 下）。
pub const DIR: &str = "backup-before-0.2";

/// 复制到一半时的名字。
pub const PARTIAL: &str = "backup-before-0.2.partial";

/// `.partial` 里“复制完了”的标记：有它的 `.partial` 下次只重试改名，不删。
pub const COMPLETE: &str = ".backup-complete";

/// 备份要给盘上留的余量（复制完以后至少还剩这么多）：别把玩家的盘塞满。
pub const HEADROOM: u64 = 512 * 1024 * 1024;

/// `KOTONE_HOME` 下整个不备份的：（名字，是什么）。
pub const SKIPPED_AT_HOME: &[(&str, &str)] = &[
    (
        "models",
        "模型：语音识别、唤醒、文字识别（`kotone_stt::model::models_dir_from` 没改过模型目录时的 `<KOTONE_HOME>/models`，文字识别在 \
         `models/ocr`）；能重新下载，一个就几百 MB",
    ),
    (
        "cache",
        "缓存：她的填充话合成好的语音（`companion::fillers` 的 `cache/tts`），删了会重新合成",
    ),
    (DIR, "备份自己"),
    (PARTIAL, "复制到一半的备份"),
];

/// `KOTONE_HOME` 下这几个文件夹里面、不管多深（至少第三层），路径最后是这些的文件夹不备份（缓存）：（文件夹，不备份的名字——
/// 带 `/` 的是最后几层，是什么）。
pub const SKIPPED_IN: &[(&str, &[&str], &str)] = &[
    (
        "plugins",
        &["asset-cache", "cache"],
        "插件的缓存：rc.17 英雄联盟插件的图片缓存 `plugins/<插件 id>/asset-cache`（英雄联盟插件 crate 的 `upgrade::CARRIED` 搬的那个），\
         插件桥给每个插件的 `plugins/<id>/cache/`",
    ),
    (
        "browser",
        &[
            "Cache",
            "Code Cache",
            "GPUCache",
            "GrShaderCache",
            "GraphiteDawnCache",
            "ShaderCache",
            "DawnCache",
            "DawnGraphiteCache",
            "DawnWebGPUCache",
            "Service Worker/CacheStorage",
            "ScriptCache",
            "Crashpad",
        ],
        "内置浏览器（WebView2 的用户数据目录 `browser/`）里 Chromium 的网页、脚本、显卡缓存，网页离线缓存（`Service Worker/CacheStorage`、\
         `ScriptCache`），崩溃转储（`Crashpad`）；登录、扩展照样备份",
    ),
];

/// 备份的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backup {
    /// 备份好了：备份文件夹、复制了几个文件。
    Made { path: PathBuf, files: usize },
    /// 备份文件夹已经在（以前备份过）：没碰它。
    AlreadyThere { path: PathBuf },
    /// 有的没复制成（升级照跑）：备份文件夹（有一份是一份；一个都没复制成时可能不在；没改成名时是 `.partial`）、复制了几个、
    /// 哪几个为什么没复制成。
    Failed {
        path: PathBuf,
        files: usize,
        errors: Vec<String>,
    },
    /// 盘上的地方不够（要的加上 [`HEADROOM`] 比剩的多）：没有备份（升级照跑）。`path` 是本来要放的备份文件夹（不在）。
    NoRoom {
        path: PathBuf,
        needed: u64,
        free: u64,
    },
}

impl Backup {
    /// 备份文件夹。
    pub fn path(&self) -> &Path {
        match self {
            Backup::Made { path, .. }
            | Backup::AlreadyThere { path }
            | Backup::Failed { path, .. }
            | Backup::NoRoom { path, .. } => path,
        }
    }

    /// 给“0.2.0 变了什么”那一页的一句话。
    pub fn note(&self) -> String {
        match self {
            Backup::Made { path, .. } => format!(
                "升级以前的数据整份备份在 {}（模型和缓存没有备份）；要回到 0.2.0 以前的版本，用这个文件夹",
                path.display()
            ),
            Backup::AlreadyThere { path } => format!(
                "升级以前的数据以前备份过，在 {}（这一次没有再备份、没有覆盖它）",
                path.display()
            ),
            Backup::Failed { path, errors, .. } if path.ends_with(PARTIAL) => format!(
                "升级以前的数据复制好了，但没能改名成备份文件夹（{}）：现在在 {}，下次启动再改名；升级照常做完了",
                summary(errors),
                path.display()
            ),
            Backup::Failed { path, errors, .. } => format!(
                "升级以前的数据没有备份完整（{}）：已经复制的在 {}，没复制成的不会再补；升级照常做完了",
                summary(errors),
                path.display()
            ),
            Backup::NoRoom { path, needed, free } => format!(
                "升级以前的数据没有备份：要约 {}，{} 所在的盘只剩 {}（还要留 {} 余量）；升级照常做完了，以后不会再自动备份。\
                 要留一份的话，自己把 {} 这个文件夹（模型和 cache 除外）复制到别处",
                size(*needed),
                path.parent().unwrap_or(path).display(),
                size(*free),
                size(HEADROOM),
                path.parent().unwrap_or(path).display()
            ),
        }
    }

    /// 没复制成的原因（[`Backup::Failed`]）。
    pub fn error(&self) -> Option<String> {
        match self {
            Backup::Failed { errors, .. } => Some(summary(errors)),
            Backup::NoRoom { needed, free, .. } => Some(format!(
                "盘上的地方不够：要 {needed} 字节加 {HEADROOM} 字节余量，只剩 {free} 字节"
            )),
            _ => None,
        }
    }
}

/// 给人看的大小（MB / GB）。
fn size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.0} MB", mb.ceil())
    }
}

/// 盘上还剩多少（字节）：`KOTONE_HOME` 所在的盘。说不准（None）时照样备份。
pub type Space<'a> = &'a dyn Fn(&Path) -> Option<u64>;

/// 最多说前三个，后面的说还有几个。
fn summary(errors: &[String]) -> String {
    let shown: Vec<&str> = errors.iter().take(3).map(String::as_str).collect();
    let mut text = shown.join("；");
    if errors.len() > 3 {
        text.push_str(&format!("；另外还有 {} 个", errors.len() - 3));
    }
    text
}

/// 备份 `home`（`KOTONE_HOME`）到 `home/backup-before-0.2/`（见模块说明）。`free`：盘上还剩多少（说不准时照样备份）。
pub fn before_0_2(home: &Path, free: Space<'_>) -> Backup {
    before_0_2_with(home, free, &|from, to| std::fs::copy(from, to).map(|_| ()))
}

/// [`before_0_2`]，复制一个文件用 `copy`（测试用它逼出复制失败）。
pub fn before_0_2_with(
    home: &Path,
    free: Space<'_>,
    copy: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Backup {
    let path = home.join(DIR);
    if path.exists() {
        return Backup::AlreadyThere { path };
    }
    if let Some(renamed) = retry_rename(home) {
        return renamed;
    }
    let partial = home.join(PARTIAL);
    if partial.exists() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    // 先估算：要复制多少（和复制同一个跳过的规矩），和盘上还剩多少比
    let (planned, needed) = measure(home, home);
    if let Some(free) = free(home) {
        if needed.saturating_add(HEADROOM) > free {
            crate::log::log(&format!(
                "升级前备份：没有备份，盘上的地方不够（{planned} 个文件 {needed} 字节，加余量 {HEADROOM} 字节，只剩 {free} 字节）"
            ));
            return Backup::NoRoom { path, needed, free };
        }
    }
    crate::log::log(&format!(
        "升级前备份：开始，{planned} 个文件 {needed} 字节 → {}",
        path.display()
    ));
    let started = std::time::Instant::now();
    let mut copied = Copied::default();
    let mut errors = Vec::new();
    if let Err(error) = std::fs::create_dir_all(&partial) {
        errors.push(format!("建不了备份文件夹 {}：{error}", partial.display()));
        return Backup::Failed {
            path,
            files: 0,
            errors,
        };
    }
    copy_dir(home, home, &partial, copy, &mut copied, &mut errors);
    crate::log::log(&format!(
        "升级前备份：结束，复制了 {} 个文件 {} 字节，没复制成 {} 个，用了 {:.1} 秒",
        copied.files,
        copied.bytes,
        errors.len(),
        started.elapsed().as_secs_f64()
    ));
    // 复制完了：先写标记，再改名（没改成名的下次只重试改名）
    if let Err(error) = std::fs::write(partial.join(COMPLETE), copied.files.to_string()) {
        errors.push(format!("写不了“复制完了”的标记：{error}"));
    }
    if let Err(error) = std::fs::rename(&partial, &path) {
        errors.push(format!(
            "备份复制好了，但没能改名成 {}：{error}（在 {}）",
            path.display(),
            partial.display()
        ));
        return Backup::Failed {
            path: partial,
            files: copied.files,
            errors,
        };
    }
    let _ = std::fs::remove_file(path.join(COMPLETE));
    if errors.is_empty() {
        Backup::Made {
            path,
            files: copied.files,
        }
    } else {
        Backup::Failed {
            path,
            files: copied.files,
            errors,
        }
    }
}

/// 上一次复制完了、只是没改成名的 `.partial`（里面有 [`COMPLETE`] 标记）：只重试改名，不删、不重新复制。备份文件夹已经在、没有
/// 带标记的 `.partial` 时是 None。不管配置是哪一版都会试（备份出错以后版本号照样写了 2，改名只能靠这里）。
pub fn retry_rename(home: &Path) -> Option<Backup> {
    let path = home.join(DIR);
    let partial = home.join(PARTIAL);
    let marker = std::fs::read_to_string(partial.join(COMPLETE)).ok()?;
    if path.exists() {
        return None;
    }
    let files = marker.trim().parse().unwrap_or(0);
    Some(match std::fs::rename(&partial, &path) {
        Ok(()) => {
            let _ = std::fs::remove_file(path.join(COMPLETE));
            crate::log::log(&format!(
                "升级前备份：上一次复制完了的备份改好名了 → {}",
                path.display()
            ));
            Backup::Made { path, files }
        }
        Err(error) => Backup::Failed {
            path: partial.clone(),
            files,
            errors: vec![format!(
                "备份复制好了，但没能改名成 {}：{error}（在 {}）",
                path.display(),
                partial.display()
            )],
        },
    })
}

/// 复制了多少。
#[derive(Default)]
struct Copied {
    files: usize,
    bytes: u64,
}

/// 照复制的规矩（[`skipped`]、不跟链接）数一数要复制几个文件、多少字节。
fn measure(home: &Path, dir: &Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut total = (0, 0);
    for entry in entries.flatten() {
        let source = entry.path();
        let relative = source.strip_prefix(home).unwrap_or(&source);
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && !skipped(relative) {
            let (files, bytes) = measure(home, &source);
            total = (total.0 + files, total.1 + bytes);
        } else if kind.is_file() {
            let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            total = (total.0 + 1, total.1 + bytes);
        }
    }
    total
}

/// 这个文件夹（`home` 下的相对路径 `relative`）备不备份。
fn skipped(relative: &Path) -> bool {
    let parts: Vec<String> = relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    match parts.as_slice() {
        [] => false,
        [top] => SKIPPED_AT_HOME.iter().any(|(name, _)| name == top),
        // 至少在第三层：`plugins/<插件>/cache` 是缓存，叫 `cache` 的插件目录 `plugins/cache` 不是
        [top, ..] if parts.len() >= 3 => SKIPPED_IN.iter().any(|(dir, names, _)| {
            dir == top
                && names.iter().any(|name| {
                    let tail: Vec<&str> = name.split('/').collect();
                    parts.len() > tail.len()
                        && parts[parts.len() - tail.len()..]
                            .iter()
                            .zip(&tail)
                            .all(|(a, b)| a == b)
                })
        }),
        _ => false,
    }
}

fn copy_dir(
    home: &Path,
    from: &Path,
    to: &Path,
    copy: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
    copied: &mut Copied,
    errors: &mut Vec<String>,
) {
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!("读不了 {}：{error}", from.display()));
            return;
        }
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let source = entry.path();
        let relative = source.strip_prefix(home).unwrap_or(&source);
        let target = to.join(entry.file_name());
        let Ok(kind) = entry.file_type() else {
            errors.push(format!("看不了 {}", relative.display()));
            continue;
        };
        if kind.is_dir() {
            if skipped(relative) {
                continue;
            }
            if let Err(error) = std::fs::create_dir_all(&target) {
                errors.push(format!("建不了 {}：{error}", relative.display()));
                continue;
            }
            copy_dir(home, &source, &target, copy, copied, errors);
        } else if kind.is_file() {
            match copy(&source, &target) {
                Ok(()) => {
                    copied.files += 1;
                    copied.bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                }
                Err(error) => errors.push(format!("{}：{error}", relative.display())),
            }
        }
        // 链接（junction、符号链接）不跟进去：指到 KOTONE_HOME 外面的东西不是 Kotone 的数据
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// 一个 rc.17 玩家的 `KOTONE_HOME`：配置、自动化、游戏配置、她的记忆、插件数据，和模型、缓存。
    fn rc17_home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        write(&h.join("config.json"), r#"{"hotkey": {"key": "CapsLock"}}"#);
        write(&h.join("automations.json"), r#"{"version": 1}"#);
        write(&h.join("profiles").join("lol.json"), r#"{"id": "x"}"#);
        write(&h.join("profiles").join("icons").join("a.webp"), "webp");
        write(
            &h.join("agent")
                .join("workspace")
                .join("memory")
                .join("MEMORY.md"),
            "她记得的",
        );
        write(
            &h.join("plugins").join("p").join("cards").join("1.json"),
            "{}",
        );
        write(
            &h.join("plugins")
                .join("p")
                .join("asset-cache")
                .join("a.png"),
            "png",
        );
        write(
            &h.join("plugins").join("q").join("cache").join("b.bin"),
            "bin",
        );
        write(
            &h.join("plugins").join("q").join("data").join("keep.json"),
            "{}",
        );
        write(&h.join("models").join("sherpa").join("model.onnx"), "big");
        write(&h.join("cache").join("tts").join("f.wav"), "wav");
        write(
            &h.join("browser")
                .join("EBWebView")
                .join("Default")
                .join("Cookies"),
            "c",
        );
        write(
            &h.join("browser")
                .join("EBWebView")
                .join("Default")
                .join("Cache")
                .join("x"),
            "cache",
        );
        write(&h.join("usage.jsonl"), "{}\n");
        home
    }

    fn listed(dir: &Path) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    out.push(
                        path.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    /// 整份复制（逐字节一样），模型和缓存不复制；原来的一个都不动。
    #[test]
    fn everything_but_models_and_caches_is_copied_byte_for_byte() {
        let home = rc17_home();
        let before = listed(home.path());
        let backup = before_0_2(home.path(), &|_| None);
        let path = home.path().join(DIR);
        assert_eq!(
            backup,
            Backup::Made {
                path: path.clone(),
                files: 9
            }
        );
        assert_eq!(
            listed(&path),
            [
                "agent/workspace/memory/MEMORY.md",
                "automations.json",
                "browser/EBWebView/Default/Cookies",
                "config.json",
                "plugins/p/cards/1.json",
                "plugins/q/data/keep.json",
                "profiles/icons/a.webp",
                "profiles/lol.json",
                "usage.jsonl",
            ]
            .map(|s| s.to_string()),
            "模型、缓存、浏览器的缓存不在里面"
        );
        for name in listed(&path) {
            assert_eq!(
                std::fs::read(path.join(&name)).unwrap(),
                std::fs::read(home.path().join(&name)).unwrap(),
                "{name}"
            );
        }
        // 原来的没动（多出来的只有备份文件夹）
        let after: Vec<String> = listed(home.path())
            .into_iter()
            .filter(|n| !n.starts_with(DIR))
            .collect();
        assert_eq!(after, before);
        assert!(!home.path().join(PARTIAL).exists());
        assert!(backup.note().contains(&path.display().to_string()));
        assert_eq!(backup.error(), None);
    }

    /// 只备份一次：备份文件夹已经在就不碰它（不覆盖、不补）。
    #[test]
    fn an_existing_backup_is_left_alone() {
        let home = rc17_home();
        write(&home.path().join(DIR).join("config.json"), "以前那一份");
        let backup = before_0_2(home.path(), &|_| None);
        assert_eq!(
            backup,
            Backup::AlreadyThere {
                path: home.path().join(DIR)
            }
        );
        assert_eq!(listed(&home.path().join(DIR)), ["config.json"]);
        assert_eq!(
            std::fs::read_to_string(home.path().join(DIR).join("config.json")).unwrap(),
            "以前那一份"
        );
        assert!(backup.note().contains("以前备份过"));
    }

    /// 有的文件复制不成：其余的照样复制、照样改名成备份文件夹，哪几个没复制成记下来（升级照跑由调用方管）。上一次留下的复制到一半的
    /// 文件夹删掉重来。
    #[test]
    fn a_failed_copy_is_reported_and_the_rest_is_kept() {
        let home = rc17_home();
        write(&home.path().join(PARTIAL).join("stale"), "上次复制到一半");
        let backup = before_0_2_with(home.path(), &|_| None, &|from, to| {
            if from.ends_with("automations.json") {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "被占着",
                ))
            } else {
                std::fs::copy(from, to).map(|_| ())
            }
        });
        let path = home.path().join(DIR);
        let Backup::Failed {
            path: at,
            files,
            errors,
        } = &backup
        else {
            panic!("{backup:?}");
        };
        assert_eq!(at, &path);
        assert_eq!(*files, 8);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("automations.json") && errors[0].contains("被占着"));
        assert!(path.join("config.json").exists());
        assert!(!path.join("automations.json").exists());
        assert!(!path.join("stale").exists(), "上次的删掉重来");
        assert!(!home.path().join(PARTIAL).exists());
        let note = backup.note();
        assert!(
            note.contains("没有备份完整") && note.contains("automations.json"),
            "{note}"
        );
        assert!(backup.error().unwrap().contains("被占着"));
    }

    /// 盘上的地方不够（要的加余量比剩的多）：不备份、什么都不写，说清楚要多少、剩多少，不说“下次再试”。
    #[test]
    fn a_backup_that_does_not_fit_is_skipped() {
        let home = rc17_home();
        let before = listed(home.path());
        let (_, needed) = measure(home.path(), home.path());
        assert!(needed > 0);
        let free = needed + HEADROOM - 1;
        let backup = before_0_2(home.path(), &|_| Some(free));
        assert_eq!(
            backup,
            Backup::NoRoom {
                path: home.path().join(DIR),
                needed,
                free
            }
        );
        assert_eq!(listed(home.path()), before, "什么都没写");
        assert!(!home.path().join(PARTIAL).exists());
        let note = backup.note();
        assert!(
            note.contains("没有备份") && !note.contains("下次"),
            "{note}"
        );
        assert!(backup.error().is_some());
        // 刚好够：照样备份
        let backup = before_0_2(home.path(), &|_| Some(needed + HEADROOM));
        assert!(
            matches!(backup, Backup::Made { files: 9, .. }),
            "{backup:?}"
        );
    }

    /// 复制完了、只是没改成名（`.partial` 里有标记）：下次只重试改名，不删、不重新复制；标记不留在备份里。没有标记的 `.partial`
    /// 删掉重来（[`a_failed_copy_is_reported_and_the_rest_is_kept`]）。
    #[test]
    fn a_complete_partial_backup_is_only_renamed_next_time() {
        let home = rc17_home();
        write(
            &home.path().join(PARTIAL).join("config.json"),
            "上次复制好的",
        );
        write(&home.path().join(PARTIAL).join(COMPLETE), "1");
        let backup = before_0_2(home.path(), &|_| None);
        let path = home.path().join(DIR);
        assert_eq!(
            backup,
            Backup::Made {
                path: path.clone(),
                files: 1
            }
        );
        assert_eq!(listed(&path), ["config.json"], "没重新复制、标记去掉了");
        assert_eq!(
            std::fs::read_to_string(path.join("config.json")).unwrap(),
            "上次复制好的"
        );
        assert!(!home.path().join(PARTIAL).exists());
        assert_eq!(retry_rename(home.path()), None, "改好了就没事了");
        // 刚备份好的那一次：标记写过又去掉了
        let fresh = rc17_home();
        before_0_2(fresh.path(), &|_| None);
        assert!(!fresh.path().join(DIR).join(COMPLETE).exists());
    }

    /// 不备份的名字只在说好的地方算：`plugins/` 外面叫 `cache` 的照样备份，`KOTONE_HOME` 下面叫 `asset-cache` 的也照样备份。
    #[test]
    fn skipped_names_only_count_where_they_are_listed() {
        assert!(skipped(Path::new("models")));
        assert!(skipped(Path::new("cache")));
        assert!(skipped(Path::new("plugins/lol/asset-cache")));
        assert!(skipped(Path::new("plugins/lol/data/asset-cache")));
        assert!(skipped(Path::new("browser/EBWebView/Default/Code Cache")));
        assert!(skipped(Path::new(
            "browser/EBWebView/Default/Service Worker/CacheStorage"
        )));
        assert!(skipped(Path::new(
            "browser/EBWebView/Default/Service Worker/ScriptCache"
        )));
        assert!(skipped(Path::new("browser/EBWebView/Crashpad")));
        assert!(
            !skipped(Path::new("browser/EBWebView/Default/Service Worker")),
            "Service Worker 里别的（登记的网页）照样备份"
        );
        assert!(!skipped(Path::new("browser/CacheStorage")));
        assert!(!skipped(Path::new("plugins")));
        assert!(
            !skipped(Path::new("plugins/cache")),
            "插件 id 叫 cache 的插件目录照样备份"
        );
        assert!(!skipped(Path::new("agent/workspace/cache")));
        assert!(!skipped(Path::new("asset-cache")));
        assert!(!skipped(Path::new("agent/models")));
    }
}
