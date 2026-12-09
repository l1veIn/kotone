//! 说话队列的表驱动测试（ADR 061“怎么验收”那几种，加上锁住她自己的话、唤醒应答、通话体验和以前一样的几条）。

use std::collections::HashMap;

use super::*;

/// 测试里的一步。时间是从开头算的毫秒。
enum Step {
    /// 来一句（名字、怎么说）。玩家在不在说话照上一次 [`Step::Poll`] / [`Step::Talking`]。
    Say(u64, &'static str, Offer),
    /// 看一眼（玩家没在说话）。
    Poll(u64),
    /// 看一眼（玩家正在说话：按着呼叫键或说话键、麦克风在收音）。
    Talking(u64),
    /// 桌面端念完了 / 停好了这一句。
    Done(u64, &'static str),
    /// “停下”：清空队列。
    Clear(u64),
    /// 停掉轮到的那一句（没人在念时）。
    StopNext(u64),
}
use Step::*;

/// 伙伴自己的话。
fn her(text: &str) -> Offer {
    Offer::her(text)
}

/// 唤醒应答 / 通话追问。
fn ack(text: &str) -> Offer {
    Offer::cut_in(text)
}

/// 插件推送的语音（能合并，`expires` 照缺省）。
fn plugin(urgency: u8, text: &str) -> Offer {
    Offer::others(Caller::plugin("lol"), "插件 · lol", text, urgency).mergeable(true)
}

/// 自动化的 `say()`（只出声，能合并）。
fn automation(text: &str) -> Offer {
    Offer::others(
        Caller::automation("a-1", crate::catalog::caller::Author::Player),
        "自动化 · 连败安慰",
        text,
        1,
    )
    .mergeable(true)
}

/// 照步骤走一遍，返回队列做了什么（一行一件事）。
fn run(config: SpeechQueueConfig, steps: Vec<Step>) -> (Vec<String>, SpeechQueue) {
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    let mut queue = SpeechQueue::new(config);
    let mut names: HashMap<Ticket, &'static str> = HashMap::new();
    let mut tickets: HashMap<&'static str, Ticket> = HashMap::new();
    let mut log = Vec::new();
    let mut talking = false;
    fn record(events: Vec<Event>, names: &HashMap<Ticket, &'static str>, log: &mut Vec<String>) {
        for event in events {
            let line = match event {
                Event::Start {
                    ticket,
                    followers,
                    text,
                } if followers.is_empty() => {
                    let _ = text;
                    format!("start {}", names[&ticket])
                }
                Event::Start {
                    ticket,
                    followers,
                    text,
                } => format!(
                    "start {}「{text}」",
                    std::iter::once(ticket)
                        .chain(followers)
                        .map(|t| names[&t])
                        .collect::<Vec<_>>()
                        .join("+")
                ),
                Event::Cut {
                    ticket, fallback, ..
                } => format!(
                    "cut {}{}",
                    names[&ticket],
                    if fallback { " → 弹幕" } else { "" }
                ),
                Event::Drop {
                    ticket,
                    why,
                    fallback,
                } => format!(
                    "drop {} {}{}",
                    names[&ticket],
                    match why {
                        Dropped::Expired => "expired",
                        Dropped::PlayerKeptTalking => "talking",
                        Dropped::Overflow => "overflow",
                        Dropped::Replaced => "replaced",
                        Dropped::Stopped => "stopped",
                    },
                    if fallback { " → 弹幕" } else { "" }
                ),
            };
            log.push(line);
        }
    }
    for step in steps {
        match step {
            Say(ms, name, offer) => match queue.offer(offer, at(ms), talking) {
                Ok((ticket, events)) => {
                    names.insert(ticket, name);
                    tickets.insert(name, ticket);
                    record(events, &names, &mut log);
                }
                Err(Refused::PlayerTalking) => log.push(format!("refuse {name}: talking")),
                Err(Refused::Busy) => log.push(format!("refuse {name}: busy")),
                Err(Refused::Duplicate) => log.push(format!("refuse {name}: duplicate")),
            },
            Poll(ms) => {
                talking = false;
                let events = queue.poll(at(ms), false);
                record(events, &names, &mut log);
            }
            Talking(ms) => {
                talking = true;
                let events = queue.poll(at(ms), true);
                record(events, &names, &mut log);
            }
            Done(ms, name) => {
                queue.finished(tickets[name], at(ms), Finish::Spoke);
            }
            Clear(ms) => {
                let events = queue.clear(at(ms));
                record(events, &names, &mut log);
            }
            StopNext(ms) => {
                let events = queue.drop_next(at(ms)).into_iter().collect();
                record(events, &names, &mut log);
            }
        }
    }
    (log, queue)
}

#[test]
fn the_speech_queue_follows_the_six_rules() {
    let cases: Vec<(&str, Vec<Step>, Vec<&str>)> = vec![
        // ---------- ADR 061 验收 ----------
        (
            "伙伴在说话时自动化 say 等着，她说完才轮到",
            vec![
                Say(0, "她", her("先出无尽")),
                Poll(0),
                Say(100, "自动化", automation("该买眼了")),
                Poll(500),
                Poll(1_900),
                Done(2_000, "她"),
                Poll(2_000),
            ],
            vec!["start 她", "start 自动化"],
        ),
        (
            "玩家按着呼叫键时插件的话不出声，松开才说",
            vec![
                Talking(0),
                Say(0, "插件", plugin(1, "大龙刷新了")),
                Talking(500),
                Talking(5_000),
                Poll(5_100),
            ],
            vec!["start 插件"],
        ),
        (
            "expires = 3 的一句排了 4 秒被丢掉并改成弹幕",
            vec![
                Say(0, "她", her("我查一下")),
                Poll(0),
                Say(
                    0,
                    "插件",
                    plugin(1, "大龙刷新了").expires(Some(Duration::from_secs(3))),
                ),
                Poll(2_999),
                Poll(4_000),
                Done(4_500, "她"),
                Poll(4_500),
            ],
            vec!["start 她", "drop 插件 expired → 弹幕"],
        ),
        (
            "高紧急度（3）掐掉正在念的低紧急度（1）插件话，被掐掉的改弹幕，不再重念",
            vec![
                Say(0, "低", plugin(1, "对面打野六级了")),
                Poll(300),
                Say(800, "高", plugin(3, "对面打野来下路了")),
                Done(820, "低"),
                Poll(820),
                Done(2_000, "高"),
                Poll(2_000),
            ],
            vec!["start 低", "cut 低 → 弹幕", "start 高"],
        ),
        (
            "门槛是 2：urgency 2 也能掐掉 urgency 1；fallback 为假的被掐掉不改弹幕",
            vec![
                Say(0, "低", plugin(1, "大龙刷新了").fallback(false)),
                Poll(300),
                Say(500, "中", plugin(2, "对面中单没闪")),
                Done(510, "低"),
                Poll(510),
            ],
            vec!["start 低", "cut 低", "start 中"],
        ),
        (
            "urgency 3 不掐她的回答：等她说完",
            vec![
                Say(0, "她", her("先出无尽，详细的写在聊天里了")),
                Poll(0),
                Say(300, "高", plugin(3, "对面打野来下路了")),
                Poll(400),
                Done(2_000, "她"),
                Poll(2_000),
            ],
            vec!["start 她", "start 高"],
        ),
        (
            "urgency 1 不掐任何：低紧急度插件话、她的话都不掐",
            vec![
                Say(0, "零", plugin(0, "小龙刷新了")),
                Poll(300),
                Say(500, "一", plugin(1, "大龙刷新了")),
                Poll(900),
                Done(1_000, "零"),
                Poll(1_000),
                Done(2_000, "一"),
                Say(2_100, "她", her("好的")),
                Poll(2_100),
                Say(2_200, "又一", plugin(1, "对面中单没闪")),
                Poll(2_600),
            ],
            vec!["start 零", "start 一", "start 她"],
        ),
        (
            "同样紧急不掐（严格高于才掐）：urgency 2 不掐 urgency 2",
            vec![
                Say(0, "甲", plugin(2, "对面中单没闪")),
                Poll(0),
                Say(100, "乙", plugin(2, "对面上单没闪")),
                Poll(200),
                Done(1_000, "甲"),
                Poll(1_000),
            ],
            vec!["start 甲", "start 乙"],
        ),
        (
            "低紧急度扎堆（300 毫秒内）合并成一句，不因冷却丢",
            vec![
                Say(0, "甲", plugin(1, "对面打野六级了。")),
                Say(50, "乙", plugin(1, "大龙刷新了")),
                Say(100, "丙", automation("该买眼了！")),
                Poll(299),
                Poll(300),
            ],
            vec!["start 甲+乙+丙「对面打野六级了；大龙刷新了；该买眼了。」"],
        ),
        (
            "合并最多 3 条：第 4 条排着下一句说；她说话期间积压的，轮到时一起合并",
            vec![
                Say(0, "她", her("我看一下")),
                Poll(0),
                Say(100, "一", plugin(1, "一号")),
                Say(200, "二", plugin(1, "二号")),
                Say(300, "三", plugin(1, "三号")),
                Say(400, "四", plugin(1, "四号")),
                Done(3_000, "她"),
                Poll(3_000),
                Done(4_000, "一"),
                Poll(4_000),
            ],
            vec![
                "start 她",
                "start 一+二+三「一号；二号；三号。」",
                "start 四",
            ],
        ),
        (
            "同一个插件 20 秒内的第二句不再被冷却丢掉：照常说",
            vec![
                Say(0, "第一句", plugin(1, "大龙刷新了")),
                Poll(300),
                Done(1_500, "第一句"),
                Say(3_000, "第二句", plugin(1, "小龙刷新了")),
                Poll(3_300),
            ],
            vec!["start 第一句", "start 第二句"],
        ),
        (
            "排不下（默认 8 条）：丢最不要紧的，同样不要紧丢最早来的，改弹幕",
            vec![
                Say(0, "她", her("我看一下")),
                Poll(0),
                Say(10, "零", plugin(0, "零")),
                Say(20, "一", plugin(1, "一")),
                Say(30, "二", plugin(1, "二")),
                Say(40, "三", plugin(1, "三")),
                Say(50, "四", plugin(1, "四")),
                Say(60, "五", plugin(1, "五")),
                Say(70, "六", plugin(1, "六")),
                Say(80, "七", plugin(1, "七")),
                Say(90, "八", plugin(1, "八")),
                Say(100, "九", plugin(2, "九")),
            ],
            vec![
                "start 她",
                "drop 零 overflow → 弹幕",
                "drop 一 overflow → 弹幕",
            ],
        ),
        (
            "高紧急度不合并、不等窗口：空着就马上说",
            vec![Say(0, "高", plugin(2, "对面打野来下路了")), Poll(0)],
            vec!["start 高"],
        ),
        (
            "同一个 key 的更新换掉还排着的旧的（推送的更新）",
            vec![
                Say(0, "她", her("我看一下")),
                Poll(0),
                Say(100, "旧", plugin(1, "选中间那个").key("push:lol:augment")),
                Say(800, "新", plugin(1, "选左边那个").key("push:lol:augment")),
                Done(2_000, "她"),
                Poll(2_000),
            ],
            vec!["start 她", "drop 旧 replaced", "start 新"],
        ),
        (
            "先来 urgency 1、后来 urgency 2：都排着时轮到 2 先说（排着的不掐）",
            vec![
                Say(0, "她", her("我看一下")),
                Poll(0),
                Say(100, "低", plugin(1, "大龙刷新了")),
                Say(200, "高", plugin(2, "对面中单没闪")),
                Done(1_000, "她"),
                Poll(1_000),
                Done(2_000, "高"),
                Poll(2_000),
            ],
            vec!["start 她", "start 高", "start 低"],
        ),
        (
            "同一个 key 的更新在旧版本正在念时来：不掐它，等它念完再说",
            vec![
                Say(0, "旧", plugin(1, "选中间那个").key("push:lol:augment")),
                Poll(300),
                Say(800, "新", plugin(1, "选左边那个").key("push:lol:augment")),
                Poll(1_200),
                Done(1_500, "旧"),
                Poll(1_500),
            ],
            vec!["start 旧", "start 新"],
        ),
        (
            "念不出来时要不要改弹幕不一样的不合并（合并句只由领头的那条改弹幕）",
            vec![
                Say(0, "改弹幕", plugin(1, "大龙刷新了")),
                Say(50, "不改", plugin(1, "小龙刷新了").fallback(false)),
                Say(100, "也改弹幕", automation("该买眼了")),
                Poll(300),
                Done(1_000, "改弹幕"),
                Poll(1_000),
            ],
            vec![
                "start 改弹幕+也改弹幕「大龙刷新了；该买眼了。」",
                "start 不改",
            ],
        ),
        (
            "换模型目录（独占）、试听照以前不看麦克风：玩家在说话时也马上拿到",
            vec![
                Talking(0),
                Say(0, "独占", Offer::exclusive("换模型目录")),
                Talking(0),
                Done(100, "独占"),
                Say(200, "试听", her("打野有闪了").only_if_idle()),
                Talking(200),
            ],
            vec!["start 独占", "start 试听"],
        ),
        // ---------- 她自己的话、唤醒应答、通话体验和以前一样 ----------
        (
            "她的话不被别人排着的话耽误超过正在念的那一句",
            vec![
                Say(0, "插件", plugin(1, "大龙刷新了").mergeable(false)),
                Poll(0),
                Say(100, "自动化甲", automation("该买眼了").mergeable(false)),
                Say(200, "自动化乙", automation("该回城了").mergeable(false)),
                Say(300, "她", her("先出无尽")),
                Poll(400),
                Done(1_000, "插件"),
                Poll(1_000),
                Done(2_000, "她"),
                Poll(2_000),
                Done(3_000, "自动化甲"),
                Poll(3_000),
            ],
            vec!["start 插件", "start 她", "start 自动化甲", "start 自动化乙"],
        ),
        (
            "她的几句之间先来先说（填充话说完才念回答）",
            vec![
                Say(0, "填充话", her("我想想")),
                Poll(0),
                Say(300, "回答", her("先出无尽")),
                Poll(400),
                Done(900, "填充话"),
                Poll(900),
            ],
            vec!["start 填充话", "start 回答"],
        ),
        (
            "唤醒应答照旧掐掉正在念的（她的整段回答被掐掉改弹幕，和以前一样）",
            vec![
                Say(0, "她", her("先出无尽，详细的写在聊天里了")),
                Poll(0),
                Say(500, "应答", ack("我在")),
                Done(520, "她"),
                Poll(520),
            ],
            vec!["start 她", "cut 她 → 弹幕", "start 应答"],
        ),
        (
            "唤醒应答也掐掉别人的话，排在所有人前面",
            vec![
                Say(0, "插件", plugin(3, "对面打野来下路了")),
                Poll(0),
                Say(10, "她", her("好的")),
                Say(500, "应答", ack("嗯？")),
                Done(510, "插件"),
                Poll(510),
                Done(900, "应答"),
                Poll(900),
            ],
            vec!["start 插件", "cut 插件 → 弹幕", "start 应答", "start 她"],
        ),
        (
            "玩家正在说话时唤醒应答直接不收（正在录音不播应答）",
            vec![Talking(0), Say(0, "应答", ack("我在"))],
            vec!["refuse 应答: talking"],
        ),
        (
            "玩家一直在说话：她的话等 30 秒还不能说就不说了，改弹幕（以前等麦克风也是 30 秒）",
            vec![
                Talking(0),
                Say(0, "她", her("先出无尽")),
                Talking(29_999),
                Talking(30_000),
            ],
            vec!["drop 她 talking → 弹幕"],
        ),
        (
            "玩家开口时她已经在说：队列不打断她（通话里怎么压低、停不停照旧由“听”那边定）",
            vec![
                Say(0, "她", her("先出无尽")),
                Poll(0),
                Talking(300),
                Say(400, "插件", plugin(1, "大龙刷新了")),
                Talking(1_000),
                Done(2_000, "她"),
                Talking(2_000),
                Poll(3_000),
            ],
            vec!["start 她", "start 插件"],
        ),
        (
            "换模型目录（独占）期间：唤醒应答不收、别人的话等着",
            vec![
                Say(0, "独占", Offer::exclusive("换模型目录")),
                Poll(0),
                Say(100, "应答", ack("我在")),
                Say(200, "插件", plugin(2, "大龙刷新了")),
                Poll(300),
                Done(1_000, "独占"),
                Poll(1_000),
            ],
            vec!["start 独占", "refuse 应答: busy", "start 插件"],
        ),
        (
            "只在空闲时要的（试听）：正忙就不收",
            vec![
                Say(0, "她", her("先出无尽")),
                Poll(0),
                Say(100, "试听", her("打野有闪了").only_if_idle()),
            ],
            vec!["start 她", "refuse 试听: busy"],
        ),
        // ---------- 停下 ----------
        (
            "“停下”以后队列为空：排着的都不说，也不改弹幕",
            vec![
                Say(0, "她", her("先出无尽")),
                Poll(0),
                Say(100, "插件", plugin(1, "大龙刷新了")),
                Say(200, "自动化", automation("该买眼了")),
                Clear(300),
                Done(310, "她"),
                Poll(1_000),
            ],
            vec!["start 她", "drop 插件 stopped", "drop 自动化 stopped"],
        ),
        (
            "停掉轮到的那一句：玩家在说话时等着的那条不说了，后面的照排",
            vec![
                Talking(0),
                Say(0, "插件", plugin(1, "大龙刷新了")),
                Say(100, "自动化", automation("该买眼了")),
                StopNext(200),
                Poll(1_000),
            ],
            vec!["drop 插件 stopped", "start 自动化"],
        ),
    ];
    for (name, steps, expected) in cases {
        let (log, _) = run(SpeechQueueConfig::default(), steps);
        assert_eq!(log, expected, "{name}");
    }
}

/// 参数从 [`SpeechQueueConfig`] 来，不写死：门槛改成 3 时 urgency 2 掐不掉 1；窗口改成 0 不等；上限改成 2 合并两条。
#[test]
fn the_rules_read_their_numbers_from_the_config() {
    let config = SpeechQueueConfig {
        interrupt_min_urgency: 3,
        merge_window: Duration::ZERO,
        merge_max_items: 2,
        queue_max_len: 1,
        ..SpeechQueueConfig::default()
    };
    let (log, _) = run(
        config.clone(),
        vec![
            Say(0, "一", plugin(1, "一号")),
            Poll(0),
            Say(100, "二", plugin(2, "二号")),
            Done(500, "一"),
            Poll(500),
        ],
    );
    assert_eq!(log, ["start 一", "start 二"], "门槛 3：urgency 2 不掐");
    let (log, _) = run(
        config,
        vec![
            Say(0, "她", her("我看一下")),
            Poll(0),
            Say(10, "甲", plugin(1, "甲")),
            Say(20, "乙", plugin(1, "乙")),
        ],
    );
    assert_eq!(log, ["start 她", "drop 甲 overflow → 弹幕"], "上限 1 条");
    let config = SpeechQueueConfig {
        merge_window: Duration::ZERO,
        merge_max_items: 2,
        ..SpeechQueueConfig::default()
    };
    let (log, _) = run(
        config,
        vec![
            Say(0, "甲", plugin(1, "甲")),
            Say(0, "乙", plugin(1, "乙")),
            Say(0, "丙", plugin(1, "丙")),
            Poll(0),
        ],
    );
    assert_eq!(
        log,
        ["start 甲+乙「甲；乙。」"],
        "窗口 0 不等、最多合并 2 条"
    );
    assert_eq!(SpeechQueueConfig::default().interrupt_min_urgency, 2);
    assert_eq!(
        SpeechQueueConfig::default().merge_window,
        Duration::from_millis(300)
    );
    assert_eq!(SpeechQueueConfig::default().merge_max_items, 3);
    assert_eq!(SpeechQueueConfig::default().queue_max_len, 8);
}

/// 合并以后不超过一句播报的字数上限：放不下的那条留着下一句说。
#[test]
fn a_merge_never_exceeds_one_utterance() {
    let long = "很长".repeat(100);
    let other = "非常".repeat(100);
    let (log, _) = run(
        SpeechQueueConfig::default(),
        vec![
            Say(0, "长", plugin(1, &long)),
            Say(10, "又长", plugin(1, &other)),
            Say(20, "短", plugin(1, "短")),
            Poll(300),
        ],
    );
    assert_eq!(log.len(), 1);
    assert!(log[0].starts_with("start 长+短「"), "{log:?}");
}

/// 最近的输出（给 ADR 073 的 `output.recent`）：念完的、被掐掉的、过时丢掉的，都带来源；只留最近几条。
#[test]
fn recent_outputs_are_remembered_with_their_source() {
    let (_, queue) = run(
        SpeechQueueConfig::default(),
        vec![
            Say(0, "低", plugin(1, "对面打野六级了")),
            Poll(300),
            Say(500, "高", plugin(3, "对面打野来下路了")),
            Done(510, "低"),
            Poll(510),
            Say(
                600,
                "过时",
                automation("该买眼了").expires(Some(Duration::from_secs(1))),
            ),
            Poll(1_700),
            Done(2_000, "高"),
        ],
    );
    let recent: Vec<(String, String, RecentWhat)> = queue
        .recent()
        .map(|r| (r.source.clone(), r.text.clone(), r.what))
        .collect();
    assert_eq!(
        recent,
        [
            (
                "插件 · lol".into(),
                "对面打野六级了".into(),
                RecentWhat::Cut
            ),
            (
                "自动化 · 连败安慰".into(),
                "该买眼了".into(),
                RecentWhat::Dropped(Dropped::Expired)
            ),
            (
                "插件 · lol".into(),
                "对面打野来下路了".into(),
                RecentWhat::Spoken
            ),
        ]
    );
    let mut queue = SpeechQueue::new(SpeechQueueConfig {
        recent_len: 2,
        merge_window: Duration::ZERO,
        ..SpeechQueueConfig::default()
    });
    let now = Instant::now();
    for text in ["一", "二", "三"] {
        let (ticket, _) = queue.offer(her(text), now, false).unwrap();
        queue.poll(now, false);
        queue.finished(ticket, now, Finish::Spoke);
    }
    let texts: Vec<&str> = queue.recent().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["二", "三"], "环形缓冲只留最近的");
}

/// 她边生成边念的那一路排的时候字还没来：念的时候把真念出来的字记上，最近的输出里记的是它（ADR 073 第 2 期）；
/// 不是正在念的那句什么都不动。
#[test]
fn a_streamed_reply_is_remembered_with_what_she_actually_said() {
    let mut queue = SpeechQueue::new(SpeechQueueConfig {
        merge_window: Duration::ZERO,
        ..SpeechQueueConfig::default()
    });
    let now = Instant::now();
    let (ticket, _) = queue.offer(her(""), now, false).unwrap();
    let (waiting, _) = queue.offer(plugin(1, "大龙刷新了"), now, false).unwrap();
    queue.poll(now, false);
    assert!(!queue.set_spoken_text(waiting, "不是它"));
    assert!(queue.set_spoken_text(ticket, "先出无尽"));
    assert!(queue.set_spoken_text(ticket, "先出无尽，再出饮血"));
    queue.finished(ticket, now, Finish::Spoke);
    let said: Vec<String> = queue
        .outputs()
        .query(now, None, None)
        .iter()
        .map(|e| e.summary.clone())
        .collect();
    assert_eq!(said, ["先出无尽，再出饮血"]);
}

/// 正在念的、排着的都算忙；念完、清空以后不忙。别人的票号念完什么都不动。
#[test]
fn busy_covers_speaking_and_waiting() {
    let mut queue = SpeechQueue::default();
    let now = Instant::now();
    assert!(!queue.busy());
    let (her_ticket, _) = queue.offer(her("先出无尽"), now, false).unwrap();
    assert!(queue.busy(), "排着也算");
    queue.poll(now, false);
    assert_eq!(queue.speaking(), Some(Who::Her));
    assert!(queue.is_speaking(her_ticket));
    let (other, _) = queue.offer(plugin(1, "大龙刷新了"), now, false).unwrap();
    assert!(
        !queue.finished(other, now, Finish::Spoke),
        "不是正在念的那句"
    );
    assert!(queue.finished(her_ticket, now, Finish::Spoke));
    assert!(queue.busy());
    queue.withdraw(other);
    assert!(!queue.busy());
}

#[test]
fn merged_text_is_joined_simply() {
    assert_eq!(merge_texts(&["大龙刷新了。"]), "大龙刷新了。", "一条原样");
    assert_eq!(
        merge_texts(&["对面打野六级了！", "大龙刷新了", "该买眼了。"]),
        "对面打野六级了；大龙刷新了；该买眼了。"
    );
    assert_eq!(
        merge_texts(&["大龙刷新了", "大龙刷新了。"]),
        "大龙刷新了。",
        "一样的只留一次"
    );
    assert_eq!(merge_texts(&[]), "");
}

/// 合并念的一句里有谁、各说了哪句（ADR 067：合成费用按说话的那一方分开记）。
#[test]
fn the_speaking_turn_knows_who_says_what() {
    let t0 = Instant::now();
    let mut queue = SpeechQueue::new(SpeechQueueConfig {
        merge_window: Duration::ZERO,
        ..SpeechQueueConfig::default()
    });
    assert!(queue.speaking_by().is_empty());
    queue.offer(plugin(1, "大龙刷新了"), t0, false).unwrap();
    queue.offer(automation("该买眼了"), t0, false).unwrap();
    let events = queue.poll(t0, false);
    assert!(matches!(&events[..], [Event::Start { followers, .. }] if followers.len() == 1));
    assert_eq!(
        queue.speaking_by(),
        vec![
            (Caller::plugin("lol"), "大龙刷新了".to_string()),
            (
                Caller::automation("a-1", crate::catalog::caller::Author::Player),
                "该买眼了".to_string()
            ),
        ]
    );
    // 她的话、唤醒应答是伙伴的，试听可以换成玩家的
    assert_eq!(her("好").caller, Caller::companion());
    assert_eq!(ack("嗯？").caller, Caller::companion());
    assert_eq!(her("试听").by(Caller::Player).caller, Caller::Player);
    assert_eq!(Offer::exclusive("换模型目录").caller, Caller::Kotone);
}

/// ADR 073 `output.recent` 的底座：队列把念了的、合并进一句的、被打断的、过时丢掉的、排不下丢掉的、被同一条更新换掉的、
/// 停下清掉的都记进 [`SpeechQueue::outputs`]，每条带来源 [`Caller`]；按来源查得出来。
#[test]
fn recent_outputs_carry_caller_and_status() {
    use crate::output::recent::{OutputKind, OutputStatus};
    let (_, queue) = run(
        SpeechQueueConfig {
            queue_max_len: 2,
            ..SpeechQueueConfig::default()
        },
        vec![
            // 两条低紧急度的在窗口里合并成一句
            Say(0, "甲", plugin(1, "对面出了无尽")),
            Say(10, "乙", automation("对面出了帽子")),
            Poll(300),
            // 正在念时来了更紧急的：打断
            Say(400, "急", plugin(3, "对面打野来下路了")),
            Done(410, "甲"),
            Poll(410),
            // 同一个 key 的更新换掉旧的
            Say(510, "旧", plugin(1, "大龙 60 秒").key("push:lol:baron")),
            Say(520, "新", plugin(1, "大龙 30 秒").key("push:lol:baron")),
            // 排不下（上限 2）：最不要紧、最早来的丢掉
            Say(530, "挤", plugin(1, "小龙刷新了")),
            Say(540, "又挤", plugin(1, "先锋刷新了")),
            // 过时
            Say(
                550,
                "过时",
                automation("该买眼了").expires(Some(Duration::from_secs(1))),
            ),
            Poll(1_600),
            Done(2_000, "急"),
            Clear(2_100),
        ],
    );
    let outputs = queue.outputs();
    let now = Instant::now() + Duration::from_secs(3);
    let all: Vec<(String, OutputStatus)> = outputs
        .query(now, None, None)
        .iter()
        .map(|e| {
            assert_eq!(e.kind, OutputKind::Say);
            (e.summary.clone(), e.status)
        })
        .collect();
    for expected in [
        ("对面出了无尽", OutputStatus::Interrupted),
        ("对面出了帽子", OutputStatus::Interrupted),
        ("对面打野来下路了", OutputStatus::Delivered),
        ("该买眼了", OutputStatus::Expired),
        ("大龙 60 秒", OutputStatus::Replaced),
    ] {
        assert!(
            all.contains(&(expected.0.to_string(), expected.1)),
            "{expected:?} 不在 {all:?}"
        );
    }
    assert!(
        all.iter().any(|(_, s)| *s == OutputStatus::Overflow),
        "{all:?}"
    );
    assert!(
        all.iter().any(|(_, s)| *s == OutputStatus::Stopped),
        "{all:?}"
    );
    // 按来源查：自动化 a-1 说的两句（被打断的那句、过时的那句）
    let automation_caller = Caller::automation("a-1", crate::catalog::caller::Author::Player);
    let by_automation = outputs.query(now, None, Some(&automation_caller));
    assert_eq!(by_automation.len(), 2);
    assert!(by_automation.iter().all(|e| e.caller == automation_caller));

    // 合并念完：领头的算发出去了，跟着的算合并
    let t0 = Instant::now();
    let mut queue = SpeechQueue::new(SpeechQueueConfig {
        merge_window: Duration::ZERO,
        ..SpeechQueueConfig::default()
    });
    let (lead, _) = queue.offer(plugin(1, "大龙刷新了"), t0, false).unwrap();
    queue.offer(automation("该买眼了"), t0, false).unwrap();
    queue.poll(t0, false);
    queue.finished(lead, t0, Finish::Spoke);
    let statuses: Vec<(String, OutputStatus)> = queue
        .outputs()
        .query(t0, None, None)
        .iter()
        .map(|e| (e.summary.clone(), e.status))
        .collect();
    assert_eq!(
        statuses,
        [
            ("大龙刷新了".to_string(), OutputStatus::Delivered),
            ("该买眼了".to_string(), OutputStatus::Merged),
        ]
    );
    // 念到一半被停下（玩家按停下，不是被更紧急的掐掉）：记“停下”，不是“发出去了”；合并在这一句里的也一样
    let config = SpeechQueueConfig {
        merge_window: Duration::ZERO,
        ..SpeechQueueConfig::default()
    };
    let statuses = |queue: &SpeechQueue| -> Vec<(String, OutputStatus)> {
        queue
            .outputs()
            .query(t0, None, None)
            .iter()
            .map(|e| (e.summary.clone(), e.status))
            .collect()
    };
    let mut queue = SpeechQueue::new(config.clone());
    let (lead, _) = queue.offer(plugin(1, "大龙刷新了"), t0, false).unwrap();
    queue.offer(automation("该买眼了"), t0, false).unwrap();
    queue.poll(t0, false);
    assert!(queue.finished(lead, t0, Finish::Stopped));
    assert_eq!(
        statuses(&queue),
        [
            ("大龙刷新了".to_string(), OutputStatus::Stopped),
            ("该买眼了".to_string(), OutputStatus::Stopped),
        ]
    );
    assert!(queue
        .recent()
        .all(|r| r.what == RecentWhat::Dropped(Dropped::Stopped)));
    // 调用方不等了（轮到了却没开口）、语音合成失败：都是“没念出来”
    let mut queue = SpeechQueue::new(config);
    let (gone, _) = queue.offer(plugin(1, "小龙刷新了"), t0, false).unwrap();
    queue.poll(t0, false);
    assert!(queue.finished(gone, t0, Finish::Unspoken), "调用方不等");
    let (failed, _) = queue.offer(automation("该买眼了"), t0, false).unwrap();
    queue.poll(t0, false);
    assert!(queue.finished(failed, t0, Finish::Unspoken), "合成失败");
    assert_eq!(
        statuses(&queue),
        [
            ("小龙刷新了".to_string(), OutputStatus::Unspoken),
            ("该买眼了".to_string(), OutputStatus::Unspoken),
        ]
    );
    assert!(queue.recent().all(|r| r.what != RecentWhat::Spoken));
    // 写的是交进来的那一份（地基共用的）
    let shared = crate::output::recent::SharedOutputs::default();
    let mut queue = SpeechQueue::default().with_outputs(shared.clone());
    let (one, _) = queue.offer(her("好的"), t0, false).unwrap();
    queue.poll(t0, false);
    queue.finished(one, t0, Finish::Spoke);
    assert_eq!(shared.len(), 1);
    // 换模型目录（独占）不是输出，不记
    let mut queue = SpeechQueue::default();
    let (ticket, _) = queue
        .offer(Offer::exclusive("换模型目录"), t0, false)
        .unwrap();
    queue.poll(t0, false);
    queue.finished(ticket, t0, Finish::Spoke);
    assert!(queue.outputs().is_empty());
}

/// 参数热更新（ADR 073：`kotone.output.speech.*` 改了马上生效）：同一个队列换了门槛、合并窗口以后，下一句照新的排。
#[test]
fn changed_settings_take_effect_on_the_running_queue() {
    use crate::output::settings::SpeechSettings;
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    let mut queue = SpeechQueue::new(SpeechSettings::default().queue_config());
    // 缺省门槛 2：urgency 2 打断正在念的 urgency 1
    let (one, _) = queue.offer(plugin(1, "一"), at(0), false).unwrap();
    assert!(
        queue.poll(at(100), false).is_empty(),
        "缺省窗口 300 毫秒还没到"
    );
    queue.poll(at(300), false);
    assert!(queue.is_speaking(one));
    let (two, events) = queue.offer(plugin(2, "二"), at(310), false).unwrap();
    assert!(matches!(&events[..], [Event::Cut { .. }]), "{events:?}");
    queue.finished(one, at(320), Finish::Spoke);
    queue.poll(at(320), false);
    assert!(queue.is_speaking(two));
    queue.finished(two, at(330), Finish::Spoke);
    assert!(!queue.busy());
    // 换成门槛 3、合并窗口 0：低紧急度不等，来了就说；urgency 2 不再打断
    queue.set_config(
        SpeechSettings {
            interrupt_min_urgency: 3,
            merge_window_ms: 0,
            ..SpeechSettings::default()
        }
        .queue_config(),
    );
    assert_eq!(queue.config().interrupt_min_urgency, 3);
    let (three, _) = queue.offer(plugin(1, "三"), at(500), false).unwrap();
    let events = queue.poll(at(500), false);
    assert!(
        matches!(&events[..], [Event::Start { ticket, .. }] if *ticket == three),
        "窗口 0：不等 {events:?}"
    );
    let (four, events) = queue.offer(plugin(2, "四"), at(510), false).unwrap();
    assert!(events.is_empty(), "门槛 3：urgency 2 不打断 {events:?}");
    queue.finished(three, at(600), Finish::Spoke);
    queue.poll(at(600), false);
    queue.finished(four, at(700), Finish::Spoke);
    // 合并窗口调大到 2 秒：低紧急度的多等一会儿
    queue.set_config(
        SpeechSettings {
            merge_window_ms: 2_000,
            ..SpeechSettings::default()
        }
        .queue_config(),
    );
    queue.offer(plugin(1, "五"), at(700), false).unwrap();
    assert!(queue.poll(at(1_000), false).is_empty(), "2 秒的窗口还没到");
    assert!(matches!(
        &queue.poll(at(2_700), false)[..],
        [Event::Start { .. }]
    ));
}

/// 别人的话同文防复读：正在念的一模一样时拒收（Duplicate）；还在排队的同文直接替换旧条目，不连着念很多遍。
#[test]
fn identical_others_text_is_deduped_while_speaking_and_waiting() {
    let (log, _) = run(
        SpeechQueueConfig::default(),
        vec![
            Say(0, "一", automation("没发出去").mergeable(false)),
            Poll(0),
            // 正在念同一句：拒收
            Say(100, "二", automation("没发出去").mergeable(false)),
            // 正在念别的话时连来三条同文：队列里只保留最新一条
            Say(200, "三", automation("不在游戏里").mergeable(false)),
            Say(250, "四", automation("不在游戏里").mergeable(false)),
            Say(300, "五", automation("不在游戏里").mergeable(false)),
            Done(1_000, "一"),
            Poll(1_000),
            Done(2_000, "五"),
            Poll(2_000),
        ],
    );
    assert_eq!(
        log,
        vec![
            "start 一",
            "refuse 二: duplicate",
            "drop 三 replaced",
            "drop 四 replaced",
            "start 五",
        ]
    );
}
