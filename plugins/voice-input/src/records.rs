//! 识别记录（以前是本体的 `kotone-core/src/history.rs`，ADR 070 第 1 期原样搬进语音输入插件）：插件数据目录里
//! `records/records.jsonl` 追加式 JSONL（`<KOTONE_HOME>/plugins/voice-input/data/records/`，宿主分配的目录）。
//!
//! 设计要点（照旧）：
//! - 追加式 JSONL：每处理一句（`voice-input.process`）追加一行，零索引成本；发没发出去由 `voice-input.mark` 改写那一行
//!   （[`update_in`]）；
//! - sessionId 就是工具给出去的 `record`；
//! - 录音（includeAudio）独立写到 `records/audio/<sessionId>.wav`，记录里的 audioFile 存相对文件名（这一期还没有谁交录音来，
//!   “语音输入”那条自动化是第 2 期的；0.1 的记录带着的录音照旧能放）；
//! - 同一目录的 append / trim / delete / clear / update / audio 写入在进程内串行，避免原子重写与追加竞争造成记录丢失；每个
//!   目录缓存非空行数，只有 capped 真正超限时才读取并裁剪完整 JSONL。
//! - 0.1 的识别记录（`~/.kotone/history/history.jsonl` 和 `audio/`，或者玩家自定义的目录）升级时复制一份过来（[`import_old`]，
//!   只一次，复制过记个标记 [`IMPORTED_MARK`]，清空记录以后也不再复制回来；旧的不删，ADR 072）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Default)]
struct DirectoryState {
    /// 当前进程首次访问时按需统计；之后随写操作维护。
    record_count: Option<usize>,
}

fn directory_state(dir: &Path) -> Arc<Mutex<DirectoryState>> {
    static STATES: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<DirectoryState>>>>> = OnceLock::new();
    let states = STATES.get_or_init(|| Mutex::new(HashMap::new()));
    let key = dir.to_path_buf();
    let mut states = states.lock().unwrap();
    states
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(DirectoryState::default())))
        .clone()
}

/// 历史记录模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecordsMode {
    /// 只保留最近 maxRecords 条（默认）
    Capped,
    /// 全部保留（不裁剪）
    KeepAll,
    /// 关闭：orchestrator 侧连草稿都不建，零开销
    Off,
}

/// 识别记录配置（插件设置的 `records` / `records_max`，[`crate::settings`]；默认 capped / 1000 / 不含音频）
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordsConfig {
    pub mode: RecordsMode,
    /// capped 模式下的容量上限
    pub max_records: u32,
    /// 是否随记录独立保存音频到 records/audio/
    pub include_audio: bool,
}

impl Default for RecordsConfig {
    fn default() -> Self {
        Self {
            mode: RecordsMode::Capped,
            max_records: 1000,
            include_audio: false,
        }
    }
}

/// 这一句后来怎么样了
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Sent,
    Cancelled,
    Error,
    /// 处理好了，还没说发没发出去（`voice-input.process` 刚记下，等 `voice-input.mark`）。
    Processed,
}

/// 一条历史记录（camelCase，与 config.json / eval 录档同风格）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    /// 与 eval 录档互查的会话 id
    pub session_id: String,
    /// 终态落账时间（ISO 8601 UTC）
    pub ts: String,
    pub engine_id: String,
    pub profile_id: Option<String>,
    /// 最终文本（无产出为空串）
    pub final_text: String,
    /// STT 识别原文；旧记录或缺省为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
    /// 后处理墙钟耗时；未跑 pipeline 或旧记录为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_duration_ms: Option<u64>,
    pub audio_ms: u64,
    pub first_partial_ms: Option<u64>,
    pub finalize_latency_ms: Option<u64>,
    pub outcome: Outcome,
    pub error: Option<String>,
    /// 相对 records/audio/ 的文件名；includeAudio 关闭或音频写入失败时为 null
    pub audio_file: Option<String>,
    /// 发到了哪个游戏（游戏配置 id 和名字，取自“发到游戏”入口的结果，ADR 043 D10）。没发出去、旧记录没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<Place>,
    /// 发到了哪个频道（频道 id 和名字，例如 `team` / “队伍”）。没发出去、旧记录没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Place>,
    /// 发的时候前台那个窗口（HWND 的数值，取自“发到游戏”入口的回执，ADR 070 第 2 期）：“重发”只发回这个窗口。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
}

/// 识别记录里“发到了哪里”的一项：id（游戏配置 id、频道 id）和界面上的名字（当时的名字，改了配置也照旧显示）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Place {
    pub id: String,
    pub name: String,
}

// ---------- 路径 ----------

/// 插件数据目录里放识别记录的地方。
pub fn records_dir(data: &Path) -> PathBuf {
    data.join("records")
}

/// 记录文件（0.1 叫 `history.jsonl`，[`import_old`] 复制过来时改名）。
pub const FILE: &str = "records.jsonl";
/// 0.1 的记录文件名。
pub const OLD_FILE: &str = "history.jsonl";

fn jsonl_path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

fn audio_dir(dir: &Path) -> PathBuf {
    dir.join("audio")
}

// ---------- 追加 ----------

