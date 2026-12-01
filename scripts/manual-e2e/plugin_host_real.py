"""ADR 065 phase 4 (2026-12-01): the plugin bridge's new host on the real Kotone, with the `hello` plugin installed through
the debug-only dev config (`KOTONE_DEV_PLUGINS` → crates/kotone-plugin/examples/hello/dev-plugins.json, a separate
process like a third-party plugin).

No AI key, no OS input, nothing typed, no sound, no player data. The real desktop app (debug build with the web UI) runs
`--background` in an isolated KOTONE_HOME=target/plugin-host-real/home; host commands go through WebView2's DevTools
port (`window.__TAURI_INTERNALS__.invoke` in the settings page); the plugins page is read from the DOM (a DOM click on
the nav item, not a system click).

Checks:
H1 hello is on the new host and running (always-on, stdio);
H2 its tool answers through the host (`plugin_host_call_dev`, debug-only command);
H3 `hello.quit` three times (the plugin exits on its own = a crash each time): crashes 1, 2 (back to running after the
   1 s and 5 s backoff), the third time error with a reason;
H4 while in error its tool returns “插件没在运行” at once;
H5 the plugins page shows the hello card “出错” with the reason and a “重启” button;
H6 `plugin_host_restart` brings it back: running, crashes 0, the tool answers, the page shows “运行中” and no button.

Stops before starting if a game is running or in front. Takes target/tmp/real.lock. Prerequisites:
`pnpm -C apps/desktop build:web`, `cargo build -p kotone-tauri --features tauri/custom-protocol`, `cargo build -p hello`;
the Kotone exe is copied to target/plugin-host-real/bin first. Takes about half a minute.
usage: python -X utf8 -I scripts/manual-e2e/plugin_host_real.py [--keep]
"""
import json
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from voice_turn_real import GAMES, foreground_process  # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
WORK = os.path.join(REPO, "target", "plugin-host-real")
HOME = os.path.join(WORK, "home")
LOCK = os.path.join(REPO, "target", "tmp", "real.lock")
SRC_EXE = os.path.join(REPO, "target", "debug", "kotone.exe")
HELLO_EXE = os.path.join(REPO, "target", "debug", "hello.exe")
DEV_PLUGINS = os.path.join(REPO, "crates", "kotone-plugin", "examples", "hello", "dev-plugins.json")
BIN = os.path.join(WORK, "bin")
EXE = os.path.join(BIN, "kotone.exe")
DEVTOOLS = 9361
RESULTS = []

