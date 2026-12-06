//! 识别时的热词从哪来：
//!
//! - **推模型（主路径）**：插件随前台切换经插件桥 `kotone/hearing.set_hotwords` 推送到内存态槽位（[`set`]），
//!   [`current`] / [`current_cached`] 直接 O(1) 读取，不跨线程拉取插件；
//! - **拉模型兜底（过渡期保留，待 3C 移除）**：若尚未推送（槽位为 `None`），回退到外壳通过 [`install`] 注册的拉取回调，
//!   按现在在玩的游戏（无游戏时 [`ANY_GAME`]）取热词并缓存 [`CACHE_FOR`]。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// “哪个游戏都行”：没有游戏在玩时向插件要的那一份（拉模型兜底用）。
pub const ANY_GAME: &str = "*";

/// 同一个游戏的热词记多久（拉模型兜底用）。
pub const CACHE_FOR: Duration = Duration::from_secs(5);

/// 推模型一次最多保留的热词条数。
pub const MAX_PUSHED_WORDS: usize = 500;

/// 单条热词的最大字符数。
pub const MAX_WORD_CHARS: usize = 128;

type Source = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

static PUSHED: RwLock<Option<Vec<String>>> = RwLock::new(None);
static SOURCE: RwLock<Option<Source>> = RwLock::new(None);
static CACHE: Mutex<Option<(String, Instant, Vec<String>)>> = Mutex::new(None);
/// 后台正在问（[`cached_for_game`] 只起一个）。
static REFRESHING: AtomicBool = AtomicBool::new(false);

/// 推送当前生效的热词列表（去首尾空白、去空、去重、单条超长跳过、最多保留 [`MAX_PUSHED_WORDS`] 条）。
/// 推送后 [`current`] / [`current_cached`] 直接 O(1) 返回这份热词，不再跨线程拉取插件。返回实际保留的条数。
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

/// 清空已推送的热词槽位（回到 `None`，测试隔离用）。
pub fn clear_pushed() {
    *PUSHED.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 装热词的来源（外壳启动时装一次；再装换掉，记着的清掉）。
pub fn install(source: impl Fn(&str) -> Vec<String> + Send + Sync + 'static) {
    *SOURCE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(source));
    forget();
}

/// 记着的热词清掉（玩家在游戏库里改了热词）。
pub fn forget() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 当前生效的热词：已通过 [`set`] 推送则直接 O(1) 返回；否则回退到旧拉取回调（[`crate::known_games::current`]）。
pub fn current() -> Vec<String> {
    if let Some(words) = PUSHED.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return words.clone();
    }
    let game = crate::known_games::current().unwrap_or_else(|| ANY_GAME.to_string());
    for_game(&game)
}

/// 当前生效的热词，**不等插件**：已通过 [`set`] 推送则直接 O(1) 返回 `Some(words)`；否则走旧缓存路径。
pub fn current_cached() -> Option<Vec<String>> {
    if let Some(words) = PUSHED.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Some(words.clone());
    }
    let game = crate::known_games::current().unwrap_or_else(|| ANY_GAME.to_string());
    cached_for_game(&game)
}

/// [`current_cached`]：这个游戏。
pub fn cached_for_game(game: &str) -> Option<Vec<String>> {
    if SOURCE.read().unwrap_or_else(|e| e.into_inner()).is_none() {
        return Some(Vec::new());
    }
    let (fresh, words) = {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        match cache.as_ref() {
            Some((id, at, words)) if id == game => (at.elapsed() < CACHE_FOR, Some(words.clone())),
            _ => (false, None),
        }
    };
    if !fresh && !REFRESHING.swap(true, Ordering::SeqCst) {
        let game = game.to_string();
        std::thread::spawn(move || {
            for_game(&game);
            REFRESHING.store(false, Ordering::SeqCst);
        });
    }
    words
}

/// 这个游戏的热词（[`ANY_GAME`] = 没对上游戏时那一份）。
pub fn for_game(game: &str) -> Vec<String> {
    let source = SOURCE.read().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(source) = source else {
        return Vec::new();
    };
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((id, at, words)) = cache.as_ref() {
            if id == game && at.elapsed() < CACHE_FOR {
                return words.clone();
            }
        }
    }
    let words = source(game);
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((game.to_string(), Instant::now(), words.clone()));
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// 装了来源才有热词；同一个游戏记一小会儿，换游戏、清掉就重新问。
    #[test]
    fn asks_the_installed_source_and_remembers_briefly() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_pushed();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        install(move |game| {
            count.fetch_add(1, Ordering::SeqCst);
            vec![format!("{game}的词")]
        });
        assert_eq!(for_game("a"), ["a的词"]);
        assert_eq!(for_game("a"), ["a的词"]);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(for_game(ANY_GAME), ["*的词"]);
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        forget();
        for_game(ANY_GAME);
        assert_eq!(asked.load(Ordering::SeqCst), 3);
        // 不等的那一份：没记着这个游戏是 None，后台问完就有；过期了先给旧的、后台再问
        forget();
        assert_eq!(cached_for_game("b"), None);
        let started = Instant::now();
        while cached_for_game("b").is_none() {
            assert!(started.elapsed() < Duration::from_secs(5), "后台没问");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(cached_for_game("b"), Some(vec!["b的词".to_string()]));
        *SOURCE.write().unwrap() = None;
        forget();
        assert!(for_game("a").is_empty());
        assert_eq!(cached_for_game("a"), Some(Vec::new()), "没有来源：没有热词");
    }

    /// 推模型：set() 清洗去空、去重、截断上限并直接覆盖旧拉取回调；clear_pushed() 恢复兜底。
    #[test]
    fn pushed_hotwords_override_source_are_cleaned_deduped_and_capped() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_pushed();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        install(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            vec!["拉取兜底词".into()]
        });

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
        assert_eq!(
            current_cached(),
            Some(vec!["大龙".into(), "闪现".into(), "男爵".into()])
        );
        assert_eq!(
            asked.load(Ordering::SeqCst),
            0,
            "已推送热词时不再跨线程拉取插件"
        );

        // 推空列表也算已推送：返回空，不回退到旧回调
        assert_eq!(set(Vec::new()), 0);
        assert!(current().is_empty());
        assert_eq!(current_cached(), Some(Vec::new()));
        assert_eq!(asked.load(Ordering::SeqCst), 0);

        // 超过上限截断到 MAX_PUSHED_WORDS
        let many: Vec<String> = (0..(MAX_PUSHED_WORDS + 50))
            .map(|i| format!("热词{i}"))
            .collect();
        assert_eq!(set(many), MAX_PUSHED_WORDS);
        assert_eq!(current().len(), MAX_PUSHED_WORDS);

        // clear_pushed() 后恢复旧拉取回调兜底
        clear_pushed();
        assert_eq!(current(), ["拉取兜底词"]);
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        *SOURCE.write().unwrap() = None;
        forget();
    }
}