/// 追加一条记录到指定目录（测试可指向临时目录）。
/// capped 且超上限时裁剪：全读 → 保留尾部 maxRecords 条 → 原子重写；
/// 被裁掉的记录若带 audioFile，一并删除对应 wav（best-effort）。
pub fn append_in(dir: &Path, record: &Record, cfg: &RecordsConfig) -> Result<(), String> {
    if cfg.mode == RecordsMode::Off {
        return Ok(());
    }
    let state = directory_state(dir);
    let mut state = state.lock().unwrap();
    append_unlocked(dir, record, cfg, &mut state)
}

fn append_unlocked(
    dir: &Path,
    record: &Record,
    cfg: &RecordsConfig,
    state: &mut DirectoryState,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建历史目录失败: {e}"))?;
    let line = serde_json::to_string(record).map_err(|e| format!("序列化历史记录失败: {e}"))?;
    let path = jsonl_path(dir);
    {
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("打开历史文件失败: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("写入历史记录失败: {e}"))?;
    }
    if cfg.mode == RecordsMode::Capped {
        let count = match state.record_count {
            Some(count) => count.saturating_add(1),
            None => count_nonempty_lines(&path)?,
        };
        state.record_count = Some(count);
        if count > cfg.max_records as usize {
            state.record_count = Some(trim_unlocked(dir, cfg.max_records)?);
        }
    } else if let Some(count) = state.record_count.as_mut() {
        *count = count.saturating_add(1);
    }
    Ok(())
}

/// capped 裁剪：超出 max 时保留尾部 N 条原子重写，并清理被裁记录的音频
fn trim_unlocked(dir: &Path, max: u32) -> Result<usize, String> {
    let path = jsonl_path(dir);
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return Ok(0), // 刚写完读不到是异常情况；不致命，下次再裁
    };
    let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let max = max as usize;
    if lines.len() <= max {
        return Ok(lines.len());
    }
    let (dropped, kept) = lines.split_at(lines.len() - max);
    let kept_audio: std::collections::HashSet<String> = kept
        .iter()
        .filter_map(|line| serde_json::from_str::<Record>(line).ok())
        .filter_map(|rec| rec.audio_file)
        .collect();
    // 被裁记录的音频一并删除（best-effort，删不掉不阻塞裁剪）
    for line in dropped {
        if let Ok(rec) = serde_json::from_str::<Record>(line) {
            if let Some(file) = rec.audio_file {
                // error → retry 会产生两条共享同一会话音频的记录；
                // 只裁掉旧记录时不能误删仍被保留记录引用的 WAV。
                if !kept_audio.contains(&file) {
                    let _ = std::fs::remove_file(audio_dir(dir).join(file));
                }
            }
        }
    }
    let mut out = kept.join("\n");
    out.push('\n');
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, out).map_err(|e| format!("裁剪历史失败: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("落盘历史裁剪失败: {e}"))?;
    Ok(kept.len())
}

fn count_nonempty_lines(path: &Path) -> Result<usize, String> {
    use std::io::BufRead as _;
    let file = std::fs::File::open(path).map_err(|e| format!("读取历史记录数失败: {e}"))?;
    let reader = std::io::BufReader::new(file);
    reader.lines().try_fold(0usize, |count, line| {
        let line = line.map_err(|e| format!("读取历史记录数失败: {e}"))?;
        Ok(count + usize::from(!line.trim().is_empty()))
    })
}

// ---------- 读取 / 清空 ----------

/// 读取指定目录的全部记录（新→旧；坏行跳过不致命）
pub fn list_in(dir: &Path) -> Result<Vec<Record>, String> {
    let state = directory_state(dir);
    let _state = state.lock().unwrap();
    list_unlocked(dir)
}

fn list_unlocked(dir: &Path) -> Result<Vec<Record>, String> {
    let path = jsonl_path(dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("读取历史文件失败: {e}"))?;
    let mut records: Vec<Record> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    records.reverse();
    Ok(records)
}

/// 删除一条记录（按 sessionId + ts 精确匹配；未找到 = 静默成功，幂等）。
/// 该记录带录音时，若对应 wav 不再被任何保留记录引用则一并删除——
/// error → retry 会共享同 sessionId 的音频，不能误删仍被引用的 WAV。
/// 删除指定目录中的一条记录：全读 → 过滤目标行 → 原子重写（同 trim_in 模式），
/// 再按引用保护清理音频。记录不存在时直接返回成功（幂等，无 IO 副作用）。
pub fn delete_in(dir: &Path, session_id: &str, ts: &str) -> Result<(), String> {
    let state = directory_state(dir);
    let mut state = state.lock().unwrap();
    let removed = delete_unlocked(dir, session_id, ts)?;
    if removed > 0 {
        if let Some(count) = state.record_count.as_mut() {
            *count = count.saturating_sub(removed);
        }
    }
    Ok(())
}

fn delete_unlocked(dir: &Path, session_id: &str, ts: &str) -> Result<usize, String> {
    let path = jsonl_path(dir);
    if !path.exists() {
        return Ok(0);
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("读取历史文件失败: {e}"))?;
    let mut kept: Vec<String> = Vec::new();
    let mut removed_audio: Option<String> = None;
    let mut removed_count = 0usize;
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        if let Ok(rec) = serde_json::from_str::<Record>(line) {
            if rec.session_id == session_id && rec.ts == ts {
                removed_count += 1;
                removed_audio = rec.audio_file;
                continue; // 丢弃目标行
            }
        }
        kept.push(line.to_string());
    }
    if removed_count == 0 {
        return Ok(0);
    }
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, out).map_err(|e| format!("删除历史记录失败: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("落盘历史删除失败: {e}"))?;
    // 音频清理：仅当该 wav 不再被保留记录引用（error→retry 共享音频保护）
    if let Some(file) = removed_audio {
        let still_referenced = kept.iter().any(|line| {
            serde_json::from_str::<Record>(line)
                .ok()
                .is_some_and(|r| r.audio_file.as_deref() == Some(file.as_str()))
        });
        if !still_referenced {
            let _ = std::fs::remove_file(audio_dir(dir).join(&file));
        }
    }
    Ok(removed_count)
}

/// 清空指定目录（jsonl + audio/ 目录整体删除）
pub fn clear_in(dir: &Path) -> Result<(), String> {
    let state = directory_state(dir);
    let mut state = state.lock().unwrap();
    // 任一步骤失败都让下次 append 从磁盘重新统计，避免部分清理后的缓存过期。
    state.record_count = None;
    let path = jsonl_path(dir);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("删除历史文件失败: {e}"))?;
    }
    let adir = audio_dir(dir);
    if adir.exists() {
        std::fs::remove_dir_all(&adir).map_err(|e| format!("删除历史音频目录失败: {e}"))?;
    }
    state.record_count = Some(0);
    Ok(())
}

