//! ADR 067“怎么验收”最后一条（第 5 期）：本体不内置任何自动化（锚点原则 5）——代码里 grep 不到以前装内置自动化的那两个名字
//! （“all”和“ensure”各接“_builtin”；游戏配置那个同名的改叫 `ensure_bundled_profiles`，和自动化无关）。查的是本体、插件、界面的
//! 源码（`crates/`、`plugins/`、`apps/desktop/src`、`apps/desktop/src-tauri/src`、`apps/desktop/src-tauri/tests`、`apps/desktop/e2e`），
//! 不查文档（ADR 里写着要删掉的名字）。按标识符的开头找（前面不是字母、数字、下划线；后面接什么都算，`…_in` 这样的也抓），
//! 所以别的词里正好含着这几个字母的（伙伴的 `call` 接 `_builtin`、两个 crate 的测试名里的 `…_all` 接 `_builtin_…`）不算。这个文件
//! 自己写的名字是拼出来的。

use std::path::{Path, PathBuf};

const SOURCE_EXTENSIONS: &[&str] = &["rs", "ts", "svelte", "luau", "toml"];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if path.is_dir() {
            if !matches!(
                name.as_ref(),
                "target" | "node_modules" | ".svelte-kit" | "gen"
            ) {
                sources(&path, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| SOURCE_EXTENSIONS.iter().any(|x| e == *x))
        {
            out.push(path);
        }
    }
}

/// 找的规矩本身：抓得到老名字（连带后缀的也抓），不抓别的词里正好含着的。
#[test]
fn the_scan_catches_the_old_names() {
    let hit = |text: &str, needle: &str| {
        text.match_indices(needle).any(|(at, _)| {
            !text[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    };
    let all = format!("{}_{}", "all", "builtin");
    let ensure = format!("{}_{}", "ensure", "builtin");
    assert!(hit(&format!("let x = {all}(0);"), &all));
    assert!(hit(&format!("library.{ensure}(specs)"), &ensure));
    assert!(hit(&format!("fn {ensure}_in(dir: &Path)"), &ensure));
    assert!(!hit(&format!("self.c{all}(id)"), &all));
    assert!(!hit(
        &format!("fn registry_discovers_{all}_processors()"),
        &all
    ));
}

#[test]
fn no_code_installs_builtin_automations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let needles = [
        format!("{}_{}", "all", "builtin"),
        format!("{}_{}", "ensure", "builtin"),
    ];
    let mut files = Vec::new();
    for dir in [
        "crates",
        "plugins",
        "apps/desktop/src",
        "apps/desktop/src-tauri/src",
        "apps/desktop/src-tauri/tests",
        "apps/desktop/e2e",
    ] {
        sources(&root.join(dir), &mut files);
    }
    assert!(files.len() > 100, "找到的源码太少：{}", files.len());
    let mut found = Vec::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for needle in &needles {
            let starts_an_identifier = text.match_indices(needle.as_str()).any(|(at, _)| {
                !text[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            });
            if starts_an_identifier {
                found.push(format!("{}：{needle}", file.display()));
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}
