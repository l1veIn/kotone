//! 英雄联盟在选英雄和对局里的推送（ADR 043 D7：原来的两个覆盖层改成推送，本体的覆盖层整个去掉了）：
//!
//! - **选英雄**（[`champ_select`]，清单 `[[pushes]]` 的 `champ-select`，页面 `ui://kotone/lol/champ-select`）：
//!   选英雄时一张卡片——海斗是我方 5 人的评级和胜率、备选席里比你现在高的；峡谷是每个人这个位置的强度。
//!   同一次选英雄一个 key，重随、换英雄时原地更新；选英雄结束时再推一次（标上“结束了”），带一句给她的说明。
//! - **海克斯三选一**（[`augment_pick`]，`augment-pick`，页面 `ui://kotone/lol/augment-pick`）：海斗对局里截三张卡片
//!   名字那一横条识别（名字同一行、以中线对称等距排开（三张或四张）才算），推一张卡片（每张一个判断：首选 / 可选 /
//!   可刷新）+ 她说一句“选第二个”；卡片在屏幕上时每秒看一次，刷新了哪张就原地换哪一格，最好的那张变了才再说；卡片没了标上“选好了”
//!   （`push_done`）。截图识别固定用本地模型（宿主管，和全局的选择无关）；一个都没装时推一张卡片问要不要下载（页面
//!   `ui://kotone/lol/augment-ocr`），用不了时一行说清楚原因（每局最多一次）。
//! - **对局中的提醒**（[`alerts`]，B 轮）：关键等级（到 6 级，卡萨丁 16 级这类）、出了关键装备、记下的召唤师技能转好了、峡谷资源刷新前
//!   30 秒、对面死了好几个、你阵亡时一张对面装备的卡片——第 4 步 8b-1 起不是推送了：这里只报同一个判断的游戏事件（等级、装备、阵亡、
//!   技能转好、资源快刷、对面阵亡，ADR 068 第 8a 期），先过 [`Pacer`]；说法、卡片在自带的自动化 `automations/*.luau` 里。
//!
//! 评级和三选一的判断规则在 [`rules`]（照 AramHex，MIT）。开局战绩、这局总结两条卡片在 `watcher/auto_cards.rs`。
//! 插件只说游戏里的东西是什么（固定规则算出来的判断、数据源的数字，ADR 043 D2）；不读游戏内存、不注入、不抓包。

/// 对局中的提醒和等级、装备事件（ADR 043 B 轮第 2 条）。
pub(crate) mod alerts;
pub(crate) mod augment_pick;
/// 第 8a 期冻结的“之前”：每条推送现在产生的样子（`tests/fixtures/068-pushes-before.json`，8b 的回放基准）。
#[cfg(test)]
mod before_068;
pub(crate) mod champ_select;
/// 选人卡片的阵容（客户端的英雄资料，固定规则数数）。
pub(crate) mod comp;
/// 峡谷选人的几块：到哪一步、可以禁的、英雄池、对线的是谁（ADR 043 B 轮）。
pub(crate) mod draft;
/// 选人卡片上“我的英雄”那块和一键导入 `lol.import`（ADR 043 B 轮）。
pub(crate) mod import;
pub(crate) mod rules;

use std::sync::Arc;

use kotone_plugin_api::Host;

use crate::client::live::LiveGame;
use crate::client::Lcu;
pub(crate) use crate::pacer::{Paced, Pacer};
use crate::LolPlugin;

