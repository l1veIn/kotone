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
        // 清零，和以前游戏中心的 `game.stopped` 一样（ADR 069 第 3 期；本体不写插件的事件名，照清单认）；状态条件触发也照
        // 这个复位（ADR 075“退出游戏复位”，ADR 069 第 4 期游戏中心删了以后改认这个信号）
        if game_stopped_signal(&event.kind) {
            triggers.match_over(event.game_id());
            super::on_when::game_stopped(event.game_id());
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

/// 总线上的事交到自动化的触发（ADR 057）。这两条以前在游戏中心（ADR 069 第 4 期删了）、挪到 `foundation/bus.rs` 又不行
/// （地基不引用脚本引擎，`foundation/computer/tests.rs`），放在自动化这边。
#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::bus::Bus;
    use kotone_core::catalog::Caller;
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// ADR 047 D5、ADR 057：第三方插件的事发到总线上，自动化照样触发、拿到整份数据，来源是那个插件。以前在游戏中心
    /// （ADR 069 第 4 期删了），“不进她看的最近几件事（`game.state`）”那半随 `game.state` 删了。
    #[test]
    fn third_party_events_reach_automations() {
        use kotone_script::triggers::EventTrigger;
        let mut data = serde_json::Map::new();
        data.insert("to".into(), Value::from("success"));
        data.insert("lastStatus".into(), Value::from("全部完成"));
        let event = Event::new("zzz-od.run_finished", Caller::plugin("zzz-od"))
            .in_game("zzz")
            .at(1_000)
            .with_data(data);
        let on: EventTrigger =
            serde_json::from_value(json!({"event": ["zzz-od.run_finished"], "game": "zzz"}))
                .unwrap();
        let fires = Triggers::default().on_event(
            &[Armed {
                id: "a",
                trigger: &on,
            }],
            &event,
            2_000,
        );
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].event.data["lastStatus"], "全部完成");
        assert_eq!(fires[0].event.source, Caller::plugin("zzz-od"));
    }

    /// ADR 057 第 4 期（“怎么验收”：私有字段删了）：同传听到的一句经总线发出去，事件上带着不可信的标记，自动化触发时拿到
    /// 整份数据。以前在游戏中心（ADR 069 第 4 期删了），“她看的 `game.state` 里包成数据块”那半随 `game.state` 删了。第 4 步 6c
    /// 删了以前用的“同传翻好一句”（ADR 071 第 3 期），换成同传现在的“听到一句”（`kotone_plugin_interpreter::EVENT_HEARD`，也是不可信、不给外部 Agent），
    /// 断言照旧。
    #[test]
    fn interpreted_lines_reach_automations_as_untrusted_data() {
        use kotone_script::triggers::EventTrigger;
        let kind = kotone_plugin_interpreter::EVENT_HEARD.to_string();
        // 第 4 步 6a 同传搬上插件桥：它登记的事件由新宿主交给事件目录（`plugins::host::catalog_entries_for`，单元测试里全局的
        // 宿主不起），这里照新宿主给内置插件的那样加上它的清单（`kotone_plugin::host::catalog_entries`，内置）
        let mut catalog =
            crate::foundation::bus::event_catalog(&kotone_core::settings::Settings::default());
        let manifest =
            kotone_plugin::Manifest::from_toml(kotone_plugin_interpreter::MANIFEST).unwrap();
        for entry in kotone_plugin::host::catalog_entries(&manifest, true) {
            catalog.add(entry).unwrap();
        }
        let catalog = Arc::new(catalog);
        assert!(catalog.knows(&kind));
        let entry = catalog.get(&kind).unwrap();
        assert!(entry.spec.untrusted && !entry.external);
        let mut data = serde_json::Map::new();
        data.insert("text".into(), Value::from("打野来中路"));
        data.insert("source".into(), Value::from("speaker"));
        data.insert("app".into(), Value::from("Discord.exe"));
        data.insert("language".into(), Value::from("zh"));
        let event = Event::new(&kind, Caller::plugin("interpreter"))
            .in_game("lol")
            .at(1_000)
            .with_data(data);
        let bus = Bus::default().checking_schema(true);
        let lookup = catalog.clone();
        bus.set_lookup(Arc::new(move |kind: &str| lookup.info(kind)));
        let sent = bus.publish(event).unwrap();
        assert!(sent.untrusted);
        let on: EventTrigger = serde_json::from_value(json!({"event": [kind.clone()]})).unwrap();
        let fires = Triggers::default().on_event(
            &[Armed {
                id: "a",
                trigger: &on,
            }],
            &sent,
            2_000,
        );
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].event.data["text"], "打野来中路");
        assert!(fires[0].event.untrusted);
    }
}
