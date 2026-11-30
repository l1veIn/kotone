"""Real-machine check for the general hotkey mechanism (ADR 040; ADR 056: hotkeys stay registered, keys that need
“听” wait for it). Rewritten 2026-11-30 after voice input was deleted (ADR 056 phase 2): the same mechanism, now on
the call key (呼叫键 kotone.call) and the stop hotkey (停下热键 kotone.stop), keys F19-F22.

========================================================================================================================
SAFETY — without `--no-keys` this script PRESSES KEYS. Read before running.
  * `--no-keys`: no keyboard / mouse input at all and no test window; every check that needs a key press is a SKIP
    line. Everything else (registration, Esc refusal, changing a key, conflicts, “听” not ready) still runs.
  * With keys: F19-F22 only (no keyboard has them; F23 is the console-channel trigger, F24 the hook probe), each only
    while the test window (target_window.ps1 -Chat, title KotoneScriptTarget) is in front. Esc combinations are never
    pressed (Ctrl+Esc opens Start, Alt+Esc switches windows, Ctrl+Shift+Esc opens Task Manager) — they are only
    checked through the registration status. Nothing is typed into any window. It prints:
        会按 F21、F22，测试期间别碰键盘鼠标（约 1 分钟）
    Refuses to start if a game process (voice_turn_real.GAMES, Steam included) is running or the foreground is not a
    terminal / the test window (SAFE_FOREGROUND below). Before every key press the test window is brought to front
    (fg.ps1) and checked; while waiting for Kotone the foreground is watched: anything else in front →
    `hearing.unload` and the script exits. Clean-up releases held F-keys only when no game is in front.
  * Isolated: KOTONE_HOME, the WebView2 profile and the test window live under target/hotkeys-real/; the exe is a
    copy of target/debug/kotone.exe in target/hotkeys-real/bin/ (`--background`: the settings window stays hidden,
    nothing takes the foreground). ~/.kotone is not read; at the end the script checks that ~/.kotone/config.json did
    not change. No microphone: speech recognition is the built-in `mock-stream` engine (local, no model files, fixed
    text) recording VB-CABLE's “CABLE Output” (silence). No AI key, no credentials. Her input tools
    (game_chat.send, game.act, automation.run) are denied.
  * Clean-up (always): hearing.unload, app.quit, close the test window.
========================================================================================================================

How keys reach Kotone: the default hotkey backend is the low-level hook, which ignores injected input by design. The
isolated config sets `hotkeyBackend: "register"` (RegisterHotKey through tauri-plugin-global-shortcut), which does
react to SendInput, so `SendInput(F22)` is the player pressing the call key. RegisterHotKey swallows the key and can't
let it through, so on this backend a key that needs “听” is registered only while “听” is ready (ADR 056; the low-level
hook keeps it registered and lets it through instead). The stop hotkey doesn't need “听” and is registered on the
low-level hook even here (app-level hotkeys prefer it), so it is never pressed — only its status is checked.
A key that Kotone took never reaches the test window (no `DOWN F22` line in its log); a key Kotone let through does.

The hotkey table (`hotkeys.bindings`, ADR 040 D8) is written into the isolated config before start:
  呼叫键 kotone.call = F22 (说一句就走), 停下热键 kotone.stop = F20,
  启动 / 停止本地语音识别 kotone.speech-toggle = Shift+Escape (as an older version could have saved it).

Checks (PASS / FAIL / SKIP lines, total at the end):
  1. registration: before “听” is ready (mock-stream not loaded) the call key is not registered (RegisterHotKey can't
     let it through) and the stop hotkey is (it doesn't need “听”); after `hearing.load` the call key is registered
     at F22 without anything else; the Esc combination is NOT registered and its status says why (“Esc 留给停下她和
     取消收音”), the row stays in the table (shown red on the page);
  2. a key changed in the table takes effect at once: `set_hotkey` (what 「设置 → 热键」 calls) moves the call key to
     F21 — saved although the Esc row is already in the table, registered right away, written to the table and the
     old `assistant.hotkey` mirror; [keys] F22 now goes to the test window and starts nothing; F21 fires the call key
     (“named hotkey fired: assistant”) and never reaches the test window;
  3. conflicts are not saved, through all three ways: `hotkeys.conflicts` reports F21 as the call key's; 停下热键 →
     F21 is refused through the table (`set_hotkey`), the old field (`settings.update automationStopHotkey`) and a
     whole-table replacement (`settings.update hotkeys.bindings`); 停下热键 → Ctrl+Escape is refused with the Esc
     reason; the config file still has F20 for it and it is still registered at F20;
  4. “听” not ready (`hearing.unload`): the call key is no longer registered, the stop hotkey still is; [keys] F21 now
     reaches the test window and starts nothing (let through to the game, not swallowed); `hearing.load` again → the
     call key is registered at F21 again. The hint itself (bubble) needs a REAL press on the low-level hook — it
     ignores injected keys — so it is a SKIP line and part of the checklist printed at the end;
  5. isolation: ~/.kotone/config.json unchanged.
Not covered (needs a person at the keyboard, see the checklist printed at the end): the low-level hook backend (the
default) — hold / release, a combination released modifier-first, the hint when “听” isn't ready, modifier-mismatch
diagnostics, mouse side buttons, the WebView in front; the five call modes (call_mode_real.py presses the chat page's
call button instead).

Prerequisites: target/debug/kotone.exe with the web UI embedded (README 准备: `pnpm build:web`, then
`cargo build -p kotone-tauri --features tauri/custom-protocol`), copied to target/hotkeys-real/bin/ on start; VB-CABLE
(“CABLE Output”); node + @playwright/test in apps/desktop. If the repo folder carries the Low integrity label, pass
`--exe` with a copy outside the repo (README 准备 step 2), otherwise Windows drops the injected keys.
usage: python -X utf8 -I scripts/manual-e2e/hotkeys_real.py [--exe path\\to\\kotone.exe] [--no-keys]
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import json
import os
import re
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from voice_turn_real import GAMES, foreground_process  # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
WORK = os.path.join(REPO, "target", "hotkeys-real")
HOME = os.path.join(WORK, "home")
WINDOW_DIR = os.path.join(WORK, "window")
BIN = os.path.join(WORK, "bin", "kotone.exe")  # a copy, so a running test instance is never taken for `pnpm dev`
DEBUG_EXE = os.path.join(REPO, "target", "debug", "kotone.exe")
DEVTOOLS = 9344
PLAYER_CONFIG = os.path.join(os.path.expanduser("~"), ".kotone", "config.json")  # never read, only its mtime
CABLE_OUTPUT = "CABLE Output (VB-Audio Virtual Cable)"
TEST_TITLE = "KotoneScriptTarget"
BANNER = "会按 F21、F22，测试期间别碰键盘鼠标（约 1 分钟）"
SAFE_FOREGROUND = {"powershell.exe", "pwsh.exe", "windowsterminal.exe", "openconsole.exe", "conhost.exe", "cmd.exe",
                   "warp.exe", "code.exe", "claude.exe", "wezterm-gui.exe", "alacritty.exe", "mintty.exe"}
RULES = {"game_chat.send": "deny", "game.act": "deny", "automation.run": "deny"}

VK = {"F19": 0x82, "F20": 0x83, "F21": 0x84, "F22": 0x85}
CALL, CALL_NEW, STOP = "F22", "F21", "F20"
ESC_COMBO = "Shift+Escape"  # never pressed
ESC_REASON = "Esc 留给停下她和取消收音"
CONFLICT_WORDS = "已经是"  # “「F21」已经是「…」的热键：先在「设置 → 热键」把它换掉，或者换一个键。”
CMD_CALL = "kotone.call"
CMD_STOP = "kotone.stop"
CMD_TOGGLE = "kotone.speech-toggle"
# `hotkeys.status` `named[].id` keeps the phase-1 ids (ADR 040 implementation record, revision 4)
STATUS_ID = {CMD_CALL: "assistant", CMD_STOP: "automation-stop", CMD_TOGGLE: "runtime-toggle"}
TABLE = [
    {"key": CALL, "command": CMD_CALL},
    {"key": STOP, "command": CMD_STOP},
    {"key": ESC_COMBO, "command": CMD_TOGGLE},
]
CHECKLIST = """
Needs a real press (the low-level hook ignores injected keys) — default backend, Kotone's own config:
  a. 呼叫键 = Mouse4 / a combination (e.g. Ctrl+Space), 按住说话: hold → listening, release → handed to her; with a
     combination let go of Ctrl FIRST, keep Space down a second: still listening until Space is released; no space
     typed into the game / chat; nothing else fires.
  b. Local recognition not loaded: press 呼叫键 → the bubble says it isn't ready, and the key still reaches the game
     (the letter is typed / the game reacts).
  c. Press a hotkey with an extra modifier (Shift+F-key, Ctrl+F-key): it goes to the game; the process log
     (diagnostics) has a `hotkey_fired` line with NamedKeyMissed.
  d. Change 呼叫键 in 「设置 → 热键」: the new key works at once, the old one goes to the game.
  e. A row set to an Esc combination is red with the reason; Esc while she listens still cancels it.
  f. Kotone's settings window in front (WebView focused): 呼叫键 and 停下热键 still work.
  g. 停下热键 in a game: stops her and every automation; music / 同传 keep going.
