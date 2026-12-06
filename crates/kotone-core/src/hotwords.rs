//! 识别时的热词槽位（纯推模型）：
//!
//! 语音输入插件随前台切换经插件桥 `kotone/hearing.set_hotwords` 推送到地基内存槽（[`set`]），
//! 识别会话创建时经 [`current`] 直接 O(1) 读取，不跨线程拉取任何插件。

use std::collections::HashSet;
use std::sync::RwLock;

/// 一次最多保留的热词条数。
pub const MAX_PUSHED_WORDS: usize = 500;

/// 单条热词的最大字符数。
pub const MAX_WORD_CHARS: usize = 128;

static PUSHED: RwLock<Option<Vec<String>>> = RwLock::new(None);

/// 推送当前生效的热词列表（去首尾空白、去空、去重、单条超长或含控制字符跳过、最多保留 [`MAX_PUSHED_WORDS`] 条）。
/// 推送后 [`current`] 直接 O(1) 返回这份热词。返回实际保留的条数。
pub fn set(words: Vec<String>) -> usize {
    let mut cleaned = Vec::with_capacity(words.len().min(MAX_PUSHED_WORDS));
    let mut seen = HashSet::with_capacity(words.len().min(MAX_PUSHED_WORDS));
    for word in words {
        let word = word.trim();
        if word.is_empty()
            || word.chars().count() > MAX_WORD_CHARS
            || word.chars().any(char::is_control)
        {
            continue;
        }
        if seen.insert(word.to_string()) {
            cleaned.push(word.to_string());
            if cleaned.len() >= MAX_PUSHED_WORDS {
                break;
            }
        }
    }
    let count = cleaned.len();
    *PUSHED.write().unwrap_or_else(|e| e.into_inner()) = Some(cleaned);
    count
}

/// 清空已推送的热词槽位（回到空，测试隔离用）。
pub fn clear_pushed() {
    *PUSHED.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 当前生效的热词：直接 O(1) 读取已推送的槽位，尚未推送时返回空列表。
pub fn current() -> Vec<String> {
    PUSHED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// 推模型：未推送时为空；set() 清洗去空、去重、截断上限；clear_pushed() 清空回到空。
    #[test]
    fn pushed_hotwords_are_cleaned_deduped_capped_and_cleared() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_pushed();
        assert!(current().is_empty());

        let saved = set(vec![
            "  大龙  ".into(),
            "".into(),
            "   ".into(),
            "大龙".into(),
            "闪现".into(),
            "带控制\n字符".into(),
            "a".repeat(MAX_WORD_CHARS + 1),
            "男爵".into(),
        ]);
        assert_eq!(saved, 3);
        assert_eq!(current(), ["大龙", "闪现", "男爵"]);

        // 推空列表后返回空
        assert_eq!(set(Vec::new()), 0);
        assert!(current().is_empty());

        // 超过上限截断到 MAX_PUSHED_WORDS
        let many: Vec<String> = (0..(MAX_PUSHED_WORDS + 50))
            .map(|i| format!("热词{i}"))
            .collect();
        assert_eq!(set(many), MAX_PUSHED_WORDS);
        assert_eq!(current().len(), MAX_PUSHED_WORDS);

        // clear_pushed() 后回到空
        clear_pushed();
        assert!(current().is_empty());
    }
}
