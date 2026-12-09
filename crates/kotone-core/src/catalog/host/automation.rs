//! 交给桌面宿主执行的能力里，自动化的那些（ADR 058 第 3 期：定义是纯数据，按 `owner` 分文件登记在地基的目录里；
//! 实现在桌面端对应的块，`foundation/catalog.rs` 的 `invoke_from` 照 `owner` 交过去）：运行、保存、看、停（`automation.*`）。

use serde_json::json;

use super::{id, none, object, open, Def};
use crate::catalog::capability::Block;
use crate::catalog::capability::Effect;

pub const TOOL_AUTOMATION_RUN: &str = "automation.run";
pub const TOOL_AUTOMATION_RUNS: &str = "automation.runs";
pub const TOOL_AUTOMATION_STOP: &str = "automation.stop";
pub const TOOL_AUTOMATION_SAVE: &str = "automation.save";
pub const TOOL_AUTOMATION_GET: &str = "automation.get";
pub const TOOL_AUTOMATION_LIST: &str = "automation.list";
pub const TOOL_AUTOMATION_DELETE: &str = "automation.delete";
/// 改插件带的自动化的参数（ADR 067 第 2 期）。
pub const TOOL_AUTOMATION_SET_PARAMS: &str = "automation.set_params";

/// 这一块的定义（`order` 是在 `system.capabilities` 里的位置，[`super::host_capabilities`] 照它排）。
pub(super) fn defs() -> (Block, Vec<Def>) {
    (
        Block::Automation,
        vec![
            Def {
                name: TOOL_AUTOMATION_RUN,
                description: "Run an automation: either a saved one by id (with args checked against its declared params; see automation.save) or an ad-hoc sandboxed Luau program in source (written by the companion or an Agent). Every automation is a program; what it calls decides the rules (judged from the source, conservatively; names inside comments and strings don't count). A program that presses keys, types, sends to the game chat, uses the mouse, looks at the screen or calls game_focused USES THE GAME WINDOW: it acts on the CURRENT foreground window — switch to the game first (a game that allows automation input) — and that window is bound when you call this, also for delayed runs: if it is gone when the run is due, the run fails instead of pressing keys elsewhere; input pauses while it is not in front; at most 3 such runs at once (BUSY for an immediate run; a delayed one that comes due while 3 are running fails). A program that only speaks, shows danmaku or a card, asks the player, asks 琴音, logs or waits binds NO window: no foreground check (target null), not counted in the 3, never paused or ended because a window closed (a window function called there fails at once). Delays: delaySeconds or at (up to 7 days); a saved automation that declares a number param delay_seconds starts that many seconds later on top of that (7 days in total at most). A run missed by more than 120 s (Kotone closed) is recorded as missed and never run late; runs are never retried. 琴音 herself cannot run a saved automation that asks her (it would hand the turn back to her); the player, hotkeys, game events and external Agents can. When 琴音 or an external Agent runs an automation (this tool or saved.*), its game chat, game voice and ask() are also checked against that caller's own permission row and the stricter of that row and the automation's own rules wins: a refusal there is the caller's row, not a broken automation. A row set to ask first counts as refused (a run cannot stop to ask), so by default an external Agent that is not set to full trust cannot run an automation that sends to the game chat, speaks in game voice or asks 琴音: it is refused before it starts (PERMISSION_DENIED) until the player allows it in 设置 → 权限; automations it runs from inside carry the same caller; hotkeys, game events, ▶ and plugin page clicks are unaffected. Whitelisted functions only (coordinates are window-client ratios 0..1 everywhere): key(name) / key_down / key_up / type_text(text); chat(text, {channel = \"team\"|\"all\"}) sends to the game chat through the same entry as game_chat.send (the game profile's chat keys, one message per line) — use it instead of pressing Enter yourself; click(x, y, {button left/right/middle, count 1-3}), mouse_move(x, y), mouse_down(button) / mouse_up(button) (drag = move, down, move, up), scroll(n) (+ up); wait(ms), every(ms, fn, {for_ms, times}) (fn returning false stops), wait_until(cond, {poll_ms, stable_frames, timeout_ms}) → bool, now(); region(x, y, w, h), brightness(region) 0..255, color_at(x, y) → r, g, b; find_color(region, color, {variation 0-255 per channel = 0, largest = false, min_pixels}) → x, y, n like AutoHotkey PixelSearch (first match top-to-bottom, left-to-right; largest = center of the biggest connected patch); find_image(region, args.<image param>, {variation, trans = color}) → center x, y, top-left x, y like ImageSearch (first match, template compared at its own size, trans color ignored); find_text(region, text) → center x, y of the text via OCR; ocr(region) → object with :has(text) / :count() / :find(text) (screen text can be tested and located but never copied into input); colors are {r, g, b} or \"#RRGGBB\"; log(text), game_focused(), stop(). A run started by a hotkey carries that key: pressed() → the key was pressed again since this run started (a press while that run is still running starts nothing new; a delayed run still waiting to start does not count). Only a hold hotkey (a hotkey entry with press = \"hold\") reports the release: held() → still held, wait_release() waits until it is let go, wait_release{timeout_ms = n} → true when let go, false if still held after n ms. For a tap hotkey held() is false and wait_release() returns true at once; in runs not started by a hotkey (▶, schedules, game events, 琴音 or an Agent) held() and pressed() are false and wait_release() returns true at once. listen(\"release\" | \"silence\" | \"again\" | \"auto\", {timeout = seconds, hotwords = {…}}) — or listen{[\"until\"] = …, timeout = …} (until is a Lua keyword, so write it as [\"until\"]) — hears the player say one sentence and returns {text, cancelled, durationMs, reason}; text is the player's own words. release listens while the hotkey is held (a hold hotkey only), silence stops when they finish speaking (the default), again stops at the next press of the same key, auto is silence for a tap and release for a hold longer than hotkeys.holdMs; with a key, pressing it again always ends the sentence. release / again / auto need a run started by a hotkey (an error otherwise). timeout 1-600 s (default 60) ends it with what was heard. It waits while her own voice session uses the microphone, and without a key it also waits until queued speech is done (counted in timeout); pressing the call key cancels it (calls come first). cancelled = true with a reason when the player is holding or presses the call key, the run is stopped, Esc is pressed or hearing is not ready (local model not loaded); with silence / auto and nothing said it ends early with empty text. The floating window shows which automation is listening. state(path) reads Kotone's shared world state table at once (the same data and rules as the tool state.get, no wait): path is a namespace (kotone or a plugin id) then fields, e.g. state(\"kotone.playing\"), state(\"<plugin id>.me.gold\"), brackets for keys with dots: state('<plugin id>.watches[\"<event>\"].status') → a read-only copy (table, number, boolean or text), nil when nothing is there, or nil, reason; in a third-party plugin's namespace text values are nil and only the fields its [state] schema declares are there (look them up with state.schema). Telling the player is the program's own job — nothing is said or shown unless it calls one of these: say(text, {urgency = 0-3, expires = seconds, fallback = true, danmaku = true}) speaks (≤300 chars; waits until said, in Kotone's one speech queue behind her own speech, at most 240 s; waits while the mic is recording; urgency (default 1) of 2 or more may cut off a less urgent line being spoken; not said within expires seconds (default 10) or voice fails → shown as danmaku when fallback (default true); danmaku = true also shows the same line as danmaku at the same time); danmaku(text) danmaku only (≤300, doesn't wait); card{summary = text, key = k, tell_her = true} puts a card in the current conversation and shows the summary in the floating window (summary ≤40 chars, one line, no voice, no model call; the same key updates that card in place; with tell_her = true the summary also goes into her context so she sees it next turn, otherwise she doesn't; also accepts append = {text, detail} with key (not with ui) and floating = false to hide from the floating window; at least 1 s apart), line(text) is card{summary = text}; both take an optional tone = \"good\" | \"ok\" | \"bad\" (card{…, tone = …}, line(text, {tone = …})) that colors the line good / ok / bad, uncolored without it; ask_player(text, {choices = {…}, timeout = seconds}) asks the player and waits for a button on the card (default 可以 / 不要) or, in a call, the spoken answer → the chosen choice, or nil after timeout (default 30 s); draw{shapes = {{type = \"rect\" | \"circle\" | \"arrow\" | \"text\" | \"highlight\", …}}, space = \"game\" | \"screen\", key = k, ttl_ms = n, color = \"#RRGGBB\", allow_in_avoid_zone = true} draws marks on the player's screen like overlay.draw (0..1 coordinates of the game window like every other function — the foreground game, the same view game.look sees, so it needs a game in front; space = \"screen\" uses the whole screen instead; rect / highlight x, y, w, h, circle x, y, r, arrow x1, y1, x2, y2, text x, y, text; click-through, gone after ttl_ms (default 5000, at most 30000); at most 12 on screen per program (more are cut off), highlight fill at most a quarter of the screen, at most 20 draws a second; marks over an avoid zone such as the minimap are skipped unless allow_in_avoid_zone) → key, or nil, reason when nothing could be drawn; clear(key) / clear() removes this program's own marks → how many. ask(text) hands one sentence to 琴音 in the main conversation (≤500; saved automations only; waits until she is free, at most 2 min, → true if handed over; costs one AI call each time; the text must not contain values filled in from the triggering game event — refused; when triggered by a game event, at most 3 per match for each automation). tool(name, args) calls one of Kotone's tools and waits for it — write name as a literal string: tool(\"music.player\", {action = \"play\", query = args.song}) (a name built at run time is refused when saving or running); args is a table (≤4 KB; llm.complete allows ≤32 KB) or omitted; at most 30 s per call, calls to the same tool at least 1 s apart (a faster one waits by itself), stopping the program cancels the call it is waiting on → the tool's data as a read-only table (its structured result when it has one; ≤8 levels, ≤256 KB, else nil, reason), or nil, reason when the tool says it did not work (plugin error, timeout). Tools whose results hold other people's text (music.player, third-party plugins) give the program only {status = \"…\"} (status is the result's own lowercase status word, else \"ok\"), and nil, \"没成\" when they fail. Not callable from a program: automation's own tools (automation.*, saved.*), tools that type or press keys in the game (game_chat.send, game.act and plugin tools that send to the game chat for the player — use chat() / key() / click()), read-only tools whose results are other people's text (ocr.recognize, game.look, a plugin's lookup of other players; game_chat.read is the exception: like ocr() it gives an opaque object — .status, .messages (how many), .new (how many are new this read), :has(text) / :count(text) / :find(text) (which message) / :fresh() (only the new ones) — never the text itself), and what only 琴音 has in conversation (say, web.search …). The user's permissions decide the rest (same table and decision as hotkeys): allowed → runs; blocked, or read-only mode with side effects → refused; ask first → a saved automation calls it only after the player clicked 允许 (Allow) for it on the 自动化 (Automation) page, and until then it does not run at all, from anywhere; an ad-hoc program (source) can only call tools that need no confirmation — save it and let the player allow it. Editing the program voids the allowance; renaming or changing params and triggers keeps it. A run whose tools cannot be called right now is not started (the reason comes back); each tool() is checked again while running. args is a read-only table of the call's arguments (regions are {x, y, w, h} usable with brightness/ocr, colors {r, g, b}). No files, network or processes. Guards: 30 min max, step limit, ≥50 ms between keys, max 10000 inputs (keys and mouse), held keys released at the end; stop with automation.stop, the 停下 (stop) hotkey (default Ctrl+Shift+F12) or 停下 in the tray menu. Returns at once with {status started/scheduled, id, target (window label; null when no window is bound), dueAtUnixMs}; the end arrives as an automation.finished event carrying the run record (status finished/failed/cancelled/missed, message, report {outcome finished/stopped/limit/error, keys, durationMs, log}).",
                side_effects: &["input", "captures-screen", "may-speak"],
                egress: "backend-dependent",
                input: object(&[], json!({"id": id("已保存自动化的 ID（与 source 二选一）"), "args": {"type": "object", "description": "已保存自动化的入参，按它声明的 params 校验；缺省值自动补上"}, "source": {"type": "string", "minLength": 1, "maxLength": 8000, "description": "临时 Luau 程序（与 id 二选一）"}, "name": {"type": "string", "maxLength": 40}, "delaySeconds": {"type": "integer", "minimum": 0, "maximum": 604800, "description": "几秒后开始（与 at 二选一；都不传 = 立即）"}, "at": {"type": "integer", "minimum": 0, "description": "开始时刻（Unix 毫秒）"}})),
                output: object(&["status", "id"], json!({"status": {"enum": ["started", "scheduled"]}, "id": {"type": "string"}, "target": {"type": ["string", "null"], "description": "绑定的游戏窗口；不用游戏窗口的程序为 null"}, "dueAtUnixMs": {"type": "integer"}})),
                // 程序能 chat() 发到游戏聊天、ask() 叫她（花钱）、tool() 调任意工具：对外
                effect: Some(Effect::External),
                order: 50,
                ..Def::default()
            },
            Def {
                name: TOOL_AUTOMATION_RUNS,
                description: "Automation run records, reminders included (pending and running first by due time, then finished ones newest first; up to 50). Every run is a program (reminders and older speak records too): id, sessionId, action {kind program, name, source, automationId, args, target {label} or null (null = not bound to a game window, e.g. a reminder), event {type, game} when a game event triggered it, when {state, when, forSecs} when a state condition triggered it}, createdAtMs, dueAtMs, startedAtMs, finishedAtMs, status pending/running/finished/failed/cancelled/missed, message, report {outcome, keys, durationMs, log}. running counts the running runs bound to a game window (at most maxRunning = 3); pending counts all pending ones.",
                side_effects: &[],
                egress: "none",
                input: none(),
                output: object(&["running", "pending", "runs"], json!({"running": {"type": "integer"}, "pending": {"type": "integer"}, "maxRunning": {"type": "integer"}, "runs": {"type": "array"}})),
                order: 51,
                ..Def::default()
            },
            Def {
                name: TOOL_AUTOMATION_STOP,
                description: "Cancel a pending run or stop a running one by id (reminders too). Without id (same as the 停下 hotkey): stop every running run and cancel every pending run bound to a game window; pending runs that don't use the game window (reminders, programs that only speak or show a card) are kept — cancel those one by one by id. Held keys are released. Returns how many runs were affected.",
                side_effects: &["stops-automation"],
                egress: "none",
                input: json!({"type": ["object", "null"], "additionalProperties": false, "properties": {"id": id("执行记录 ID（automation.run / automation.runs）")}}),
                output: object(&["stopped"], json!({"stopped": {"type": "integer"}})),
                order: 52,
                ..Def::default()
            },
            Def {
                name: TOOL_AUTOMATION_SAVE,
                description: "Save an automation for reuse (create, or overwrite by id). action is {kind: program, source: Luau} — the functions are listed under automation.run: to tell the player write say / danmaku / line / card in the program (without them it stays silent), to hand something to 琴音 write ask(text). The older forms {kind: speak, text, delivery: [voice|danmaku]} ({name} in text = that param) and {kind: prompt, text} (≤500) are still accepted and saved as the equivalent program (say / danmaku with the params joined in, ask(\"…\")); prefer writing the program. params declare typed arguments the program reads as args.<name>: type number {min, max, integer} / text {maxLength ≤200, no newlines} / boolean / choice {options} / key (key name such as Q, Enter, Ctrl+Q) / region ({x, y, w, h} window-client ratios) / color ({r, g, b}) / image (template for find_image: pass {png: base64} — e.g. from screen.capture → image.crop → artifact.get — and it is stored as {image: sha256}; PNG ≤512×512, ≤512 KB); each has name (lowercase identifier), optional label, description and default (no default = required); a number param named delay_seconds starts every run that many seconds later. Programs are syntax-checked. schedule {cron, enabled, args} runs it on a crontab-like schedule in local time (5 fields \"min hour day month weekday\", or @hourly / @daily / @weekly / @monthly; missed runs are not caught up). on {event: [types or a plugin's prefix like <plugin id>.*], game?: game id, match?: {data field: value or [values] meaning or}, for?: seconds a phase must hold (kept for old automations: nothing reports phases since 0.2.0, so it never fires), mode?: single|restart|queued (only for programs that use the game window; the others run on every trigger), oncePerMatch?, cooldownSeconds?, enabled} runs it when a game event happens (ADR 036; the events each plugin registers, with their data fields, are listed in its manifest). Or on {state: namespace (kotone or a plugin id; its fields from state.schema), when: a read-only Luau condition on that namespace's snapshot (top-level fields are globals, e.g. \"me.gold >= 3000 and me.alive\"; comparisons and the pure functions math, string, type, tonumber, tostring, pairs, ipairs, next, select, rawequal, rawlen, rawget only — calling anything else, or a condition that never ends, is refused when saving), forSecs?: seconds it must keep holding (0-3600), resetWhen?: a condition that must turn true before it can fire again (without it, it re-arms as soon as the condition turns false), oncePerMatch?, cooldownSeconds?, enabled} runs it once at the moment the condition turns true (ADR 075): not again while it stays true; re-armed when the namespace is cleared (its plugin stopped or crashed) and when a match of a game its plugin covers starts or that game exits (the games in the plugin's manifest, even when the plugin id differs from the game id; not when a match ends); a condition that is already true when saved fires only after it turns false and true again; the run record carries the condition as when {state, when, forSecs}. Inside any program state(path) reads the table directly. Put every condition the event data can express into on.match (subset match, arrays mean or, e.g. {team: \"ally\", alliesAlive: [0, 1]}) rather than checking it in the program: a run whose program checks args and returns early still counts as a trigger and uses up oncePerMatch and cooldownSeconds. Data fields with the same name as a param (camelCase field = snake_case param) fill that param — they may be names other players chose: fine for say / danmaku / line / card, refused inside ask. ask() hands the turn to 琴音 with the event attached (one AI call each time, at most 3 per match per automation). The result (like automation.get / automation.list) carries usesWindow (binds the game window: needs the game in front, ▶ counts down first), asks (hands a turn to 琴音; such automations are not offered to her as saved.* tools and she cannot run them herself), tools [{name, title, state, reason}] — every tool() the program calls, in order; state ready (callable) / confirm (needs the player's 允许 (Allow) on the 自动化 (Automation) page) / off (its plugin or data switch is off: reason says which) / blocked (cannot be called: reason says why) — and needsConfirm (true = some tool waits for the player's 允许: tell the player to click 允许 on the 自动化 page; it does not run until then); automation.save also returns triggerNotes when there is something to know about on: its events cannot happen right now (e.g. their plugin is off), or it has oncePerMatch / cooldownSeconds while the program reads event-filled args (if the program only uses them to talk, nothing to change; if it checks them, move the condition into on.match). It is saved either way. An automation with off / blocked tools is saved anyway but does not run until that is fixed. Saved automations run without calling a model unless they ask (automation.run with id and args); runs keep a snapshot, so editing or deleting later does not change scheduled runs. Max 200.",
                side_effects: &["writes-automations"],
                egress: "none",
                input: object(&["name", "action"], json!({
                    "id": id("要覆盖的自动化 ID；不传 = 新建"),
                    "name": {"type": "string", "minLength": 1, "maxLength": 40},
                    "description": {"type": "string", "maxLength": 200},
                    "params": {"type": "array", "maxItems": 16, "items": {"type": "object", "required": ["name", "type"], "properties": {
                        "name": {"type": "string", "pattern": "^[a-z][a-z0-9_]{0,31}$"},
                        "label": {"type": "string", "maxLength": 40},
                        "description": {"type": "string", "maxLength": 200},
                        "type": {"enum": ["number", "text", "boolean", "choice", "key", "region", "color", "image"]},
                        "min": {"type": "number"}, "max": {"type": "number"}, "integer": {"type": "boolean"},
                        "maxLength": {"type": "integer", "minimum": 1, "maximum": 200},
                        "options": {"type": "array", "items": {"type": "string"}, "maxItems": 16},
                        "default": {}
                    }}},
                    "action": {"type": "object", "required": ["kind"], "properties": {
                        "kind": {"enum": ["program", "speak", "prompt"]},
                        "source": {"type": "string", "maxLength": 8000},
                        "text": {"type": "string", "maxLength": 500, "description": "旧写法，保存时转成程序：speak 说的话（≤300）；prompt 交给琴音的一句话（≤500）"},
                        "delivery": {"type": "array", "items": {"enum": ["voice", "danmaku"]}, "description": "旧写法 speak 的说法"}
                    }},
                    "schedule": {"type": ["object", "null"], "required": ["cron"], "properties": {
                        "cron": {"type": "string", "maxLength": 100, "description": "如 0 8 * * *（每天 8 点）、*/10 * * * *、0 9 * * 1-5、@daily"},
                        "enabled": {"type": "boolean"},
                        "args": {"type": "object", "description": "到点运行时的入参"}
                    }},
                    "on": {
                        "description": "两种触发写法二选一（严禁混写两种字段）：1) 离散事件触发（需事件载荷、多主体独立事件、外部流）写 event；2) 世界状态条件触发（连续数值阈值、持续时长、回差防抖）写 state + when。",
                        "oneOf": [
                            {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["event"],
                                "description": "事件触发（on.event）：离散事实、外部消息流或需事件字段载荷时使用",
                                "properties": {
                                    "event": {"type": "array", "minItems": 1, "maxItems": 8, "items": {"type": "string", "maxLength": 64}, "description": "游戏事件类型（各插件在清单里登记的），或某个插件的前缀如 <插件 id>.*"},
                                    "game": {"type": "string", "maxLength": 64, "description": "只在这个游戏配置上触发；不写 = 任何游戏"},
                                    "match": {"type": "object", "description": "对事件 data 的子集匹配，数组表示“或”，如 {\"team\": \"enemy\"}、{\"spike\": [\"ult\", \"power\"]}；能写进来的条件优先写进来（放程序里 return 的那次也算触发）"},
                                    "mode": {"enum": ["single", "restart", "queued"]},
                                    "oncePerMatch": {"type": "boolean"},
                                    "cooldownSeconds": {"type": "integer", "minimum": 0, "maximum": 86400},
                                    "enabled": {"type": "boolean"}
                                }
                            },
                            {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["state", "when"],
                                "description": "状态条件触发（on.when）：连续数值阈值、持续满 N 秒、带回差防抖时使用",
                                "properties": {
                                    "state": {"type": "string", "maxLength": 64, "description": "共享世界状态表里的命名空间（kotone 或插件 id；字段见 state.schema）"},
                                    "when": {"type": "string", "maxLength": 500, "description": "只读 Luau 表达式，快照顶层字段是全局名字，如 \"me.gold >= 3000 and me.alive\"；从不成立变成成立的那一刻运行一次"},
                                    "forSecs": {"type": "integer", "minimum": 0, "maximum": 3600, "description": "条件连续成立多少秒后触发"},
                                    "resetWhen": {"type": "string", "maxLength": 500, "description": "触发后要等该回差条件成立才重新武装（不写 = when 变假即复位）"},
                                    "oncePerMatch": {"type": "boolean", "description": "每局（或命名空间清空前）最多触发一次"},
                                    "cooldownSeconds": {"type": "integer", "minimum": 0, "maximum": 86400, "description": "两次触发之间至少间隔多少秒"},
                                    "enabled": {"type": "boolean"}
                                }
                            },
                            {"type": "null"}
                        ]
                    }
                })),
                output: open("保存后的自动化：id、name、description、params（补全 label 与规范化缺省值）、action（{kind: program, source}）、usesWindow、asks、tools（[{name, title, state: ready | confirm | off | blocked, reason}]，程序里调的工具）、needsConfirm（要玩家在「自动化」页点“允许”）、createdBy、createdAtMs、updatedAtMs；有关于触发的提醒时多一项 triggerNotes（触发里的事现在不会发生；开了一局一次或冷却、程序又读了事件填的参数）"),
                order: 53,
                ..Def::default()
            },
            Def {
                name: TOOL_AUTOMATION_GET,
                description: "One saved automation by id, including the program source, usesWindow (it presses keys or looks at the screen: binds the game window), asks (it hands a turn to 琴音), tools (each tool() it calls with state ready / confirm / off / blocked and reason) and needsConfirm (it waits for the player's 允许 on the 自动化 page and does not run until then); same shape as the automation.save result.",
                side_effects: &[],
                egress: "none",
                input: object(&["id"], json!({"id": id("自动化 ID")})),
                output: open("自动化（同 automation.save 的结果）"),
                order: 54,
                ..Def::default()
            },
            Def {
                name: TOOL_AUTOMATION_LIST,
                description: "Saved automations sorted by name (program source omitted; use automation.get): id, name, description, params, action kind (always program), usesWindow, asks, tools and needsConfirm (see automation.save), schedule, on, createdBy, timestamps.",
                side_effects: &[],
                egress: "none",
                input: none(),
                output: object(&["automations"], json!({"automations": {"type": "array"}, "max": {"type": "integer"}})),
                order: 55,
                ..Def::default()
            },
            Def {
                name: TOOL_AUTOMATION_DELETE,
                description: "Delete a saved automation. Runs already scheduled from it keep their snapshot and still happen (cancel them with automation.stop).",
                side_effects: &["writes-automations"],
                egress: "none",
                input: object(&["id"], json!({"id": id("自动化 ID")})),
                output: object(&["deleted"], json!({"deleted": {"type": "boolean"}})),
                order: 56,
                ..Def::default()
            },
            // ADR 067 第 2 期：插件带的自动化（实例）能调参数、能开关，不能改、不能删。影响“动本机”（和 automation.save 同一个
            // 副作用标记），照权限表（ADR 059）走；程序里调不了（自动化自己的工具）
            Def {
                name: TOOL_AUTOMATION_SET_PARAMS,
                description: "Change the params of an automation that came with a plugin. Such automations have the id <plugin>.<automation> and an instance field in automation.list / automation.get: fields (each param with label, description, type, options, min / max, default), values (what it uses now), changed, enabled, blocked (why it does not run right now) and notice (a param the player had set was reset when the plugin was upgraded). params maps a param id to its new value; null puts it back to the plugin's default. Each value is checked against its field (type, options, range, text up to 200 characters without newlines); if one does not fit, nothing changes. Only for these plugin automations — ordinary automations change through automation.save. The same as config.set on the keys automation.<id>.<param> (ADR 073): the change is recorded in the configuration change history and a receipt card with an Undo button goes into the current conversation. If the change history cannot be written, nothing changes and the call fails (a change that cannot be undone is not made). Params that are a folder or file path cannot be changed here, as with config.set: ask the player to change them on the Automations page. A plugin's automation cannot be deleted: automation.delete only turns it off (it returns deleted: false). Saving it through automation.save with a changed program makes an ordinary copy written by you that no longer follows the plugin's updates, and turns the plugin's one off. Returns the automation in the automation.get shape.",
                side_effects: &["writes-automations"],
                egress: "none",
                input: object(&["id", "params"], json!({
                    "id": id("插件带的自动化的 ID（<插件>.<自动化>）"),
                    "params": {"type": "object", "description": "参数 id → 新的值；null = 恢复插件的默认值"}
                })),
                output: open("改好以后的自动化（同 automation.get 的结果；instance.values 是现在用的值）"),
                order: 66,
                ..Def::default()
            },
        ],
    )
}
