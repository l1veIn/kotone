"""Match recap against the real DeepSeek service: a game process exits → recap in the chat + the game's memory.

Since ADR 069 phase 3 the recap is the game library's bundled automation `game-library.match-recap` ("游戏关了就整理这一局"):
on `game-library.stopped` it checks the match length (param `min_minutes`) and whether anything happened in the match
(`companion.activity`), then asks her once (`ask`) to read `memory.match_log` and update the game's memory.

Isolated Kotone (KOTONE_HOME=target/recap-e2e/home, hotkeys off, speech volume 0) with the real DeepSeek key
(real_deepseek.py, memory only, deleted afterwards). The "game" is a copy of Windows' PING.EXE renamed
kotone-fake-game.exe and run as `-n 600 127.0.0.1` (a unique process name, so none of the player's own programs is watched
or touched), added to the game library as "测试游戏" (id test-game) through the library's own data file in the isolated home
(`plugins/game-library/data/games.json`). `config.set` lowers the recap's `min_minutes` to 1. While the game runs, three
things are said to 琴音 (assistant.submit); after more than a minute the process is killed and the script waits for the
recap run and her reply.
usage: python -X utf8 -I scripts/manual-e2e/recap_real.py
"""
import glob
import json
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import real_deepseek  # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
WORK = os.path.join(REPO, "target", "recap-e2e")
HOME = os.path.join(WORK, "home")
EXE = os.path.join(REPO, "target", "debug", "kotone.exe")
FAKE = os.path.join(WORK, "kotone-fake-game.exe")
os.environ.setdefault("KOTONE_AGENT_CONNECTION", __import__("secrets").token_hex(32))  # ADR 059: one CLI connection, trusted in debug isolated instances
ENV = dict(os.environ, KOTONE_HOME=HOME, WEBVIEW2_USER_DATA_FOLDER=os.path.join(WORK, "webview"))
ENV.pop("KOTONE_TOOL_SERVICE_DIR", None)
GAME = "test-game"
RECAP = "game-library.match-recap"
# 游戏库的数据目录（插件数据目录）：玩家自己加的游戏在这里的 games.json；不搬旧的游戏配置（隔离目录里本来也没有）
LIBRARY_GAMES = os.path.join(HOME, "plugins", "game-library", "data", "games.json")
SAID = [
    "我在玩测试游戏，记住：这个游戏里按 F 是开地图，按 Tab 看比分。",
    "这把我玩的是法师，提醒我 30 秒后补血。",
    "这游戏的 Boss 叫“石像鬼”，打它要先拆两边的柱子，记一下。",
]


# 真机测试不让琴音按键：会往前台窗口打字、点鼠标的工具一律禁止（2026-11-18 voice_chat_real 里她选了打字，
# 字和回车进了桌面）。
NO_INPUT = {"game_chat.send": "deny", "game.act": "deny", "automation.run": "deny"}


def call(tool, args=None, timeout_ms=30_000):
    return real_deepseek.tools_call(EXE, ENV, tool, args or {}, timeout_ms)


def wait(check, seconds, what):
    deadline = time.time() + seconds
    while time.time() < deadline:
        value = check()
        if value:
            return value
        time.sleep(1)
    raise AssertionError(f"timed out waiting for {what}")


def recap_runs():
    return [r for r in call("automation.runs")["runs"] if r.get("action", {}).get("automationId") == RECAP]


