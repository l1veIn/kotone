//! 识别时的热词从哪来（ADR 069 第 2 期下半）：“听”按现在在玩的游戏向插件要热词（经桥：清单 `[hotwords]` 的工具，插件标准
//! §3.10），地基不写游戏、不写插件 id。没有游戏在玩时问“没对上游戏时”的那一份（[`ANY_GAME`]）。
//!
//! - 来源由外壳装（[`install`]：插件桥的宿主问开着的插件，超时就当没有）；没装（命令行、测试）是空的。
//! - 同一个游戏的热词记一小会儿（[`CACHE_FOR`]），识别要会话配置时不用每次都问一遍插件。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// “哪个游戏都行”：没有游戏在玩时向插件要的那一份。
pub const ANY_GAME: &str = "*";

/// 同一个游戏的热词记多久。
pub const CACHE_FOR: Duration = Duration::from_secs(5);

type Source = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

static SOURCE: RwLock<Option<Source>> = RwLock::new(None);
static CACHE: Mutex<Option<(String, Instant, Vec<String>)>> = Mutex::new(None);
/// 后台正在问（[`cached_for_game`] 只起一个）。
static REFRESHING: AtomicBool = AtomicBool::new(false);

/// 装热词的来源（外壳启动时装一次；再装换掉，记着的清掉）。
pub fn install(source: impl Fn(&str) -> Vec<String> + Send + Sync + 'static) {
    *SOURCE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(source));
    forget();
}

/// 记着的热词清掉（玩家在游戏库里改了热词）。
pub fn forget() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 现在在玩的游戏（[`crate::known_games::current`]）的热词。
pub fn current() -> Vec<String> {
    let game = crate::known_games::current().unwrap_or_else(|| ANY_GAME.to_string());
    for_game(&game)
}

/// 现在在玩的游戏的热词，**不等插件**（识别状态这种要马上回的地方用，ADR 069 第 2 期下半审查）：记着的给记着的（过期了也给），
/// 过期了、没记着时在后台问一次。没记着这个游戏是 None（调用方当“不知道”，别当成“没有热词”）。
pub fn current_cached() -> Option<Vec<String>> {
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

    /// 装了来源才有热词；同一个游戏记一小会儿，换游戏、清掉就重新问。
    #[test]
    fn asks_the_installed_source_and_remembers_briefly() {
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
}
