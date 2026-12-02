//! 插件交出自带自动化的文件（ADR 067 第 2 期）：宿主只管**从哪儿读** `automations/*.luau`，读进来的文字交给自动化那一块
//! （`kotone_script::bundled`）去解释、记实例。
//!
//! **编进 Kotone 的内置插件**（进程内跑的，第 4 步起）没有可读的文件夹：外壳在编译时把它的 `automations/*.luau` 嵌进来
//! （`include_str!`），交给宿主（[`PluginHost::embed_automations`]）。读的规矩和文件夹里的一样（[`read_files`]：只认 `.luau`、按文件名
//! 排、最多 [`MAX_FILES`] 个、每个不超过 [`MAX_FILE_BYTES`]），交出去的也是同样的 [`AutomationFile`]，之后的解释、实例、升级都是
//! 同一条路。嵌入的优先于文件夹。
//!
//! 插件的文件夹（[`PluginHost::folder`]）：
//!
//! 1. 外壳明说的（[`PluginHost::set_folder`]：Kotone 自己带的进程内插件、测试）；
//! 2. 独立进程起的、工作目录里有 `plugin.toml` 的（开发配置 `KOTONE_DEV_PLUGINS` 装的插件，工作目录就是插件文件夹）；
//! 3. 装进来的包 `<KOTONE_HOME>/plugins/<id>/package/`（`plugin install`，插件标准第 2 节）。
//!
//! 只经 `mcp.json` 连、没有包的服务器（清单是 `kotone://manifest` 给的）**现在交不了自带的自动化**：最保守的做法，写进标准第 9 节，
//! 等玩家定要不要加一个 MCP 资源来交。只给工具的第三方（0.1 清单、没有清单）也没有。

use std::path::PathBuf;

use super::{Launch, PluginHost};

/// 一个插件最多读几条自带的自动化（多的不读）。和 `kotone_script::bundled::MAX_PER_PLUGIN` 一样。
pub const MAX_FILES: usize = 32;
/// 一个文件最多多少字节（和 `kotone_script::bundled::MAX_FILE_BYTES` 一样）。
pub const MAX_FILE_BYTES: u64 = 64 * 1024;

/// 读到的一个 `automations/<stem>.luau`。
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationFile {
    /// 文件名（不带 `.luau`）。
    pub stem: String,
    /// 文件的文字；读不了的（太大、不是 UTF-8）说为什么。
    pub text: Result<String, String>,
}

impl PluginHost {
    /// 明说某个插件的文件夹（进程内的插件没有工作目录可看）。
    pub fn set_folder(&self, id: &str, dir: PathBuf) {
        self.shared
            .folders
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_string(), dir);
    }

    /// 插件的文件夹（里面有 `plugin.toml`）；没有包的（只经 `mcp.json` 连的服务器）是 None。
    pub fn folder(&self, id: &str) -> Option<PathBuf> {
        let managed = self.shared.get(id)?;
        if managed.tools_only {
            return None;
        }
        if let Some(dir) = self
            .shared
            .folders
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
        {
            return Some(dir.clone());
        }
        if let Launch::Stdio { cwd: Some(dir), .. } = &managed.launch {
            if dir.join(crate::MANIFEST_FILE).is_file() {
                return Some(dir.clone());
            }
        }
        let package = self.plugin_dir(id).join(super::package::PACKAGE_DIR);
        package
            .join(crate::MANIFEST_FILE)
            .is_file()
            .then_some(package)
    }

    /// 编进 Kotone 的内置插件带的 `automations/*.luau`（`files`：（文件名，文字），文件名照包里的写，例如 `match-recap.luau`）。
    /// 只给进程内跑的插件（第三方插件的文件只从它的文件夹读）；插件还没装进宿主、或者不是进程内的，说为什么。再交一次换掉上一次的。
    pub fn embed_automations(&self, id: &str, files: &[(&str, &str)]) -> Result<(), String> {
        let managed = self
            .shared
            .get(id)
            .ok_or_else(|| format!("宿主里没有插件 {id}"))?;
        if !managed.launch.builtin() {
            return Err(format!(
                "{id} 不是进程内的插件：它带的自动化只从它的文件夹读"
            ));
        }
        self.shared
            .embedded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                id.to_string(),
                files
                    .iter()
                    .map(|(name, text)| (name.to_string(), text.to_string()))
                    .collect(),
            );
        Ok(())
    }

    /// 插件带的 `automations/*.luau`（按文件名排，最多 [`MAX_FILES`] 个）：编进 Kotone 的（[`PluginHost::embed_automations`]）
    /// 优先，否则读文件夹。都没有的是空的。
    pub fn automation_files(&self, id: &str) -> Vec<AutomationFile> {
        let embedded = self
            .shared
            .embedded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned();
        if let Some(files) = embedded {
            return read_files(
                files
                    .into_iter()
                    .map(|(name, text)| (PathBuf::from(name), Ok(text.into_bytes())))
                    .collect(),
            );
        }
        let Some(dir) = self.folder(id) else {
            return Vec::new();
        };
        read_automations(&dir.join("automations"))
    }
}

/// 读到的一个文件：路径（只看文件名和后缀）、内容（读不了的说为什么）。
type RawFile = (PathBuf, Result<Vec<u8>, String>);

/// 文件夹里的和嵌入的共用的读法：只认 `.luau`，按文件名排，最多 [`MAX_FILES`] 个，超过 [`MAX_FILE_BYTES`] 的、不是 UTF-8 的说为什么。
fn read_files(mut files: Vec<RawFile>) -> Vec<AutomationFile> {
    files.retain(|(path, _)| path.extension().is_some_and(|e| e == "luau"));
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
        .into_iter()
        .take(MAX_FILES)
        .map(|(path, bytes)| {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = bytes.and_then(|bytes| {
                if bytes.len() as u64 > MAX_FILE_BYTES {
                    return Err(format!("文件超过 {} KB", MAX_FILE_BYTES / 1024));
                }
                String::from_utf8(bytes).map_err(|_| "不是 UTF-8 文字".to_string())
            });
            AutomationFile { stem, text }
        })
        .collect()
}

/// 读一个 `automations/` 目录。
pub fn read_automations(dir: &std::path::Path) -> Vec<AutomationFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let files: Vec<RawFile> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "luau"))
        .map(|path| {
            // 太大的不读进来（先看大小）
            let bytes = match std::fs::metadata(&path) {
                Ok(meta) if meta.len() > MAX_FILE_BYTES => {
                    Err(format!("文件超过 {} KB", MAX_FILE_BYTES / 1024))
                }
                Ok(_) => std::fs::read(&path).map_err(|e| format!("读不了：{e}")),
                Err(e) => Err(format!("读不了：{e}")),
            };
            (path, bytes)
        })
        .collect();
    read_files(files)
}