"""

EXE = BIN
ENV = {}
KEYS = True
RESULTS = []  # (name, "PASS" | "FAIL" | "SKIP")
HELD = set()

user32 = ctypes.WinDLL("user32", use_last_error=True)


# ---------- results ----------

def check(name, ok, detail=""):
    RESULTS.append((name, "PASS" if ok else "FAIL"))
    print(("PASS " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""), flush=True)
    return bool(ok)


def skip(name, reason):
    RESULTS.append((name, "SKIP"))
    print(f"SKIP {name} — {reason}", flush=True)


NO_KEYS = "--no-keys: no key presses"


# ---------- safety ----------

def running_games():
    out = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, text=True, errors="replace").stdout
    names = {line.split('","')[0].strip('"').lower() for line in out.splitlines() if line}
    return sorted(n for n in names if any(g in n for g in GAMES))


def foreground():
    """(exe path, window title) of the foreground window."""
    path = foreground_process()
    title = ctypes.create_unicode_buffer(256)
    user32.GetWindowTextW(user32.GetForegroundWindow(), title, 256)
    return path, title.value


def in_front():
    return foreground()[1] == TEST_TITLE


def game_in_front():
    path, _ = foreground()
    name = os.path.basename(path).lower()
    return "riot games" in path.lower() or any(g in name for g in GAMES)


def guard(where):
    games = running_games()
    if games:
        raise SystemExit(f"STOP ({where}): a game is running ({', '.join(games)}) - not sending any input.")
    path, title = foreground()
    name = os.path.basename(path)
    if game_in_front() or (title != TEST_TITLE and name.lower() not in SAFE_FOREGROUND):
        raise SystemExit(f"STOP ({where}): '{title}' ({name or 'unknown process'}) is in front - only a terminal "
                         "or the test window may be.")


def focus(where):
    """Bring the test window to front (only from a terminal / the test window) and make sure it is there."""
    guard(where)
    if not in_front():
        out = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                              os.path.join(HERE, "fg.ps1"), "-Title", TEST_TITLE], capture_output=True, text=True)
        time.sleep(0.4)
        if "True" not in out.stdout:
            raise SystemExit(f"STOP ({where}): could not bring the test window to front: {out.stdout.strip()} "
                             f"{out.stderr.strip()[:200]} - not pressing keys.")
    if not in_front():
        raise SystemExit(f"STOP ({where}): the test window is not in front ({foreground()}) - not pressing keys.")


def emergency_stop(why):
    """Something else came to front: unload “听” (the call key stops listening) before anything else happens."""
    call_raw("hearing.unload", timeout_ms=5000)
    raise SystemExit(f"STOP: {why} - unloaded Kotone's speech recognition.")


def watch_foreground():
    if KEYS and not in_front():
        emergency_stop(f"the test window lost the foreground to {foreground()}")


def pause(seconds):
    """Wait while watching the foreground."""
    deadline = time.time() + seconds
    while time.time() < deadline:
        watch_foreground()
        time.sleep(0.1)


# ---------- keys ----------

class KEYBDINPUT(ctypes.Structure):
    _fields_ = [("wVk", wt.WORD), ("wScan", wt.WORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD),
                ("dwExtraInfo", ctypes.c_size_t)]


class INPUT(ctypes.Structure):
    class _U(ctypes.Union):
        _fields_ = [("ki", KEYBDINPUT), ("pad", ctypes.c_byte * 32)]
    _anonymous_ = ("u",)
    _fields_ = [("type", wt.DWORD), ("u", _U)]


def send_key(vk, up):
    if not KEYS:
        raise RuntimeError("--no-keys: refusing to send a key")
    i = INPUT(type=1)
    i.ki = KEYBDINPUT(vk, user32.MapVirtualKeyW(vk, 0), 2 if up else 0, 0, 0)
    sent = user32.SendInput(1, ctypes.byref(i), ctypes.sizeof(INPUT))
    (HELD.discard if up else HELD.add)(vk)
    if sent != 1:
        raise RuntimeError(f"SendInput failed ({ctypes.get_last_error()})")


def key_down(key):
    """Press one of F19-F22, only with the test window in front."""
    if not in_front():
        emergency_stop(f"the test window is not in front before pressing {key}")
    send_key(VK[key], False)


def key_up(key):
    send_key(VK[key], True)


def tap(key):
    key_down(key)
    time.sleep(0.05)
    key_up(key)


def release_held():
    """Clean-up: never leave an F-key held down; skipped when a game is in front."""
    for vk in list(HELD):
        if game_in_front():
            print(f"WARN not releasing VK {vk:#x}: a game is in front")
            continue
        send_key(vk, True)


# ---------- Kotone: tool service (`kotone.exe tools call`, arguments on stdin) and DevTools port ----------

def call_raw(tool, args=None, timeout_ms=30_000):
    if not ENV:
        return {"ok": False, "error": {"code": "NOT_STARTED"}}
    out = subprocess.run([EXE, "tools", "call", tool, "--args-file", "-", "--timeout-ms", str(timeout_ms)],
                         input=json.dumps(args if args is not None else {}, ensure_ascii=False),
                         capture_output=True, text=True, encoding="utf-8", env=ENV)
    try:
        return json.loads(out.stdout)
    except json.JSONDecodeError:
        return {"ok": False, "error": {"code": "NO_JSON", "message": (out.stdout + out.stderr)[-400:]}}


def call(tool, args=None, timeout_ms=30_000):
    envelope = call_raw(tool, args, timeout_ms)
    if not envelope.get("ok"):
        raise RuntimeError(f"{tool}: {json.dumps(envelope.get('error'), ensure_ascii=False)[:400]}")
    return envelope["result"]


def error_text(envelope):
    return json.dumps(envelope.get("error"), ensure_ascii=False)


PAGE_EVAL = r"""
import { chromium } from "@playwright/test";
const browser = await chromium.connectOverCDP("http://127.0.0.1:__PORT__");
const page = browser.contexts().flatMap((c) => c.pages()).find((p) => p.url().includes("#/settings"));
try {
  const r = page ? await page.evaluate(async () => {
    try { return { ok: await (async () => { __BODY__ })() }; } catch (e) { return { error: String(e) }; }
  }) : { error: "settings page not found" };
  console.log(JSON.stringify(r));
} finally { await browser.close(); }
"""


def page_eval(body):
    """Run `body` (the inside of an async JS function) in the settings page through WebView2's DevTools port."""
    code = PAGE_EVAL.replace("__PORT__", str(DEVTOOLS)).replace("__BODY__", body)
    out = subprocess.run(["node", "--input-type=module"], input=code, capture_output=True, text=True,
                         encoding="utf-8", cwd=os.path.join(REPO, "apps", "desktop"))
    try:
        return json.loads(out.stdout.strip().splitlines()[-1])
    except Exception:  # noqa: BLE001
        raise RuntimeError((out.stdout + out.stderr)[-1500:])