/// 选英雄卡片的页面（原来是选英雄的覆盖层，地址沿用：外部宿主可能已经认它，ADR 043 D7）。
pub const PAGE_CHAMP_SELECT: &str = "ui://kotone/lol/champ-select";
/// 问要不要下载本地文字识别模型的那张卡片的页面（海克斯三选一要用）。
pub const PAGE_AUGMENT_OCR: &str = "ui://kotone/lol/augment-ocr";
/// 海克斯三选一的卡片（ADR 043 D7 的 2026-11-26 晚修订：不再是悬浮窗里的一行三格）。
pub const PAGE_AUGMENT_PICK: &str = "ui://kotone/lol/augment-pick";
/// 你阵亡时那张对面装备的卡片（B 轮）。
pub const PAGE_ENEMY_BUILD: &str = "ui://kotone/lol/enemy-build";
/// 清单 `[[pushes]]` 里这两条推送的 id。
pub const PUSH_CHAMP_SELECT: &str = "champ-select";
pub const PUSH_AUGMENT_PICK: &str = "augment-pick";
/// 海克斯大乱斗（海斗）的队列。
pub(crate) const MAYHEM_QUEUE: i64 = 2400;
/// 数据从哪来：卡片上的来源标签（ADR 043 D8，页面的 `SourceTag`，id 和 `stats_tools.rs` 的来源一样）。
pub(crate) const SOURCE_QQ101: &str = "qq101";
pub(crate) const SOURCE_ARAMHEX: &str = "aramhex";
pub(crate) const SOURCE_OPGG: &str = "opgg";
pub(crate) const SOURCE_CLIENT_DATA: &str = "client";

/// 现在的 Unix 毫秒。
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 两条推送现在的样子（防止重复推同样的东西、识别叠在一起）。
#[derive(Default)]
pub(crate) struct PushState {
    pub(crate) champ_select: champ_select::CardState,
    pub(crate) pick: augment_pick::PickState,
    /// 对局中的提醒：上一份局内数据、这局提醒过什么。
    pub(crate) alerts: alerts::Alerts,
    /// 局内的事报给总线前过的那一道（总线每个来源每秒 20 件）。
    pub(crate) pacer: Pacer,
    /// 已经起了“一个窗口以后补发排着的”那一下（[`LolPlugin::emit_paced`]）。
    pub(crate) flush_scheduled: bool,
}

impl LolPlugin {
    /// 后台每一轮的最后（客户端开着时）：选英雄时推 / 更新选英雄卡片；告诉三选一的循环现在是不是在海斗对局里。
    pub(crate) async fn update_pushes(
        &self,
        host: &Arc<dyn Host>,
        lcu: &Lcu,
        phase: &str,
        live: Option<&LiveGame>,
    ) {
        self.champ_select_card(host.as_ref(), lcu, phase).await;
        self.note_live_game(host.as_ref(), phase, live);
        self.live_alerts(host, phase, live);
    }

    /// 局内的事经 [`Pacer`] 报给总线：`events` 按要紧的程度插进排着的，这一刻能发的发出去（`events` 是空的时只发排着的）。
    /// 还有排着的：一个窗口（[`crate::pacer::WINDOW`]）以后再发一次，直到发完（不等主循环的下一轮）。
    pub(crate) fn emit_paced(&self, host: &Arc<dyn Host>, events: Vec<Paced>) {
        let (ready, flush) = {
            let mut p = self.pushes.lock().unwrap();
            let ready = p.pacer.admit(std::time::Instant::now(), events);
            let flush = p.pacer.waiting() > 0 && !p.flush_scheduled;
            if flush {
                p.flush_scheduled = true;
            }
            (ready, flush)
        };
        send_paced(host.as_ref(), ready);
        if flush {
            let pushes = self.pushes.clone();
            let task_host = host.clone();
            host.spawn(Box::pin(async move {
                loop {
                    tokio::time::sleep(crate::pacer::WINDOW).await;
                    let (ready, more) = {
                        let mut p = pushes.lock().unwrap();
                        let ready = p.pacer.admit(std::time::Instant::now(), Vec::new());
                        let more = p.pacer.waiting() > 0;
                        p.flush_scheduled = more;
                        (ready, more)
                    };
                    send_paced(task_host.as_ref(), ready);
                    if !more {
                        break;
                    }
                }
            }));
        }
    }

    /// 不在对局里了：这局的提醒从头来，排着没发的局内事件不发了。
    pub(crate) fn clear_live_alerts(&self) {
        let mut p = self.pushes.lock().unwrap();
        p.alerts = alerts::Alerts::default();
        p.pacer.clear();
    }

