"""ADR 036 phase 1 real-machine check without opening the game: the game hub, LoL adapter, event-triggered automations
(a program that calls ask() with the real DeepSeek model, and an old-style speak automation with event data as args,
which ADR 045 saves as a program). The match recap is not triggered here any more: since ADR 069 phase 3 it is the game
library's bundled automation on `game-library.stopped` (a game process exits) and the fake client has no game process;
recap_real.py checks it.

The fake client from lol_tools_real.py (same recording, HTTPS, random token) plays a timeline instead of a frozen game:
  0 s  Lobby → 8 s ChampSelect → 16 s InProgress (in-game API answers 404: loading) → 22 s in-game data (game clock
  runs) → 40 s the enemy takes a fire dragon → 60 s EndOfGame (in-game API gone) → 70 s Lobby.
Setup as lol_tools_real.py (debug build with the web UI embedded, `--background`, isolated
KOTONE_HOME=target/game-events-real/home, real DeepSeek key in memory only, input tools and real-window tools denied,
speech volume 0). No OS input at all, so it may run while the player is in a match.
Before the timeline starts: the built-in template “英雄联盟进加载界面播报突破口” (ADR 045: a program `ask("…")`) is
switched on (the player's flow) and an automation “对面拿了{dragon_name}” is saved in the old speak form with
on {lol.dragon_kill, team enemy} — ADR 045 D1 keeps accepting that form and saves it as the program
`danmaku("对面拿了" .. args.dragon_name)` (ADR 061: `toast` is `danmaku` now), so this also checks the conversion.

Checks:
G0. (ADR 045) the template is a program that asks her; the old speak form came back as a program that doesn't use the
    game window (usesWindow false, asks false);
G1. the hub shows lol in menu (claimed by the LoL adapter), then pre_match; D7 switched activeProfileId to lol;
G2. loading → the template's ask() ran: a system message in the conversation, she called lol.scout and said something;
G3. the dragon → the converted program ran with dragon_name = 火龙 (event data as args): a finished program run of
    that automation, not bound to a window (target null), with the triggering event {type lol.dragon_kill};
G4. game.state lists the recent events (phase changes, lol.dragon_kill);
G5. EndOfGame → game.match_ended; no match recap runs from it (the recap waits for the game process to exit, ADR 069).
G6. (ADR 043 D7) champion select → the champ-select card (push `champ-select`, page ui://kotone/lol/champ-select) is in
    the chat; at 12 s the synthetic session rerolls (my champion swaps with the first bench seat) and the same card is
    updated in place (same key, still one card, `updatedAtMs`, my row shows the new champion); when the game starts the
    card is marked over and a short note for her is appended. The fake client reports the Mayhem queue (2400; so the
    opening / summary cards and, with no local OCR model in the isolated home, the “文字识别模型” question card are
    pushed too); the Mayhem table comes from Tencent 101 (network). Pushes don't pop the floating window (popup off).
G7. (ADR 043 B round, in-game alerts) at 30 s the enemy Ashe and Jax go from level 5 to 6: Ashe (a global ultimate,
    “寒冰”) → the push `enemy-ult` (“对面寒冰 6 级了”, voice + line) is in the chat, and `lol.level` events are in
    game.state's recent events;
G8. at 34 s the enemy Jax finishes Guardian Angel → the push `enemy-item` (“对面贾克斯出了复活甲”) is in the chat and a
    `lol.item` event (completed item) is in game.state's recent events. The floating window stays off (bubble off).
usage: python -X utf8 -I scripts/manual-e2e/game_events_real.py [--probe DIR] [--gamedata DIR]
"""
import json
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import lol_tools_real as lt  # noqa: E402
import real_deepseek  # noqa: E402

bt = lt.bt
bt.WORK = os.path.join(lt.REPO, "target", "game-events-real")
bt.HOME = os.path.join(bt.WORK, "home")
bt.PORT = 9341
bt.guard = lambda: None  # 不发任何系统按键（玩家同意对局中也跑，2026-11-23）
check = bt.check

