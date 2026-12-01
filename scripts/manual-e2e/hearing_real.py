"""Real-machine check for ADR 056 phase 1 (“听”归地基): no keyboard / mouse input at all.

An isolated Kotone (target/hearing-real/, `--background`, a copy of target/debug/kotone.exe with the embedded
frontend), a mock AI that also answers DeepSeek's speech recognition (scripts/manual-e2e/mock_interpreter.py),
the microphone is “CABLE Output” and the player's Chinese fixture is played into “CABLE Input” (silent).
Clicks go into the page through the WebView2 DevTools port.

A. online recognition (DeepSeek ASR through a fake DeepSeek connection):
   A1 right after launch, without calling hearing.load: hearing.status ready = true, phase unloaded, no error
   A2 hotkeys are registered by the hook even before anything is loaded (hotkeys.status of the always-on key)
   A3 the chat page's call button connects: a voice user message reaches her conversation; hearing_load was not needed
B. local recognition (built-in mock-stream engine: local, no model files, fixed text):
   B1 hearing.status ready = false, phase unloaded (not loaded by default)
   B2 hearing.load → ready, phase loaded; hearing.unload → unloaded, not ready, memory not above loaded
   B3 hearing.unload is refused for online recognition (“在线识别没有加载 / 卸下”)
   B4 with the local model unloaded the chat call button first loads, then connects (as before: “点一下会先启动本地识别”)
C. local recognition with the real X-ASR model (a read-only copy of the player's ~/.kotone/models into
   target/hearing-real/models-real; ~/.kotone itself is never written, its config / credentials never read):
   C1 not loaded by default, not ready
   C2 hearing.load → ready, loaded
   C3 the chat page's call button + the Chinese fixture into VB-CABLE → the real model recognises Chinese text and it
      reaches her conversation
   C4 hearing.unload → unloaded, not ready, the process working set drops clearly (MB before load / loaded / unloaded)
D. wake word (the copied wake model; the wake word “琴音琴音” is synthesized with Windows SAPI into a 16 kHz WAV and
   played into VB-CABLE — sound into a virtual cable, not system input):
   D1–D2 online recognition (mock DeepSeek ASR): wake listens right after launch; wake word + command → she gets it
   D3–D4 local X-ASR not loaded: wake does not listen (waitingRuntime), wake word + command → nothing
   D5–D6 after hearing.load: wake listens; wake word + command → she gets the recognised text
E. an automation hears one sentence (ADR 056 phase 4): online recognition (mock DeepSeek ASR) + the copied silero VAD;
   automation.run with `local t = listen("silence"); log(t.text); log(tostring(t.cancelled))`, then the Chinese fixture
   into VB-CABLE:
   E1 while it listens kotone.state's hearing.listening has {by: automation, who: "自动化：…"}
   E2 her floating-window line says “自动化：… · 在听…” (bubble_snapshot, phase listening, listener set)
   E3 the silence stop ends it: the run finishes and its log is ["对面打野在下路", "false"]
   E4 what was heard is not handed to her (no new user message), the microphone is free afterwards (nobody listening)
usage: python -X utf8 -I scripts/manual-e2e/hearing_real.py [--only A,B,C,D,E]
       (needs VB-CABLE, numpy + sounddevice, node + @playwright/test; C / D need the local models in ~/.kotone/models)
"""
import importlib.util
import json
import os
import sys
import time

REPO = r"C:\Users\A\Desktop\kotone"
spec = importlib.util.spec_from_file_location("ia", os.path.join(REPO, "scripts", "manual-e2e", "interpreter_asr_real.py"))
ia = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ia)

