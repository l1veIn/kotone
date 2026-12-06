//! 测试用的假网易云和假播放器（不连网、不出声）：插件自己的测试（`tests/tools.rs`）和外壳的测试（真宿主 +
//! [`crate::app::server_with`]）共用。正式的插件不用它（[`crate::server`] 用 [`crate::app::real`]）。

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::app::{Build, Deck, Netease, OnState};
use crate::{
    Account, LyricLine, Lyrics, MusicError, MusicProvider, PlayMode, PlayOutcome, Playable,
    PlayerState, Playlist, QrPoll, QrStart, Quality, SessionStore, Status, StreamInfo, Track,
};

/// 一份“登录过”的凭据（假的 Cookie）。
pub const LOGIN: &str = r#"{"cookies":{"MUSIC_U":"secret-token","__csrf":"c"},"deviceId":"D"}"#;

/// 假网易云上登的账号。
pub fn account() -> Account {
    Account {
        id: "42".into(),
        nickname: "琴音".into(),
        avatar_url: None,
        vip: false,
    }
}

/// 一首能完整放的歌（歌手周杰伦）。
pub fn track(id: &str, name: &str) -> Track {
    Track {
        id: format!("ne:{id}"),
        name: name.into(),
        artists: vec!["周杰伦".into()],
        album: "叶惠美".into(),
        cover_url: None,
        duration_ms: 269_000,
        playable: Playable::Full,
        reason: None,
    }
}

/// 假网易云：登录状态在 `session` 里，`valid` = 存着的凭据网易云认不认（false = 过期了）。
pub struct FakeNetease {
    pub session: Arc<dyn SessionStore>,
    /// 存着的凭据网易云认不认（false = 过期了）。
    pub valid: AtomicBool,
    /// 插件说了几次“过期了”。
    pub expired: AtomicUsize,
}

impl FakeNetease {
    /// 存着登录凭据。
    pub fn stored(&self) -> bool {
        self.session
            .load()
            .is_some_and(|s| crate::app::has_login(&s))
    }
}

#[async_trait]
impl MusicProvider for FakeNetease {
    fn id(&self) -> &'static str {
        "ne"
    }
    async fn account(&self) -> Result<Option<Account>, MusicError> {
        Ok((self.stored() && self.valid.load(Ordering::SeqCst)).then(account))
    }
    async fn login_qr_start(&self) -> Result<QrStart, MusicError> {
        Ok(QrStart {
            key: "k".into(),
            content: "https://music.163.com/login?codekey=k".into(),
            svg: "<svg/>".into(),
        })
    }
    async fn login_qr_poll(&self, _key: &str) -> Result<QrPoll, MusicError> {
        self.session.save(LOGIN);
        self.valid.store(true, Ordering::SeqCst);
        Ok(QrPoll::Ok(account()))
    }
    async fn logout(&self) -> Result<(), MusicError> {
        self.session.clear();
        Ok(())
    }
    async fn search(&self, query: &str, _: u32, _: u32) -> Result<(Vec<Track>, bool), MusicError> {
        Ok((vec![track("1", query)], false))
    }
    async fn stream(&self, _: &str, _: Quality) -> Result<Option<StreamInfo>, MusicError> {
        Ok(None)
    }
    async fn daily(&self) -> Result<Vec<Track>, MusicError> {
        if !self.valid.load(Ordering::SeqCst) {
            return Err(MusicError::NeedLogin);
        }
        Ok(vec![track("2", "晴天"), track("3", "七里香")])
    }
    async fn playlists(&self) -> Result<Vec<Playlist>, MusicError> {
        Ok(Vec::new())
    }
    async fn playlist(&self, id: &str) -> Result<(Playlist, Vec<Track>), MusicError> {
        Err(MusicError::Api {
            code: 404,
            message: format!("没有 {id}"),
        })
    }
    async fn liked(&self) -> Result<Vec<Track>, MusicError> {
        Ok(Vec::new())
    }
    async fn fm(&self) -> Result<Vec<Track>, MusicError> {
        Ok(Vec::new())
    }
    async fn like(&self, _: &str, _: bool) -> Result<(), MusicError> {
        Ok(())
    }
    async fn is_liked(&self, _: &str) -> Result<bool, MusicError> {
        Ok(false)
    }
    async fn lyrics(&self, track_id: &str) -> Result<Lyrics, MusicError> {
        if track_id == "ne:inst" {
            return Ok(Lyrics {
                synced: false,
                instrumental: true,
                lines: Vec::new(),
                plain: "纯音乐，请欣赏".into(),
            });
        }
        Ok(Lyrics {
            synced: true,
            instrumental: false,
            lines: vec![
                LyricLine {
                    time_ms: 0,
                    text: "故事的小黄花".into(),
                    translation: Some("Little yellow flower of the story".into()),
                },
                LyricLine {
                    time_ms: 15_000,
                    text: "从出生那年就飘着".into(),
                    translation: None,
                },
            ],
            plain: "故事的小黄花\n从出生那年就飘着".into(),
        })
    }
}

