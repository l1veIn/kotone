"""Real-machine check for ADR 074 (覆盖层归地基): the passthrough layer (danmaku + screen annotations) on a real Kotone.
NO keyboard or mouse input at all, no game: an isolated Kotone (target/overlay-real/, `--background`, a copy of
target/debug/kotone.exe built with the embedded frontend), driven through the tool service (`kotone.exe tools call`,
the external-Agent exit of overlay.draw / overlay.clear / danmaku / game.look) and, for the stop, through the page's
WebView2 DevTools port (`debug_stop_everything`, the same stop as the stop hotkey and the tray's 停下; debug builds
only). Whatever window is in front stands in for “the game” and is never activated, moved or typed into: overlay.draw
with space = "game" and game.look both use the foreground window's view (it must not be Kotone itself). game.look's
screenshot of it is only analysed in memory (magenta pixels counted), never saved.

P. positive control (a second instance with KOTONE_OVERLAY_CAPTURABLE=1, i.e. the passthrough layer NOT excluded from
   capture): a magenta box + arrow drawn over the foreground window DO show up in game.look's screenshot — so the
   pixel counter below can see them.
O1 idle: right after start the passthrough window (title “Kotone 提醒”) exists, is hidden (and so is its WebView2
   page: document.visibilityState is "hidden" in the #/overlay page, read through DevTools), never takes the focus
   (WS_EX_NOACTIVATE), is click-through (WS_EX_TRANSPARENT | WS_EX_LAYERED), topmost, and is excluded from capture
   (GetWindowDisplayAffinity == WDA_EXCLUDEFROMCAPTURE).
O2 overlay.draw (a box and an arrow, space = game, ttl 5 s) draws 2; the passthrough window shows, covers the monitor
   of the foreground window, the foreground window does not change (no focus taken), the layer is still click-through.
O3 game.look right after: no magenta in the screenshot (the layer is not captured; P shows it would be otherwise).
O4 after the TTL the marks are gone (get_overlay_annotations is empty) and the passthrough window is hidden again,
   its page hidden too.
O5 a box (ttl 30 s) and a danmaku on screen, then the stop (debug_stop_everything): within 1.0 s — timed inside one
   DevTools session from the call to the #/overlay page turning hidden, so node / DevTools start-up is not counted —
   the marks and the danmaku are gone, the passthrough window is hidden, and the stop says it stopped something.
O6 overlay.clear takes away only the caller's own marks (returns how many) and hides the empty layer.
Manual (needs input or a game, see the ADR 074 manual checklist): a click inside a drawn box reaches a borderless game
under it and the focus stays there; the same in an exclusive-fullscreen game (nothing drawn, the layer hides).
Takes target/tmp/real.lock; stops if a game process is running or a game is in front.
usage: python -X utf8 -I scripts/manual-e2e/overlay_real.py   (log: target/verify-logs/074-3-overlay-real.log)
"""
import base64
import ctypes
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import time

REPO = r"C:\Users\A\Desktop\kotone"
HERE = os.path.join(REPO, "scripts", "manual-e2e")
sys.path.insert(0, HERE)
import focus_steal_real as fs  # noqa: E402  (per-monitor DPI aware: physical pixels)

spec = importlib.util.spec_from_file_location("ia", os.path.join(HERE, "interpreter_asr_real.py"))
ia = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ia)

ia.WORK = os.path.join(REPO, "target", "overlay-real")
ia.EXE = os.path.join(ia.WORK, "bin", "kotone.exe")
ia.DEVTOOLS = 9395
ia.LOCK = os.path.join(REPO, "target", "tmp", "real.lock")
LOG = os.path.join(REPO, "target", "verify-logs", "074-3-overlay-real.log")
TITLE = "Kotone 提醒"
MAGENTA = "#FF00FF"
WDA_EXCLUDEFROMCAPTURE = 0x11
WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_LAYERED = 0x8, 0x20, 0x80000
user32 = fs.user32
user32.GetWindowDisplayAffinity.argtypes = [fs.wt.HWND, ctypes.POINTER(fs.wt.DWORD)]
LINES = []


def say(text):
    print(text, flush=True)
    LINES.append(text)


def check(name, ok, detail=""):
    ia.RESULTS.append((name, bool(ok)))
    say(f"{'PASS' if ok else 'FAIL'}  {name}" + (f"  — {detail}" if detail else ""))
    return ok


def passthrough(pid):
    return ia.wait_until(lambda: fs.find_window(pid, TITLE), 20)


def window_state(hwnd):
    affinity = fs.wt.DWORD()
    user32.GetWindowDisplayAffinity(hwnd, ctypes.byref(affinity))
    return {
        "visible": bool(user32.IsWindowVisible(hwnd)),
        "ex": user32.GetWindowLongPtrW(hwnd, -20),
        "affinity": affinity.value,
        "rect": fs.rect(hwnd),
    }


