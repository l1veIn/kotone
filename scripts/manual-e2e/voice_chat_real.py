"""琴音 speaks to teammates (ADR 020) with the real DeepSeek service.

Isolated Kotone (KOTONE_HOME=target/voicechat-e2e/home, hotkeys off) with the real DeepSeek key (real_deepseek.py,
memory only, deleted afterwards); game voice on, the player's own microphone NOT mixed in (includeMic=false), so only
琴音's voice goes into the virtual cable. The player says (in-game entry) "跟队友说我去拿龙了"; expected: she first
speaks to the teammates with game_voice.say, then answers the player with say — heard on "CABLE Output" (what the game
would hear as the microphone) and on the player's own speakers (WASAPI loopback, needs `soundcard`).

Step 4 period 3b (ADR 068): game voice is a plugin on the plugin bridge (off by default: turned on here in
`plugins.game-voice`, settings `include_mic`); her tool is the foundation entry `game_voice.say` (the plugin's method
`game-voice.say` does the synthesis); the plugin's status is `game-voice.status`; the player-side copy is the plugin's
bundled automation "替你说了一句以后你自己也听一遍" (echo) and the chat record is its bundled automation
"替你说了一句以后留一张卡片" (said): one card, trigger `game-voice.said`, summary “她对队友说了”, lines in
`card.structuredContent.lines`.

What she said to the teammates also leaves a record in the chat — one card “她对队友说了” (game-voice plugin, from its
bundled automation `said`) with that sentence in the conversation, and no note for her. Prints the related log lines.
Runs a copy of target/debug/kotone.exe (target/voicechat-e2e/bin/), so it is not mistaken for the player's `pnpm dev`.
Plays sound on the default speakers: exits when a game is running.
usage: python -X utf8 -I scripts/manual-e2e/voice_chat_real.py
"""
import glob
import json
import os
import shutil
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import real_deepseek  # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
WORK = os.path.join(REPO, "target", "voicechat-e2e")
HOME = os.path.join(WORK, "home")
DEBUG_EXE = os.path.join(REPO, "target", "debug", "kotone.exe")
EXE = os.path.join(WORK, "bin", "kotone.exe")
os.environ.setdefault("KOTONE_AGENT_CONNECTION", __import__("secrets").token_hex(32))  # ADR 059: one CLI connection, trusted in debug isolated instances
ENV = dict(os.environ, KOTONE_HOME=HOME, WEBVIEW2_USER_DATA_FOLDER=os.path.join(WORK, "webview"))
ENV.pop("KOTONE_TOOL_SERVICE_DIR", None)
LISTEN_S = 40
GAMES = ("league of legends", "leagueclient", "riotclient", "dota2", "cs2", "yuanshen", "genshinimpact",
         "valorant", "starrail", "zenlesszonezero")


def running_games():
    out = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, text=True, errors="replace").stdout
    names = {line.split('","')[0].strip('"').lower() for line in out.splitlines() if line}
    return sorted(n for n in names if any(g in n for g in GAMES))


# 真机测试不让琴音按键：会往前台窗口打字、点鼠标的工具一律禁止（2026-11-18 voice_chat_real 里她选了打字，
# 字和回车进了桌面）。
NO_INPUT = {"game_chat.send": "deny", "game.act": "deny", "automation.run": "deny"}


def call(tool, args=None, timeout_ms=30_000):
    return real_deepseek.tools_call(EXE, ENV, tool, args or {}, timeout_ms)


def log_text():
    try:
        with open(os.path.join(HOME, "kotone.log"), encoding="utf-8", errors="replace") as f:
            return f.read()
    except FileNotFoundError:
        return ""


def record_cable(result):
    """Peak per 0.5 s on CABLE Output (the virtual microphone the game would use)."""
    import numpy as np
    import sounddevice as sd
    dev = next(i for i, d in enumerate(sd.query_devices())
               if d["name"].startswith("CABLE Output") and d["max_input_channels"] > 0
               and sd.query_hostapis(d["hostapi"])["name"] == "MME")
    data = sd.rec(int(16000 * LISTEN_S), samplerate=16000, channels=1, device=dev, dtype="float32", blocking=True)
    result["cable"] = [float(np.abs(c).max()) for c in np.array_split(data[:, 0], LISTEN_S * 2)]


def record_speaker(result):
    try:
        import numpy as np
        import soundcard as sc
        mic = sc.get_microphone(sc.default_speaker().name, include_loopback=True)
        data = mic.record(samplerate=16000, numframes=16000 * LISTEN_S)
        result["speaker"] = [float(np.abs(c).max()) for c in np.array_split(data.mean(axis=1), LISTEN_S * 2)]
    except Exception as e:  # noqa: BLE001
        result["speaker_error"] = str(e)


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (f"  ({detail})" if detail else ""))
    return bool(ok)


