//! 只给「游戏库」页（MCP App）的工具（ADR 069 第 4 期）：列游戏库、存一个游戏、删 / 恢复、图标、控制台通道的开关。
//! 页面经桥调它们（宿主记为玩家在页面上点的，ADR 066）；她、自动化、外部 Agent 看不到。

use std::sync::Arc;

use kotone_plugin::manifest::KeySequence;
use kotone_plugin::sdk::{Context, ToolError, ToolOutput};
use serde_json::{json, Value};

use crate::chat::{self, ANY};
use crate::library::{self, Edit, Icon, Library};
use crate::{blocking, console, find, text_arg, Inner};

/// 一个游戏在页面上的样子：游戏库的数据加上发聊天的按键（`chat`）和生效的热词（`hotwords`）。
fn game_view(library: &Library, game: &library::Game) -> Value {
    let mut out = serde_json::to_value(game).unwrap_or_default();
    if let Some(chat) = library.chat(&game.id) {
        out["chat"] = json!(chat.keys);
        out["hotwords"] = json!(chat.hotwords);
    }
    out
}

fn id_arg(args: &Value) -> Result<String, ToolError> {
    text_arg(args, "game")
        .map(str::to_string)
        .ok_or_else(|| ToolError::new("要给 game：游戏 id"))
}

/// 游戏库里的游戏（页面的列表和每个游戏一页都从这里读），加上没对上游戏时那一份和现在在玩什么。
pub(crate) async fn games(
    inner: Arc<Inner>,
    ctx: Context,
    _args: Value,
) -> Result<ToolOutput, ToolError> {
    let library = inner.library_for(ctx.bridge());
    let mut out = blocking(&inner, move |_| {
        let games: Vec<Value> = library
            .games()
            .iter()
            .map(|g| game_view(&library, g))
            .collect();
        let any = library.chat(ANY).expect("* 总有");
        json!({
            "games": games,
            "default": {"chat": any.keys, "hotwords": any.hotwords},
        })
    })
    .await?;
    let state = inner.tracker().state();
    out["running"] = state.get("running").cloned().unwrap_or(json!([]));
    out["foreground"] = state.get("foreground").cloned().unwrap_or(Value::Null);
    Ok(ToolOutput::json(out))
}

/// 页面交来的新图标：扩展名和 base64 的字节。
fn icon_arg(value: &Value) -> Result<(String, Vec<u8>), ToolError> {
    let extension = value
        .get("extension")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let bytes = value
        .get("data")
        .and_then(Value::as_str)
        .and_then(base64_decode)
        .ok_or_else(|| ToolError::new("图标的 data 不是 base64"))?;
    library::check_icon(&extension, &bytes).map_err(ToolError::new)?;
    Ok((extension, bytes))
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    })
}