def devtools(body):
    """Run `body` with `settings(expr)` / `overlay(expr)` (evaluate an expression in the #/settings or #/overlay page)
    over the DevTools port — raw CDP (Runtime.evaluate over the page's WebSocket), not Playwright: Playwright's
    connectOverCDP emulates a focused, visible page, so `document.visibilityState` would always read "visible"."""
    code = """
const list = await (await fetch("http://127.0.0.1:%d/json/list")).json();
async function open(part) {
  const target = list.find((t) => t.type === "page" && t.url.includes(part));
  if (!target) return null;
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((r) => ws.addEventListener("open", r));
  let next = 0;
  const waiting = new Map();
  ws.addEventListener("message", (e) => { const m = JSON.parse(e.data); waiting.get(m.id)?.(m); });
  const run = async (expression) => {
    const id = ++next;
    const reply = new Promise((r) => waiting.set(id, r));
    ws.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
    const m = await reply;
    return m.result?.result?.value;
  };
  run.close = () => ws.close();
  return run;
}
const settings = await open("#/settings");
const overlay = await open("#/overlay");
const out = {};
try {
%s
} finally { console.log(JSON.stringify(out)); settings?.close(); overlay?.close(); }
""" % (ia.DEVTOOLS, body)
    proc = subprocess.run(["node", "--input-type=module", "-e", code], capture_output=True, text=True,
                          encoding="utf-8", cwd=os.path.join(REPO, "apps", "desktop"))
    if proc.returncode != 0:
        raise RuntimeError((proc.stdout + proc.stderr)[-2000:])
    return json.loads(proc.stdout.strip().splitlines()[-1])


def page_visibility():
    """document.visibilityState of the #/overlay page ("hidden" when its WebView2 controller is hidden)."""
    return devtools('out.v = overlay ? await overlay("document.visibilityState") : null;').get("v")


def foreground():
    return fs.hval(user32.GetForegroundWindow())


def box_and_arrow(ttl_ms, key=None):
    ia.guard()  # the player started a game meanwhile: stop before drawing over it
    args = {"space": "game", "ttl_ms": ttl_ms, "color": MAGENTA, "shapes": [
        {"type": "rect", "x": 0.30, "y": 0.30, "w": 0.40, "h": 0.30},
        {"type": "arrow", "x1": 0.15, "y1": 0.85, "x2": 0.30, "y2": 0.62},
    ]}
    if key:
        args["key"] = key
    return ia.call("overlay.draw", args)


def magenta_pixels(look):
    from PIL import Image
    image = Image.open(io.BytesIO(base64.b64decode(look["image"]["base64"]))).convert("RGB")
    count = 0
    for r, g, b in getattr(image, "get_flattened_data", image.getdata)():
        if r > 170 and b > 170 and g < 110 and abs(r - b) < 80:
            count += 1
    return count, image.size


def marks():
    result = ia.invoke("get_overlay_annotations", {})
    return result.get("ok")


def start(name, capturable):
    ia.set_home(name)
    if capturable:
        ia.ENV["KOTONE_OVERLAY_CAPTURABLE"] = "1"
    ia.write_config(os.path.join(ia.WORK, "models-empty"))
    app = ia.start_app()
    ia.wait_until(lambda: ia.call("system.status"), 60, "the tool service")
    return app


def game_in_front():
    front = foreground()
    if not front or fs.window_pid(front) == os.getpid():
        return None
    return front


def phase_positive():
    app = start("capturable", True)
    try:
        if not game_in_front():
            say("SKIP  P: no foreground window to stand in for the game")
            return None
        drawn = box_and_arrow(15_000)
        time.sleep(0.8)
        look = ia.call("game.look")
        count, size = magenta_pixels(look)
        check("P: with the layer capturable, the magenta box shows in game.look", count > 200,
              f"{count} magenta pixels in {size[0]}x{size[1]} (drawn {drawn.get('drawn')})")
        return count
    finally:
        ia.stop_app(app)