def main():
    games = running_games()
    if games:
        print("a game is running, not playing sound on the player's speakers:", games)
        return False
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(HOME)
    os.makedirs(os.path.dirname(EXE))
    shutil.copy2(DEBUG_EXE, EXE)
    with open(os.path.join(HOME, "config.json"), "w", encoding="utf-8") as f:
        json.dump({"ui": {"firstRunCompleted": True}, "adminPromptDismissed": True, "toolService": {"enabled": True},
                   "hotkey": {"key": "F24", "mode": "toggle"}, "runtimeToggleHotkey": "", "automationStopHotkey": "",
                   "assistant": {"hotkey": "", "callHotkeyDefaulted": True, "speechVolume": 70, "wake": {"enabled": False}},
                   "agent": {"permissions": {"mode": "allow-all", "rules": NO_INPUT}, "progressSpeech": False},
                   "plugins": {"game-voice": {"enabled": True, "settings": {"include_mic": False}}}}, f)
    app = subprocess.Popen([EXE, "--background"], env=ENV)
    passed = True
    try:
        time.sleep(8)
        cid = real_deepseek.add_connection(EXE, ENV)
        call("settings.update", {"patch": {"assistant": {"connectionId": cid}}})
        deadline = time.time() + 20
        status = {}
        while time.time() < deadline:
            try:
                status = call("game-voice.status")
            except RuntimeError as e:  # the plugin may still be starting
                status = {"error": str(e)}
            if status.get("running"):
                break
            time.sleep(0.5)
        passed &= check("game voice is routing into the virtual cable", status.get("running"),
                        json.dumps(status, ensure_ascii=False)[:300])
        result = {}
        threads = [threading.Thread(target=record_cable, args=(result,)), threading.Thread(target=record_speaker, args=(result,))]
        for t in threads:
            t.start()
        time.sleep(0.5)
        t0 = time.time()
        call("assistant.submit", {"text": "跟队友说我去拿龙了"})
        for t in threads:
            t.join()
        conv = max(glob.glob(os.path.join(HOME, "agent", "conversations", "*.json")), key=os.path.getmtime)
        messages = json.load(open(conv, encoding="utf-8"))["messages"]
        calls = [(c["name"], c["arguments"]) for m in messages if m["role"] == "assistant" for c in m.get("toolCalls", [])]
        print("tool calls:", calls)
        names = [n for n, _ in calls]
        ack = "say" in names and "game_voice.say" in names and names.index("game_voice.say") < names.index("say")
        passed &= check("she spoke to teammates (game_voice.say), then told the player (say)", ack)
        # 游戏语音自带的自动化“替你说了一句以后留一张卡片”：聊天里一张“她对队友说了”，里面是她说的那句；不给她留说明（她自己说的）
        said_text = next((json.loads(a).get("text", "") for n, a in calls if n == "game_voice.say"), "")
        deadline = time.time() + 15
        cards = []
        while time.time() < deadline:
            messages = [m for path in glob.glob(os.path.join(HOME, "agent", "conversations", "*.json"))
                        for m in json.load(open(path, encoding="utf-8")).get("messages", [])]
            cards = [m["push"] for m in messages if m.get("role") == "notice" and (m.get("push") or {}).get("plugin") == "game-voice"]
            if cards:
                break
            time.sleep(1)
        lines = [line.get("text") for c in cards for line in ((c.get("card") or {}).get("structuredContent") or {}).get("lines", [])]
        passed &= check("one 她对队友说了 card in the chat with that sentence",
                        len(cards) == 1 and cards[0].get("trigger") == "game-voice.said"
                        and cards[0].get("summary") == "她对队友说了"
                        and ((cards[0].get("card") or {}).get("ui") or {}).get("uri") == "ui://game-voice/cards/said"
                        and said_text and said_text in lines, f"{len(cards)} card(s), lines {lines}")
        notes = [m for m in messages if m.get("role") == "user" and m.get("source") == "auto-card"]
        passed &= check("no note for her about it", not notes, f"{len(notes)} note(s)")
        cable = result.get("cable", [])
        loud = [i / 2 for i, p in enumerate(cable) if p > 0.05]
        passed &= check("the teammates' side (CABLE Output) carried her voice", loud,
                        f"peak {max(cable or [0]):.2f}, loud from {loud[:1]} s to {loud[-1:]} s")
        speaker = result.get("speaker")
        if speaker is None:
            print("SKIP player's speakers:", result.get("speaker_error"))
        else:
            passed &= check("the player heard it too (default speaker)", max(speaker) > 0.05, f"peak {max(speaker):.2f}")
        log = log_text()
        for line in log.splitlines():
            if any(k in line for k in ("游戏语音", "game-voice", "voice-timing", "voice reply:")):
                print("  log:", line.strip()[:200])
        print(f"took {time.time() - t0:.1f} s")
    finally:
        real_deepseek.delete_connection(EXE, ENV)
        try:
            call("app.quit")
        except Exception as e:  # noqa: BLE001
            print("quit:", e)
        time.sleep(3)
        if app.poll() is None:
            app.terminate()
    print("done:", "ALL PASS" if passed else "SOME FAILED")
    return passed


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