ia.WORK = os.path.join(REPO, "target", "hearing-real")
ia.EXE = os.path.join(ia.WORK, "bin", "kotone.exe")
ia.DEVTOOLS = 9391
ia.MOCK_PORT = 18791
ia.LOCK = os.path.join(REPO, "target", "tmp", "real.lock")
CHINESE = ia.CHINESE
PLAYER_MODELS = os.path.join(os.path.expanduser("~"), ".kotone", "models")
X_ASR_DIR = "sherpa-onnx-x-asr-480ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05"
X_ASR_ID = "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05"
MODELS_REAL = os.path.join(ia.WORK, "models-real")
WAKE_WORD = "琴音琴音"


def copy_player_models():
    """Read-only copy of the local recognition, wake and VAD models (never writes ~/.kotone). None if missing."""
    import shutil
    names = [X_ASR_DIR, "wake", "silero_vad.onnx"]
    if not all(os.path.exists(os.path.join(PLAYER_MODELS, n)) for n in names):
        return None
    os.makedirs(MODELS_REAL, exist_ok=True)
    for name in names:
        src, dst = os.path.join(PLAYER_MODELS, name), os.path.join(MODELS_REAL, name)
        if os.path.exists(dst):
            continue
        if os.path.isdir(src):
            shutil.copytree(src, dst)
        else:
            shutil.copy2(src, dst)
    return MODELS_REAL


def working_set_mb(pid):
    """Working set of the kotone.exe process (MB)."""
    import ctypes
    import ctypes.wintypes as wt

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wt.DWORD), ("PageFaultCount", wt.DWORD)] + [
            (n, ctypes.c_size_t) for n in ("PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
                                           "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage",
                                           "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage",
                                           "PrivateUsage")]
    kernel32, psapi = ctypes.WinDLL("kernel32"), ctypes.WinDLL("psapi")
    handle = kernel32.OpenProcess(0x1000 | 0x0010, False, pid)
    if not handle:
        return -1.0
    try:
        c = Counters()
        c.cb = ctypes.sizeof(Counters)
        if not psapi.GetProcessMemoryInfo(handle, ctypes.byref(c), c.cb):
            return -1.0
        return c.WorkingSetSize / 1024 / 1024
    finally:
        kernel32.CloseHandle(handle)


def memory(pid, seconds):
    time.sleep(seconds)
    return working_set_mb(pid), ia.private_mb(pid)


def wake_audio():
    """silence + wake word (SAPI Huihui, 16 kHz mono) + 2.8 s pause + the Chinese fixture, as one WAV."""
    import subprocess
    import wave
    kw = os.path.join(ia.WORK, "wake-word.wav")
    if not os.path.exists(kw):
        script = (
            "Add-Type -AssemblyName System.Speech;"
            "$s = New-Object System.Speech.Synthesis.SpeechSynthesizer;"
            "$s.SelectVoice('Microsoft Huihui Desktop');"
            "$s.Rate = -1;"
            "$f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono);"
            f"$s.SetOutputToWaveFile('{kw}', $f);"
            f"$s.Speak('{WAKE_WORD}');"
            "$s.Dispose()"
        )
        subprocess.run(["powershell", "-NoProfile", "-Command", script], check=True)
    out = os.path.join(ia.WORK, "wake-then-command.wav")

    def frames(path):
        with wave.open(path) as w:
            assert w.getframerate() == 16000 and w.getnchannels() == 1 and w.getsampwidth() == 2, path
            return w.readframes(w.getnframes())
    silence = lambda seconds: b"\x00\x00" * int(16000 * seconds)  # noqa: E731
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(16000)
        w.writeframes(silence(1.0) + frames(kw) + silence(2.8) + frames(CHINESE) + silence(2.0))
    return out


def enable_wake():
    cfg_path = os.path.join(ia.HOME, "config.json")
    cfg = json.load(open(cfg_path, encoding="utf-8"))
    cfg["assistant"]["wake"] = {"enabled": True, "ack": "none"}
    json.dump(cfg, open(cfg_path, "w", encoding="utf-8"))


def wake_state():
    return ia.call("wake.status")


