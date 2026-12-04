//! 找 Steam 里装的 CS2（appid 730）：注册表里 Steam 的安装目录 → `steamapps/libraryfolders.vdf` 里的各个库 → 哪个库的
//! `steamapps/appmanifest_730.acf` 说装完了 → `<库>/steamapps/common/<installdir>`。
//!
//! 以前这一段在系统适配层（`kotone-platform-windows`），ADR 069 第 1 期搬进了游戏库插件；CS2 插件不直接依赖别的插件，由外壳启动时
//! 交进来（`cfg::set_steam_finder`）。第 4 步 7a（ADR 068“平台代码搬进插件要带上测试”）：插件只依赖插件桥，这一小段照游戏库
//! `find/mod.rs`、`find/registry.rs` 的同一套写法放进插件自己的 src/（只读注册表、只读这两种文件），带上解析的测试；只找 730
//! 一个，不扫别的游戏。

use std::path::{Path, PathBuf};

/// CS2 的 Steam appid。
pub const APPID: &str = "730";

/// Valve KeyValues（vdf / acf）里所有 `"key" "value"` 的值（不区分大小写；反斜杠转义还原）。
pub fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let tokens = quoted_tokens(line);
        if tokens.len() == 2 && tokens[0].eq_ignore_ascii_case(key) {
            out.push(tokens[1].clone());
        }
    }
    out
}

fn quoted_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut token = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        token.push(next);
                    }
                }
                '"' => break,
                _ => token.push(c),
            }
        }
        tokens.push(token);
    }
    tokens
}

/// 一个 Steam 游戏清单（appmanifest_*.acf）：(appid, installdir)。没装完（StateFlags 没有 4）返回 None。
pub fn parse_acf(text: &str) -> Option<(String, String)> {
    let first = |key| vdf_values(text, key).into_iter().next();
    let flags: u32 = first("StateFlags")?.parse().ok()?;
    if flags & 4 == 0 {
        return None;
    }
    Some((first("appid")?, first("installdir")?))
}

/// Steam 的各个库：安装目录和它的 `steamapps/libraryfolders.vdf` 里登记的（不分大小写去重；`/` 换成 `\`）。
pub fn libraries_of(root: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![root.to_path_buf()];
    if let Ok(text) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
        for path in vdf_values(&text, "path") {
            let path = PathBuf::from(path.replace('/', "\\"));
            if !libraries.iter().any(|l| {
                l.to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())
            }) {
                libraries.push(path);
            }
        }
    }
    libraries
}

/// 在这几个库里找装完了的 `appid`：`<库>/steamapps/common/<installdir>`（第一个找到的）。
pub fn install_dir_in(libraries: &[PathBuf], appid: &str) -> Option<PathBuf> {
    libraries.iter().find_map(|library| {
        let steamapps = library.join("steamapps");
        let text =
            std::fs::read_to_string(steamapps.join(format!("appmanifest_{appid}.acf"))).ok()?;
        let (id, dir) = parse_acf(&text)?;
        (id == appid && !dir.trim().is_empty()).then(|| steamapps.join("common").join(dir))
    })
}

/// 这台电脑上 Steam 里的 CS2 装在哪（没装 Steam、没装 CS2、没装完时 None）。读注册表和几个小文件：插件记住结果，不反复找。
pub fn find_cs2() -> Option<PathBuf> {
    let root = imp::steam_root()?;
    install_dir_in(&libraries_of(&root), APPID)
}

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;

    use winreg::enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    };
    use winreg::{RegKey, HKEY};

    /// 读字符串值（64 位、32 位两个视图都试；去掉首尾空白，空的当没有）。
    fn string(root: HKEY, path: &str, value: &str) -> Option<String> {
        [KEY_WOW64_64KEY, KEY_WOW64_32KEY]
            .into_iter()
            .find_map(|view| {
                let key = RegKey::predef(root)
                    .open_subkey_with_flags(path, KEY_READ | view)
                    .ok()?;
                let text: String = key.get_value(value).ok()?;
                let text = text.trim().trim_end_matches('\0').trim().to_string();
                (!text.is_empty()).then_some(text)
            })
    }

    /// Steam 的安装目录（注册表：当前用户的 `SteamPath`，没有再看本机的 `InstallPath`）。
    pub fn steam_root() -> Option<PathBuf> {
        string(HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath")
            .or_else(|| string(HKEY_LOCAL_MACHINE, "SOFTWARE\\Valve\\Steam", "InstallPath"))
            .map(|r| PathBuf::from(r.replace('/', "\\")))
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn steam_root() -> Option<std::path::PathBuf> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 和游戏库 `find::tests::reads_steam_library_folders_and_manifests` 同样的样子（那一份原样搬过来的解析）。
    #[test]
    fn reads_steam_library_folders_and_manifests() {
        let folders = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
	}
}"#;
        assert_eq!(
            vdf_values(folders, "path"),
            ["C:\\Program Files (x86)\\Steam", "D:\\SteamLibrary"]
        );
        let acf = r#""AppState"
{
	"appid"		"730"
	"name"		"Counter-Strike 2"
	"StateFlags"		"4"
	"installdir"		"Counter-Strike Global Offensive"
}"#;
        assert_eq!(
            parse_acf(acf),
            Some(("730".into(), "Counter-Strike Global Offensive".into()))
        );
        assert_eq!(
            parse_acf(&acf.replace("\"4\"", "\"1026\"")),
            None,
            "下载中没装完"
        );
    }

    /// 假的 Steam（临时目录，不碰真的）：安装目录里登记了第二个库，CS2 装在第二个库里；没装完的不算；没有清单的找不到。
    #[test]
    fn finds_the_install_dir_across_libraries() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("tmp")
            .join("cs2-tests");
        std::fs::create_dir_all(&root).unwrap();
        let tmp = tempfile::tempdir_in(&root).unwrap();
        let steam = tmp.path().join("Steam");
        let second = tmp.path().join("SteamLibrary");
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        std::fs::create_dir_all(second.join("steamapps")).unwrap();
        let folders = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
            steam.display().to_string().replace('\\', "\\\\"),
            second.display().to_string().replace('\\', "\\\\"),
        );
        std::fs::write(steam.join("steamapps/libraryfolders.vdf"), folders).unwrap();
        let libraries = libraries_of(&steam);
        assert_eq!(libraries.len(), 2, "安装目录自己不重复算：{libraries:?}");
        assert_eq!(install_dir_in(&libraries, APPID), None, "还没有清单");
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"StateFlags\"\t\t\"1026\"\n\t\"installdir\"\t\t\"Counter-Strike Global Offensive\"\n}\n";
        std::fs::write(second.join("steamapps/appmanifest_730.acf"), acf).unwrap();
        assert_eq!(install_dir_in(&libraries, APPID), None, "没装完");
        std::fs::write(
            second.join("steamapps/appmanifest_730.acf"),
            acf.replace("1026", "4"),
        )
        .unwrap();
        assert_eq!(
            install_dir_in(&libraries, APPID),
            Some(
                second
                    .join("steamapps")
                    .join("common")
                    .join("Counter-Strike Global Offensive")
            )
        );
        // 只认 730：别的游戏的清单不算
        assert_eq!(install_dir_in(&libraries, "570"), None);
    }
}
