//! ADR 069“怎么验收”：游戏的东西不进 `crates/` 和 `apps/desktop/`（锚点“文件夹的规矩”第 3 条）。
//!
//! - 本体的代码里不再写任何游戏 id 的字符串（游戏 id 照游戏库自带的游戏 `plugins/game-library/data/games.json`：lol、dota2、
//!   cs2、genshin、zzz……）。扫的是代码里的字符串（Rust、TypeScript、Svelte、JavaScript，和界面文案 `messages/*.json`），注释
//!   不算；插件（`plugins/`）和 e2e（`apps/desktop/e2e`）不扫。**测试代码不扫**（`tests/` 目录、`tests.rs` / `*_tests.rs` /
//!   `tests_*.rs`、`#[cfg(test)]` 的模块、浏览器预览的假后端 `*Mock.ts`）：它们拿真的游戏 id 当测试数据（录下来的对局、以前的
//!   游戏配置对拍），不是本体认得哪个游戏——ADR 没写测试算不算，按“本体的行为不认游戏”理解，报告里写了，待玩家定。
//!   留着的列在 [`ALLOWED`]（第 4 步 9e-1 删完了 068 收尾的项，剩下长期留着的和第三方预设那一期的）：每个文件写明几处、
//!   为什么、什么时候删；处数变了（多了或少了）这个测试就失败，要回来改这张表。
//! - **长期例外：外壳 `apps/desktop/src-tauri/src/plugins/<插件>.rs` 里的升级步骤**（ADR 072 一次性升级：英雄联盟的
//!   `move_shout_hotkeys_in`、`moved_but_stopped`、`rename_chat_method`、`carry_data_once`……，语音输入的搬键和文字处理）。它们只属于
//!   某一个插件，但要在宿主启动、插件桥起来以前改玩家的设置和热键表，插件自己做不了。插件特有的数据（提示原文、旧 id、要搬的
//!   文件名）第 4 步 9e-1 起由插件 crate 导出（`kotone_plugin_<插件>::upgrade`），外壳的这几个文件只引用，所以这里扫不出游戏 id；
//!   语音输入那张表 9e-2 挪。0.3 不再认 rc.17（0.2.0 以前的数据）时连同这些步骤一起删。
//! - 游戏中心和游戏配置的名字（`GameProfile`、`activeProfileId`、`games::Hub`）grep 不到；升级时丢掉旧设置要认得
//!   `activeProfileId` 的那几处列在 [`OLD_NAMES_ALLOWED`]。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// 留着的：（文件，几处，为什么）。第 4 步 9e-1（ADR 068 收尾）删完了 ADR 068 收尾要删的项：她的工具分组、聊天页的开箱清单和喊话
/// 卡片、浏览器预览的示例数据、工具说明和热键说明里举的例子都挪进了插件或换成了通用的。剩下的：长期留着的（插件 id 的保留名、
/// 测试用的服务器、升级认得旧数据、快照还原表里已经发出去的旧原文）；第三方插件预设挪出 `crates/` 那一期一起删的；她的设置说明
/// `plugins.*` 逐个写内置插件的 id（改成照插件清单生成那一期删）。
const ALLOWED: &[(&str, usize, &str)] = &[
    // ---- 第三方插件的预设（绝区零一条龙，ADR 047）：预设挪进插件目录那一期删（不是 068 收尾）----
    (
        "crates/kotone-plugin/src/host/third_party/manifest.rs",
        2,
        "Kotone 带的第三方插件预设 presets/zzz-onedragon.json；预设挪出 crates/ 那一期删",
    ),
    (
        "crates/kotone-script/src/library.rs",
        2,
        "“一条龙跑完放一行字”模板（要绝区零一条龙的预设）；同上",
    ),
    (
        "apps/desktop/src/lib/automation.ts",
        2,
        "浏览器预览里和后端 library::templates() 一样的“一条龙跑完放一行字”模板；同上（英雄联盟的示例 9e-1 挪进了插件的 e2e/mock.ts）",
    ),
    // ---- 长期：第三方插件不许冒用的名字，本体要认得 ----
    (
        "crates/kotone-plugin/src/naming.rs",
        3,
        "第三方插件 id 不许用的保留名字（内置插件的 id）；不删",
    ),
    (
        "crates/kotone-plugin/examples/remote_test_server.rs",
        1,
        "测试用的第三方插件服务器（examples/，只给测试和手工试）；不删",
    ),
    // ---- 她的设置说明（plugins.*）：逐个写内置插件的 id，她照它替玩家开关插件 ----
    (
        "crates/kotone-core/src/config/foundation.rs",
        1,
        "她的设置说明 plugins.* 逐个写内置插件的 id 和名字（lol（英雄联盟、cs2（CS2、genshin（原神……：她照它写 \
         plugins.<id>.enabled，外壳的 every_plugin_is_in_her_settings_guide 查每个内置插件都写着）；改成照插件清单生成那一期删\
         （9e-2 和游戏库、语音输入两个缺口一起由玩家定）",
    ),
    // ---- 长期：升级（ADR 072）认得旧数据才搬得走 ----
    (
        "crates/kotone-core/src/settings.rs",
        2,
        "读旧设置时把老的英雄联盟设置搬到 plugins.lol；0.3 不再认 0.1 的配置时删",
    ),
    (
        "crates/kotone-script/src/upgrade.rs",
        3,
        "升级时认得以前内置的两条英雄联盟自动化（ADR 067 第 5 期）；同上",
    ),
    // ---- 长期：快照还原表里已经发出去的旧原文（快照不重新生成，四个出口的快照测试照它还原回去再比）----
    (
        "crates/kotone-core/src/catalog/host/mod.rs",
        11,
        "还原表里以前的说明：REWORDED_IN_068_9E 的四段和 UI_OPEN_PAGE_068_9E（9e-1 以前举的 lol.shout、lol.scout、lol.*、\
         ui://lol/…、ui://kotone/lol/match）、REWORDED_IN_068_8D 的两段（8d-2b 审查前后的 ui.open）、ON_EVENT_069_4 的两段\
         （on.event 的 lol.*）、REWORDED_IN_061 的 automation.run 那两段（lol.scout）；快照还在就留着",
    ),
];

