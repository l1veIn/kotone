//! 从内置迁往市场的 ID。安装来源、传输方式、可用的桥服务是三个独立判断。
//! 只接受独立 Ed25519 密钥签发的文件集合，ZIP 和 npm 具有相同内容。
//! 用 scripts/sign-market-plugin.py 对已审核的独立包签名。

use super::{ServerSpec, PACKAGE_DIR};
use crate::host::automations::{read_automations, AutomationFile};
use crate::host::package::{sha256_bytes, sha256_of};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// 桌面端与宿主共用的旧地址、开关和工具权限。只读编译时随宿主发布的表，不能由插件自己申请。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Migration {
    pub id: String,
    pub old_name: String,
    pub old_pages: BTreeMap<String, String>,
    pub env: Vec<String>,
    pub cleanup_on_disable: bool,
    pub cleanup_path_setting: Option<String>,
    pub settings_tool: Option<String>,
    pub launch_tool: Option<String>,
    pub writes_files: Vec<String>,
    pub source: String,
    pub needs_source: Vec<String>,
}

pub static MIGRATIONS: LazyLock<Vec<Migration>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("migrations.json")).expect("官方插件迁移表")
});

pub fn migration_for(id: &str) -> Option<&'static Migration> {
    MIGRATIONS.iter().find(|m| m.id == id)
}

pub fn is_migrated_plugin(id: &str) -> bool {
    migration_for(id).is_some()
}

pub(super) fn executable(package: &Path, id: &str) -> PathBuf {
    package.join(format!("kotone-plugin-{id}.exe"))
}

fn check_tree(
    root: &Path,
    dir: &Path,
    remaining: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let io = |e: std::io::Error| format!("检查官方插件包失败：{e}");
    let meta = dir.symlink_metadata().map_err(io)?;
    if !meta.is_dir() || meta.is_symlink() {
        return Err("官方插件包必须是普通目录".into());
    }
    for item in std::fs::read_dir(dir).map_err(io)? {
        let item = item.map_err(io)?;
        let ty = item.file_type().map_err(io)?;
        let path = item.path();
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if ty.is_dir()
            && remaining
                .keys()
                .any(|key| key.starts_with(&format!("{rel}/")))
        {
            check_tree(root, &path, remaining)?;
        } else if !ty.is_file()
            || remaining.remove(&rel).as_deref() != Some(sha256_of(&path)?.as_str())
        {
            return Err(format!("官方插件文件未通过校验：{rel}"));
        }
    }
    Ok(())
}

const SIGNATURE: &str = "kotone-signature.json";
const PUBLIC_KEY: &[u8; 32] = include_bytes!("official-public-key.bin");
const CONTEXT: &[u8] = b"Kotone official plugin v1\n";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    signed: String,
    signature: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignedPackage {
    id: String,
    version: String,
    kotone: String,
    bridge_api: u32,
    files: BTreeMap<String, String>,
}

fn authenticate(bytes: &[u8], public_key: &[u8]) -> Result<SignedPackage, String> {
    let bad = "官方插件签名无效，请重新下载";
    let env: Envelope = serde_json::from_slice(bytes).map_err(|_| bad)?;
    let payload = STANDARD.decode(env.signed).map_err(|_| bad)?;
    let signature = STANDARD.decode(env.signature).map_err(|_| bad)?;
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&[CONTEXT, &payload].concat(), &signature)
        .map_err(|_| bad)?;
    serde_json::from_slice(&payload).map_err(|_| bad.into())
}

/// 先验证签名，再信任元数据。封装文件也纳入本次目录检查，防止回读到其他版本。
fn inventory(dir: &Path, id: &str) -> Result<BTreeMap<String, String>, String> {
    use std::io::Read;
    const LIMIT: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(dir.join(SIGNATURE))
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| "请安装带有官方签名的插件包")?;
    if bytes.len() > LIMIT as usize {
        return Err("官方插件签名文件超过限制".into());
    }
    let mut signed = authenticate(&bytes, PUBLIC_KEY)?;
    let manifest =
        std::fs::read_to_string(dir.join(crate::MANIFEST_FILE)).map_err(|e| e.to_string())?;
    let parsed = crate::Manifest::from_toml(&manifest).map_err(|e| e.to_string())?;
    if !is_migrated_plugin(id)
        || signed.id != id
        || parsed.id != id
        || signed.version != parsed.version
        || signed.kotone != parsed.kotone
        || signed.bridge_api != parsed.bridge_api
        || signed.files.get(crate::MANIFEST_FILE) != Some(&sha256_bytes(manifest.as_bytes()))
        || !signed
            .files
            .contains_key(&format!("kotone-plugin-{id}.exe"))
        || signed
            .files
            .insert(SIGNATURE.into(), sha256_bytes(&bytes))
            .is_some()
    {
        return Err(format!("插件 {id} 的发布签名与清单不匹配"));
    }
    Ok(signed.files)
}