def recap_replies():
    """她在聊天里的复盘：交给她的那句（复盘程序 ask 的，带游戏事件）以后她的回答（只调工具的那几步也在里面）。"""
    replies = []
    for path in glob.glob(os.path.join(HOME, "agent", "conversations", "*.json")):
        conv = json.load(open(path, encoding="utf-8"))
        messages = conv.get("messages", [])
        asked = [i for i, m in enumerate(messages)
                 if m.get("role") == "user" and "这一局刚打完" in json.dumps(m, ensure_ascii=False)]
        if asked:
            replies += [m for m in messages[asked[-1] + 1:] if m.get("role") == "assistant"]
    return replies


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(HOME)
    shutil.copy(r"C:\Windows\System32\PING.EXE", FAKE)
    os.makedirs(os.path.dirname(LIBRARY_GAMES))
    with open(LIBRARY_GAMES, "w", encoding="utf-8") as f:
        json.dump({"importedProfiles": True, "importedChat": True, "games": [{
            "id": GAME, "name": "测试游戏", "processNames": ["kotone-fake-game.exe"], "launchPath": "",
            "needsElevatedInput": False, "exclusiveFullscreen": False}]}, f, ensure_ascii=False)
    with open(os.path.join(HOME, "config.json"), "w", encoding="utf-8") as f:
        json.dump({"ui": {"firstRunCompleted": True}, "adminPromptDismissed": True, "toolService": {"enabled": True},
                   "hotkey": {"key": "F24", "mode": "toggle"}, "runtimeToggleHotkey": "", "automationStopHotkey": "",
                   "assistant": {"hotkey": "", "callHotkeyDefaulted": True, "speechVolume": 0, "wake": {"enabled": False}},
                   "agent": {"permissions": {"mode": "allow-all", "rules": NO_INPUT}, "progressSpeech": False}}, f)
    app = subprocess.Popen([EXE, "--background"], env=ENV)
    game = None
    try:
        time.sleep(8)
        cid = real_deepseek.add_connection(EXE, ENV)
        call("settings.update", {"patch": {"assistant": {"connectionId": cid}}})
        # 短一点的局也整理：复盘自带的参数 min_minutes（默认 3）改成 1，和「自动化」页同一条路
        changed = call("config.set", {"changes": [{"key": f"automation.{RECAP}.min_minutes", "value": 1}],
                                      "reason": "真机测试：一分钟的局也整理"})
        print("config.set:", changed.get("summary"))
        game = subprocess.Popen([FAKE, "-n", "600", "127.0.0.1"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                creationflags=subprocess.CREATE_NO_WINDOW)
        started = time.time()
        time.sleep(6)
        convs = os.path.join(HOME, "agent", "conversations")
        for text in SAID:
            call("assistant.submit", {"text": text})
            # 等这一轮答完（对话文件里出现新的回答）
            before = sum(1 for _ in glob.glob(os.path.join(convs, "*.json")))
            time.sleep(12)
            print("said:", text, "| conversations:", before)
        # 一局要过 min_minutes（1 分钟）；游戏库每 2 秒看一次进程，多等一会儿
        wait(lambda: time.time() - started > 75, 120, "the match to last more than a minute")
        game.kill()
        game = None
        killed = time.time()
        print("game process killed; waiting for the recap …")
        run = wait(lambda: next((r for r in recap_runs() if r.get("status") in ("finished", "failed", "cancelled")), None),
                   60, "the recap run")
        print("recap run:", run.get("status"), run.get("message") or "")
        # ask() 交给她以后她另外回到对话里：等她在聊天里写复盘、再等她改这个游戏的记忆（局里她可能已经记过，看改动时间）
        wait(lambda: any(m.get("text") for m in recap_replies()), 240, "her recap in the chat")
        memory_path = os.path.join(HOME, "agent", "workspace", "memory", "games", f"{GAME}.md")
        try:
            wait(lambda: os.path.exists(memory_path) and os.path.getmtime(memory_path) > killed, 90,
                 "her update of the game's memory")
        except AssertionError as e:
            print("memory:", e)
        memory = open(memory_path, encoding="utf-8").read() if os.path.exists(memory_path) else ""
        print("\n== game memory ==\n" + memory)
        replies = recap_replies()
        print("== recap in the chat ==")
        for m in replies:
            if m.get("text"):
                print(m["text"][:1200])
        ok = (run.get("status") == "finished" and bool(replies) and "F" in memory
              and ("石像鬼" in memory or "柱子" in memory))
        print("\nusage today:", json.dumps(call("usage.summary")["byKind"], ensure_ascii=False)[:600])
        print("done:", "PASS" if ok else "CHECK BY HAND")
    finally:
        if game:
            game.kill()
        real_deepseek.delete_connection(EXE, ENV)
        try:
            call("app.quit")
        except Exception as e:  # noqa: BLE001
            print("quit:", e)
        time.sleep(3)
        if app.poll() is None:
            app.terminate()


if __name__ == "__main__":
    main()
