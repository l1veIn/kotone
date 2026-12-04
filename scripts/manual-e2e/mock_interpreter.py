"""OpenAI-compatible mock for the interpreter (同传) real-machine test (ADR 021 / ADR 029 phase 2). No network, no cost.

Routes by the system prompt: a background task's prompt says "在后台替玩家做事的帮手", the main conversation's does not.
Step 4 6c (ADR 071 phase 3): the background follows the interpreter skill (skills/interpreter/SKILL.md) — it listens with
the interpreter's own tools (`interpreter.speaker.start` / `interpreter.speaker.read`), translates itself and shows each line
with the foundation's `card {key: "interpreter.match"}`; it no longer uses her `hearing.listen_app` (the skill says not to).

main        "帮我盯着队友" / "帮我跑同传" (the interpreter page's bundled automation 开始听队友 asks her this)
                            -> agent.start(name=interpreter, label=这局的同传, playerStarted=true) -> final "好，开始听了"
main        "停止同传"      -> agent.stop(interpreter) -> final "已经停了"
main        other           -> final "收到"
background  task start      -> interpreter.speaker.start(apps = [MOCK_LISTEN_APP]) (no session back -> final "开不了")
background  after start / card / an empty read / a new turn (Kotone asks it to keep reading)
                            -> interpreter.speaker.read(session, waitMs 30000)
background  a read with lines
                            -> card({key: "interpreter.match", summary: "（译）<text>", append: {text: "（译）<text>",
                               detail: <text>}}) for the lines of that read, joined with " / " (danmaku when card is not
                               offered) -> then reads again
background  a read with `ended` -> final "同传停了"
MOCK_BACKGROUND=hearing (interpreter_asr_real.py: it measures the foundation's recognition behind her
`hearing.listen_app`, not the interpreter skill) keeps the background from before 6c:
background  task            -> hearing.listen_app(app = MOCK_LISTEN_APP) -> final "开始听了"
background  heard sentence  -> card({key: "interpreter.match", append: {text: "（译）<text>", detail: <text>}}) (danmaku when
                               card is not offered) -> final "好的"
background  “……停了” note (app_audio.rs, e.g. local recognition stopped) -> final "同传停了"
POST …/tools/asr (DeepSeek speech recognition, multipart) -> {"text": MOCK_ASR_TEXT} (default "Enemy behind the red house.")

Every request body is appended to <log dir>/requests.jsonl.
usage: python -X utf8 -I mock_interpreter.py <port> <log dir>
"""
import json
import os
import re
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 18766
LOG_DIR = sys.argv[2] if len(sys.argv) > 2 else "."
APP = os.environ.get("MOCK_LISTEN_APP", "python.exe")
ASR_TEXT = os.environ.get("MOCK_ASR_TEXT", "Enemy behind the red house.")
BACKGROUND = os.environ.get("MOCK_BACKGROUND", "skill")


def chunk(delta, finish=None):
    return {"id": "x", "object": "chat.completion.chunk", "created": 0, "model": "mock",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}


def text_of(message):
    content = message.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(part.get("text", "") for part in content if isinstance(part, dict))
    return ""


def api(name):
    """The function name the model sees (dots become underscores)."""
    return name.replace(".", "_")


def json_in(text):
    """The first JSON object in a tool result (results may be wrapped in a data block); {} when there is none."""
    decoder = json.JSONDecoder()
    for at in [m.start() for m in re.finditer(r"\{", text)]:
        try:
            value, _ = decoder.raw_decode(text[at:])
        except ValueError:
            continue
        if isinstance(value, dict):
            return value
    return {}


def last_call(messages):
    """(name, result text) of the newest tool call in this turn, or (None, "") when the turn has none yet."""
    for i in range(len(messages) - 1, -1, -1):
        m = messages[i]
        if m.get("role") == "user":
            return None, ""
        if m.get("role") == "assistant" and m.get("tool_calls"):
            name = m["tool_calls"][-1].get("function", {}).get("name", "")
            results = [text_of(x) for x in messages[i + 1:] if x.get("role") == "tool"]
            return name, (results[-1] if results else "")
    return None, ""


def session_of(messages):
    for m in messages:
        if m.get("role") == "tool":
            found = re.search(r'\\?"session\\?"\s*:\s*\\?"([^"\\]+)', text_of(m))
            if found:
                return found.group(1)
    return None


def call(name, args, n):
    return [chunk({"role": "assistant", "tool_calls": [{"index": 0, "id": f"call_{n}", "type": "function",
                                                         "function": {"name": api(name), "arguments": json.dumps(args, ensure_ascii=False)}}]}),
            chunk({}, "tool_calls")]


def final(text):
    return [chunk({"role": "assistant", "content": text}, "stop")]