def invoke(command, args=None):
    """A Tauri command as the page calls it: {"ok": result} or {"error": "..."}."""
    return page_eval("return await window.__TAURI_INTERNALS__.invoke(%s, %s);"
                     % (json.dumps(command), json.dumps(args or {}, ensure_ascii=False)))


# ---------- files: kotone.log, config, test window ----------

LOG = os.path.join(HOME, "kotone.log")
CONFIG = os.path.join(HOME, "config.json")


def size(path):
    return os.path.getsize(path) if os.path.exists(path) else 0


def read_from(path, mark):
    if not os.path.exists(path):
        return ""
    with open(path, "rb") as f:
        if os.path.getsize(path) >= mark:
            f.seek(mark)
        return f.read().decode("utf-8", errors="replace")


def wait_log(mark, pattern, timeout, watch=True):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if watch:
            watch_foreground()
        m = re.search(pattern, read_from(LOG, mark))
        if m:
            return m
        time.sleep(0.2)
    return None


def config_on_disk():
    with open(CONFIG, encoding="utf-8") as f:
        return json.load(f)


def table_key(config, command):
    for b in (config.get("hotkeys") or {}).get("bindings") or []:
        if isinstance(b, dict) and b.get("command") == command:
            return b.get("key")
    return None


def window_lines():
    try:
        with open(os.path.join(WINDOW_DIR, "events.log"), encoding="utf-8", errors="replace") as f:
            return f.read().splitlines()
    except FileNotFoundError:
        return []