/// 改一条记录（`voice-input.mark`：发没发出去）：找这个 sessionId 最后写的那一行，`edit` 改完原子重写。找不到回 Ok(None)。
pub fn update_in(
    dir: &Path,
    session_id: &str,
    edit: impl FnOnce(&mut Record),
) -> Result<Option<Record>, String> {
    let state = directory_state(dir);
    let _state = state.lock().unwrap();
    let path = jsonl_path(dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("读取识别记录失败: {e}"))?;
    let mut lines: Vec<String> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    let Some((at, mut record)) = lines.iter().enumerate().rev().find_map(|(i, line)| {
        serde_json::from_str::<Record>(line)
            .ok()
            .filter(|r| r.session_id == session_id)
            .map(|r| (i, r))
    }) else {
        return Ok(None);
    };
    edit(&mut record);
    lines[at] = serde_json::to_string(&record).map_err(|e| format!("序列化识别记录失败: {e}"))?;
    let mut out = lines.join("\n");
    out.push('\n');
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, out).map_err(|e| format!("改写识别记录失败: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("落盘识别记录失败: {e}"))?;
    Ok(Some(record))
}

/// 一条录音的路径（`audioFile` 只能是 [`write_audio_in`] 写的那种文件名，不许带目录）。
pub fn audio_path(dir: &Path, file: &str) -> Option<PathBuf> {
    let safe = !file.is_empty()
        && file.ends_with(".wav")
        && !file.contains(['/', '\\', ':'])
        && !file.contains("..");
    safe.then(|| audio_dir(dir).join(file))
}

/// 0.1 的识别记录复制过（或者确认过没有可复制的）的标记：插件识别记录目录里的一个空文件。[`clear_in`] 只删记录文件和录音，
/// 不删它：玩家清空了记录，下次启动不会把 0.1 的旧记录又复制回来（隐私）。
pub const IMPORTED_MARK: &str = ".imported-0.1";

/// [`import_old`] 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OldRecords {
    /// 以前复制过（或者确认过没有可复制的）：有 [`IMPORTED_MARK`]，什么都没动。
    Done,
    /// 旧目录不在（没用过语音输入；或者玩家自定义的文件夹这会儿找不到）：什么都没动、没写标记，要不要当作“没有”由调用的定
    /// （[`mark_imported`]）。
    Missing,
    /// 旧目录在、里面没有记录文件：确认没有可复制的，写了标记。
    Nothing,
    /// 复制了这几条（连录音），写了标记。
    Copied(usize),
}

/// 写 [`IMPORTED_MARK`]（确认没有可复制的时候，例如默认的 `~/.kotone/history/` 不在）。
pub fn mark_imported(new: &Path) -> Result<(), String> {
    std::fs::create_dir_all(new).map_err(|e| format!("创建识别记录目录失败: {e}"))?;
    std::fs::write(new.join(IMPORTED_MARK), b"").map_err(|e| format!("记下“旧记录复制过”失败: {e}"))
}

/// 一行记录的 (sessionId, ts)：合并时认重复用。读不懂的行是 None（照样留着）。
fn record_key(line: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    Some((
        value.get("sessionId")?.as_str()?.to_string(),
        value.get("ts")?.as_str()?.to_string(),
    ))
}