TIMELINE = [(0, "Lobby"), (8, "ChampSelect"), (16, "InProgress"), (60, "EndOfGame"), (70, "Lobby")]
LIVE_FROM, LIVE_UNTIL, DRAGON_AT = 22, 60, 40
# 对局中的提醒（ADR 043 B 轮）：对面都从 5 级升到 6 级的时刻（对面寒冰是全图大招）；对面贾克斯出复活甲的时刻
LEVEL_AT, ITEM_AT = 30, 34
GUARDIAN_ANGEL = 3026
# 选英雄里重随（我和备选席第一个换英雄）的时刻；海斗的队列（选英雄卡片按海斗的胜率表画）
REROLL_AT, MAYHEM_QUEUE = 12, 2400


class Timeline(lt.Recording):
    """The recording, played as a match over about a minute."""

    def __init__(self, probe, gamedata):
        super().__init__(probe, gamedata)
        self.t0 = None  # 时间线开始（配置好自动化之后）
        game = self.live
        mine = next((p["team"] for p in game["allPlayers"]
                     if p.get("riotId") == game["activePlayer"].get("riotId")), "ORDER")
        enemy = next(p for p in game["allPlayers"] if p["team"] != mine)
        self.enemy_name = enemy.get("riotIdGameName") or enemy.get("summonerName", "")

    def elapsed(self):
        return -1 if self.t0 is None else time.time() - self.t0

    def phase(self):
        t = self.elapsed()
        if t < 0:
            return "Lobby"
        return [name for at, name in TIMELINE if t >= at][-1]

    def lcu(self, path):
        bare = path.partition("?")[0]
        if bare == "/lol-gameflow/v1/gameflow-phase":
            return self.phase()
        if bare == "/lol-gameflow/v1/session":
            # 海斗的队列（选英雄卡片照海斗的胜率表画）
            session = json.loads(json.dumps(self.session))
            session["gameData"]["queue"]["id"] = MAYHEM_QUEUE
            return session
        if bare == "/lol-champ-select/v1/session" and self.champ_select is not None and self.elapsed() >= REROLL_AT:
            return self.rerolled()
        return super().lcu(path)

    def rerolled(self):
        """重随以后的选英雄：我的英雄和备选席第一个换了。"""
        cs = json.loads(json.dumps(self.champ_select))
        me = next(m for m in cs["myTeam"] if m["cellId"] == cs["localPlayerCellId"])
        bench = cs["benchChampions"]
        me["championId"], bench[0]["championId"] = bench[0]["championId"], me["championId"]
        return cs

    def my_champion(self, rerolled):
        cs = self.rerolled() if rerolled else self.champ_select
        return next(m["championId"] for m in cs["myTeam"] if m["cellId"] == cs["localPlayerCellId"])

    def live_data(self, path):
        t = self.elapsed()
        if path.partition("?")[0] != "/liveclientdata/allgamedata" or not (LIVE_FROM <= t < LIVE_UNTIL):
            return None  # 加载中 / 不在对局里：404
        data = json.loads(json.dumps(self.live))
        data["gameData"]["gameTime"] = 1.0 + t - LIVE_FROM
        events = data.setdefault("events", {}).setdefault("Events", [])
        if t >= DRAGON_AT:
            events.append({"EventID": 1000, "EventName": "DragonKill", "EventTime": DRAGON_AT - LIVE_FROM,
                           "DragonType": "Fire", "Stolen": "False", "KillerName": self.enemy_name})
        # 对局中的提醒：对面寒冰、贾克斯 5 → 6 级（只动两个人：game.state 只给最近 8 件事，G4 还要看到拿龙）；
        # 对面贾克斯出了复活甲
        mine = next((p["team"] for p in data["allPlayers"]
                     if p.get("riotId") == data["activePlayer"].get("riotId")), "ORDER")
        for p in data["allPlayers"]:
            if p["team"] == mine or not p["rawChampionName"].endswith(("_Ashe", "_Jax")):
                continue
            p["level"] = 6 if t >= LEVEL_AT else 5
            if p["rawChampionName"].endswith("_Jax") and t >= ITEM_AT:
                p["items"] = p.get("items", []) + [{"itemID": GUARDIAN_ANGEL, "displayName": "守护天使", "count": 1,
                                                    "slot": 1, "price": 3200}]
        return data