def window_since(mark):
    """Keys the test window got since line `mark` (target_window.ps1 -Chat lines: `<ts> DOWN <key> …`)."""
    downs, chars = [], 0
    for line in window_lines()[mark:]:
        parts = line.split()
        if len(parts) >= 3 and parts[0].isdigit() and parts[1] == "DOWN":
            downs.append(parts[2])
        elif len(parts) >= 2 and parts[1] == "CHAR":
            chars += 1
    return {"downs": downs, "chars": chars}


# ---------- hotkey status ----------

def status():
    return call("hotkeys.status")


def registered_at(st, command):
    """The key a command is registered at right now (None = not registered)."""
    sid = STATUS_ID.get(command, command)
    for n in st.get("named") or []:
        if n.get("id") in (sid, command) and n.get("key"):
            return n["key"]
    return None


def named_error(st, command):
    sid = STATUS_ID.get(command, command)
    for n in st.get("named") or []:
        if n.get("id") in (sid, command):
            return n.get("error") or ""
    return ""


def row(st, command):
    for b in st.get("bindings") or []:
        if b.get("command") == command:
            return b
    return {}


def wait_registered(command, key, seconds=10):
    """Wait until `command` is registered at `key` (None = not registered); the last status either way."""
    return wait_until(lambda: (lambda s: s if registered_at(s, command) == key else None)(status()), seconds, 0.5) \
        or status()


