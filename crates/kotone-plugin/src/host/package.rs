//! 从文件夹或 zip 装一个插件（插件标准第 2 节“包的格式”，ADR 065“打包”：**0.2.0 只做从文件夹或 zip 装、校验 sha256**；
//! 签名、吊销清单、插件目录、更新不在 0.2.0）。
//!
//! - 包是一个 zip，根目录直接放 `plugin.toml`；同时发一个 `<文件名>.sha256`（`<64 位小写十六进制>  <文件名>`）。装 zip 时
//!   **一定要校验 sha256**：调用的人给，或者 zip 旁边的 `.sha256` 文件里有；对不上、都没有就不装。文件夹不校验（本机开发用）。
//! - 装之前照 `plugin validate` 查一遍（[`crate::bundle::validate_path`]，按第三方的规矩）：有 ✗ 的不装；0.1 的清单不装。
//! - 装到 `<KOTONE_HOME>/plugins/<id>/package/`（换掉旧的那份；插件自己的 `data`、`cache`、`logs` 不动）。怎么起它照旧写在
//!   `mcp.json` 里（`command` 写包里的程序；工作目录缺省是包，[`super::third_party::Server`]）；包里的 `plugin.toml` 优先于
//!   服务器给的 `kotone://manifest`。

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::bundle::{validate_path, Level};
use crate::{Manifest, Rules};

/// 包装在插件目录下的哪个子目录。
pub const PACKAGE_DIR: &str = "package";
/// 一个包最多多大（解出来的总字节数）。
pub const MAX_UNPACKED_BYTES: u64 = 512 * 1024 * 1024;

/// 装好了。
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub manifest: Manifest,
    /// 装到哪（`<KOTONE_HOME>/plugins/<id>/package`）。
    pub dir: PathBuf,
    /// 校验过的 sha256（文件夹装的没有）。
    pub sha256: Option<String>,
}

/// 一个文件的 sha256（小写十六进制）。
pub fn sha256_of(path: &Path) -> Result<String, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("读不了 {}：{e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读不了 {}：{e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// zip 旁边的 `<文件名>.sha256` 里写的值（第一段）。
fn sidecar(zip: &Path) -> Option<String> {
    let mut name = zip.file_name()?.to_os_string();
    name.push(".sha256");
    let text = std::fs::read_to_string(zip.with_file_name(name)).ok()?;
    text.split_whitespace().next().map(str::to_ascii_lowercase)
}

/// 装一个插件：`src` 是插件文件夹或 zip；`sha256` 是 zip 的校验值（不给就读旁边的 `.sha256`）；`home` 是 `KOTONE_HOME`。
pub fn install(src: &Path, sha256: Option<&str>, home: &Path) -> Result<Installed, String> {
    let plugins = home.join("plugins");
    std::fs::create_dir_all(&plugins).map_err(|e| format!("建不了 {}：{e}", plugins.display()))?;
    if src.is_dir() {
        let manifest = check(src)?;
        let target = plugins.join(&manifest.id).join(PACKAGE_DIR);
        let staging = staging_dir(&plugins)?;
        copy_dir(src, &staging)?;
        return finish(staging, target, manifest, None);
    }
    let is_zip = src
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if !src.is_file() || !is_zip {
        return Err(format!("{} 不是插件文件夹，也不是 .zip", src.display()));
    }
    let expected = sha256
        .map(|s| s.trim().to_ascii_lowercase())
        .or_else(|| sidecar(src))
        .ok_or_else(|| {
            format!(
                "装 zip 要校验 sha256：给出它的 sha256，或者在旁边放 {}.sha256",
                src.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
    let actual = sha256_of(src)?;
    if actual != expected {
        return Err(format!(
            "sha256 对不上：应该是 {expected}，这个文件是 {actual}（下载坏了，或者不是那一个包）"
        ));
    }
    let staging = staging_dir(&plugins)?;
    if let Err(why) = unzip(src, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(why);
    }
    let manifest = match check(&staging) {
        Ok(manifest) => manifest,
        Err(why) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(why);
        }
    };
    let target = plugins.join(&manifest.id).join(PACKAGE_DIR);
    finish(staging, target, manifest, Some(actual))
}

/// 照 `plugin validate` 查一遍（第三方的规矩）：有 ✗ 不装。
fn check(dir: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(dir.join(crate::MANIFEST_FILE)).map_err(|_| {
        format!(
            "{} 里没有 plugin.toml（zip 的根目录要直接放 plugin.toml）",
            dir.display()
        )
    })?;
    let manifest = Manifest::from_toml(&text).map_err(|e| e.to_string())?;
    let report = validate_path(dir, &Rules { builtin: false })?;
    let failures: Vec<String> = report
        .sections
        .iter()
        .flat_map(|s| s.lines.iter())
        .filter(|l| l.level == Level::Fail)
        .map(|l| l.text.clone())
        .collect();
    if !failures.is_empty() {
        return Err(format!(
            "插件 {} 没过检查，没装：{}",
            manifest.id,
            failures.join("；")
        ));
    }
    Ok(manifest)
}

fn staging_dir(plugins: &Path) -> Result<PathBuf, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir = plugins.join(format!(".installing-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("建不了 {}：{e}", dir.display()))?;
    Ok(dir)
}

/// 换掉旧的那份（插件自己的 data、cache、logs 不动）。
fn finish(
    staging: PathBuf,
    target: PathBuf,
    manifest: Manifest,
    sha256: Option<String>,
) -> Result<Installed, String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("建不了 {}：{e}", parent.display()))?;
    }
    if target.exists() {
        std::fs::remove_dir_all(&target)
            .map_err(|e| format!("旧的那份删不掉（插件还在跑？）{}：{e}", target.display()))?;
    }
    std::fs::rename(&staging, &target).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("挪不到 {}：{e}", target.display())
    })?;
    Ok(Installed {
        manifest,
        dir: target,
        sha256,
    })
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("建不了 {}：{e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("读不了 {}：{e}", from.display()))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            // 开发时文件夹里的 target、.git 不要
            let name = entry.file_name();
            if name == "target" || name == ".git" {
                continue;
            }
            copy_dir(&path, &dest)?;
        } else if kind.is_file() {
            std::fs::copy(&path, &dest).map_err(|e| format!("复制不了 {}：{e}", path.display()))?;
        }
    }
    Ok(())
}

