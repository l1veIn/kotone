"""Real-model check of the interpreter (同传) end to end on an isolated Kotone, with the real DeepSeek key (ADR 071 acceptance 1).

Step 4 6c (ADR 071 phase 3): the interpreter's push and `interpreter.show` are gone. The interpreter's home page (an MCP
App) runs its bundled automation 开始听队友 (`kotone.automation.run {automation: "listen"}`, recorded as the player); the
automation asks her “帮我跑同传：……” (second tier); the real DeepSeek 琴音 must hand it to a background task marked
player-started (`agent.start playerStarted = true`), which follows the interpreter skill: `interpreter.speaker.start` on
kotone-speaker.exe (a renamed powershell.exe playing an English SAPI sentence twice, volume 40), `interpreter.speaker.read`,
translates, and shows each line with the foundation's `card {key: "interpreter.match", append: {text, detail}}`.

Checks:
- the page's “开始” (`kotone.automation.run`) is scheduled; she hands it to a background task;
- the background listens with the interpreter's tools (log: `listen: plugin interpreter … listens to kotone-speaker.exe`);
- the main conversation gets ONE card from her whose key contains `interpreter.match`, with Chinese lines and the English
  heard; the push's line (what the floating window shows as its one line, the card's `summary`) is set; no note for her;
- “停下” (the stop hotkey's path, `debug_stop_everything`: no real key is pressed) leaves the player-started background
  task running and the home page (`interpreter.home`, the same `sessions` as `interpreter.status`) still shows one session;
- the page's “停止” (`interpreter.stop`) stops the listening; the background task ends by itself after its next read.

Isolated: KOTONE_HOME=target/interp-e2e/home (shared with interpreter_e2e.py; SenseVoice is already there), its own
WebView2 data; the key stays in memory (real_deepseek.py) and the test connection is deleted afterwards. NO keyboard or
mouse input; typing tools denied. Plays sound on the default speakers: stops when a game is in front.
Needs target/debug/kotone.exe (a debug build: `debug_stop_everything` only exists there).
usage: python -X utf8 -I scripts/manual-e2e/interpreter_push_real.py
"""
import json
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import interpreter_e2e as base  # noqa: E402
import real_deepseek  # noqa: E402

NO_INPUT = {"game_chat.send": "deny", "game.act": "deny", "automation.run": "deny"}


def page(tool, arguments=None):
    """The interpreter's home page calls a tool (the click is recorded first, ADR 061 phase 3)."""
    base.invoke("plugin_page_clicked", {"plugin": "interpreter"})
    r = base.invoke("plugin_call", {"plugin": "interpreter", "tool": tool, "arguments": arguments or {}})
    return r.get("ok"), r.get("err") or r.get("error")


def sessions():
    """What the home page shows as listening (`interpreter.home`'s `sessions`: the same list as `interpreter.status`); None
    when the page could not read it (so “nothing is listening” never passes on an error)."""
    r = base.invoke("plugin_call", {"plugin": "interpreter", "tool": "interpreter.home", "arguments": {}})
    content = (r.get("ok") or {}).get("structuredContent")
    return content.get("sessions") if isinstance(content, dict) else None