/// 存一个游戏（页面上的“保存”）：没给的项照原来的。先把要存的都查一遍（按键、热词、图标、进程名和别的游戏重不重），
/// 都对了再写，免得存一半。
pub(crate) async fn save(
    inner: Arc<Inner>,
    ctx: Context,
    args: Value,
) -> Result<ToolOutput, ToolError> {
    let id = id_arg(&args)?;
    let library = inner.library_for(ctx.bridge());
    if library.dir().is_none() {
        return Err(ToolError::new("宿主没给游戏库数据目录，存不了"));
    }
    let keys: Option<KeySequence> = match args.get("chat") {
        Some(value) => Some(
            serde_json::from_value(value.clone())
                .map_err(|e| ToolError::new(format!("chat 不是按键数据：{e}")))?,
        ),
        None => None,
    };
    if let Some(keys) = &keys {
        chat::check_keys(keys).map_err(ToolError::new)?;
    }
    let hotwords = args.get("hotwords").and_then(strings);
    if let Some(words) = &hotwords {
        chat::tidy_hotwords(words).map_err(ToolError::new)?;
    }
    let icon = match args.get("icon") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => Some(Some(icon_arg(value)?)),
    };
    // chatRegion: null 清掉记着的聊天区（读聊天时又整窗识别）；页面只能清，不能设（ADR 069 第 4 期审查 7：伙伴设置里那一行
    // 删了以后玩家在这里清）
    let clear_region = match args.get("chatRegion") {
        None => false,
        Some(Value::Null) => true,
        Some(_) => return Err(ToolError::new("chatRegion 只能给 null（清掉记着的聊天区）")),
    };
    let saved = blocking(&inner, move |_| -> Result<Value, String> {
        let save_chat = |library: &Library, id: &str| -> Result<(), String> {
            if keys.is_none() && hotwords.is_none() && !clear_region {
                return Ok(());
            }
            let current = library
                .chat(id)
                .ok_or_else(|| format!("游戏库里没有 {id}"))?;
            library.save_chat(
                id,
                keys.as_ref().unwrap_or(&current.keys),
                hotwords.as_deref().unwrap_or(&current.hotwords),
                if clear_region {
                    None
                } else {
                    current.chat_region
                },
            )
        };
        if id == ANY {
            save_chat(&library, ANY)?;
            let any = library.chat(ANY).expect("* 总有");
            return Ok(json!({"id": ANY, "chat": any.keys, "hotwords": any.hotwords}));
        }
        let current = library
            .get(&id)
            .ok_or_else(|| format!("游戏库里没有 {id}"))?;
        let name = args.get("name").and_then(Value::as_str).map(str::trim);
        let processes = args.get("processNames").and_then(strings).map(|list| {
            list.into_iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
        });
        let launch_path = args
            .get("launchPath")
            .and_then(Value::as_str)
            .map(|p| p.trim().to_string());
        if let Some(processes) = &processes {
            let games = library.games();
            if let Some((process, other)) = processes.iter().find_map(|p| {
                games
                    .iter()
                    .find(|g| g.id != id && g.matches(p))
                    .map(|g| (p, g))
            }) {
                return Err(format!(
                    "进程名 {process} 已经是「{}」的了（{}），同一个进程不能认成两个游戏",
                    other.name, other.id
                ));
            }
        }
        if name.is_some() || processes.is_some() || launch_path.is_some() || icon.is_some() {
            let edit = Edit {
                id: id.clone(),
                name: name.map_or_else(|| current.name.clone(), str::to_string),
                process_names: processes.unwrap_or_else(|| current.process_names.clone()),
                launch_path: launch_path.unwrap_or_else(|| current.launch_path.clone()),
                // 没给 = 不动（同名）；null = 去掉；新图标的名字由游戏库定
                icon: match &icon {
                    Some(None) => None,
                    _ => current.icon.clone(),
                },
            };
            let new_icon = match &icon {
                Some(Some((extension, bytes))) => Some(Icon { extension, bytes }),
                _ => None,
            };
            library.save(&edit, new_icon)?;
        }
        let flag = |name: &str| args.get(name).and_then(Value::as_bool);
        let (elevated, fullscreen) = (flag("needsElevatedInput"), flag("exclusiveFullscreen"));
        if elevated.is_some() || fullscreen.is_some() {
            library.set_flags(
                &id,
                elevated.unwrap_or(current.needs_elevated_input),
                fullscreen.unwrap_or(current.exclusive_fullscreen),
            )?;
        }
        save_chat(&library, &id)?;
        let game = library
            .get(&id)
            .ok_or_else(|| format!("存了但读不回 {id}"))?;
        Ok(game_view(&library, &game))
    })
    .await?
    .map_err(ToolError::new)?;
    let refreshed = inner.clone();
    blocking(&inner, move |_| refreshed.refresh_known()).await?;
    Ok(ToolOutput::json(json!({ "saved": saved })))
}

/// 删掉玩家自己加的游戏；自带的恢复原样（和旧「游戏」页一样：自带的是“恢复默认”）。
pub(crate) async fn remove(
    inner: Arc<Inner>,
    ctx: Context,
    args: Value,
) -> Result<ToolOutput, ToolError> {
    let id = id_arg(&args)?;
    let library = inner.library_for(ctx.bridge());
    if library.dir().is_none() {
        return Err(ToolError::new("宿主没给游戏库数据目录，存不了"));
    }
    let result = blocking(&inner, move |_| -> Result<&'static str, String> {
        let game = library
            .get(&id)
            .ok_or_else(|| format!("游戏库里没有 {id}"))?;
        if game.builtin {
            library.reset(&id)?;
            Ok("reset")
        } else {
            library.remove(&id)?;
            Ok("deleted")
        }
    })
    .await?
    .map_err(ToolError::new)?;
    let refreshed = inner.clone();
    blocking(&inner, move |_| refreshed.refresh_known()).await?;
    Ok(ToolOutput::json(json!({ "result": result })))
}