/// 游戏中心、游戏配置的名字还能出现的地方：（文件，为什么）。
const OLD_NAMES_ALLOWED: &[(&str, &str)] = &[
    ("crates/kotone-core/tests/no_game_ids.rs", "这个测试自己"),
    (
        "crates/kotone-core/src/upgrade.rs",
        "升级时丢掉的旧设置 activeProfileId（DROPPED_SETTINGS）",
    ),
    (
        "crates/kotone-core/src/config/foundation.rs",
        "配置目录对 073 快照的测试：activeProfileId 是 073 以后删掉的设置",
    ),
    (
        "crates/kotone-core/src/config/describe_before_073.json",
        "073 以前的配置说明快照（不重新生成）",
    ),
    (
        "crates/kotone-core/src/settings.rs",
        "读旧设置的测试里老用户的设置文件带着 activeProfileId",
    ),
    // ADR 072 的升级夹具：0.1.13 / rc.17 自己读、存出来的配置文件原样（那时的设置里有 activeProfileId），不改
    (
        "apps/desktop/src-tauri/tests/fixtures/config-0.1.13-default.json",
        "升级夹具：0.1.13 默认配置原样",
    ),
    (
        "apps/desktop/src-tauri/tests/fixtures/config-0.1.13-voice-input.json",
        "升级夹具：0.1.13 改过语音输入的配置原样",
    ),
    (
        "apps/desktop/src-tauri/tests/fixtures/config-0.2.0-rc.17-full.json",
        "升级夹具：rc.17 什么都用的配置原样",
    ),
];

/// 生成的、装的东西不看；`code_only` 时测试目录（`tests/`）和 e2e 也不看。
fn skip_dir(name: &str, code_only: bool) -> bool {
    matches!(
        name,
        "node_modules" | "target" | "paraglide" | "dist" | ".svelte-kit" | ".git"
    ) || (code_only && matches!(name, "e2e" | "tests"))
}

fn walk(dir: &Path, code_only: bool, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if path.is_dir() {
            if !skip_dir(&name, code_only) {
                walk(&path, code_only, out);
            }
        } else {
            out.push(path);
        }
    }
}