def main():
    base.guard()
    shutil.rmtree(os.path.join(base.HOME, "agent"), ignore_errors=True)
    shutil.rmtree(os.path.join(base.WORK, "webview"), ignore_errors=True)
    os.makedirs(base.HOME, exist_ok=True)
    with open(os.path.join(base.HOME, "config.json"), "w", encoding="utf-8") as f:
        json.dump({"toolService": {"enabled": True}, "ui": {"firstRunCompleted": True}, "adminPromptDismissed": True,
                   "hotkey": {"key": "F24", "mode": "toggle"}, "runtimeToggleHotkey": "", "automationStopHotkey": "",
                   "assistant": {"hotkey": "", "callHotkeyDefaulted": True, "speechVolume": 0, "wake": {"enabled": False}},
                   "agent": {"permissions": {"mode": "allow-all", "rules": NO_INPUT}, "progressSpeech": False}}, f)
    app = subprocess.Popen([base.EXE, "--background"], env=base.ENV)
    player = None
    try:
        base.wait_until(lambda: "ok" in base.invoke("agent_state", {}), 90, "the settings page")
        cid = real_deepseek.add_connection(base.EXE, base.ENV)
        base.call("settings.update", {"patch": {"assistant": {"connectionId": cid}}})
        # 首页上设听哪个程序、译成什么（和插件设置页同一份）
        saved, err = page("interpreter.home.save", {"app": base.SPEAKER, "target": "中文"})
        base.check("home page: saved the program and the target", saved, err or "")
        speech = os.path.join(base.WORK, "speech.wav")
        base.make_speech(speech)

        t0 = time.time()
        main_id = (base.invoke("agent_state", {}).get("ok") or {}).get("current")
        ran, err = page("kotone.automation.run", {"automation": "listen"})
        base.check("home page: “开始” ran the bundled automation 开始听队友 (as the player)", ran,
                   json.dumps(ran or err, ensure_ascii=False)[:200])

        def conversation():
            return base.wait_until(lambda: (base.invoke("agent_state", {}).get("ok") or {}).get("current"), 30)
        main_id = conversation() or main_id

        def task():
            conv = base.invoke("agent_conversation", {"id": main_id}).get("ok") or {}
            return next((a for a in conv.get("subagents", []) if a.get("name") == "interpreter"), None) \
                or next(iter(conv.get("subagents", [])), None)
        t = base.wait_until(task, 120, "the background task")
        base.check("she handed it to a background task", t,
                   f"{(t or {}).get('name')} / {(t or {}).get('label')} after {time.time() - t0:.1f} s")
        base.check(f"the background listens with the interpreter's tools ({base.SPEAKER})",
                   base.wait_until(lambda: "listen: plugin interpreter" in base.log_text()
                                   and f"listens to {base.SPEAKER}" in base.log_text(), 90))
        player = base.start_speaker(speech, 2)

        def shown():
            msgs = (base.invoke("agent_subagent_messages", {"conversationId": main_id, "name": t["name"]}).get("ok")
                    or {}).get("messages", [])
            return [c for m in msgs if m["role"] == "assistant" for c in m.get("toolCalls", [])
                    if c["name"] in ("card", "danmaku", "interpreter.speaker.read", "hearing.listen_app")]
        calls = base.wait_until(lambda: [c for c in (shown() or []) if c["name"] == "card"], 120) or shown() or []
        names = [c["name"] for c in calls]
        base.check("the background used card for the translation", "card" in names, str(names))
        base.check("the background did not use hearing.listen_app", "hearing.listen_app" not in names, str(names))
        if calls:
            print("INFO first call:", calls[0]["name"], calls[0]["arguments"][:200])

        def cards():
            conv = base.invoke("agent_conversation", {"id": main_id}).get("ok") or {}
            pushes = [m.get("push") for m in conv.get("messages", []) if m.get("role") == "notice" and m.get("push")]
            return [p for p in pushes if p.get("plugin") == "companion" and "interpreter.match" in (p.get("key") or "")]
        found = base.wait_until(cards, 30) or []
        data = ((found[0].get("card") or {}).get("structuredContent") or {}) if found else {}
        lines = data.get("lines") or []
        base.check("one card in the main conversation, its key contains interpreter.match", len(found) == 1,
                   f"{len(found)} card(s), key {(found[0].get('key') if found else None)}, {len(lines)} line(s)")
        has_cjk = lambda s: any("一" <= ch <= "鿿" for ch in s)  # noqa: E731
        base.check("its lines are Chinese translations with the English heard",
                   lines and all(has_cjk(line.get("text", "")) for line in lines) and any(line.get("detail") for line in lines),
                   json.dumps(lines, ensure_ascii=False)[:300])
        cell = (((found[0].get("line") or {}).get("cells") or [{}])[0].get("text", "")) if found else ""
        base.check("the floating window has a line (the push's line, from the card's summary)", bool(cell.strip()), cell)
        conv = base.invoke("agent_conversation", {"id": main_id}).get("ok") or {}
        notes = [m for m in conv.get("messages", []) if m.get("role") == "user" and m.get("source") == "auto-card"]
        base.check("no note for her", not notes, f"{len(notes)} note(s)")

        # 停下（停止热键、托盘「停下」、说“停下”同一条路；不按真实热键）：同传是玩家开的，不停
        r = base.invoke("debug_stop_everything", {})
        base.check("“停下” ran (the stop hotkey's path)", "ok" in r, json.dumps(r, ensure_ascii=False)[:160])
        time.sleep(3)
        base.check("after “停下” the player-started background task is still there",
                   (task() or {}).get("status") == "running", (task() or {}).get("status"))
        listening = sessions()
        base.check("after “停下” the home page still shows one session", listening is not None and len(listening) == 1,
                   json.dumps(listening, ensure_ascii=False)[:200])

        # 首页的“停止”：停的是这个插件开的几路；后台那件事下一次读到“停了”就收尾
        stopped, err = page("interpreter.stop")
        base.check("home page: “停止” (interpreter.stop) answered", stopped, err or "")
        base.check("nothing is listening any more", base.wait_until(lambda: sessions() == [], 30), json.dumps(sessions())[:160])
        base.check("the background task ended after its next read",
                   base.wait_until(lambda: (task() or {}).get("status") != "running", 90), (task() or {}).get("status"))
        print(f"INFO took {time.time() - t0:.1f} s")
    finally:
        if player:
            try:
                player.wait(timeout=60)
            except Exception:  # noqa: BLE001
                player.kill()
        try:
            real_deepseek.delete_connection(base.EXE, base.ENV)
        except Exception as e:  # noqa: BLE001
            print("delete connection:", e)
        try:
            base.call("app.quit")
        except Exception as e:  # noqa: BLE001
            print("quit:", e)
        time.sleep(3)
        if app.poll() is None:
            app.terminate()
    failed = [name for name, ok in base.RESULTS if not ok]
    print(f"\n{len(base.RESULTS) - len(failed)}/{len(base.RESULTS)} passed" + (f"; failed: {failed}" if failed else ""))
    return not failed


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