def passes_through(key, where, wait=2.0):
    """Tap `key`: True if the test window got it and Kotone fired nothing."""
    focus(where)
    log0, win0 = size(LOG), len(window_lines())
    tap(key)
    pause(wait)
    w = window_since(win0)
    fired = re.search(r"named hotkey fired[^\r\n]*|state -> listening\b", read_from(LOG, log0))
    return key in w["downs"] and not fired, f"window {w['downs']}, kotone {fired.group(0) if fired else '-'}"


# ---------- setup / clean-up ----------

def write_config():
    config = {
        "ui": {"firstRunCompleted": True, "autoStart": False},
        "adminPromptDismissed": True,
        "toolService": {"enabled": True},
        "models": {"dir": os.path.join(WORK, "models")},  # empty: the mock engine needs no model
        "sttEngine": "mock-stream",
        "audioDeviceId": CABLE_OUTPUT,
        "hotkeyBackend": "register",
        "activeProfileId": "generic",
        "automationStopHotkey": STOP,
        "runtimeToggleHotkey": ESC_COMBO,
        "hotkeys": {"bindings": TABLE},
        "soundFeedback": {"record": {"enabled": False}, "send": {"enabled": False}},
        "assistant": {"hotkey": CALL, "callHotkeyRevision": 1, "callMode": "one-shot", "speechVolume": 0,
                      "wake": {"enabled": False}},
        "agent": {"permissions": {"mode": "default", "rules": RULES}, "progressSpeech": False},
    }
    with open(CONFIG, "w", encoding="utf-8") as f:
        json.dump(config, f, ensure_ascii=False, indent=1)


def prepare_exe(explicit):
    if explicit:
        return os.path.abspath(explicit)
    if not os.path.exists(DEBUG_EXE) and not os.path.exists(BIN):
        raise SystemExit("no target/debug/kotone.exe - build it first (README 准备: pnpm build:web, then "
                         "cargo build -p kotone-tauri --features tauri/custom-protocol)")
    if os.path.exists(DEBUG_EXE) and (not os.path.exists(BIN) or os.path.getmtime(DEBUG_EXE) > os.path.getmtime(BIN)):
        os.makedirs(os.path.dirname(BIN), exist_ok=True)
        shutil.copy2(DEBUG_EXE, BIN)
    return BIN