fn rel(path: &Path) -> String {
    path.strip_prefix(repo())
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

/// 测试代码：`tests.rs`、`*_tests.rs`、`tests_*.rs`、浏览器预览的假后端 `*Mock.ts`，和父模块里写成 `#[cfg(test)] mod x;` 的文件。
fn test_file(path: &Path, test_modules: &[PathBuf]) -> bool {
    let name = path.file_name().unwrap().to_string_lossy();
    name == "tests.rs"
        || name.ends_with("_tests.rs")
        || name.starts_with("tests_")
        || name.contains("Mock.")
        || test_modules
            .iter()
            .any(|m| path.starts_with(m) || path == m)
}

/// 每个 Rust 文件里 `#[cfg(test)]` 下一行声明的子模块（`mod x;`）对应的文件或目录。
fn test_modules(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for file in files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rs"))
    {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let stem = file.file_stem().unwrap().to_string_lossy().to_string();
        let dir = if matches!(stem.as_str(), "mod" | "lib" | "main") {
            file.parent().unwrap().to_path_buf()
        } else {
            file.parent().unwrap().join(&stem)
        };
        for (i, line) in lines.iter().enumerate() {
            if line.trim() != "#[cfg(test)]" {
                continue;
            }
            let Some(next) = lines.get(i + 1) else {
                continue;
            };
            let next = next.trim();
            let decl = next
                .strip_prefix("pub(crate) ")
                .or_else(|| next.strip_prefix("pub "))
                .unwrap_or(next);
            if let Some(name) = decl.strip_prefix("mod ").and_then(|r| r.strip_suffix(';')) {
                out.push(dir.join(format!("{name}.rs")));
                out.push(dir.join(name));
            }
        }
    }
    out
}

/// 一行里的字符串字面量（"…"、'…'、`…`）。
fn literals(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let quote = chars[i];
        if quote == '"' || quote == '\'' || quote == '`' {
            let mut j = i + 1;
            let mut body = String::new();
            while j < chars.len() && chars[j] != quote {
                if chars[j] == '\\' && j + 1 < chars.len() {
                    body.push(chars[j]);
                    j += 1;
                }
                body.push(chars[j]);
                j += 1;
            }
            if j < chars.len() {
                out.push(body);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// 这个文件里有游戏 id 的字符串的行数（注释、`#[cfg(test)]` 的模块不算）。
fn hits(path: &Path, ids: &[String]) -> usize {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let rust = path.extension().is_some_and(|e| e == "rs");
    let lines: Vec<&str> = text.lines().collect();
    let mut count = 0;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if rust
            && trimmed == "#[cfg(test)]"
            && lines.get(i + 1).is_some_and(|n| {
                let n = n.trim();
                n.starts_with("mod ")
                    || n.starts_with("pub mod ")
                    || n.starts_with("pub(crate) mod ")
            })
            && lines.get(i + 1).is_some_and(|n| !n.trim().ends_with(';'))
        {
            // 测试模块写在文件末尾（这个仓库的习惯）：后面都是测试
            break;
        }
        if trimmed.starts_with("//") || trimmed.starts_with('*') || trimmed.starts_with("/*") {
            continue;
        }
        let found = literals(line).iter().any(|body| {
            body.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|token| ids.iter().any(|id| id == token))
        });
        if found {
            count += 1;
        }
    }
    count
}

fn game_ids() -> Vec<String> {
    let text =
        std::fs::read_to_string(repo().join("plugins/game-library/data/games.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let games = value
        .as_array()
        .or_else(|| value["games"].as_array())
        .expect("游戏库自带的游戏");
    let ids: Vec<String> = games
        .iter()
        .map(|g| g["id"].as_str().unwrap().to_string())
        .collect();
    assert!(ids.len() >= 5, "{ids:?}");
    ids
}

fn body_files(code_only: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(&repo().join("crates"), code_only, &mut files);
    walk(&repo().join("apps/desktop"), code_only, &mut files);
    files
}

#[test]
fn the_body_has_no_game_ids() {
    let ids = game_ids();
    let files = body_files(true);
    let test_modules = test_modules(&files);
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().to_string();
        let path = rel(file);
        let code = [".rs", ".ts", ".svelte", ".js"]
            .iter()
            .any(|ext| name.ends_with(ext))
            && !name.ends_with(".d.ts");
        let messages = path.starts_with("apps/desktop/messages/") && name.ends_with(".json");
        if !(code || messages) || test_file(file, &test_modules) {
            continue;
        }
        let n = hits(file, &ids);
        if n > 0 {
            found.insert(path, n);
        }
    }
    let allowed: BTreeMap<String, usize> = ALLOWED
        .iter()
        .map(|(path, n, why)| {
            assert!(!why.is_empty());
            (path.to_string(), *n)
        })
        .collect();
    let extra: Vec<String> = found
        .iter()
        .filter(|(path, n)| allowed.get(*path) != Some(n))
        .map(|(path, n)| format!("{path}：{n} 处（白名单里写的是 {:?}）", allowed.get(path)))
        .collect();
    assert!(
        extra.is_empty(),
        "本体里有游戏 id 的字符串（挪进插件，或者写进白名单并写明原因和哪一期删）：\n{}",
        extra.join("\n")
    );
    let gone: Vec<&String> = allowed.keys().filter(|p| !found.contains_key(*p)).collect();
    assert!(gone.is_empty(), "白名单里这几项已经没有了，删掉：{gone:?}");
}

#[test]
fn the_game_hub_and_game_profiles_are_gone() {
    let mut files = body_files(false);
    walk(&repo().join("plugins"), false, &mut files);
    walk(&repo().join("integrations"), false, &mut files);
    let mut found = Vec::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        if ["GameProfile", "activeProfileId", "games::Hub"]
            .iter()
            .any(|name| text.contains(name))
        {
            found.push(rel(file));
        }
    }
    let allowed: Vec<&str> = OLD_NAMES_ALLOWED.iter().map(|(p, _)| *p).collect();
    let extra: Vec<&String> = found
        .iter()
        .filter(|p| !allowed.contains(&p.as_str()))
        .collect();
    assert!(extra.is_empty(), "还有游戏中心 / 游戏配置的名字：{extra:?}");
    let gone: Vec<&&str> = allowed
        .iter()
        .filter(|p| !found.iter().any(|f| f == *p))
        .collect();
    assert!(gone.is_empty(), "白名单里这几项已经没有了，删掉：{gone:?}");
}