def log_text():
    try:
        return open(os.path.join(bt.HOME, "kotone.log"), encoding="utf-8", errors="replace").read()
    except FileNotFoundError:
        return ""


def game_state():
    return bt.call("game.state", {"game": "lol"})


def lol_phase():
    playing = (game_state().get("playing") or [])
    return playing[0]["phase"] if playing else None


def champ_select_cards():
    """当前对话里选英雄的推送（Notice 的 push）。"""
    cid_ = bt.state().get("current") or ""
    msgs = bt.conversation(cid_).get("messages", []) if cid_ else []
    return [m["push"] for m in msgs if m.get("role") == "notice" and (m.get("push") or {}).get("trigger") == "champ-select"]


def pushes_of(trigger):
    """当前对话里某一条推送的 Notice（`push`）。"""
    cid_ = bt.state().get("current") or ""
    msgs = bt.conversation(cid_).get("messages", []) if cid_ else []
    return [m["push"] for m in msgs if m.get("role") == "notice" and (m.get("push") or {}).get("trigger") == trigger]


def my_row(push):
    team = ((push.get("card") or {}).get("structuredContent") or {}).get("team") or []
    return next((r for r in team if r.get("me")), {})


def main():
    shutil.rmtree(bt.WORK, ignore_errors=True)
    os.makedirs(bt.HOME)
    lt.REC = Timeline(lt.PROBE, lt.GAMEDATA)
    server, port = lt.serve()
    os.environ.setdefault("KOTONE_AGENT_CONNECTION", __import__("secrets").token_hex(32))  # ADR 059: one CLI connection, trusted in debug isolated instances
    bt.ENV = dict(os.environ, KOTONE_HOME=bt.HOME, WEBVIEW2_USER_DATA_FOLDER=os.path.join(bt.WORK, "webview"),
                  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={bt.PORT}",
                  KOTONE_LOL_LCU=f"{port}:{lt.TOKEN}", KOTONE_LOL_LIVE=f"https://127.0.0.1:{port}")
    bt.ENV.pop("KOTONE_TOOL_SERVICE_DIR", None)
    with open(os.path.join(bt.HOME, "config.json"), "w", encoding="utf-8") as f:
        json.dump({"ui": {"firstRunCompleted": True}, "adminPromptDismissed": True, "toolService": {"enabled": True},
                   "hotkey": {"key": "F24", "mode": "toggle"}, "runtimeToggleHotkey": "", "automationStopHotkey": "",
                   "assistant": {"hotkey": "", "callHotkeyDefaulted": True, "speechVolume": 0,
                                 "wake": {"enabled": False}},
                   "output": {"bubble": {"enabled": False}},
                   # 推送（选英雄卡片）不弹悬浮窗的小窗：玩家可能正在用这台电脑
                   "agent": {"autoCards": {"popup": False},
                             "permissions": {"mode": "allow-all", "rules": lt.DENIED}}}, f)
    app = subprocess.Popen([bt.EXE, "--background"], env=bt.ENV)
    try:
        bt.wait_ui()
        cid = real_deepseek.add_connection(bt.EXE, bt.ENV, model="deepseek-flash")
        bt.call("settings.update", {"patch": {"assistant": {"connectionId": cid}}})
        bt.invoke("agent_new_conversation", {})

        # 玩家的做法：打开内置模板（ADR 045：一行 ask(…) 的程序）；再存一个“对面拿龙就说”。后者故意用旧写法 speak
        # （工具照旧收），保存时转成程序——顺便测转换
        template = bt.call("automation.get", {"id": "builtin-lol-scout-on-loading"})
        action = template["action"]
        check("G0: the template is a program that asks her",
              action.get("kind") == "program" and "ask(" in action.get("source", "") and template.get("asks") is True,
              json.dumps(template, ensure_ascii=False)[:300])
        on = dict(template["on"], enabled=True)
        bt.call("automation.save", {"id": template["id"], "name": template["name"], "description": template["description"],
                                    "action": action, "on": on})
        dragon = bt.call("automation.save", {"name": "对面拿龙就说", "params": [{"name": "dragon_name", "type": "text"}],
                                             "action": {"kind": "speak", "text": "对面拿了{dragon_name}", "delivery": ["danmaku"]},
                                             "on": {"event": ["lol.dragon_kill"], "game": "lol", "match": {"team": "enemy"},
                                                    "enabled": True}})
        source = (dragon.get("action") or {}).get("source", "")
        check("G0: the old speak form was saved as a program that doesn't use the game window",
              dragon["action"].get("kind") == "program" and "danmaku(" in source and "args.dragon_name" in source
              and dragon.get("usesWindow") is False and dragon.get("asks") is False,
              json.dumps(dragon, ensure_ascii=False)[:300])

        menu = bt.wait_until(lambda: lol_phase() == "menu", 30, 1)
        check("G1: the hub shows lol in the lobby (LoL adapter claimed it)", menu, json.dumps(game_state())[:200])
        lt.REC.t0 = time.time()
        pre = bt.wait_until(lambda: lol_phase() == "pre_match", 20, 1)
        check("G1: champion select → pre_match", pre, str(lol_phase()))
        settings = bt.call("settings.get", {})
        active = (settings.get("settings") or settings).get("activeProfileId")
        check("G1: D7 switched the current game profile to lol", active == "lol" or "自动切到 lol" in log_text(), str(active))

        # 选英雄卡片（ADR 043 D7）：选英雄一开始就在聊天里；重随以后同一张原地更新
        first = bt.wait_until(lambda: (champ_select_cards() or [None])[0], 12, 1)
        before = lt.REC.my_champion(False)
        check("G6: champion select → the champ-select card is in the chat",
              first and first["card"]["ui"]["uri"] == "ui://kotone/lol/champ-select"
              and my_row(first).get("champion", {}).get("id") == before,
              json.dumps(first, ensure_ascii=False)[:300] if first else [l for l in log_text().splitlines() if "push:" in l][-3:])
        after = lt.REC.my_champion(True)
        updated = bt.wait_until(lambda: next((p for p in champ_select_cards()
                                              if my_row(p).get("champion", {}).get("id") == after), None), 10, 1)
        cards = champ_select_cards()
        check("G6: the reroll updated the same card in place (one card, same key, updatedAtMs)",
              updated and len(cards) == 1 and updated["key"] == first["key"] and updated.get("updatedAtMs"),
              json.dumps(cards, ensure_ascii=False)[:300])

        loading = bt.wait_until(lambda: lol_phase() == "loading", 20, 1)
        check("G2: InProgress without in-game data → loading", loading, str(lol_phase()))
        ended = bt.wait_until(lambda: next((p for p in champ_select_cards()
                                            if (p.get("card") or {}).get("structuredContent", {}).get("ended")), None), 10, 1)
        check("G6: champion select over → the card is marked over (still one card)",
              ended and len(champ_select_cards()) == 1, json.dumps(champ_select_cards(), ensure_ascii=False)[:300])
        main = bt.state().get("current") or ""

        def asked():
            convs = [c["id"] for c in bt.state().get("conversations", [])]
            for cid_ in convs:
                msgs = bt.conversation(cid_).get("messages", [])
                if any(m["role"] == "user" and m.get("source") == "automation" and "game.phase_changed" in m.get("text", "")
                       for m in msgs) and not bt.state().get("running"):
                    return cid_, msgs
            return None
        got = bt.wait_until(asked, 90, 2)
        check("G2: the template handed her the request (system message)", got, "")
        if got:
            _, msgs = got
            tools = [c["name"] for m in msgs if m["role"] == "assistant" for c in m.get("toolCalls", [])]
            # 游戏里的一轮用 say 开口（ADR 029 §八），正文可能是空的
            spoken = [json.loads(c["arguments"]).get("text", "") for m in msgs if m["role"] == "assistant"
                      for c in m.get("toolCalls", []) if c["name"] == "say"]
            said = " / ".join(spoken) or next((m.get("text", "") for m in reversed(msgs)
                                               if m["role"] == "assistant" and m.get("text")), "")
            check("G2: she used lol.scout and said something", "lol.scout" in tools and said, f"{tools}: {said[:160]}")
            print(f"   she said: {said[:200]}")

        in_match = bt.wait_until(lambda: lol_phase() == "in_match", 30, 1)
        check("G3: in-game data → in_match", in_match, str(lol_phase()))

        def dragon_run():
            # ADR 045：执行记录只有程序；按自动化 id 找这一条，等它结束
            runs = bt.invoke("automation_runs", {}).get("ok", {}).get("runs", [])
            return next((r for r in runs if r["action"].get("kind") == "program"
                         and r["action"].get("automationId") == dragon["id"]
                         and r["status"] not in ("pending", "running")), None)
        run = bt.wait_until(dragon_run, 40, 1)
        # 事件的 dragonName 填进参数 dragon_name（camelCase 字段 = snake_case 参数）；只出弹幕的程序不绑游戏窗口
        a = (run or {}).get("action") or {}
        check("G3: the dragon ran the converted program with dragon_name = 火龙 (finished, no window, event attached)",
              run and run["status"] == "finished" and "火龙" in str((a.get("args") or {}).get("dragon_name", ""))
              and a.get("target") is None and (a.get("event") or {}).get("type") == "lol.dragon_kill",
              json.dumps(run, ensure_ascii=False)[:300] if run else "no run")
        recent = [e["type"] for e in ((game_state().get("playing") or [{}])[0].get("recent") or [])]
        check("G4: game.state lists recent events", "lol.dragon_kill" in recent and "game.phase_changed" in recent, str(recent))

        # 对局中的提醒（ADR 043 B 轮）：对面寒冰到 6 级、对面贾克斯出了复活甲；等级、装备两类事件
        ult = bt.wait_until(lambda: (pushes_of("enemy-ult") or [None])[0], 20, 1)
        check("G7: level 6 → the push 对面寒冰 6 级了 (voice + line) is in the chat",
              ult and "寒冰" in (ult.get("said") or "") and (ult.get("line") or {}).get("cells"),
              json.dumps(ult, ensure_ascii=False)[:300] if ult else [l for l in log_text().splitlines() if "push:" in l][-5:])
        item = bt.wait_until(lambda: (pushes_of("enemy-item") or [None])[0], 20, 1)
        check("G8: Guardian Angel → the push 对面贾克斯出了复活甲 is in the chat",
              item and "复活甲" in (item.get("said") or "") and (item.get("line") or {}).get("cells"),
              json.dumps(item, ensure_ascii=False)[:300] if item else [l for l in log_text().splitlines() if "push:" in l][-5:])
        events = (game_state().get("playing") or [{}])[0].get("recent") or []
        levels = [e for e in events if e.get("type") == "lol.level"]
        items = [e for e in events if e.get("type") == "lol.item"]
        check("G7: lol.level events (enemies reaching 6) are in game.state", levels, json.dumps(events, ensure_ascii=False)[:400])
        check("G8: a lol.item event (Guardian Angel, completed) is in game.state",
              any(GUARDIAN_ANGEL == (e.get("data") or {}).get("itemId") for e in items), json.dumps(items, ensure_ascii=False)[:300])
        print(f"   alerts: {ult and ult.get('said')} / {item and item.get('said')}; {len(levels)} level events, {len(items)} item events")

        ended = bt.wait_until(lambda: "game.match_ended" in log_text(), 40, 1)
        check("G5: EndOfGame → game.match_ended", ended, "")
        # 对局复盘是游戏库自带的自动化，等游戏进程关掉（game-library.stopped），不跟 game.match_ended（ADR 069 第 3 期）
        time.sleep(5)
        recaps = [r for r in bt.call("automation.runs")["runs"]
                  if (r.get("action") or {}).get("automationId") == "game-library.match-recap"]
        check("G5: no match recap from game.match_ended", not recaps, json.dumps(recaps, ensure_ascii=False)[:300])
        lines = [line for line in log_text().splitlines() if "game: lol" in line or "automation" in line and "触发" in line]
        print("   hub log:\n     " + "\n     ".join(lines[:20]))
    finally:
        real_deepseek.delete_connection(bt.EXE, bt.ENV)
        try:
            bt.call("app.quit")
        except Exception as e:  # noqa: BLE001
            print("quit:", e)
        time.sleep(3)
        if app.poll() is None:
            app.terminate()
        bt.sweep_credentials()
        server.shutdown()
        if lt.MISSES:
            print("not served:", dict(lt.MISSES))
    return bt.finish()


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