/// 图标：游戏库里的游戏用它的图标，`find` 给的已安装游戏用主程序的图标（取过的记住）。
pub(crate) async fn icon(
    inner: Arc<Inner>,
    ctx: Context,
    args: Value,
) -> Result<ToolOutput, ToolError> {
    let id = text_arg(&args, "game")
        .map(str::to_string)
        .ok_or_else(|| ToolError::new("要给 game：游戏 id 或已安装游戏 id"))?;
    let library = inner.library_for(ctx.bridge());
    let lookup = id.clone();
    let own = blocking(&inner, move |_| {
        library.get(&lookup).map(|_| library.icon(&lookup))
    })
    .await?;
    let bytes = match own {
        Some(bytes) => bytes,
        None => {
            let cached = inner
                .icons
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .cloned();
            match cached {
                Some(bytes) => bytes,
                None => {
                    let wanted = id.clone();
                    let bytes = blocking(&inner, move |s| {
                        s.installed(None)
                            .into_iter()
                            .find(|g| g.id == wanted)
                            .and_then(|g| s.installed_icon(&g))
                    })
                    .await?;
                    inner
                        .icons
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(id, bytes.clone());
                    bytes
                }
            }
        }
    };
    Ok(ToolOutput::json(
        json!({ "dataUrl": bytes.as_deref().map(data_url) }),
    ))
}

/// 控制台通道的开关（[`console`]）：不给 `enabled` 是看状态。
pub(crate) async fn console(
    inner: Arc<Inner>,
    ctx: Context,
    args: Value,
) -> Result<ToolOutput, ToolError> {
    let id = id_arg(&args)?;
    let enabled = args.get("enabled").and_then(Value::as_bool);
    let library = inner.library_for(ctx.bridge());
    let lookup = id.clone();
    let (game, keys) = blocking(&inner, move |_| {
        (library.get(&lookup), library.chat(&lookup).map(|c| c.keys))
    })
    .await?;
    let game = game.ok_or_else(|| ToolError::new(format!("游戏库里没有 {id}")))?;
    let console_keys = keys.and_then(|k| k.console);
    let backups = inner.library().dir().map(|d| d.join("backups"));
    let status = blocking(&inner, move |s| -> Result<console::Status, String> {
        let seen = || {
            let matches = |p: &str| game.matches(p);
            let steam: Vec<find::InstalledGame> = s
                .installed(None)
                .into_iter()
                .filter(|g| g.source == "steam")
                .collect();
            console::Seen {
                install_dir: (!game.process_names.is_empty())
                    .then(|| find::find_match(&steam, &game.name, &game.process_names))
                    .flatten()
                    .map(|g| std::path::PathBuf::from(&g.install_dir)),
                running: s.processes().iter().any(|p| matches(p)),
                started_ms: s.started_ms(&matches),
            }
        };
        let Some(enabled) = enabled else {
            return Ok(console::status(console_keys.as_ref(), &seen()));
        };
        let keys = console_keys
            .as_ref()
            .ok_or("这个游戏的按键数据里没有控制台通道")?;
        let now = seen();
        if now.running {
            return Err(format!(
                "「{}」正在运行：先退出游戏再切换（游戏开着时不改它的目录）",
                game.name
            ));
        }
        let install = now.install_dir.clone().ok_or_else(|| {
            format!(
                "没找到「{}」的 Steam 安装目录（控制台通道只支持 Steam 版）",
                game.name
            )
        })?;
        let backups = backups.ok_or("宿主没给游戏库数据目录，备份不了 autoexec.cfg")?;
        let cfg = console::cfg_dir_in(&install, keys);
        console::write_switch(&cfg, keys.trigger_key.trim(), enabled, &backups, s.now_ms())?;
        Ok(console::status(Some(keys), &now))
    })
    .await?
    .map_err(ToolError::new)?;
    Ok(ToolOutput::json(json!(status)))
}

// ---------------------------------------------------------------- base64（页面和插件之间传图标、文件的字节）

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// 标准 base64（带 `=` 补齐）。
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// 读标准 base64（空白忽略，`=` 补齐可有可无）；不是 base64 是 None。
pub(crate) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buffer, mut bits) = (0u32, 0u32);
    let mut ended = false;
    for c in text.bytes() {
        if c.is_ascii_whitespace() {
            continue;
        }
        if c == b'=' {
            ended = true;
            continue;
        }
        if ended {
            return None;
        }
        let value = ALPHABET.iter().position(|a| *a == c)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// 图标字节 → `data:` 地址（按文件头认 PNG / JPEG / WebP）。
fn data_url(bytes: &[u8]) -> String {
    let mime = if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "application/octet-stream"
    };
    format!("data:{mime};base64,{}", base64_encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for sample in [
            &b""[..],
            b"f",
            b"fo",
            b"foo",
            b"foob",
            b"fooba",
            b"foobar",
            &[0, 255, 128, 7],
        ] {
            let text = base64_encode(sample);
            assert_eq!(base64_decode(&text).as_deref(), Some(sample), "{text}");
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_decode("Zm8").as_deref(), Some(&b"fo"[..]));
        assert_eq!(base64_decode("不是"), None);
        assert_eq!(base64_decode("Zm=8"), None);
    }
}