def background_hearing(body, messages):
    """MOCK_BACKGROUND=hearing: her `hearing.listen_app` delivers each sentence as a message (“（听到…”)."""
    last_user = max((i for i, m in enumerate(messages) if m.get("role") == "user"), default=-1)
    user = text_of(messages[last_user]) if last_user >= 0 else ""
    done = sum(1 for m in messages[last_user + 1:] if m.get("role") == "tool")
    if "停了" in user and "（听到" not in user:
        steps, last = [], "同传停了"
    elif "（听到" in user:
        heard = re.findall(r"KOTONE_DATA（[^）]*）\n(.*?)\nKOTONE_DATA", user, re.S)
        said = heard[-1].strip() if heard else user[-80:]
        offered = {t.get("function", {}).get("name") for t in body.get("tools", []) if isinstance(t, dict)}
        if "card" in offered:
            steps = [("card", {"key": "interpreter.match", "summary": ("（译）" + said)[:40],
                               "append": {"text": "（译）" + said[:200], "detail": said[:200]}})]
        else:
            steps = [("danmaku", {"text": "（译）" + said[:200]})]
        last = "好的"
    else:
        steps, last = [("hearing.listen_app", {"app": APP})], "开始听了"
    if done < len(steps):
        name, args = steps[done]
        return call(name, args, done)
    return final(last)


def background(body, messages):
    if BACKGROUND == "hearing":
        return background_hearing(body, messages)
    offered = {t.get("function", {}).get("name") for t in body.get("tools", []) if isinstance(t, dict)}
    n = sum(1 for m in messages if m.get("role") == "tool")
    name, result = last_call(messages)
    session = session_of(messages)
    if session is None:
        if name is None:
            return call("interpreter.speaker.start", {"apps": [APP]}, n)
        return final("开不了：" + result[:120])
    # a new turn (Kotone asks it to keep reading) or after start / card: read again with the same session
    read = call("interpreter.speaker.read", {"session": session, "waitMs": 30000}, n)
    if name != api("interpreter.speaker.read"):
        return read
    got = json_in(result)
    if got.get("ended") or (not got and "ended" in result):
        return final("同传停了")
    lines = [line.get("text", "") for line in got.get("lines", []) if isinstance(line, dict) and line.get("text")]
    if not lines:
        lines = re.findall(r'\\?"text\\?"\s*:\s*\\?"((?:[^"\\]|\\.)*)', result)
    if not lines:
        return read
    said = " / ".join(lines)[:200]
    if api("card") in offered:
        return call("card", {"key": "interpreter.match", "summary": ("（译）" + said)[:40],
                             "append": {"text": "（译）" + said, "detail": said}}, n)
    return call("danmaku", {"text": "（译）" + said}, n)


def plan(body):
    messages = body.get("messages", [])
    system = text_of(messages[0]) if messages and messages[0].get("role") == "system" else ""
    last_user = max((i for i, m in enumerate(messages) if m.get("role") == "user"), default=-1)
    user = text_of(messages[last_user]) if last_user >= 0 else ""
    done = sum(1 for m in messages[last_user + 1:] if m.get("role") == "tool")
    if "在后台替玩家做事的帮手" in system:
        return background(body, messages)
    if "帮我盯着队友" in user or "帮我跑同传" in user:
        steps = [("agent.start", {"name": "interpreter", "label": "这局的同传", "playerStarted": True,
                                  "task": "先读技能 interpreter 照着做：interpreter.speaker.start 听 " + APP
                                          + "，interpreter.speaker.read 一直读，每句翻成中文，用 card 显示。"})]
        last = "好，开始听了"
    elif "停止同传" in user:
        steps = [("agent.stop", {"name": "interpreter"})]
        last = "已经停了"
    else:
        steps = []
        last = "收到"
    if done < len(steps):
        name, args = steps[done]
        return call(name, args, done)
    return final(last)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        body = json.dumps({"data": [{"id": "mock"}]}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        length = int(self.headers.get("content-length", "0"))
        raw = self.rfile.read(length)
        if self.path.endswith("/tools/asr"):
            with open(os.path.join(LOG_DIR, "asr.jsonl"), "a", encoding="utf-8") as f:
                f.write(json.dumps({"bytes": len(raw)}) + "\n")
            data = json.dumps({"text": ASR_TEXT}).encode()
            self.send_response(200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        body = json.loads(raw or b"{}")
        with open(os.path.join(LOG_DIR, "requests.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(body, ensure_ascii=False) + "\n")
        events = plan(body)
        payload = "".join(f"data: {json.dumps(e, ensure_ascii=False)}\n\n" for e in events) + "data: [DONE]\n\n"
        data = payload.encode()
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


HTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