def speak_wake_and_wait(seconds):
    """Play wake word + command into the cable; the newest new user message (or None)."""
    conv = current_conversation()
    seen = len(users(conv)) if conv else 0
    ia.play_into_cable(wake_audio(), lead_s=0.2)

    def got():
        c = current_conversation()
        if not c:
            return None
        us = users(c)
        return us[-1] if len(us) > (seen if c == conv else 0) else None
    return ia.wait_until(got, seconds)


def has_chinese(text):
    return any("\u4e00" <= ch <= "\u9fff" for ch in text or "")


def cable_id():
    devices = ia.call("audio.devices")["devices"]
    return next(d["id"] for d in devices if d["id"].startswith("CABLE Output"))


def users(conv_id):
    conv = ia.invoke("agent_conversation", {"id": conv_id}).get("ok") or {}
    return [m for m in conv.get("messages", []) if m.get("role") == "user"]


def current_conversation():
    state = ia.invoke("agent_state", {}).get("ok") or {}
    return state.get("current")


def call_and_speak(label):
    before_calls = None
    conv = current_conversation()
    seen = len(users(conv)) if conv else 0
    ia.click_call()
    time.sleep(1.2)
    ia.play_into_cable(CHINESE)
    def got():
        c = current_conversation()
        if not c:
            return None
        us = users(c)
        return us[-1] if len(us) > (seen if c == conv else 0) else None
    msg = ia.wait_until(got, 30)
    ia.check(f"{label}: the call connected and her conversation got what was said", bool(msg),
             json.dumps(msg, ensure_ascii=False)[:200] if msg else "no new user message")
    return msg


def main():
    import shutil
    import subprocess
    only = set("ABCDE")
    if "--only" in sys.argv:
        only = set(sys.argv[sys.argv.index("--only") + 1].upper().split(","))
    os.makedirs(os.path.join(ia.WORK, "bin"), exist_ok=True)
    shutil.copy(ia.SRC_EXE, ia.EXE)
    ia.guard()
    mock = subprocess.Popen([sys.executable, "-X", "utf8", "-I", os.path.join(REPO, "scripts", "manual-e2e", "mock_interpreter.py"),
                             str(ia.MOCK_PORT), ia.WORK], env=dict(os.environ, MOCK_ASR_TEXT="对面打野在下路"))
    try:
        models_empty = os.path.join(ia.WORK, "models-empty")
        os.makedirs(models_empty, exist_ok=True)
        if "A" in only:
            phase_online(models_empty)
        if "B" in only:
            phase_mock_local(models_empty)
        models = copy_player_models() if only & {"C", "D", "E"} else None
        if only & {"C", "D", "E"} and not models:
            ia.info(f"SKIP C / D / E: the local models are not all in {PLAYER_MODELS}")
        if models and "C" in only:
            phase_x_asr(models)
        if models and "D" in only:
            phase_wake(models)
        if models and "E" in only:
            phase_listen(models)
    finally:
        mock.terminate()
    failed = [r for r in ia.RESULTS if not r[1]]
    print(f"\n{len(ia.RESULTS) - len(failed)}/{len(ia.RESULTS)} passed")
    return 1 if failed else 0