    /// 客户端关了、插件或“读客户端数据”关了：选英雄卡片不再更新，三选一的那一行收起，排着的局内事件清掉。
    pub(crate) fn reset_pushes(&self, host: &dyn Host) {
        self.pushes.lock().unwrap().champ_select = champ_select::CardState::default();
        self.note_live_game(host, "", None);
        self.clear_live_alerts();
    }
}

/// 发出去（[`LolPlugin::emit_paced`]）。
fn send_paced(host: &dyn Host, ready: Vec<Paced>) {
    for Paced {
        kind,
        source,
        data,
        time,
    } in ready
    {
        host.game_event("lol", kind, source, data, time);
    }
}

/// 局内事件经 [`LolPlugin::emit_paced`] 走真实的宿主（ADR 068 第 8a 期审查后）：一份发不完的一个窗口以后补发，不等主循环；
/// 换局清掉排着的。用真的时间（[`crate::pacer::WINDOW`] 1.2 秒），一个测试三秒上下。
#[cfg(test)]
mod paced_tests {
    use std::time::{Duration, Instant};

    use serde_json::{json, Map};

    use super::*;
    use crate::pacer::{Paced, BUDGET, WINDOW};
    use crate::test_host::{until, RecordingHost};

    fn levels(n: usize) -> Vec<Paced> {
        (0..n)
            .map(|i| {
                let mut data = Map::new();
                data.insert("i".into(), json!(i));
                Paced::live("lol.level", data, i as f64)
            })
            .collect()
    }

    #[tokio::test]
    async fn what_is_left_goes_out_one_window_later_without_the_main_loop() {
        let plugin = LolPlugin::new();
        let fake = RecordingHost::new(&[]);
        let host: Arc<dyn Host> = fake.clone();
        let t0 = Instant::now();
        plugin.emit_paced(&host, levels(40));
        assert_eq!(fake.events().len(), BUDGET, "这一刻发得出去的");
        assert!(plugin.pushes.lock().unwrap().flush_scheduled);
        until(|| fake.events().len() >= 2 * BUDGET).await;
        let second = t0.elapsed();
        assert!(second >= WINDOW, "{second:?}");
        assert!(second < WINDOW * 2, "第一次补发在一个窗口以后：{second:?}");
        until(|| fake.events().len() == 40).await;
        assert!(t0.elapsed() < WINDOW * 3);
        // 发完了补发的那一下停了；照来的顺序，一件不丢
        until(|| !plugin.pushes.lock().unwrap().flush_scheduled).await;
        let order: Vec<i64> = fake
            .events()
            .iter()
            .map(|e| e.1["i"].as_i64().unwrap())
            .collect();
        assert_eq!(order, (0..40).collect::<Vec<_>>());
        assert_eq!(plugin.pushes.lock().unwrap().pacer.waiting(), 0);
    }

    #[tokio::test]
    async fn a_new_game_drops_what_is_still_waiting() {
        let plugin = LolPlugin::new();
        let fake = RecordingHost::new(&[]);
        let host: Arc<dyn Host> = fake.clone();
        plugin.emit_paced(&host, levels(40));
        assert_eq!(fake.events().len(), BUDGET);
        // 不在对局里了（客户端关了 / 换局）：排着的清掉，补发的那一下没东西可发
        plugin.reset_pushes(host.as_ref());
        assert_eq!(plugin.pushes.lock().unwrap().pacer.waiting(), 0);
        tokio::time::sleep(WINDOW + Duration::from_millis(300)).await;
        assert_eq!(fake.events().len(), BUDGET);
        assert!(!plugin.pushes.lock().unwrap().flush_scheduled);
        // 不在对局里的那一轮（live_alerts 的“没有对局”）也清
        plugin.emit_paced(&host, levels(40));
        plugin.live_alerts(&host, "Lobby", None);
        assert_eq!(plugin.pushes.lock().unwrap().pacer.waiting(), 0);
    }
}