/// 升级（ADR 072）：0.1 的识别记录目录（`old`：`~/.kotone/history/`，或者玩家在 0.1 设置里自定义的目录）里的
/// `history.jsonl` 和 `audio/` 复制到插件的记录目录（`new`），只一次（[`IMPORTED_MARK`]），旧的不删。
///
/// 插件这边已经有记录（上次复制到一半、或者复制成之前 0.2 已经记过）：旧的排在前面合进去，(sessionId, ts) 一样的不重复写，
/// 0.2 记的不会被盖掉。录音先复制、记录文件最后原子换上、标记最后写：中途失败回 Err，下次启动再来（再来一遍也不会重复）。
pub fn import_old(old: &Path, new: &Path) -> Result<OldRecords, String> {
    if new.join(IMPORTED_MARK).exists() {
        return Ok(OldRecords::Done);
    }
    if !old.is_dir() {
        return Ok(OldRecords::Missing);
    }
    let from = old.join(OLD_FILE);
    if !from.is_file() {
        mark_imported(new)?;
        return Ok(OldRecords::Nothing);
    }
    let state = directory_state(new);
    let mut state = state.lock().unwrap();
    std::fs::create_dir_all(new).map_err(|e| format!("创建识别记录目录失败: {e}"))?;
    let old_audio = audio_dir(old);
    if old_audio.is_dir() {
        let new_audio = audio_dir(new);
        std::fs::create_dir_all(&new_audio).map_err(|e| format!("创建录音目录失败: {e}"))?;
        for entry in std::fs::read_dir(&old_audio)
            .map_err(|e| format!("读取旧录音目录失败: {e}"))?
            .flatten()
        {
            let path = entry.path();
            if path.is_file() {
                if let Some(name) = path.file_name() {
                    std::fs::copy(&path, new_audio.join(name))
                        .map_err(|e| format!("复制录音失败: {e}"))?;
                }
            }
        }
    }
    let old_text =
        std::fs::read_to_string(&from).map_err(|e| format!("读取以前的识别记录失败: {e}"))?;
    let current = jsonl_path(new);
    let now_text = if current.exists() {
        std::fs::read_to_string(&current).map_err(|e| format!("读取识别记录失败: {e}"))?
    } else {
        String::new()
    };
    let have: std::collections::HashSet<(String, String)> =
        now_text.lines().filter_map(record_key).collect();
    let mut merged = String::new();
    let mut copied = 0;
    for line in old_text.lines().filter(|l| !l.trim().is_empty()) {
        if record_key(line).is_some_and(|key| have.contains(&key)) {
            continue;
        }
        merged.push_str(line);
        merged.push('\n');
        copied += 1;
    }
    for line in now_text.lines().filter(|l| !l.trim().is_empty()) {
        merged.push_str(line);
        merged.push('\n');
    }
    // 记录文件最后写（先写临时文件再改名）：没复制完的下次启动再来
    let tmp = current.with_extension("jsonl.tmp");
    std::fs::write(&tmp, merged).map_err(|e| format!("复制识别记录失败: {e}"))?;
    std::fs::rename(&tmp, &current).map_err(|e| format!("落盘识别记录失败: {e}"))?;
    state.record_count = Some(count_nonempty_lines(&current)?);
    drop(state);
    mark_imported(new)?;
    Ok(OldRecords::Copied(copied))
}