/// 只在登记时取一次经核验的技能和自动化。刷新清单时不从可能已被改写的磁盘读入指令。
pub(crate) struct VerifiedAssets {
    pub skill: String,
    pub automations: Vec<AutomationFile>,
}

impl VerifiedAssets {
    pub fn load(dir: &Path, id: &str) -> Result<Self, String> {
        let files = inventory(dir, id)?;
        let check = |key: &str, text: &str| {
            if files.get(key) == Some(&sha256_bytes(text.as_bytes())) {
                Ok(())
            } else {
                Err(format!("官方插件文件未通过校验：{key}"))
            }
        };
        let key = format!("skills/{id}/SKILL.md");
        let skill = std::fs::read_to_string(dir.join(&key)).map_err(|e| e.to_string())?;
        check(&key, &skill)?;
        let automations = read_automations(&dir.join("automations"));
        if automations.len()
            != files
                .keys()
                .filter(|k| k.starts_with("automations/") && k.ends_with(".luau"))
                .count()
        {
            return Err(format!("官方插件 {id} 的自动化不完整"));
        }
        for file in &automations {
            check(
                &format!("automations/{}.luau", file.stem),
                file.text.as_ref().map_err(Clone::clone)?,
            )?;
        }
        Ok(Self { skill, automations })
    }
}

pub(crate) fn verify_payload(dir: &Path, id: &str) -> Result<(), String> {
    let mut files = inventory(dir, id)?;
    check_tree(dir, dir, &mut files)?;
    if !files.is_empty() {
        return Err(format!("官方插件 {id} 缺少文件，请重新安装"));
    }
    Ok(())
}

/// 同名的手填 MCP 配置、额外的命令参数或环境变量都不能接管旧 ID。
pub fn verify_migrated_install(home: &Path, id: &str, spec: &ServerSpec) -> Result<(), String> {
    if !is_migrated_plugin(id) {
        return Err("不是由内置迁移的插件".into());
    }
    let package = home.join("plugins").join(id).join(PACKAGE_DIR);
    let command = executable(&package, id);
    if !command.is_absolute()
        || spec.to_entry() != json!({"command": command})
        || !spec.keys().is_empty()
    {
        return Err(format!("官方插件 {id} 启动配置不匹配，请重新安装"));
    }
    verify_payload(&package, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_original_ids_are_migrated() {
        use crate::naming::{MIGRATED_CS2, MIGRATED_GENSHIN};
        assert_eq!(MIGRATIONS.len(), 2);
        for id in [MIGRATED_CS2, MIGRATED_GENSHIN] {
            let policy = migration_for(id).unwrap();
            for (old, new) in &policy.old_pages {
                assert!(old.starts_with(&format!("ui://kotone/{id}/")));
                assert!(new.starts_with(&format!("ui://{id}/")));
            }
        }
    }

    #[test]
    fn rejects_wrong_keys_modified_signatures_and_unsigned_files() {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let test_key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let payload =
            br#"{"id":"demo","version":"1.2.3","kotone":">=0.2.4","bridgeApi":1,"files":{}}"#;
        let sig = test_key.sign(&[CONTEXT, payload].concat());
        let envelope = |text| {
            serde_json::to_vec(
                &json!({"signed":STANDARD.encode(text), "signature":STANDARD.encode(sig.as_ref())}),
            )
            .unwrap()
        };
        let valid = envelope(payload.as_slice());
        let key = test_key.public_key().as_ref();
        assert_eq!(authenticate(&valid, key).unwrap().version, "1.2.3");
        assert!(authenticate(&valid, PUBLIC_KEY).is_err());
        assert!(authenticate(&envelope(b"changed"), key).is_err());
        assert!(authenticate(payload, key).is_err());
        let temp = tempfile::tempdir().unwrap();
        assert!(verify_payload(temp.path(), crate::naming::MIGRATED_CS2).is_err());
    }

    #[test]
    fn exact_package_required() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("plugin.toml");
        std::fs::write(&file, "good").unwrap();
        let mut expected = BTreeMap::from([("plugin.toml".into(), sha256_bytes(b"good"))]);
        check_tree(tmp.path(), tmp.path(), &mut expected.clone()).unwrap();
        std::fs::write(&file, "changed").unwrap();
        assert!(check_tree(tmp.path(), tmp.path(), &mut expected.clone()).is_err());
        std::fs::write(&file, "good").unwrap();
        std::fs::write(tmp.path().join("extra.dll"), "").unwrap();
        assert!(check_tree(tmp.path(), tmp.path(), &mut expected).is_err());
    }
}
