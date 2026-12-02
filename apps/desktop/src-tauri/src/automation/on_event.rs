//! 自动化的事件触发（`on`，ADR 036 D6、ADR 057）：订阅总线上能触发自动化的事（[`Filter::triggerable`]，
//! `automation.*` 不在里面），交给 `kotone_script::triggers` 判，对上的交给 [`super::run_on_event`]。
//! `for` 的计时也在这里（每 2 秒看一次到点的）。以前是游戏中心的 `dispatch` 直接调。
//!
//! 接收端容量 [`CAPACITY`]：跟不上时总线丢掉新来的、记一笔写日志（丢了几条），不挡发的一方。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_core::bus::{self, Event, Filter};
use kotone_script::library::Automation;
use kotone_script::triggers::{Armed, Fire, Triggers, ASKS_PER_MATCH};
use tauri::AppHandle;

/// 自动化触发的接收端最多攒几件（ADR 057“风险·订阅方掉事件”）。
pub const CAPACITY: usize = 1024;

/// `for` 多久看一次到点的（和以前游戏中心看进程的间隔一样）。
const TICK: Duration = Duration::from_secs(2);

fn triggers() -> &'static Mutex<Triggers> {
    static TRIGGERS: OnceLock<Mutex<Triggers>> = OnceLock::new();
    TRIGGERS.get_or_init(Default::default)
}

fn now_ms() -> u64 {
    kotone_core::clock::now_ms()
}

/// 有事件触发的自动化。每局叫她几次看程序里的 `ask()`（[`take_ask`]）。
fn armed(automations: &[Automation]) -> Vec<Armed<'_>> {
    automations
        .iter()
        .filter_map(|a| {
            let trigger = a.on.as_ref()?.as_event()?;
            Some(Armed { id: &a.id, trigger })
        })
        .collect()
}

/// 按游戏事件触发的执行要叫她一次（程序里的 `ask()`，ADR 045 D2）：这一局这个自动化在这个游戏上还没到
/// [`ASKS_PER_MATCH`] 次就记一次、返回 true；到了返回 false（这次不交给她）。和触发次数同处清零
/// （一局结束、游戏退出）。手动、热键、定时运行的不走这里（不限）。
pub fn take_ask(automation: &str, game: &str) -> bool {
    triggers()
        .lock()
        .unwrap()
        .take_ask(automation, game, ASKS_PER_MATCH)
}

fn run(app: &AppHandle, fires: Vec<Fire>) {
    for fire in fires {
        super::run_on_event(app, &fire);
    }
}

fn on_event(app: &AppHandle, event: &Event) {
    // 对局切换：状态条件触发（ADR 075 第 3 期）复位这个游戏的命名空间
    super::on_when::match_switched(event);
    let automations = super::saved_list(app);
    let fires = {
        let armed = armed(&automations);
        let mut triggers = triggers().lock().unwrap();
        let fires = triggers.on_event(&armed, event, now_ms());
        // 插件声明成“游戏关了”的信号（清单 `signal = "game_stopped"`，例如游戏库的）：这个游戏的每局次数、每局叫她的次数
        // 清零，和本体的 `game.stopped` 一样（ADR 069 第 3 期；本体不写插件的事件名，照清单认）
        if game_stopped_signal(&event.kind) {
            triggers.match_over(event.game_id());
        }
        fires
    };
    run(app, fires);
}

/// 这件事是不是某个插件声明成“游戏关了”的信号。
fn game_stopped_signal(kind: &str) -> bool {
    crate::plugins::host::host()
        .and_then(|host| host.game_signal(kind))
        .is_some_and(|signal| signal == kotone_plugin::Signal::GameStopped)
}

fn tick(app: &AppHandle) {
    let automations = super::saved_list(app);
    let fires = {
        let armed = armed(&automations);
        triggers().lock().unwrap().tick(&armed, now_ms())
    };
    run(app, fires);
}

/// 启动时：订阅总线，开始等事件和 `for` 的计时。
pub fn start(app: &AppHandle) {
    let events = bus::subscribe("automation.on", Filter::triggerable(), CAPACITY);
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-automation-on".into())
        .spawn(move || {
            let mut next_tick = Instant::now() + TICK;
            loop {
                let wait = next_tick.saturating_duration_since(Instant::now());
                match events.recv_timeout(wait) {
                    Ok(Some(event)) => on_event(&app, &event),
                    Ok(None) => {}
                    Err(_) => return,
                }
                if Instant::now() >= next_tick {
                    tick(&app);
                    next_tick = Instant::now() + TICK;
                }
            }
        });
}