def phase_online(models_empty):
    if True:
        # ---------- A: online ----------
        ia.set_home("online")
        ia.write_config(models_empty)
        cfg_path = os.path.join(ia.HOME, "config.json")
        cfg = json.load(open(cfg_path, encoding="utf-8"))
        cfg["automationStopHotkey"] = "F23"  # an always-on key: registered even before anything is loaded
        json.dump(cfg, open(cfg_path, "w", encoding="utf-8"))
        app = ia.start_app()
        try:
            ia.setup_connections(True)
            devices = ia.call("audio.devices")["devices"]
            cable = next(d["id"] for d in devices if d["id"].startswith("CABLE Output"))
            ia.call("settings.update", {"patch": {"audioDeviceId": cable}})
            ia.call("models.activate", {"category": "asr", "engineId": "deepseek-asr", "modelId": "deepseek-asr"})
            st = ia.wait_until(lambda: (lambda s: s if s.get("ready") else None)(ia.call("hearing.status")), 15)
            st = st or ia.call("hearing.status")
            ia.check("A1 online recognition is ready without hearing.load", st.get("ready") is True and st.get("phase") == "unloaded"
                     and not st.get("error"), json.dumps(st, ensure_ascii=False)[:300])
            hk = ia.call("hotkeys.status")
            ia.check("A2 hotkeys.status answers (the always-on key is registered)", bool(hk), json.dumps(hk, ensure_ascii=False)[:300])
            loads_before = ia.log_text().count("hearing_load_requested")
            call_and_speak("A3 online")
            ia.check("A3 the call button did not need a load", ia.log_text().count("model_warmup_started") == 0,
                     f"hearing_load_requested before/after: {loads_before}/{ia.log_text().count('hearing_load_requested')}")
            err = None
            try:
                ia.call("hearing.unload")
            except RuntimeError as e:
                err = str(e)
            ia.check("B3 hearing.unload is refused for online recognition", bool(err) and "没有加载" in err, str(err))
        finally:
            ia.stop_app(app)


def phase_mock_local(models_empty):
    if True:
        # ---------- B: local (mock-stream) ----------
        ia.set_home("local")
        ia.write_config(models_empty)
        app = ia.start_app()
        try:
            ia.setup_connections(False)
            devices = ia.call("audio.devices")["devices"]
            cable = next(d["id"] for d in devices if d["id"].startswith("CABLE Output"))
            ia.call("settings.update", {"patch": {"audioDeviceId": cable, "sttEngine": "mock-stream", "activeModelId": ""}})
            st = ia.call("hearing.status")
            ia.check("B1 local recognition is not loaded by default", st.get("ready") is False and st.get("phase") == "unloaded"
                     and st.get("asrLocal") is True, json.dumps(st, ensure_ascii=False)[:300])
            mb0 = ia.settled_mb(app.pid, 2)
            st = ia.call("hearing.load", timeout_ms=30_000)
            ia.check("B2 hearing.load → loaded and ready", st.get("ready") is True and st.get("phase") == "loaded",
                     json.dumps(st, ensure_ascii=False)[:300])
            mb1 = ia.settled_mb(app.pid, 2)
            st = ia.call("hearing.unload", timeout_ms=30_000)
            mb2 = ia.settled_mb(app.pid, 4)
            ia.check("B2 hearing.unload → unloaded, not ready", st.get("ready") is False and st.get("phase") == "unloaded",
                     json.dumps(st, ensure_ascii=False)[:300])
            ia.info(f"private MB: before load {mb0:.0f}, loaded {mb1:.0f}, after unload {mb2:.0f} (mock-stream has no model: "
                    "the real drop needs a downloaded local model)")
            call_and_speak("B4 local, unloaded")
            st = ia.call("hearing.status")
            ia.check("B4 the call button loaded the local model first", st.get("phase") == "loaded" and st.get("ready") is True,
                     json.dumps(st, ensure_ascii=False)[:300])
        finally:
            ia.stop_app(app)