def wait_until(predicate, seconds, step=1.0):
    deadline = time.time() + seconds
    while time.time() < deadline:
        try:
            value = predicate()
        except Exception:  # noqa: BLE001
            value = None
        if value:
            return value
        time.sleep(step)
    return None


def player_mtime():
    return os.stat(PLAYER_CONFIG).st_mtime_ns if os.path.exists(PLAYER_CONFIG) else None


def load_hearing():
    rt = call("hearing.load", timeout_ms=30_000)
    if not rt.get("ready"):
        rt = wait_until(lambda: (lambda s: s if s.get("ready") else None)(call("hearing.status")), 60, 1) \
            or call("hearing.status")
    return rt


# ---------- the test ----------

def main():
    global EXE, ENV, KEYS
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--exe", help="kotone.exe to test (default: a copy of target/debug/kotone.exe in "
                                      "target/hotkeys-real/bin)")
    parser.add_argument("--no-keys", action="store_true",
                        help="no keyboard / mouse input and no test window; key-press checks are SKIP lines")
    opts = parser.parse_args()
    KEYS = not opts.no_keys

    print("=" * 72)
    if KEYS:
        print("  " + BANNER)
        print("  (Ctrl+C within 5 s to cancel)")
    else:
        print("  --no-keys: 不按键、不开测试窗口")
    print("=" * 72, flush=True)
    if KEYS:
        guard("start")
        time.sleep(5)
        guard("start")
    elif running_games():
        print(f"note: a game is running ({', '.join(running_games())}); --no-keys sends no input, carrying on")

    EXE = prepare_exe(opts.exe)
    os.environ.setdefault("KOTONE_AGENT_CONNECTION", __import__("secrets").token_hex(32))  # ADR 059: one CLI connection, trusted in debug isolated instances
    ENV = dict(os.environ, KOTONE_HOME=HOME, WEBVIEW2_USER_DATA_FOLDER=os.path.join(WORK, "webview"),
               WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={DEVTOOLS}")
    ENV.pop("KOTONE_TOOL_SERVICE_DIR", None)
    # a test instance / window left over from an interrupted run
    call_raw("app.quit", timeout_ms=3000)
    if os.path.isdir(WINDOW_DIR):
        with open(os.path.join(WINDOW_DIR, "control.txt"), "w") as f:
            f.write("close")
    time.sleep(2)
    for d in (HOME, WINDOW_DIR, os.path.join(WORK, "webview")):
        shutil.rmtree(d, ignore_errors=True)
    os.makedirs(HOME, exist_ok=True)
    os.makedirs(WINDOW_DIR, exist_ok=True)
    os.makedirs(os.path.join(WORK, "models"), exist_ok=True)
    write_config()
    before = player_mtime()

    app = window = None
    started = time.time()
    try:
        app = subprocess.Popen([EXE, "--background"], env=ENV)
        if not wait_until(lambda: call_raw("app.status", timeout_ms=3000).get("ok"), 90):
            raise SystemExit("the isolated instance's tool service did not come up")
        if not wait_until(lambda: "ok" in invoke("agent_state"), 90):
            raise SystemExit("the settings page is not reachable on the DevTools port (embedded web UI built?)")

        devices = call("audio.devices").get("devices", [])
        cable = next((d["id"] for d in devices if str(d.get("id", "")).startswith("CABLE Output")), None)
        if not cable:
            raise SystemExit(f"VB-CABLE “CABLE Output” not found among {[d.get('id') for d in devices]} - "
                             "not recording a real microphone")
        if cable != CABLE_OUTPUT:
            call("settings.update", {"patch": {"audioDeviceId": cable}})

        if KEYS:
            window = subprocess.Popen(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                                       os.path.join(HERE, "target_window.ps1"), "-Dir", WINDOW_DIR, "-Chat"])
            if not wait_until(lambda: os.path.exists(os.path.join(WINDOW_DIR, "ready.txt")), 30, 0.25):
                raise SystemExit("the test window did not come up")

        # 1. registration
        print("\n== 1. registration ==")
        st = wait_until(lambda: (lambda s: s if registered_at(s, CMD_STOP) == STOP else None)(status()), 10) \
            or status()
        named = [(n.get("id"), n.get("key"), n.get("error")) for n in st.get("named") or []
                 if n.get("key") or n.get("error")]
        print(f"before hearing.load: named {named}")
        ready = call("hearing.status").get("ready")
        check("1: “听” is not ready yet (mock-stream is local, not loaded)", ready is False, f"ready {ready}")
        check("1: the stop hotkey (doesn't need “听”) is registered at F20 anyway",
              registered_at(st, CMD_STOP) == STOP, f"{registered_at(st, CMD_STOP)}")
        check("1: the call key is not registered yet (RegisterHotKey can't let it through)",
              registered_at(st, CMD_CALL) is None, f"{registered_at(st, CMD_CALL)}")
        rt = load_hearing()
        if not rt.get("ready"):
            raise SystemExit(f"speech recognition (mock-stream) did not load: {rt}")
        st = wait_registered(CMD_CALL, CALL)
        if st.get("backend") != "register":
            raise SystemExit(f"the RegisterHotKey backend is not active ({st.get('backend')}) - injected keys would "
                             "not reach Kotone, nothing to test")
        named = [(n.get("id"), n.get("key"), n.get("error")) for n in st.get("named") or []
                 if n.get("key") or n.get("error")]
        print(f"after hearing.load: backend {st.get('backend')}, named {named}")
        check("1: after hearing.load the call key is registered at F22 (nothing else needed)",
              registered_at(st, CMD_CALL) == CALL, f"{registered_at(st, CMD_CALL)}")
        check("1: the Esc combination is not registered and says why",
              registered_at(st, CMD_TOGGLE) is None and ESC_REASON in named_error(st, CMD_TOGGLE),
              f"{registered_at(st, CMD_TOGGLE)} / {named_error(st, CMD_TOGGLE)}")
        check("1: the Esc row stays in the table (shown red, not dropped)",
              row(st, CMD_TOGGLE).get("key") == ESC_COMBO, f"{row(st, CMD_TOGGLE).get('key')}")

        # 2. change the call key in the table → takes effect at once
        print("\n== 2. change 呼叫键 to F21 in the table ==")
        changed = invoke("set_hotkey", {"id": CMD_CALL, "key": CALL_NEW})
        check("2: set_hotkey (「设置 → 热键」) saves F21 for 呼叫键, although an Esc row is already in the table",
              "ok" in changed, f"{changed.get('error', '')[:300]}")
        st = wait_registered(CMD_CALL, CALL_NEW)
        check("2: registered at F21 right away", registered_at(st, CMD_CALL) == CALL_NEW,
              f"{registered_at(st, CMD_CALL)}")
        disk = config_on_disk()
        mirror = (disk.get("assistant") or {}).get("hotkey")
        check("2: written to the table and the old assistant.hotkey mirror",
              table_key(disk, CMD_CALL) == CALL_NEW and mirror == CALL_NEW,
              f"table {table_key(disk, CMD_CALL)}, assistant.hotkey {mirror}")
        if KEYS:
            ok, detail = passes_through(CALL, "2 (old key)")
            check("2: the old key F22 now goes to the test window and starts nothing", ok, detail)
            focus("2 (new key)")
            log0, win0 = size(LOG), len(window_lines())
            tap(CALL_NEW)
            fired = wait_log(log0, r"named hotkey fired: assistant\b", 5)
            pause(1.0)
            w = window_since(win0)
            check("2: F21 fires the call key", bool(fired), read_from(LOG, log0)[-300:] if not fired else "")
            check("2: F21 never reached the test window and nothing was typed",
                  CALL_NEW not in w["downs"] and w["chars"] == 0, f"{w}")
            # the call it started (说一句就走 on silence, no AI key) ends by itself; give it a moment
            wait_log(log0, r"state -> idle\b", 15)
        else:
            skip("2: the old key F22 goes to the test window", NO_KEYS)
            skip("2: F21 fires the call key and never reaches the test window", NO_KEYS)

        # 3. conflicts are not saved
        print("\n== 3. conflicts are not saved ==")
        stop_row = row(status(), CMD_STOP).get("id") or STATUS_ID[CMD_STOP]
        conflicts = call("hotkeys.conflicts", {"key": CALL_NEW, "except": stop_row}).get("conflicts") or []
        check("3: hotkeys.conflicts says F21 is 呼叫键's", any(c.get("command") == CMD_CALL for c in conflicts),
              f"{[(c.get('id'), c.get('command')) for c in conflicts]}")
        refused = invoke("set_hotkey", {"id": CMD_STOP, "key": CALL_NEW})
        check("3: 停下热键 → F21 through the table is refused, saying who has it",
              "error" in refused and CONFLICT_WORDS in refused["error"], f"{refused}"[:300])
        env = call_raw("settings.update", {"patch": {"automationStopHotkey": CALL_NEW}})
        check("3: 停下热键 → F21 through the old field is refused",
              not env.get("ok") and CONFLICT_WORDS in error_text(env), error_text(env)[:300])
        bindings = [dict(b) for b in (config_on_disk().get("hotkeys") or {}).get("bindings") or []]
        for b in bindings:
            if b.get("command") == CMD_STOP:
                b["key"] = CALL_NEW
        env = call_raw("settings.update", {"patch": {"hotkeys": {"bindings": bindings}}})
        check("3: 停下热键 → F21 through a whole-table replacement is refused",
              not env.get("ok") and CONFLICT_WORDS in error_text(env), error_text(env)[:300])
        refused = invoke("set_hotkey", {"id": CMD_STOP, "key": "Ctrl+Escape"})
        check("3: 停下热键 → Ctrl+Escape is refused with the Esc reason",
              "error" in refused and ESC_REASON in refused["error"], f"{refused}"[:300])
        disk, st = config_on_disk(), status()
        check("3: nothing refused was saved; 停下热键 still F20 on disk and registered there",
              table_key(disk, CMD_STOP) == STOP and disk.get("automationStopHotkey") == STOP
              and table_key(disk, CMD_CALL) == CALL_NEW and registered_at(st, CMD_STOP) == STOP,
              f"table 停下 {table_key(disk, CMD_STOP)} / 呼叫 {table_key(disk, CMD_CALL)}, "
              f"automationStopHotkey {disk.get('automationStopHotkey')}, registered 停下 {registered_at(st, CMD_STOP)}")

        # 4. “听” not ready: the call key is let through, the stop hotkey stays
        print("\n== 4. “听” not ready ==")
        call("hearing.unload", timeout_ms=10_000)
        unloaded = wait_until(lambda: (lambda s: s if not s.get("ready") else None)(call("hearing.status")), 20, 0.5)
        st = wait_registered(CMD_CALL, None)
        check("4: unloaded; 呼叫键 no longer registered, 停下热键 still is",
              bool(unloaded) and registered_at(st, CMD_CALL) is None and registered_at(st, CMD_STOP) == STOP,
              f"ready {(unloaded or {}).get('ready')}, 呼叫 {registered_at(st, CMD_CALL)}, "
              f"停下 {registered_at(st, CMD_STOP)}")
        if KEYS:
            ok, detail = passes_through(CALL_NEW, "4 (F21)")
            check("4: F21 goes to the test window and starts nothing", ok, detail)
        else:
            skip("4: F21 goes to the test window and starts nothing", NO_KEYS)
        skip("4: the hint itself (bubble)",
             "needs a real press on the low-level hook - it ignores injected keys (checklist b)")
        rt = load_hearing()
        st = wait_registered(CMD_CALL, CALL_NEW)
        check("4: hearing.load again → 呼叫键 registered at F21 again",
              bool(rt.get("ready")) and registered_at(st, CMD_CALL) == CALL_NEW, f"{registered_at(st, CMD_CALL)}")
    finally:
        print("\n== clean-up ==")
        if KEYS:
            release_held()
        if app is not None:
            call_raw("hearing.unload", timeout_ms=10_000)
            print("app.quit:", call_raw("app.quit", timeout_ms=5000).get("ok"))
            try:
                app.wait(20)
            except subprocess.TimeoutExpired:
                app.kill()
        if window is not None:
            with open(os.path.join(WINDOW_DIR, "control.txt"), "w") as f:
                f.write("close")
            try:
                window.wait(10)
            except subprocess.TimeoutExpired:
                window.kill()

    check("5: isolation: ~/.kotone/config.json unchanged", player_mtime() == before)
    failed = [n for n, r in RESULTS if r == "FAIL"]
    skipped = [n for n, r in RESULTS if r == "SKIP"]
    passed = len(RESULTS) - len(failed) - len(skipped)
    print(f"\n{passed}/{len(RESULTS) - len(skipped)} passed, {len(skipped)} skipped, {time.time() - started:.0f} s"
          + (f"; failed: {failed}" if failed else ""))
    print(CHECKLIST)
    return not failed


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