/// 解开 zip（不许跳出目标目录的路径；总大小有上限）。
fn unzip(zip: &Path, to: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(|e| format!("读不了 {}：{e}", zip.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("{} 不是 zip：{e}", zip.display()))?;
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let mut item = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = item.enclosed_name() else {
            return Err(format!(
                "zip 里的 {} 跳出了包的目录，不装",
                String::from_utf8_lossy(item.name_raw())
            ));
        };
        let dest = to.join(name);
        if item.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
            continue;
        }
        total = total.saturating_add(item.size());
        if total > MAX_UNPACKED_BYTES {
            return Err("包解开太大了（超过 512 MB），不装".into());
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
        std::io::copy(&mut item, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const MANIFEST: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "packed"
name = "打包的"
version = "0.2.0"
"#;

    fn make_zip(path: &Path, files: &[(&str, &str)]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, text) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    /// 从 zip 装：要校验 sha256（给的、旁边文件里的），对不上不装；装到 plugins/<id>/package，换掉旧的。
    #[test]
    fn zips_are_installed_only_with_a_matching_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let zip = dir.path().join("packed-0.2.0.zip");
        make_zip(&zip, &[("plugin.toml", MANIFEST), ("bin/readme.txt", "hi")]);
        let sum = sha256_of(&zip).unwrap();
        assert_eq!(sum.len(), 64);
        assert!(install(&zip, None, &home).unwrap_err().contains("sha256"));
        assert!(install(&zip, Some(&"0".repeat(64)), &home)
            .unwrap_err()
            .contains("对不上"));
        let installed = install(&zip, Some(&sum), &home).unwrap();
        assert_eq!(installed.manifest.id, "packed");
        assert_eq!(installed.dir, home.join("plugins/packed/package"));
        assert!(installed.dir.join("bin/readme.txt").is_file());
        // 旁边的 .sha256（sha256sum 的写法）
        std::fs::write(
            dir.path().join("packed-0.2.0.zip.sha256"),
            format!("{sum}  packed-0.2.0.zip\n"),
        )
        .unwrap();
        assert_eq!(install(&zip, None, &home).unwrap().sha256, Some(sum));
        // 没有遗留的临时目录
        let leftovers: Vec<_> = std::fs::read_dir(home.join("plugins"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".installing"))
            .collect();
        assert!(leftovers.is_empty());
    }

    /// 从文件夹装；0.1 的清单、没过检查的不装；zip 里没有 plugin.toml 的不装。
    #[test]
    fn folders_install_and_bad_packages_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("plugin.toml"), MANIFEST).unwrap();
        let installed = install(&src, None, &home).unwrap();
        assert!(installed.dir.join("plugin.toml").is_file());
        assert_eq!(installed.sha256, None);
        std::fs::write(src.join("plugin.toml"), "id = \"old\"\n").unwrap();
        assert!(install(&src, None, &home).is_err(), "0.1 的清单不装");
        let reserved = MANIFEST.replace("\"packed\"", "\"lol\"");
        std::fs::write(src.join("plugin.toml"), reserved).unwrap();
        assert!(install(&src, None, &home).unwrap_err().contains("没过检查"));
        let zip = dir.path().join("empty.zip");
        make_zip(&zip, &[("x/plugin.toml", MANIFEST)]);
        let sum = sha256_of(&zip).unwrap();
        assert!(install(&zip, Some(&sum), &home)
            .unwrap_err()
            .contains("plugin.toml"));
    }
}