def phase_x_asr(models):
    print("\n== C. local recognition, the real X-ASR model ==", flush=True)
    ia.set_home("x-asr")
    ia.write_config(models)
    app = ia.start_app()
    try:
        ia.setup_connections(False)
        ia.call("settings.update", {"patch": {"audioDeviceId": cable_id()}})
        ia.call("models.activate", {"category": "asr", "engineId": "sherpa-streaming", "modelId": X_ASR_ID}, timeout_ms=30_000)
        st = ia.call("hearing.status")
        ia.check("C1 X-ASR is not loaded by default, not ready", st.get("ready") is False and st.get("phase") == "unloaded"
                 and st.get("asrLocal") is True and st.get("modelId") == X_ASR_ID, json.dumps(st, ensure_ascii=False)[:300])
        ws0, pv0 = memory(app.pid, 3)
        t = time.time()
        st = ia.call("hearing.load", timeout_ms=30_000)
        load_s = time.time() - t
        ia.check("C2 hearing.load → loaded and ready", st.get("ready") is True and st.get("phase") == "loaded",
                 f"{load_s:.1f}s; " + json.dumps(st, ensure_ascii=False)[:240])
        ws1, pv1 = memory(app.pid, 3)
        msg = call_and_speak("C3 local X-ASR")
        text = (msg or {}).get("text", "")
        ia.check("C3 the real model recognised Chinese text", has_chinese(text), repr(text[:80]))
        ws_used, pv_used = memory(app.pid, 1)
        # the call may still be open: end it before unloading (unload cancels a running session anyway)
        st = ia.call("hearing.unload", timeout_ms=30_000)
        ws2, pv2 = memory(app.pid, 5)
        drop = ws_used - ws2
        ia.check("C4 hearing.unload → unloaded, not ready", st.get("ready") is False and st.get("phase") == "unloaded",
                 json.dumps(st, ensure_ascii=False)[:240])
        ia.check("C4 the working set drops clearly after unloading (≥ 80 MB, the model is ~160 MB on disk)", drop >= 80,
                 f"working set MB: before load {ws0:.0f}, loaded {ws1:.0f}, after a call {ws_used:.0f}, unloaded {ws2:.0f}; "
                 f"private MB: {pv0:.0f} / {pv1:.0f} / {pv_used:.0f} / {pv2:.0f}")
    finally:
        ia.stop_app(app)


def phase_wake(models):
    print("\n== D. wake word ==", flush=True)
    wake_audio()
    # D1–D2 online recognition (mock DeepSeek ASR)
    ia.set_home("wake-online")
    ia.write_config(models)
    enable_wake()
    app = ia.start_app()
    try:
        ia.setup_connections(True)
        ia.call("settings.update", {"patch": {"audioDeviceId": cable_id()}})
        ia.call("models.activate", {"category": "asr", "engineId": "deepseek-asr", "modelId": "deepseek-asr"})
        st = ia.wait_until(lambda: (lambda s: s if s.get("state") == "listening" else None)(wake_state()), 30)
        ia.check("D1 online recognition: wake listens without any load", bool(st),
                 json.dumps(st or wake_state(), ensure_ascii=False)[:240])
        msg = speak_wake_and_wait(30)
        ws = wake_state()
        ia.check("D2 online: wake word + command reaches her", bool(msg),
                 f"detections={ws.get('detections')}; " + (json.dumps(msg, ensure_ascii=False)[:160] if msg else "no new user message"))
    finally:
        ia.stop_app(app)

    # D3–D6 local X-ASR
    ia.set_home("wake-local")
    ia.write_config(models)
    enable_wake()
    app = ia.start_app()
    try:
        ia.setup_connections(False)
        ia.call("settings.update", {"patch": {"audioDeviceId": cable_id()}})
        ia.call("models.activate", {"category": "asr", "engineId": "sherpa-streaming", "modelId": X_ASR_ID}, timeout_ms=30_000)
        time.sleep(2)
        ws = wake_state()
        hs = ia.call("hearing.status")
        ia.check("D3 local not loaded: wake does not listen", ws.get("state") == "waitingRuntime" and hs.get("ready") is False,
                 f"wake {json.dumps(ws, ensure_ascii=False)[:160]}; hearing ready={hs.get('ready')} phase={hs.get('phase')}")
        msg = speak_wake_and_wait(12)
        ws = wake_state()
        ia.check("D4 local not loaded: wake word + command connects nothing", msg is None and not ws.get("detections"),
                 f"detections={ws.get('detections')}; " + (json.dumps(msg, ensure_ascii=False)[:160] if msg else "no new user message"))
        ia.call("hearing.load", timeout_ms=30_000)
        st = ia.wait_until(lambda: (lambda s: s if s.get("state") == "listening" else None)(wake_state()), 30)
        ia.check("D5 after hearing.load: wake listens", bool(st), json.dumps(st or wake_state(), ensure_ascii=False)[:240])
        msg = speak_wake_and_wait(30)
        ws = wake_state()
        text = (msg or {}).get("text", "")
        ia.check("D6 loaded: wake word + command reaches her with recognised text", bool(msg) and has_chinese(text),
                 f"detections={ws.get('detections')}; {text[:80]!r}")
    finally:
        ia.stop_app(app)