#[async_trait]
impl Netease for FakeNetease {
    fn logged_in(&self) -> bool {
        self.stored()
    }
    fn expire(&self) {
        self.expired.fetch_add(1, Ordering::SeqCst);
    }
    async fn login_with_cookies(&self, _: &[(String, String)]) -> Result<Account, MusicError> {
        self.session.save(LOGIN);
        Ok(account())
    }
}

/// 假播放器：放了就是“在放”（不出声）；`play_delay_ms` 让放歌慢一点（测同时进行的调用）。
pub struct FakeDeck {
    pub state: Mutex<PlayerState>,
    pub queue: Mutex<Vec<Track>>,
    pub on_state: OnState,
    /// 现在压低着。
    pub ducked: AtomicBool,
    /// 停了几次。
    pub stops: AtomicUsize,
    /// 最后设的音质。
    pub quality: Mutex<Option<Quality>>,
    /// 放一首（`play` / `play_query` / `play_fm`）以前先等多少毫秒。
    pub play_delay_ms: AtomicU64,
}

impl FakeDeck {
    /// 改状态，再像真播放器那样报出去。
    pub fn change(&self, f: impl FnOnce(&mut PlayerState)) {
        let state = {
            let mut state = self.state.lock().unwrap();
            f(&mut state);
            state.clone()
        };
        (self.on_state)(state);
    }

    async fn start(&self, tracks: Vec<Track>, index: usize, source: Option<String>) -> PlayOutcome {
        let delay = self.play_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
        let started = tracks.get(index).cloned();
        *self.queue.lock().unwrap() = tracks.clone();
        self.change(|s| {
            s.status = Status::Playing;
            s.track = started.clone();
            s.duration_ms = started.as_ref().map(|t| t.duration_ms).unwrap_or(269_000);
            s.position_ms = 0;
            s.index = index;
            s.queue_len = tracks.len();
            s.source = source;
        });
        PlayOutcome {
            started,
            skipped: Vec::new(),
        }
    }
}