def phase_main(positive):
    app = start("main", False)
    try:
        pid = app.pid
        hwnd = passthrough(pid)
        if not check("O1: the passthrough window exists", hwnd):
            return
        s = window_state(hwnd)
        check("O1: idle → hidden", not s["visible"], json.dumps(s))
        visibility = page_visibility()
        check("O1: … and its WebView2 page is hidden too", visibility == "hidden", str(visibility))
        check("O1: never takes the focus (WS_EX_NOACTIVATE)", s["ex"] & fs.WS_EX_NOACTIVATE, hex(s["ex"]))
        check("O1: click-through (WS_EX_TRANSPARENT | WS_EX_LAYERED)",
              s["ex"] & WS_EX_TRANSPARENT and s["ex"] & WS_EX_LAYERED, hex(s["ex"]))
        check("O1: topmost", s["ex"] & WS_EX_TOPMOST, hex(s["ex"]))
        check("O1: excluded from capture (WDA_EXCLUDEFROMCAPTURE)", s["affinity"] == WDA_EXCLUDEFROMCAPTURE,
              hex(s["affinity"]))
        front = game_in_front()
        if not front:
            say("SKIP  O2–O6: no foreground window to stand in for the game")
            return
        say(f"      foreground (stands in for the game, never activated): {fs.describe(front)}")

        drawn = box_and_arrow(5_000)
        started = time.time()
        check("O2: overlay.draw draws a box and an arrow", drawn.get("drawn") == 2, json.dumps(drawn))
        ia.wait_until(lambda: window_state(hwnd)["visible"], 5)
        s = window_state(hwnd)
        check("O2: the passthrough window shows", s["visible"], json.dumps(s))
        check("O2: the foreground did not change (no focus taken)", foreground() == front, fs.describe(foreground()))
        check("O2: still click-through and excluded from capture",
              s["ex"] & WS_EX_TRANSPARENT and s["affinity"] == WDA_EXCLUDEFROMCAPTURE, json.dumps(s))
        fl, ft, fr, fb = fs.rect(front)
        cx, cy = (fl + fr) // 2, (ft + fb) // 2
        l, t, r, b = s["rect"]
        check("O2: it covers the foreground window's monitor", l <= cx < r and t <= cy < b and r - l > 600,
              f"layer {s['rect']} front {fs.rect(front)}")
        on_page = marks() or []
        check("O2: the page has both marks", sorted(m["kind"] for m in on_page) == ["arrow", "rect"],
              json.dumps(on_page)[:300])

        look = ia.call("game.look")
        count, size = magenta_pixels(look)
        detail = f"{count} magenta pixels in {size[0]}x{size[1]}" + (f" (capturable control: {positive})" if positive else "")
        check("O3: game.look does not see the marks", count < 20 and (positive is None or positive > 200), detail)

        ia.wait_until(lambda: not window_state(hwnd)["visible"], max(1, 5 - (time.time() - started)) + 3)
        gone = time.time() - started
        check("O4: after the TTL the marks are gone", marks() == [], f"{gone:.1f} s after drawing")
        check("O4: … and the passthrough window is hidden again", not window_state(hwnd)["visible"])
        visibility = page_visibility()
        check("O4: … and its WebView2 page is hidden too", visibility == "hidden", str(visibility))

        box_and_arrow(30_000, key="stop-me")
        ia.guard()
        ia.call("danmaku", {"text": "覆盖层真机测试"})
        ia.wait_until(lambda: ia.invoke("get_danmaku", {}).get("ok"), 5)
        check("O5: a box and a danmaku are on screen",
              window_state(hwnd)["visible"] and marks() and ia.invoke("get_danmaku", {}).get("ok"))
        timed = devtools("""
const t0 = Date.now();
out.stopped = await settings("window.__TAURI_INTERNALS__.invoke('debug_stop_everything').catch(String)");
out.stopMs = Date.now() - t0;
while (Date.now() - t0 < 3000 && (await overlay("document.visibilityState")) !== "hidden") {
  await new Promise((r) => setTimeout(r, 20));
}
out.hiddenMs = Date.now() - t0;
out.visibility = await overlay("document.visibilityState");
""")
        hidden = not window_state(hwnd)["visible"]
        check("O5: the stop clears the marks and the danmaku within 1.0 s",
              marks() == [] and not ia.invoke("get_danmaku", {}).get("ok") and hidden
              and timed.get("visibility") == "hidden" and timed.get("hiddenMs", 9e9) < 1000,
              f"stop took {timed.get('stopMs')} ms, page hidden after {timed.get('hiddenMs')} ms")
        check("O5: the stop says it stopped something (only marks and a danmaku were on screen)",
              timed.get("stopped") is True, json.dumps(timed.get("stopped"), ensure_ascii=False))

        box_and_arrow(30_000, key="mine")
        ia.wait_until(lambda: window_state(hwnd)["visible"], 5)
        cleared = ia.call("overlay.clear", {"key": "mine"})
        ia.wait_until(lambda: not window_state(hwnd)["visible"], 3)
        check("O6: overlay.clear takes the caller's marks and the empty layer hides",
              cleared.get("cleared") == 2 and marks() == [] and not window_state(hwnd)["visible"], json.dumps(cleared))
        log = ia.log_text()
        check("O6: nothing refused along the way", "的标注没画" not in log,
              next((line for line in log.splitlines() if "的标注没画" in line), ""))
    finally:
        ia.stop_app(app)


def main():
    ia.guard()
    if not os.path.exists(ia.SRC_EXE):
        raise SystemExit(f"no {ia.SRC_EXE} (build the desktop app with the embedded frontend first)")
    ia.take_lock()
    try:
        os.makedirs(os.path.join(ia.WORK, "bin"), exist_ok=True)
        os.makedirs(os.path.join(ia.WORK, "models-empty"), exist_ok=True)
        shutil.copy2(ia.SRC_EXE, ia.EXE)
        say(f"exe: copy of target/debug/kotone.exe built {time.ctime(os.path.getmtime(ia.SRC_EXE))}")
        positive = phase_positive()
        phase_main(positive)
    finally:
        os.rmdir(ia.LOCK)
        failed = [name for name, ok in ia.RESULTS if not ok]
        say(f"\n{len(ia.RESULTS) - len(failed)}/{len(ia.RESULTS)} passed" + (f"; failed: {failed}" if failed else ""))
        os.makedirs(os.path.dirname(LOG), exist_ok=True)
        with open(LOG, "w", encoding="utf-8", newline="\n") as f:
            f.write("\n".join(LINES) + "\n")
    return not failed


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