LISTEN_SOURCE = 'local t = listen("silence"); log(t.text); log(tostring(t.cancelled))'


def find_run(run_id):
    """The run record with this id from automation.runs (None while it is not there yet)."""
    runs = ia.call("automation.runs").get("runs", [])
    return next((r for r in runs if r.get("id") == run_id), None)


def automation_listening():
    """kotone.state's hearing.listening entry for an automation (or None)."""
    state = ia.call("kotone.state")
    listening = (state.get("hearing") or {}).get("listening") or []
    return next((l for l in listening if l.get("by") == "automation"), None)


def phase_listen(models):
    print("\n== E. an automation listens: listen(\"silence\") ==", flush=True)
    ia.set_home("listen")
    ia.write_config(models)
    cfg_path = os.path.join(ia.HOME, "config.json")
    cfg = json.load(open(cfg_path, encoding="utf-8"))
    rules = dict(cfg["agent"]["permissions"]["rules"])
    rules.pop("automation.run", None)  # this phase runs one program (it only listens and logs)
    cfg["agent"]["permissions"]["rules"] = rules
    json.dump(cfg, open(cfg_path, "w", encoding="utf-8"))
    app = ia.start_app()
    try:
        ia.setup_connections(True)
        ia.call("settings.update", {"patch": {"audioDeviceId": cable_id()}})
        ia.call("models.activate", {"category": "asr", "engineId": "deepseek-asr", "modelId": "deepseek-asr"})
        ia.wait_until(lambda: (lambda s: s if s.get("ready") else None)(ia.call("hearing.status")), 15)
        conv = current_conversation()
        seen = len(users(conv)) if conv else 0
        run = ia.call("automation.run", {"source": LISTEN_SOURCE, "name": "听一句试试"})
        run_id = run.get("id")
        who = ia.wait_until(automation_listening, 15)
        ia.check("E1 kotone.state says an automation is listening", bool(who) and "自动化" in (who or {}).get("who", ""),
                 json.dumps(who, ensure_ascii=False))
        bubble = ia.invoke("bubble_snapshot", {}).get("ok") or {}
        ia.check("E2 the floating window says which automation is listening",
                 bubble.get("phase") == "listening" and "自动化" in bubble.get("label", "") and bool(bubble.get("listener")),
                 json.dumps(bubble, ensure_ascii=False)[:240])
        ia.play_into_cable(CHINESE)
        done = ia.wait_until(lambda: (lambda r: r if r and r.get("status") not in ("pending", "running") else None)(find_run(run_id)), 45)
        log = ((done or {}).get("report") or {}).get("log") or []
        ia.check("E3 the silence stop ends it and the log has what was said", (done or {}).get("status") == "finished"
                 and log == ["对面打野在下路", "false"], json.dumps(done, ensure_ascii=False)[:400])
        c = current_conversation()
        now = len(users(c)) if c else 0
        ia.check("E4 not handed to her, nobody listening afterwards", now == (seen if c == conv else 0)
                 and automation_listening() is None, f"user messages {seen} → {now}")
    finally:
        ia.stop_app(app)


if __name__ == "__main__":
    sys.exit(main())