#[async_trait]
impl Deck for FakeDeck {
    fn set_quality(&self, quality: Quality) {
        *self.quality.lock().unwrap() = Some(quality);
    }
    fn set_volume(&self, volume: u8) {
        self.change(|s| s.volume = volume);
    }
    fn mode(&self) -> PlayMode {
        self.state.lock().unwrap().mode
    }
    fn set_mode(&self, mode: PlayMode) {
        self.change(|s| s.mode = mode);
    }
    fn duck(&self, on: bool) {
        self.ducked.store(on, Ordering::SeqCst);
    }
    async fn play(
        &self,
        tracks: Vec<Track>,
        index: usize,
        source: Option<String>,
    ) -> Result<PlayOutcome, MusicError> {
        Ok(self.start(tracks, index, source).await)
    }
    async fn play_query(&self, query: &str) -> Result<PlayOutcome, MusicError> {
        Ok(self
            .start(vec![track("1", query)], 0, Some(query.into()))
            .await)
    }
    async fn play_fm(&self, source: Option<String>) -> Result<PlayOutcome, MusicError> {
        Ok(self.start(vec![track("9", "FM")], 0, source).await)
    }
    fn pause(&self) {
        self.change(|s| s.status = Status::Paused);
    }
    fn resume(&self) {
        self.change(|s| s.status = Status::Playing);
    }
    fn toggle(&self) {
        self.change(|s| {
            s.status = if s.status == Status::Playing {
                Status::Paused
            } else {
                Status::Playing
            }
        });
    }
    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.change(|s| {
            s.status = Status::Idle;
            s.track = None;
        });
    }
    async fn next(&self) -> Result<PlayOutcome, MusicError> {
        Ok(PlayOutcome::default())
    }
    async fn previous(&self) -> Result<PlayOutcome, MusicError> {
        Ok(PlayOutcome::default())
    }
    fn seek(&self, ms: u64) {
        self.change(|s| {
            s.position_ms = if s.duration_ms > 0 {
                ms.min(s.duration_ms)
            } else {
                ms
            };
        });
    }
    async fn play_index(&self, index: usize) -> Result<PlayOutcome, MusicError> {
        let tracks = self.queue.lock().unwrap().clone();
        if index >= tracks.len() {
            return Ok(PlayOutcome::default());
        }
        let source = self.state.lock().unwrap().source.clone();
        Ok(self.start(tracks, index, source).await)
    }
    async fn remove_at(&self, index: usize) -> Result<PlayOutcome, MusicError> {
        let mut tracks = self.queue.lock().unwrap().clone();
        if index >= tracks.len() {
            return Ok(PlayOutcome::default());
        }
        tracks.remove(index);
        *self.queue.lock().unwrap() = tracks.clone();
        if tracks.is_empty() {
            self.stop();
            return Ok(PlayOutcome::default());
        }
        let cur = self.state.lock().unwrap().index;
        let next_idx = if index < cur {
            cur - 1
        } else {
            cur.min(tracks.len() - 1)
        };
        let started = tracks.get(next_idx).cloned();
        self.change(|s| {
            s.index = next_idx;
            s.queue_len = tracks.len();
            s.track = started.clone();
        });
        Ok(PlayOutcome {
            started,
            skipped: Vec::new(),
        })
    }
    fn clear_queue(&self) {
        self.queue.lock().unwrap().clear();
        self.change(|s| {
            s.status = Status::Idle;
            s.track = None;
            s.index = 0;
            s.queue_len = 0;
            s.position_ms = 0;
            s.duration_ms = 0;
            s.source = None;
        });
    }
    async fn like(&self, _: bool) -> Result<(), MusicError> {
        Ok(())
    }
    fn state(&self) -> PlayerState {
        self.state.lock().unwrap().clone()
    }
    fn queue(&self) -> (Vec<Track>, usize) {
        (
            self.queue.lock().unwrap().clone(),
            self.state.lock().unwrap().index,
        )
    }
}

/// 没在放的播放器状态（音量 70）。
pub fn idle() -> PlayerState {
    PlayerState {
        status: Status::Idle,
        track: None,
        position_ms: 0,
        duration_ms: 0,
        volume: 70,
        mode: PlayMode::Loop,
        index: 0,
        queue_len: 0,
        liked: false,
        source: None,
        error: None,
    }
}

/// 建好的那一对（假网易云、假播放器）。
pub type Pair = (Arc<FakeNetease>, Arc<FakeDeck>);

/// 建出来的假网易云和假播放器（插件第一次用到时才建）。
#[derive(Default, Clone)]
pub struct Built(pub Arc<Mutex<Option<Pair>>>);

impl Built {
    /// 给 [`crate::app::server_with`] 的建法：`valid` = 存着的凭据网易云认不认。
    pub fn build(&self, valid: bool) -> Build {
        let slot = self.0.clone();
        Arc::new(move |session, on_state| {
            let netease = Arc::new(FakeNetease {
                session,
                valid: AtomicBool::new(valid),
                expired: AtomicUsize::new(0),
            });
            let deck = Arc::new(FakeDeck {
                state: Mutex::new(idle()),
                queue: Mutex::new(Vec::new()),
                on_state,
                ducked: AtomicBool::new(false),
                stops: AtomicUsize::new(0),
                quality: Mutex::new(None),
                play_delay_ms: AtomicU64::new(0),
            });
            *slot.lock().unwrap() = Some((netease.clone(), deck.clone()));
            (netease as Arc<dyn Netease>, deck as Arc<dyn Deck>)
        })
    }

    /// 建好的假播放器（插件还没用到时 panic）。
    pub fn deck(&self) -> Arc<FakeDeck> {
        self.0.lock().unwrap().as_ref().expect("建好了").1.clone()
    }
}