os.environ.setdefault("KOTONE_AGENT_CONNECTION", __import__("secrets").token_hex(32))
ENV = dict(os.environ, KOTONE_HOME=HOME, KOTONE_DEV_PLUGINS=DEV_PLUGINS,
           WEBVIEW2_USER_DATA_FOLDER=os.path.join(WORK, "webview"),
           WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={DEVTOOLS}")
ENV.pop("KOTONE_TOOL_SERVICE_DIR", None)
ENV.pop("KOTONE_EXE", None)


def check(name, ok, detail=""):
    RESULTS.append((name, bool(ok)))
    print(("PASS " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""), flush=True)
    return bool(ok)


def guard():
    out = subprocess.run(["tasklist", "/FO", "CSV", "/NH"], capture_output=True, text=True, encoding="mbcs",
                         errors="replace").stdout.lower()
    running = [g for g in ("league of legends.exe", "leagueclient", "riotclient", "valorant", "cs2.exe",
                           "dota2.exe", "yuanshen", "genshinimpact", "zenlesszonezero", "dnf.exe", "sguard")
               if g in out]
    if running:
        raise SystemExit(f"STOP: a game is running ({running}); not testing while the player plays")
    path = foreground_process()
    if any(g in os.path.basename(path).lower() for g in GAMES) or "riot games" in path.lower():
        raise SystemExit(f"STOP: a game is in front ({os.path.basename(path)}); not testing")


def tools_call(tool, args=None, timeout_ms=30_000):
    out = subprocess.run([EXE, "tools", "call", tool, "--args-file", "-", "--timeout-ms", str(timeout_ms)],
                         input=json.dumps(args if args is not None else {}, ensure_ascii=False),
                         capture_output=True, text=True, encoding="utf-8", env=ENV)
    try:
        return json.loads(out.stdout)
    except json.JSONDecodeError:
        return {"ok": False, "error": {"code": "NO_JSON", "message": (out.stdout + out.stderr)[-400:]}}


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
    code = PAGE_EVAL.replace("__PORT__", str(DEVTOOLS)).replace("__BODY__", body)
    out = subprocess.run(["node", "--input-type=module"], input=code, capture_output=True, text=True,
                         encoding="utf-8", cwd=os.path.join(REPO, "apps", "desktop"))
    try:
        return json.loads(out.stdout.strip().splitlines()[-1])
    except Exception:  # noqa: BLE001
        return {"error": (out.stdout + out.stderr)[-800:]}


def invoke(command, args=None):
    return page_eval("return await window.__TAURI_INTERNALS__.invoke(%s, %s);" % (
        json.dumps(command), json.dumps(args or {}, ensure_ascii=False)))


def card():
    """The hello card on the plugins page (opens the page with a DOM click on the nav item, then reads the card)."""
    body = r"""
      document.querySelector('[data-testid="settings-nav-plugins"]')?.click();
      for (let i = 0; i < 40 && !document.querySelector('[data-testid="plugins-page"]'); i++) await new Promise((r) => setTimeout(r, 100));
      const pick = (id) => document.querySelector(`[data-testid="${id}"]`);
      for (let i = 0; i < 40 && !pick("plugins-host-card-hello"); i++) await new Promise((r) => setTimeout(r, 100));
      return {
        card: !!pick("plugins-host-card-hello"),
        status: pick("plugins-host-hello-status")?.textContent?.trim() ?? null,
        reason: pick("plugins-host-hello-reason")?.textContent?.trim() ?? null,
        restart: pick("plugins-host-hello-restart")?.textContent?.trim() ?? null,
        thirdParty: !!pick("plugins-grid-third-party")?.querySelector('[data-testid="plugins-host-card-hello"]'),
      };
    """
    return page_eval(body).get("ok") or {}


def wait_until(predicate, seconds, step=0.3):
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


def hello():
    return next((p for p in invoke("plugin_host_list").get("ok") or [] if p.get("id") == "hello"), None)


def status():
    return (hello() or {}).get("status")


def write_config():
    config = {
        "ui": {"firstRunCompleted": True, "autoStart": False},
        "adminPromptDismissed": True,
        "runAsAdminOnStart": False,
        "toolService": {"enabled": True},
        "assistant": {"hotkey": "", "callHotkeyDefaulted": True, "speechVolume": 0, "wake": {"enabled": False}},
        "output": {"bubble": {"enabled": False}},
        "agent": {"progressSpeech": False, "autoCards": {"popup": False}, "matchRecap": False},
    }
    with open(os.path.join(HOME, "config.json"), "w", encoding="utf-8") as f:
        json.dump(config, f, ensure_ascii=False, indent=1)


def main():
    keep = "--keep" in sys.argv
    guard()
    for path in (SRC_EXE, HELLO_EXE, DEV_PLUGINS):
        if not os.path.exists(path):
            raise SystemExit(f"missing {path} — build first (see the docstring)")
    os.makedirs(os.path.dirname(LOCK), exist_ok=True)
    try:
        os.mkdir(LOCK)
    except FileExistsError:
        raise SystemExit(f"{LOCK} exists: another real-machine test is running (remove it if stale)")
    app = None
    try:
        shutil.rmtree(WORK, ignore_errors=True)
        os.makedirs(HOME)
        os.makedirs(BIN)
        shutil.copy2(SRC_EXE, EXE)
        write_config()
        app = subprocess.Popen([EXE, "--background"], env=ENV)
        if not wait_until(lambda: tools_call("app.status", timeout_ms=3000).get("ok"), 90, 1.0):
            raise SystemExit("the isolated instance's tool service did not come up")
        if not wait_until(lambda: "ok" in invoke("agent_state"), 90, 1.0):
            raise SystemExit("the settings page did not come up (DevTools)")

        # H1
        h = wait_until(lambda: (lambda x: x if x and x.get("status") == "running" else None)(hello()), 30)
        check("H1 hello is on the new host and running (stdio, always)",
              h and h.get("transport") == "stdio" and h.get("activation") == "always", json.dumps(h, ensure_ascii=False))
        # H2
        out = invoke("plugin_host_call_dev", {"tool": "hello.greet", "arguments": {"name": "真机"}}).get("ok") or {}
        check("H2 hello.greet answers through the host", out.get("text") == "你好，真机！" and not out.get("isError"),
              json.dumps(out, ensure_ascii=False))
        # H3 three crashes (the 1 s / 5 s retry can be over before one poll of this script: count the crashes)
        seen = []
        for n in (1, 2, 3):
            if not wait_until(lambda: status() == "running", 20):
                check(f"H3 running before quit #{n}", False, json.dumps(hello(), ensure_ascii=False))
                break
            invoke("plugin_host_call_dev", {"tool": "hello.quit"})
            after = wait_until(lambda: (lambda h: h if (h or {}).get("crashes") == n else None)(hello()), 10, 0.1)
            seen.append((after or {}).get("crashes"))
        check("H3 each quit is a crash (1, 2, 3)", seen == [1, 2, 3], str(seen))
        h = hello() or {}
        check("H3 error with a reason, 3 crashes", h.get("status") == "error" and h.get("crashes") == 3
              and "3 次" in (h.get("reason") or ""), json.dumps(h, ensure_ascii=False))
        # H4
        started = time.time()
        res = invoke("plugin_host_call_dev", {"tool": "hello.greet", "arguments": {"name": "x"}})
        check("H4 the tool says “插件没在运行” at once", "插件没在运行" in json.dumps(res, ensure_ascii=False)
              and time.time() - started < 5, json.dumps(res, ensure_ascii=False))
        # H5
        c = wait_until(lambda: (lambda x: x if x.get("status") == "出错" else None)(card()), 15, 0.5) or card()
        check("H5 the page: “出错”, the reason, a “重启” button, in the third-party group",
              c.get("status") == "出错" and "3 次" in (c.get("reason") or "") and c.get("restart") == "重启"
              and c.get("thirdParty"), json.dumps(c, ensure_ascii=False))
        # H6
        res = invoke("plugin_host_restart", {"id": "hello"})
        h = (res.get("ok") or {})
        check("H6 restart → running, crashes 0", h.get("status") == "running" and h.get("crashes") == 0,
              json.dumps(res, ensure_ascii=False))
        out = invoke("plugin_host_call_dev", {"tool": "hello.greet", "arguments": {"name": "又来了"}}).get("ok") or {}
        check("H6 the tool answers again", out.get("text") == "你好，又来了！", json.dumps(out, ensure_ascii=False))
        c = wait_until(lambda: (lambda x: x if x.get("status") == "运行中" else None)(card()), 15, 0.5) or card()
        check("H6 the page: “运行中”, no reason, no button",
              c.get("status") == "运行中" and not c.get("reason") and not c.get("restart"), json.dumps(c, ensure_ascii=False))
    finally:
        if app:
            try:
                tools_call("app.quit", timeout_ms=5000)
            except Exception as e:  # noqa: BLE001
                print("quit:", e)
            time.sleep(3)
            if app.poll() is None:
                app.terminate()
        try:
            os.rmdir(LOCK)
        except OSError:
            pass
        if not keep:
            shutil.rmtree(os.path.join(WORK, "webview"), ignore_errors=True)
    failed = [name for name, ok in RESULTS if not ok]
    print(f"\n{len(RESULTS) - len(failed)}/{len(RESULTS)} passed" + (f"; failed: {failed}" if failed else ""))
    return not failed


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