/// includeAudio 落音频：把会话 PCM 直接写到 records/audio/<sessionId>.wav。
/// 成功返回相对文件名（填入 Record.audioFile）；失败返回 None，
/// 记录本身仍照常写入。该路径与 evalRecording 完全独立。
pub fn write_audio_in(dir: &Path, session_id: &str, pcm: &[f32]) -> Option<String> {
    if session_id.is_empty()
        || session_id.contains('/')
        || session_id.contains('\\')
        || session_id.contains("..")
    {
        return None;
    }
    let state = directory_state(dir);
    let _state = state.lock().unwrap();
    let adir = audio_dir(dir);
    std::fs::create_dir_all(&adir).ok()?;
    let name = format!("{session_id}.wav");
    crate::wav::write_wav(&adir.join(&name), pcm).ok()?;
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(session_id: &str, outcome: Outcome) -> Record {
        Record {
            session_id: session_id.to_string(),
            ts: "2026-05-20T12:00:00Z".to_string(),
            engine_id: "mock-stream".to_string(),
            profile_id: Some("lol".to_string()),
            final_text: format!("文本-{session_id}"),
            source_text: None,
            process_duration_ms: None,
            audio_ms: 1500,
            first_partial_ms: Some(300),
            finalize_latency_ms: Some(120),
            outcome,
            error: (outcome == Outcome::Error).then(|| "注入失败".to_string()),
            audio_file: None,
            game: None,
            channel: None,
            window: None,
        }
    }

    fn cfg(mode: RecordsMode, max: u32) -> RecordsConfig {
        RecordsConfig {
            mode,
            max_records: max,
            include_audio: false,
        }
    }

    #[test]
    fn default_config_matches_doc() {
        let c = RecordsConfig::default();
        assert_eq!(c.mode, RecordsMode::Capped);
        assert_eq!(c.max_records, 1000);
        assert!(!c.include_audio);
        // 0.1 的自定义历史目录（`history.dir`）没有了：记录在插件的数据目录里（宿主分配的），升级时从旧目录复制一份
        // （[`import_old`]）。序列化出来也没有这个键。
        assert!(serde_json::to_value(&c).unwrap().get("dir").is_none());
        // serde 形态：kebab-case 枚举 + camelCase 字段
        let j = serde_json::to_value(&c).unwrap();
        assert_eq!(j["mode"], "capped");
        assert!(j.get("maxRecords").is_some());
        assert!(j.get("includeAudio").is_some());
        assert_eq!(
            serde_json::from_value::<RecordsMode>(serde_json::json!("keep-all")).unwrap(),
            RecordsMode::KeepAll
        );
        assert_eq!(
            serde_json::from_value::<RecordsMode>(serde_json::json!("off")).unwrap(),
            RecordsMode::Off
        );
    }

    #[test]
    fn append_and_list_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        append_in(
            dir.path(),
            &rec("s1", Outcome::Sent),
            &cfg(RecordsMode::Capped, 10),
        )
        .unwrap();
        append_in(
            dir.path(),
            &rec("s2", Outcome::Cancelled),
            &cfg(RecordsMode::Capped, 10),
        )
        .unwrap();
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records.len(), 2);
        // 新→旧
        assert_eq!(records[0].session_id, "s2");
        assert_eq!(records[1].session_id, "s1");
        assert_eq!(records[1].outcome, Outcome::Sent);
        assert_eq!(records[1].profile_id.as_deref(), Some("lol"));
        assert!(records[1].error.is_none());
        assert_eq!(records[0].outcome, Outcome::Cancelled);
    }

    /// ADR 043 D10：记录里多了发到哪个游戏、哪个频道（只加字段，原则 19）。有的写、读回来一样；没有的不写这两个键；
    /// 旧版本写的记录（没有这两个键）照样读，新版本写的记录旧版本也读得了（多的键不管）。
    #[test]
    fn game_and_channel_round_trip_and_old_records_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let mut sent = rec("s1", Outcome::Sent);
        sent.game = Some(Place {
            id: "lol".into(),
            name: "英雄联盟".into(),
        });
        sent.channel = Some(Place {
            id: "team".into(),
            name: "队伍".into(),
        });
        let failed = rec("s2", Outcome::Error);
        append_in(dir.path(), &sent, &cfg(RecordsMode::KeepAll, 10)).unwrap();
        append_in(dir.path(), &failed, &cfg(RecordsMode::KeepAll, 10)).unwrap();

        let raw = std::fs::read_to_string(jsonl_path(dir.path())).unwrap();
        let lines: Vec<serde_json::Value> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            lines[0]["game"],
            serde_json::json!({"id": "lol", "name": "英雄联盟"})
        );
        assert_eq!(
            lines[0]["channel"],
            serde_json::json!({"id": "team", "name": "队伍"})
        );
        assert!(lines[1].get("game").is_none() && lines[1].get("channel").is_none());

        let records = list_in(dir.path()).unwrap();
        assert_eq!(records[1].game, sent.game);
        assert_eq!(records[1].channel, sent.channel);
        assert!(records[0].game.is_none() && records[0].channel.is_none());

        // 旧版本写的一行（没有 game / channel、也没有 sourceText 这些后加的键）
        let old = r#"{"sessionId":"old","ts":"2026-05-01T00:00:00Z","engineId":"e","profileId":null,"finalText":"老的","audioMs":0,"firstPartialMs":null,"finalizeLatencyMs":null,"outcome":"sent","error":null,"audioFile":null}"#;
        let r: Record = serde_json::from_str(old).unwrap();
        assert!(r.game.is_none() && r.channel.is_none());
        assert_eq!(r.final_text, "老的");
    }

    #[test]
    fn off_mode_skips_io() {
        let dir = tempfile::tempdir().unwrap();
        append_in(
            dir.path(),
            &rec("s1", Outcome::Sent),
            &cfg(RecordsMode::Off, 10),
        )
        .unwrap();
        assert!(!jsonl_path(dir.path()).exists(), "off 模式不应产生任何 IO");
        assert!(list_in(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn keep_all_never_trims() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..5 {
            append_in(
                dir.path(),
                &rec(&format!("s{i}"), Outcome::Sent),
                &cfg(RecordsMode::KeepAll, 2),
            )
            .unwrap();
        }
        assert_eq!(list_in(dir.path()).unwrap().len(), 5);
    }

    #[test]
    fn capped_boundary_exact_max_kept() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3 {
            append_in(
                dir.path(),
                &rec(&format!("s{i}"), Outcome::Sent),
                &cfg(RecordsMode::Capped, 3),
            )
            .unwrap();
        }
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records.len(), 3, "恰好到上限不应裁剪");
    }

    #[test]
    fn capped_over_max_trims_oldest_and_deletes_audio() {
        let dir = tempfile::tempdir().unwrap();
        // 给最老一条挂音频文件，验证裁剪联动删除
        let adir = audio_dir(dir.path());
        std::fs::create_dir_all(&adir).unwrap();
        std::fs::write(adir.join("s0.wav"), b"RIFF-fake").unwrap();
        let mut r0 = rec("s0", Outcome::Sent);
        r0.audio_file = Some("s0.wav".to_string());
        append_in(dir.path(), &r0, &cfg(RecordsMode::Capped, 2)).unwrap();
        append_in(
            dir.path(),
            &rec("s1", Outcome::Sent),
            &cfg(RecordsMode::Capped, 2),
        )
        .unwrap();
        append_in(
            dir.path(),
            &rec("s2", Outcome::Error),
            &cfg(RecordsMode::Capped, 2),
        )
        .unwrap();
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].session_id, "s2");
        assert_eq!(records[1].session_id, "s1");
        assert!(!adir.join("s0.wav").exists(), "被裁记录的音频应一并删除");
    }

    #[test]
    fn capped_trim_keeps_audio_still_referenced_by_retry_record() {
        let dir = tempfile::tempdir().unwrap();
        let adir = audio_dir(dir.path());
        std::fs::create_dir_all(&adir).unwrap();
        std::fs::write(adir.join("shared.wav"), b"RIFF-fake").unwrap();

        let mut failed = rec("same-session", Outcome::Error);
        failed.audio_file = Some("shared.wav".to_string());
        append_in(dir.path(), &failed, &cfg(RecordsMode::Capped, 1)).unwrap();

        let mut retried = rec("same-session", Outcome::Sent);
        retried.audio_file = Some("shared.wav".to_string());
        append_in(dir.path(), &retried, &cfg(RecordsMode::Capped, 1)).unwrap();

        assert_eq!(list_in(dir.path()).unwrap().len(), 1);
        assert!(
            adir.join("shared.wav").exists(),
            "仍被重试成功记录引用的音频不能删除"
        );
    }

    #[test]
    fn list_skips_corrupt_lines() {
        let dir = tempfile::tempdir().unwrap();
        append_in(
            dir.path(),
            &rec("s1", Outcome::Sent),
            &cfg(RecordsMode::Capped, 10),
        )
        .unwrap();
        // 手工追加坏行（并发写交错的最坏情况）
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(jsonl_path(dir.path()))
            .unwrap();
        writeln!(f, "not json {{{{").unwrap();
        append_in(
            dir.path(),
            &rec("s2", Outcome::Sent),
            &cfg(RecordsMode::Capped, 10),
        )
        .unwrap();
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records.len(), 2, "坏行应跳过: {records:?}");
        assert_eq!(records[0].session_id, "s2");
    }

    #[test]
    fn clear_removes_jsonl_and_audio() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = rec("s1", Outcome::Sent);
        r.audio_file = Some("s1.wav".to_string());
        append_in(dir.path(), &r, &cfg(RecordsMode::KeepAll, 10)).unwrap();
        let adir = audio_dir(dir.path());
        std::fs::create_dir_all(&adir).unwrap();
        std::fs::write(adir.join("s1.wav"), b"x").unwrap();
        clear_in(dir.path()).unwrap();
        assert!(!jsonl_path(dir.path()).exists());
        assert!(!adir.exists());
        // 空目录清空不报错
        clear_in(dir.path()).unwrap();
    }

    #[test]
    fn write_audio_writes_history_wav_without_eval_dir() {
        let dir = tempfile::tempdir().unwrap();
        let pcm = vec![0.25f32; crate::wav::SAMPLE_RATE as usize];
        let name = write_audio_in(dir.path(), "s1", &pcm);
        assert_eq!(name.as_deref(), Some("s1.wav"));
        let written = crate::wav::read_wav(&audio_dir(dir.path()).join("s1.wav")).unwrap();
        assert_eq!(written.len(), pcm.len());
        assert!(write_audio_in(dir.path(), "../escape", &pcm).is_none());
    }

    // ---------- 单条删除（delete_in） ----------

    fn rec_with_audio(session_id: &str, ts: &str, audio: Option<&str>) -> Record {
        let mut r = rec(session_id, Outcome::Sent);
        r.ts = ts.to_string();
        r.audio_file = audio.map(String::from);
        r
    }

    fn write_audio_file(dir: &Path, name: &str) {
        let adir = audio_dir(dir);
        std::fs::create_dir_all(&adir).unwrap();
        std::fs::write(adir.join(name), b"RIFF-fake").unwrap();
    }

    #[test]
    fn delete_removes_record_and_its_audio_only() {
        let dir = tempfile::tempdir().unwrap();
        write_audio_file(dir.path(), "a.wav");
        write_audio_file(dir.path(), "b.wav");
        append_in(
            dir.path(),
            &rec_with_audio("a", "t1", Some("a.wav")),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();
        append_in(
            dir.path(),
            &rec_with_audio("b", "t2", Some("b.wav")),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();
        append_in(
            dir.path(),
            &rec_with_audio("c", "t3", None),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();

        delete_in(dir.path(), "a", "t1").unwrap();
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records.len(), 2, "records: {records:?}");
        assert!(!records.iter().any(|r| r.session_id == "a"));
        assert!(
            !audio_dir(dir.path()).join("a.wav").exists(),
            "被删记录的音频应一并删除"
        );
        assert!(
            audio_dir(dir.path()).join("b.wav").exists(),
            "其他记录的音频不受影响"
        );
    }

    #[test]
    fn delete_keeps_audio_still_referenced_by_retry_record() {
        let dir = tempfile::tempdir().unwrap();
        write_audio_file(dir.path(), "shared.wav");
        // error → retry 两条同 sessionId、不同 ts，共享同一音频
        let mut failed = rec_with_audio("s1", "t1", Some("shared.wav"));
        failed.outcome = Outcome::Error;
        failed.error = Some("注入失败".into());
        append_in(dir.path(), &failed, &cfg(RecordsMode::KeepAll, 10)).unwrap();
        append_in(
            dir.path(),
            &rec_with_audio("s1", "t2", Some("shared.wav")),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();

        // 删 error 那条：记录消失，但 wav 仍被 retry 记录引用，不能删
        delete_in(dir.path(), "s1", "t1").unwrap();
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].ts, "t2");
        assert!(
            audio_dir(dir.path()).join("shared.wav").exists(),
            "仍被保留记录引用的音频不能删除"
        );

        // 删最后一条（retry）：wav 不再被引用，一并删除
        delete_in(dir.path(), "s1", "t2").unwrap();
        assert!(list_in(dir.path()).unwrap().is_empty());
        assert!(!audio_dir(dir.path()).join("shared.wav").exists());
    }

    #[test]
    fn delete_missing_record_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        append_in(
            dir.path(),
            &rec_with_audio("a", "t1", None),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();
        // 不存在的记录：静默成功，文件不变
        delete_in(dir.path(), "a", "tX").unwrap();
        delete_in(dir.path(), "nope", "t1").unwrap();
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].session_id, "a");
        // 空目录/不存在文件：幂等成功
        let empty = tempfile::tempdir().unwrap();
        delete_in(empty.path(), "a", "t1").unwrap();
    }

    #[test]
    fn delete_last_record_leaves_valid_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        write_audio_file(dir.path(), "a.wav");
        append_in(
            dir.path(),
            &rec_with_audio("a", "t1", Some("a.wav")),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();
        delete_in(dir.path(), "a", "t1").unwrap();
        assert!(list_in(dir.path()).unwrap().is_empty());
        assert!(
            jsonl_path(dir.path()).exists(),
            "jsonl 保留为空文件（append 可继续）"
        );
        assert!(!audio_dir(dir.path()).join("a.wav").exists());
        // 删除后仍可继续追加
        append_in(
            dir.path(),
            &rec_with_audio("b", "t2", None),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();
        assert_eq!(list_in(dir.path()).unwrap().len(), 1);
    }

    #[test]
    fn concurrent_appends_do_not_lose_or_corrupt_records() {
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().to_path_buf());
        let barrier = Arc::new(std::sync::Barrier::new(33));
        let mut workers = Vec::new();
        for index in 0..32 {
            let path = path.clone();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                append_in(
                    &path,
                    &rec(&format!("concurrent-{index}"), Outcome::Sent),
                    &cfg(RecordsMode::Capped, 100),
                )
            }));
        }
        barrier.wait();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }

        let records = list_in(&path).unwrap();
        assert_eq!(records.len(), 32);
        let ids: std::collections::HashSet<_> = records
            .iter()
            .map(|record| record.session_id.as_str())
            .collect();
        assert_eq!(ids.len(), 32);
    }

    #[test]
    fn concurrent_delete_and_append_preserve_all_unrelated_records() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..20 {
            append_in(
                dir.path(),
                &rec(&format!("old-{index}"), Outcome::Sent),
                &cfg(RecordsMode::KeepAll, 100),
            )
            .unwrap();
        }

        let path = Arc::new(dir.path().to_path_buf());
        let barrier = Arc::new(std::sync::Barrier::new(21));
        let mut workers = Vec::new();
        for index in 0..10 {
            let path = path.clone();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                delete_in(&path, &format!("old-{index}"), "2026-05-20T12:00:00Z")
            }));
        }
        for index in 0..10 {
            let path = path.clone();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                append_in(
                    &path,
                    &rec(&format!("new-{index}"), Outcome::Sent),
                    &cfg(RecordsMode::KeepAll, 100),
                )
            }));
        }
        barrier.wait();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }

        let records = list_in(&path).unwrap();
        assert_eq!(records.len(), 20);
        for index in 0..10 {
            assert!(records
                .iter()
                .any(|record| record.session_id == format!("new-{index}")));
            assert!(!records
                .iter()
                .any(|record| record.session_id == format!("old-{index}")));
        }
    }
    /// `voice-input.mark`：改的是这个 sessionId 最后写的那一行，别的行原样；找不到回 None。
    #[test]
    fn update_changes_only_the_last_line_of_that_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = rec("s1", Outcome::Processed);
        first.ts = "2026-05-20T12:00:00Z".into();
        let mut retry = rec("s1", Outcome::Processed);
        retry.ts = "2026-05-20T12:00:05Z".into();
        let other = rec("s2", Outcome::Processed);
        for r in [&first, &retry, &other] {
            append_in(dir.path(), r, &cfg(RecordsMode::KeepAll, 10)).unwrap();
        }
        let updated = update_in(dir.path(), "s1", |r| {
            r.outcome = Outcome::Sent;
            r.channel = Some(Place {
                id: "team".into(),
                name: "队伍".into(),
            });
        })
        .unwrap()
        .unwrap();
        assert_eq!(updated.ts, "2026-05-20T12:00:05Z");
        let records = list_in(dir.path()).unwrap();
        assert_eq!(records[0].session_id, "s2");
        assert_eq!(records[0].outcome, Outcome::Processed);
        assert_eq!(records[1].outcome, Outcome::Sent);
        assert_eq!(records[1].channel.as_ref().unwrap().name, "队伍");
        assert_eq!(records[2].outcome, Outcome::Processed);
        assert!(update_in(dir.path(), "nope", |_| {}).unwrap().is_none());
        // 追加照旧能接着写（行数缓存没乱）
        append_in(
            dir.path(),
            &rec("s3", Outcome::Sent),
            &cfg(RecordsMode::Capped, 3),
        )
        .unwrap();
        assert_eq!(list_in(dir.path()).unwrap().len(), 3);
    }

    /// 升级：0.1 的记录和录音复制过来（改名 records.jsonl），旧的不删；新目录已经有记录就不再复制；旧目录没有就不动。
    #[test]
    fn old_records_are_copied_once_and_kept() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let target = new.path().join("records");
        // 旧目录不在：什么都不动，不写标记（要不要当作“没有”由外壳定）
        let gone = old.path().join("gone");
        assert_eq!(import_old(&gone, &target).unwrap(), OldRecords::Missing);
        assert!(!target.join(IMPORTED_MARK).exists());
        std::fs::write(
            old.path().join(OLD_FILE),
            r#"{"sessionId":"old","ts":"2026-05-01T00:00:00Z","engineId":"e","profileId":null,"finalText":"老的","audioMs":0,"firstPartialMs":null,"finalizeLatencyMs":null,"outcome":"sent","error":null,"audioFile":"old.wav"}
"#,
        )
        .unwrap();
        write_audio_file(old.path(), "old.wav");
        assert_eq!(
            import_old(old.path(), &target).unwrap(),
            OldRecords::Copied(1)
        );
        let records = list_in(&target).unwrap();
        assert_eq!(records[0].final_text, "老的");
        assert!(audio_dir(&target).join("old.wav").is_file());
        assert!(target.join(IMPORTED_MARK).is_file());
        assert!(old.path().join(OLD_FILE).is_file(), "旧的不删");
        assert!(audio_dir(old.path()).join("old.wav").is_file());
        // 再来一次：复制过了，不动（之后记的不会被旧的盖掉）
        append_in(
            &target,
            &rec("new", Outcome::Sent),
            &cfg(RecordsMode::KeepAll, 10),
        )
        .unwrap();
        assert_eq!(import_old(old.path(), &target).unwrap(), OldRecords::Done);
        assert_eq!(list_in(&target).unwrap().len(), 2);
        // 玩家清空了记录：标记还在，旧记录和录音不会被复制回来（隐私）
        clear_in(&target).unwrap();
        assert!(target.join(IMPORTED_MARK).is_file());
        assert_eq!(import_old(old.path(), &target).unwrap(), OldRecords::Done);
        assert!(list_in(&target).unwrap().is_empty());
        assert!(!audio_dir(&target).exists());
    }

    /// 上次复制到一半（没写上标记），或者复制成之前 0.2 已经记过：旧的合进来排在前面，一样的不重复，新记的还在。
    #[test]
    fn an_unfinished_copy_merges_without_duplicates() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let target = new.path().join("records");
        let line = |id: &str| {
            format!(
                r#"{{"sessionId":"{id}","ts":"2026-05-01T00:00:00Z","engineId":"e","profileId":null,"finalText":"{id}","audioMs":0,"firstPartialMs":null,"finalizeLatencyMs":null,"outcome":"sent","error":null,"audioFile":null}}"#
            )
        };
        std::fs::write(
            old.path().join(OLD_FILE),
            format!("{}\n{}\n", line("a"), line("b")),
        )
        .unwrap();
        std::fs::create_dir_all(&target).unwrap();
        // 上次已经复制进来了 a（标记没写上），之后又记了一条 c
        std::fs::write(
            jsonl_path(&target),
            format!("{}\n{}\n", line("a"), line("c")),
        )
        .unwrap();
        assert_eq!(
            import_old(old.path(), &target).unwrap(),
            OldRecords::Copied(1)
        );
        let ids: Vec<String> = list_in(&target)
            .unwrap()
            .into_iter()
            .map(|r| r.session_id)
            .collect();
        assert_eq!(ids.len(), 3, "{ids:?}");
        for id in ["a", "b", "c"] {
            assert!(ids.contains(&id.to_string()), "{ids:?}");
        }
        assert_eq!(import_old(old.path(), &target).unwrap(), OldRecords::Done);
    }

    /// 旧目录在、里面没有记录：确认没有可复制的，记下标记。
    #[test]
    fn an_empty_old_dir_is_marked_done() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let target = new.path().join("records");
        assert_eq!(
            import_old(old.path(), &target).unwrap(),
            OldRecords::Nothing
        );
        assert!(target.join(IMPORTED_MARK).is_file());
        assert_eq!(import_old(old.path(), &target).unwrap(), OldRecords::Done);
    }

    #[test]
    fn audio_paths_stay_inside_the_audio_dir() {
        let dir = Path::new("x");
        assert_eq!(
            audio_path(dir, "s1.wav"),
            Some(audio_dir(dir).join("s1.wav"))
        );
        for bad in ["", "../a.wav", "a/b.wav", "a\\b.wav", "C:a.wav", "a.txt"] {
            assert_eq!(audio_path(dir, bad), None, "{bad}");
        }
    }
}
