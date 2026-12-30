"""Default desktop RPC contract with independent windows and actor fanout."""
import argparse
from contextlib import ExitStack
import json
import io
import os
from pathlib import Path
import signal
import queue
import random
import select
import socket
import subprocess
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
import device_window
import write_failure
import compaction
from core_wire import write_all
from disk_fixture import disposable_mount


def parse_cli():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("binary", type=Path)
    modes = parser.add_mutually_exclusive_group()
    for mode in ("openui", "compaction", "devices", "worker", "large-history", "large-tools",
                 "event-crash", "sandbox-plugins", "automations", "soak"):
        modes.add_argument("--" + mode, action="store_true")
    modes.add_argument("--native-wait", type=Path, metavar="HARNESS")
    modes.add_argument("--write-failure", nargs="?", const="", metavar="MOUNT")
    parser.add_argument("--editor-first", action="store_true")
    parser.add_argument("--require-wasm", action="store_true")
    args = parser.parse_args()
    if args.editor_first and not args.worker:
        parser.error("--editor-first requires --worker")
    if args.require_wasm and (args.openui or args.compaction or args.devices or args.worker or args.large_history
                              or args.large_tools or args.event_crash or args.native_wait
                              or args.write_failure is not None):
        parser.error("--require-wasm requires the main suite, --soak or --sandbox-plugins")
    return args


cli = parse_cli()


def line(data):
    return (json.dumps(data) + "\n").encode()


def user_texts(message):
    if message["role"] != "user":
        return []
    content = message["content"]
    return [content] if isinstance(content, str) else [
        part["text"] for part in content if part["type"] == "text"]


def connect(diagnostic=None):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(10)
    s.connect(ticket["socket"])
    stream = s.makefile("rwb", buffering=0)
    s.close()
    write_all(stream, bytes(ticket["token"]) + line(dict(version=1, window=diagnostic is None,workspace=diagnostic,
        generation=ticket["generation"], required_features=["window", "workspace_events", "bounded_requests", "conflict_review"])))
    assert json.loads(stream.readline())["ok"]
    return stream


def check_editor_boundary(cfg):
    # Exercise the managed server's role check directly. A Desktop client
    # would reject an editor credential locally before making a connection.
    editor = json.loads((cfg / "editor.ticket").read_bytes())
    assert editor["socket"] == ticket["socket"] and editor["generation"] == ticket["generation"]
    assert editor["token"] != ticket["token"]
    hello = line(dict(version=1, generation=editor["generation"], window=True))
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(5)
        sock.connect(editor["socket"])
        sock.sendall(bytes(editor["token"]) + hello)
        try:
            assert not sock.recv(1), "Core accepted a window handshake with an editor ticket"
        except ConnectionResetError:
            pass


class Window:
    def __init__(self, **opts):
        self.events = stack.enter_context(connect())
        write_all(self.events, line(dict(op="join", **opts)))
        self.session = json.loads(self.events.readline())["result"]
        self.id = self.session["window"]
        self.incoming = queue.Queue()
        self.eof = threading.Event()
        # The webview keeps consuming events even when it is idle. Deliberate
        # backpressure and disconnects have separate coverage in pilot.py.
        threading.Thread(target=self.consume, daemon=True).start()

    def consume(self):
        # Match the native BufReader. Unbuffered SocketIO.readline() makes
        # one syscall per byte and measures Python overhead under fanout.
        pending = bytearray()
        try:
            while not self.events.closed:
                if not select.select([self.events],[],[],.1)[0]:
                    continue
                chunk = self.events.read(64 * 1024)
                if not chunk:
                    self.eof.set()
                    return
                pending.extend(chunk)
                while b"\n" in pending:
                    frame, _, pending = pending.partition(b"\n")
                    self.incoming.put(json.loads(frame))
        except (ValueError, OSError):
            if not self.events.closed:
                raise

    def disconnect(self):
        # close() on another thread need not wake select(2) on Linux. Half
        # close this subscription and wait for Core to release the view and
        # close its end before testing exclusive actions or focus handoff.
        with socket.fromfd(self.events.fileno(), socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.shutdown(socket.SHUT_WR)
        assert self.eof.wait(timeout=5), "Core did not close the subscription"
        self.events.close()

    def call(self, op, error=False, **params):
        with connect() as conn:
            data=line(dict(op="call", window=self.id, request=dict(op=op, **params)))
            if len(data)<=65536:
                write_all(conn, data)
            else:
                data=data[:-1]
                write_all(conn, line(dict(op="upload",size=len(data))))
                assert json.loads(conn.readline())=={"ready":True}
                for i in range(0,len(data),32768):
                    chunk=data[i:i+32768]
                    write_all(conn, len(chunk).to_bytes(4,"big")+chunk)
            frame = io.BufferedReader(conn).readline(32 * 1024**2)
            assert frame.endswith(b"\n"), f"short or oversized window reply to {op}"
            reply = json.loads(frame)
            assert ("error" in reply) == error, (op, reply)
            return reply.get("result")

    def event(self, kind):
        for _ in range(100):
            msg = self.incoming.get(timeout=10)
            if kind in msg.get("event", {}):
                return msg
        raise AssertionError(kind)

    def drain(self):
        change = self.call("upgrade_begin")
        end = time.monotonic() + 10
        while True:
            status = self.call("upgrade_status")
            if not status["blockers"]:
                break
            assert time.monotonic() < end, status
            time.sleep(.05)
        assert self.call("upgrade_commit", payload=change)["phase"] == "stopping"


def retire_editor_owner(window, config, generation):
    # The auto-started daemon is not our child. Drain over its authenticated
    # window instead of sending signals to a PID read from a ticket.
    import fcntl

    window.drain()
    receipt = config / "retired.json"
    end = time.monotonic() + 15
    while not receipt.exists():
        assert time.monotonic() < end, "Missing Core retirement receipt"
        time.sleep(.05)
    assert json.loads(receipt.read_text())["generation"] == generation
    assert not any(config.glob("*.ticket"))
    fd = os.open(config.parent, os.O_RDONLY)
    try:
        while True:
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                assert time.monotonic() < end, "Retired Core still holds the profile"
                time.sleep(.05)
    finally:
        os.close(fd)
    print("ACP-started Core released both tickets and its profile after the desktop drain")


# Larger than a local socket buffer so a stalled reader gets a torn frame.
event_payload = "event-cut-716/" + random.Random(716).randbytes(512 * 1024).hex() if cli.event_crash else ""
worker_inputs = []
# Foreground requests only. At $125/$250 per million input/output tokens the
# script and its follow-up cost $0.25 each, then the next turn costs $0.50.
worker_usage = [(1000, 500), (1500, 250), (2500, 750)]
turns = []
load_turns = []
metered_calls = []
controls = []
steer_started = threading.Event()
release_steer = threading.Event()
plugin_requests=[]
download_started=threading.Event()
download_release=threading.Event()
downloads=[]


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        assert self.path.endswith("model_optimized.onnx"), self.path
        downloads.append(self.path)
        self.send_response(200)
        self.send_header("Content-Length","235052644")
        self.end_headers()
        try:
            self.wfile.write(bytes(65536))
            download_started.set()
            download_release.wait(10)
            self.wfile.write(bytes(65536))
        except (BrokenPipeError,ConnectionResetError):
            pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if cli.write_failure is not None:
            if "claimed-result-" in str(request["messages"]):
                write_failure.unsaved_seen.set()
            if "queue-save-fault" in str(request["messages"][-1]) and request.get("tools"):
                write_failure.queue_started.set()
                assert write_failure.release_queue.wait(timeout=12)
        if "from desktop" in str(request["messages"][-1]) and request.get("tools"):
            turns.append(request["model"])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        answer={"content":"window reply"}
        stop="stop"
        usage = None
        if request.get("tools"):
            if cli.openui:
                visual_requests.append(str(request["messages"]))
            plugin_requests.append(str(request["messages"])[-10000:])
            texts = user_texts(request["messages"][-1])
            if texts and texts[-1].startswith("meter-"):
                provider = "test" if self.server is http else "alternate"
                secret = "local-test-secret" if provider == "test" else "alternate-secret"
                authorized = self.headers.get("Authorization") == "Bearer " + secret
                metered_calls.append((provider, request["model"], texts[-1], authorized))
                answer = {"content": provider + " answered " + texts[-1]}
                usage = dict(prompt_tokens=1000, completion_tokens=500, total_tokens=1500)
            if cli.soak and texts and texts[-1].startswith("soak-task-"):
                load_turns.append(texts[-1])
                answer = {"content": "reply to " + texts[-1]}
            if any(marker in text for text in texts for marker in (
                    "control-check", "undo-proof", "steer", "promote only once")):
                controls.append(texts)
            if texts == ["hold-for-steer"] or (cli.automations and "hold-for-steer" in str(request["messages"][-1])):
                steer_started.set()
                assert release_steer.wait(timeout=12), "missing steering commands"
                if cli.automations:
                    return  # The cancelled client already closed this stream.
            if texts == ["control-check"]:
                answer = {"content": f"control reply {controls.count(texts)}"}
            if texts == ["undo-proof"]:
                patch = "*** Begin Patch\n*** Add File: undo-proof.txt\n+undo me\n*** End Patch"
                answer = {"tool_calls": [dict(index=0, id="undo_call", type="function",
                          function=dict(name="apply_patch", arguments=json.dumps(dict(patch=patch))))]}
                stop = "tool_calls"
            if any(marker in str(request["messages"][-1])
                   for marker in ("from editor", "editor second", "take over")):
                usage = dict(prompt_tokens=1000, completion_tokens=500, total_tokens=1500)
            if event_payload and "cut-during-event" in str(request["messages"][-1]):
                answer = {"content": event_payload}
            if cli.worker:
                last = request["messages"][-1]
                # Tool results can be projected into the active context.
                # The last message may still be the original user message.
                worker_inputs.append(str(request["messages"]))
                if len(worker_inputs) <= len(worker_usage):
                    prompt, completion = worker_usage[len(worker_inputs) - 1]
                    usage = dict(prompt_tokens=prompt, completion_tokens=completion,
                                 total_tokens=prompt + completion)
                if len(worker_inputs) == 1 and "probe-core-worker" in str(last):
                    assert {"codemode", "smart_read", "todo"} <= {t["function"]["name"] for t in request["tools"]}
                    code = ("if (typeof require !== 'undefined' || typeof fetch !== 'undefined') "
                            "throw Error('ambient access'); "
                            "const file = await tools.smart_read({path:'worker-input.txt'}); "
                            "if (!file.includes('ready')) throw Error('read failed'); "
                            "await tools.todo({action:'add',text:'Verify the Worker result'}); "
                            "const list = await tools.todo({action:'list'}); "
                            "if (!list.includes('Verify the Worker result')) throw Error('todo missing'); "
                            "return 'worker-' + (123 * 321);")
                    answer = {"tool_calls": [dict(index=0, id="worker_test", type="function",
                              function=dict(name="codemode", arguments=json.dumps(dict(code=code))))]}
                    stop = "tool_calls"
            if ("probe-slow-veto-908" in str(request["messages"][-1])
                    and request["messages"][-1]["role"] == "user"
                    and not any("probe-slow-veto-908" in msg for msg in plugin_requests[:-1])):
                assert "apply_patch" in {t["function"]["name"] for t in request["tools"]}
                patch = "*** Begin Patch\n*** Add File: hook-must-not-create.txt\n+blocked\n*** End Patch\n"
                answer = {"tool_calls": [dict(index=0, id="slow-veto", type="function",
                          function=dict(name="apply_patch", arguments=json.dumps(dict(patch=patch))))]}
                stop = "tool_calls"
            if "check-live-timeout" in str(request["messages"][-1]) and request["messages"][-1]["role"]=="user":
                answer={"tool_calls":[dict(index=0,id="timeout",type="function",function={"name":"apply_patch",
                     "arguments":json.dumps({"patch":"*** Begin Patch\n*** Add File: never-approved.txt\n+blocked\n*** End Patch\n"})})]}
                stop="tool_calls"
            if "invoke-reader-515" in str(request["messages"][-1]) and "delegate" in str(request["tools"]):
                answer = {"tool_calls": [dict(index=0, id="call_reader", type="function",
                          function={"name": "delegate", "arguments": json.dumps(
                              {"agent": "brief:reader", "task": "inspect-sample-516", "readonly": True})})]}
                stop = "tool_calls"
            if "inspect-sample-516" in str(request["messages"][-1]) and "Check facts in Chinese." in str(request["messages"]):
                plugin_requests.append("plugin-reader-ran")
            if "invoke-plugin-422" in str(request["messages"][-1]) and "bridge__echo" in str(request["tools"]):
                answer={"tool_calls":[dict(index=0,id="call_bridge",type="function",
                      function={"name":"bridge__echo","arguments":"{}"})]}
                stop="tool_calls"
        capture=device_window.provider(request)
        if cli.native_wait and request.get("tools"):
            # Two consecutive calls on the same lease, with no webview polls.
            # The first spans both the old JS heartbeat and the Core read timeout.
            last = request["messages"][-1]
            if last["role"] == "tool" and last.get("tool_call_id") == "native_long":
                key, duration = "native_next", 25
            elif last["role"] == "user" and "native-long-wait" in str(last):
                key, duration = "native_long", 5500
            elif last["role"] == "user" and "native-stop-wait" in str(last):
                key, duration = "native_stop", 10000
            else:
                duration = None
            if duration:
                capture = {"tool_calls": [dict(index=0, id=key,
                    type="function", function=dict(name="computer",
                    arguments=json.dumps(dict(action="wait", duration_ms=duration))))]}
        if capture:
            answer=capture
            stop="tool_calls"
        if cli.compaction:
            response = compaction.respond(request)
            if response is None:
                return
            answer, stop, usage = response
        chunks = [answer]
        if event_payload and answer.get("content") == event_payload:
            # Keep individual SSE records small. The final UI event contains
            # the entire reply, even though the provider streams it in chunks.
            chunks = [{"content": event_payload[i:i+16384]} for i in range(0, len(event_payload), 16384)]
        for delta in [{"role": "assistant"}, *chunks, {}]:
            choice = dict(index=0, delta=delta, finish_reason=None if delta else stop)
            event = dict(id="local", object="chat.completion.chunk", created=1,
                         model=request["model"], choices=[choice])
            if not delta and usage is not None:
                event["usage"] = usage
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


mount = None
editor_first = cli.editor_first
if cli.write_failure is not None:
    if cli.write_failure:
        mount = disposable_mount(cli.write_failure)

with tempfile.TemporaryDirectory(dir=mount) as temp, ExitStack() as stack:
    home = Path(temp).resolve()
    binary = cli.binary.resolve()
    env = dict(os.environ, HOME=temp, XDG_CONFIG_HOME=temp + "/cfg", XDG_DATA_HOME=temp + "/data")
    if sys.platform == "darwin":
        env["CFFIXED_USER_HOME"] = str(home)
    env.pop("AGENT_SESSION_DB", None)
    root = home / "project"
    root.mkdir()
    other = home / "other"
    other.mkdir()
    base = home / ".husk"
    base.mkdir(mode=0o700)
    model_config = base / "config.toml"
    profile = base
    cfg = profile / "config"
    cfg.mkdir(mode=0o700)
    http = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Provider))
    threading.Thread(target=http.serve_forever, daemon=True).start()
    stack.callback(http.shutdown)
    for key in list(env):
        if key.lower() in ("http_proxy","https_proxy","all_proxy"):
            env.pop(key)
    env["HF_ENDPOINT"]=f"http://127.0.0.1:{http.server_port}"
    model_config.write_text(f'''active_provider="test"
active_model="m"
[providers.test]
kind="openai_completions"
base_url="http://127.0.0.1:{http.server_port}/v1"
api_key="local-test-secret"
[[providers.test.models]]
id="m"
name="m"
input=["text","image"]
{compaction.CONFIG if cli.compaction else ""}
[providers.test.models.cost]
input=125.0
output=250.0
''')
    model_config.chmod(0o600)
    native=profile/"native"
    native.mkdir(mode=0o700)
    (native/"browser.json").write_text(json.dumps(dict(enabled=True,endpoint="legacy.invalid",disableHighlight=True)))
    if editor_first:
        assert not any(cfg.glob("*.ticket"))
        initialized = subprocess.run(
            [binary.with_name("husk-acp"), "--workspace", root], cwd=root, env=env,
            input=line(dict(jsonrpc="2.0", id=1, method="initialize", params={"protocolVersion": 1})),
            stdout=subprocess.PIPE, check=True, timeout=25,
        )
        assert json.loads(initialized.stdout)["result"]["protocolVersion"] == 1
    else:
        proc = stack.enter_context(subprocess.Popen([binary, "--managed"], env=env, cwd=home,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))
        stack.callback(lambda: proc.kill() if proc.poll() is None else None)
        assert json.loads(proc.stdout.readline())["pid"] == proc.pid
    ticket = json.loads((cfg / "desktop.ticket").read_text())
    if cli.openui:
        # Inspect the actual request, including on the first turn before
        # anything has written appearance preferences in this Core process.
        visual_requests = []
        signal.alarm(60)

        def check_display(window, marker, preference, *, text=None, plain_request=False, hint=None):
            sid = window.session["selection"]["active"]
            assert window.call("get_appearance")["reply_display"] == preference
            target = dict(path=str(root), id=sid, request_id=marker)
            window.call("command", **target, payload={"Prompt": {"text": text or marker}})
            assert window.event("AssistantMessage")["event"]["AssistantMessage"] == "window reply"
            for _ in range(100):
                if window.call("receipt", **target)["state"] == "completed":
                    break
                time.sleep(.03)
            else:
                raise AssertionError("OpenUI turn did not complete")
            prompt = visual_requests[-1]
            plain = preference == "markdown" or plain_request
            assert prompt.count("## Adaptive answers") == int(not plain), marker
            assert ("Do not emit OpenUI blocks." in prompt) == plain, marker
            for feature in ("@ToAssistant", "@Sort", "session_activity", "openui-patch"):
                assert (feature in prompt) != plain, (marker, feature)
            if hint:
                assert hint in prompt, marker

        window = Window(root=str(root), new_window=True)
        check_display(window, "cold-start", "auto")
        check_display(window, "trend", "auto", text="分析收入趋势", hint="Use ordered time data")
        check_display(window, "table-only", "auto", text="只要表格", plain_request=True)
        window.call("set_appearance", payload={"reply_display": "markdown"})
        check_display(window, "markdown", "markdown")
        window.events.close()
        proc.terminate()
        assert proc.wait(timeout=12) == 0
        again = stack.enter_context(subprocess.Popen(
            [binary, "--managed"], env=env, cwd=home, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))
        stack.callback(lambda: again.kill() if again.poll() is None else None)
        assert json.loads(again.stdout.readline())["pid"] == again.pid
        ticket = json.loads((cfg / "desktop.ticket").read_text())
        fresh = Window(root=str(root), new_window=True)
        check_display(fresh, "cold-restart", "markdown")
        fresh.call("set_appearance", payload={"reply_display": "visual"})
        check_display(fresh, "visual", "visual")
        fresh.events.close()
        again.terminate()
        assert again.wait(timeout=12) == 0
        print("OpenUI desktop prompt verified on cold start, preference changes and restart")
        sys.exit(0)
    if cli.compaction:
        signal.alarm(80)
        source = Window(root=str(root), new_window=True)
        cases = compaction.exercise(source, root, binary, env, line)
        source.events.close()
        calls_before_restart = len(plugin_requests)
        proc.kill()
        assert proc.wait(timeout=10) == -signal.SIGKILL
        for restart in ("SIGKILL", "graceful shutdown"):
            again = stack.enter_context(subprocess.Popen(
                [binary, "--managed"], env=env, cwd=home, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))
            stack.callback(lambda p=again: p.kill() if p.poll() is None else None)
            assert json.loads(again.stdout.readline())["generation"] != ticket["generation"]
            ticket = json.loads((cfg / "desktop.ticket").read_text())
            fresh = Window(root=str(root), new_window=True)
            compaction.recover(fresh, root, cases)
            fresh.drain()
            assert again.wait(timeout=12) == 0
            assert len(plugin_requests) == calls_before_restart, "unexpected model call on recovery"
            print("Verified compacted histories and costs after", restart)
        sys.exit(0)
    if cli.native_wait:
        harness = cli.native_wait.resolve(strict=True)
        result = subprocess.run([harness], cwd=home, timeout=35, check=True,
            env=dict(HOME=str(home), CFFIXED_USER_HOME=str(home), TMPDIR=str(home) + "/",
                     PATH="/usr/bin:/bin:/usr/sbin:/sbin", HUSK_TEST_NATIVE_DESKTOP="1",
                     HUSK_TEST_DEVICE_WORKSPACE=str(root)),
            stdout=subprocess.PIPE, text=True)
        print(result.stdout, end="")
        assert "Native waits completed without renderer polling" in result.stdout.splitlines()
        Window(root=str(root)).drain()
        assert proc.wait(timeout=12) == 0
        sys.exit(0)
    if cli.devices:
        device_window.exercise(stack, Window, connect, root, native)
        Window(root=str(root)).drain()
        assert proc.wait(timeout=12) == 0
        sys.exit(0)
    if cli.write_failure is not None:
        source, row = write_failure.exercise(Window, connect, root, profile, mount)
        sid = source.session["selection"]["active"]
        source.events.close()
        proc.kill()
        proc.wait(timeout=8)
        again = stack.enter_context(subprocess.Popen(
            [binary, "--managed"], env=env, cwd=home, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))
        stack.callback(lambda: again.kill() if again.poll() is None else None)
        assert json.loads(again.stdout.readline())["generation"] != ticket["generation"]
        ticket = json.loads((cfg / "desktop.ticket").read_text())
        other = Window(root=str(root), new_window=True)
        other.call("delete", path=str(root), id=sid, error=True)
        other.events.close()
        write_failure.recover(Window, connect, root, sid, row)
        write_failure.queue_failure(Window, root, profile, plugin_requests)
        write_failure.settings_failure(Window, root, profile)
        write_failure.shutdown(again, Window, connect, root, profile, sid)
        assert again.wait(timeout=12) == 0
        sys.exit(0)
    if cli.worker:
        # Production discovery must find the sibling in the installed bundle.
        # A valid fallback is a failure here. The main suite tests fallback.
        w = Window()
        if editor_first:
            stack.callback(retire_editor_owner, w, cfg, ticket["generation"])
            editor = json.loads((cfg / "editor.ticket").read_text())
            assert editor["pid"] == ticket["pid"] == w.session["pid"]
            assert editor["generation"] == ticket["generation"] == w.session["generation"]
            assert editor["token"] != ticket["token"]
            print("Desktop joined the same Core after ACP exited")
        else:
            # The managed profile lives inside this workspace. The optional
            # script tool runs without mounting or copying the workspace.
            root = home
        target = dict(path=str(root), id=w.call("switch_workspace", path=str(root))["active"])
        initial = w.call("execution", **target)
        assert "script_tool" in w.session["features"], w.session
        assert initial["script_tool_enabled"] and not initial["fallback_reason"], initial
        assert initial["execution_strategy"] == initial["requested_strategy"] == "code_mode", initial
        skills = {s["name"]: s for s in w.call("list_skills")}
        for name in ("computer-control", "browser-control"):
            assert not skills[name]["writable"] and not skills[name]["path"]
            detail = w.call("read_skill", payload={"name": name})
            assert detail["body"] and not detail["writable"]
        runtime = w.call("workspace_info")["runtime"]
        assert runtime["pid"] == ticket["pid"]
        assert runtime["worker_issue"] is None, runtime["worker_issue"]
        # A status read during history loading must leave the stream cursor
        # intact. Wait for the next write in another window so even a delayed
        # echo of the read would be caught before the strategy notification.
        observer = Window(root=str(root), id=target["id"])
        w.call("script_tool", **target, payload={"enabled": False})
        before = observer.event("Custom")
        assert before["event"]["Custom"]["kind"] == "execution_strategy.changed", before
        assert not w.call("execution", **target)["script_tool_enabled"]
        assert w.call("stream_status", **target)["stream"]["sequence"] == before["sequence"]
        status = w.call("strategy", **target, payload={"strategy": "code_mode"})
        assert status["runtime_available"] and status["script_tool_enabled"], status
        assert not status["fallback_reason"], status
        changed = observer.event("Custom")
        assert changed["instance"] == before["instance"] and changed["sequence"] == before["sequence"] + 1, changed
        assert changed["event"]["Custom"] == dict(kind="execution_strategy.changed", payload=status), changed

        def worker_turn(key, text, requests, total):
            msg = dict(**target, payload={"Prompt": {"text": text}}, request_id=key)
            turn = w.call("command", **msg)["turn"]
            assert w.call("command", **msg)["turn"] == turn
            end = time.monotonic() + 45
            while True:
                receipt = w.call("receipt", **target, request_id=key)
                assert receipt["turn"] == turn and receipt["state"] in ("accepted", "completed"), receipt
                if receipt["state"] == "completed" and not w.call("stream_status", **target)["stream"]["running"]:
                    break
                assert time.monotonic() < end, receipt
                time.sleep(.05)

            # Retry after the durable receipt as well. The latest token reading
            # describes one request, while the cost is the whole session so far.
            assert w.call("command", **msg)["turn"] == turn
            assert len(worker_inputs) == requests, len(worker_inputs)
            expected = dict(total=total, partial=False)
            usage = w.call("recover_view", **target)["usage"]
            assert (usage["prompt"], usage["completion"]) == worker_usage[requests - 1], usage
            assert usage["session_cost"] == expected, usage
            return turn

        (root / "worker-input.txt").write_text("ready")
        first = worker_turn("worker", "probe-core-worker", 2, .5)
        assert "Use `codemode` to combine available tools" in worker_inputs[0]
        assert "`codemode` for filtering" not in worker_inputs[0]
        assert "worker-39483" in worker_inputs[1], worker_inputs[1][-450:]
        finished = w.event("ToolCallFinished")["event"]["ToolCallFinished"]
        while finished["call_id"] != "worker_test":
            finished = w.event("ToolCallFinished")["event"]["ToolCallFinished"]
        assert finished["ok"] and "worker-39483" in finished["content"], finished
        assert worker_turn("worker-next", "probe-second-turn", 3, 1.0) != first
        assert "probe-second-turn" in worker_inputs[2]
        # The next strategy change fences the observer's ordered event stream.
        # A subscriber must receive absolute costs, never per-request deltas.
        assert w.call("strategy", **target, payload={"strategy": "react"})["execution_strategy"] == "react"
        costs = []
        while True:
            frame = observer.event("Custom")
            custom = frame["event"]["Custom"]
            if custom["kind"] == "execution_strategy.changed":
                break
            if custom["kind"] == "husk:session_cost":
                assert frame["session"] == target["id"] and frame["root"] == target["path"], frame
                costs.append(custom["payload"])
        assert costs == [dict(total=n, partial=False) for n in (.25, .5, 1.0)], costs
        assert len(worker_inputs) == 3, len(worker_inputs)
        observer.disconnect()
        print("Installed Worker returned the computed result once alongside direct tools")
        print("Three requests across two turns cost $1.00. Repeated deliveries added no charges.")
        if not editor_first:
            w.events.close()
            proc.terminate()
            assert proc.wait(timeout=12) == 0
        sys.exit(0)
    if cli.large_history or cli.large_tools:
        from history_fixture import (seed_history, seed_pending, seed_large_tools,
                                     verify_large_history, verify_large_tools, verify_pending)

        w = Window(root=str(root), new_window=True)
        sid = w.session["selection"]["active"]
        target = dict(path=str(root), id=sid, request_id="large-prepare")
        w.call("command", **target, payload={"Prompt": {"text": "seed"}})
        until = time.monotonic() + 15
        while w.call("receipt", **target)["state"] == "accepted":
            assert time.monotonic() < until
            time.sleep(.03)
        assert w.call("receipt", **target)["state"] == "completed"
        w.events.close()
        proc.terminate()
        assert proc.wait(timeout=12) == 0
        source_id = sid
        if cli.large_tools:
            sid, count, width = seed_large_tools(profile, sid)
        else:
            count, width = 20, 900 * 1024
            sid, size = seed_history(profile, source_id, count, width)
            seed_pending(profile, source_id)
            assert size > 32 * 1024**2
        fresh = stack.enter_context(subprocess.Popen(
            [binary, "--managed"], env=env, cwd=home, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))
        stack.callback(lambda: fresh.kill() if fresh.poll() is None else None)
        assert json.loads(fresh.stdout.readline())["generation"] != ticket["generation"]
        ticket = json.loads((cfg / "desktop.ticket").read_text())
        w = Window(root=str(root), id=sid)
        if cli.large_tools:
            verify_large_tools(w, str(root), sid, count, width)
        else:
            verify_large_history(w, connect, str(root), sid, count, width)
            review = Window(root=str(root), id=source_id)
            verify_pending(review, str(root), source_id)
            assert len(plugin_requests) == 1
            review.events.close()
        w.events.close()
        fresh.terminate()
        assert fresh.wait(timeout=12) == 0
        sys.exit(0)
    if cli.event_crash:
        # Give the same session a fast observer and a stalled subscriber.
        # Stop reading the latter partway through a single real event.
        active = Window(root=str(root), new_window=True)
        sid = active.session["selection"]["active"]
        target = dict(path=str(root), id=sid, request_id="event-716")
        prompt = {"Prompt": {"text": "cut-during-event"}}
        with connect() as raw:
            write_all(raw, line(dict(op="join", root=str(root), id=sid)))
            slow = io.BufferedReader(raw)
            assert "result" in json.loads(slow.readline())
            first = active.call("command", **target, payload=prompt)
            until = time.monotonic() + 12
            while True:
                prefix = slow.readline(8192)
                assert prefix and time.monotonic() < until, "large event missing"
                if b'"AssistantMessage"' in prefix and b"event-cut-716/" in prefix and not prefix.endswith(b"\n"):
                    break
                while not prefix.endswith(b"\n"):
                    prefix = slow.readline(8192)
                    assert prefix
            assert active.event("AssistantMessage")["event"]["AssistantMessage"] == event_payload
            while active.call("receipt", **target)["state"] == "accepted":
                assert time.monotonic() < until
                time.sleep(.02)
            assert active.call("receipt", **target)["state"] == "completed"
            proc.kill()
            proc.wait(timeout=8)
            tail = slow.read()
            assert b"\n" not in tail and len(prefix) + len(tail) < len(event_payload), len(tail)
            print(f"Cut event delivery after {len(prefix) + len(tail)} bytes, second window completed")
        active.events.close()
        again = stack.enter_context(subprocess.Popen(
            [binary, "--managed"], env=env, cwd=home, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))
        stack.callback(lambda: again.kill() if again.poll() is None else None)
        assert json.loads(again.stdout.readline())["generation"] != ticket["generation"]
        ticket = json.loads((cfg / "desktop.ticket").read_text())
        recovered = Window(root=str(root), id=sid)
        replay = recovered.call("command", **target, payload=prompt)
        assert replay["state"] == "completed" and replay["turn"] == first["turn"]
        view = recovered.call("recover_view", path=str(root), id=sid)
        assert [m["content"] for m in view["history"] if m["role"] == "assistant"] == [event_payload]
        assert sum("cut-during-event" in req for req in plugin_requests) == 1
        recovered.events.close()
        again.terminate()
        assert again.wait(timeout=12) == 0
        print("Recovered a torn event with one provider call and one committed reply")
        sys.exit(0)
    if cli.automations:
        window = Window(root=str(root), new_window=True)
        task = window.call("automation_save", payload=dict(
            name="Stop fixture", workspace=str(root), prompt="hold-for-steer",
            schedule=dict(kind="every", interval_secs=3600), enabled=True))["task"]
        target = dict(id=task["id"])
        run = window.call("automation_run_now", payload=target)["run"]
        try:
            assert steer_started.wait(timeout=8), (window.call("automation_runs"), str(plugin_requests)[-400:])
            window.call("automation_toggle", payload=dict(target, enabled=False))
            window.call("automation_stop", payload=dict(target, run_id="stale"), error=True)
            active = window.call("automation_list")
            assert active["active_runs"][task["id"]]["run_id"] == run["run_id"]
            window.call("automation_stop", payload=dict(target, run_id=run["run_id"]))
            for _ in range(100):
                state = window.call("automation_list")
                if not state["running_ids"]:
                    break
                time.sleep(.05)
            assert not state["running_ids"], state
            assert window.call("automation_runs")["runs"][0]["status"] == "cancelled"
            assert state["tasks"][0]["consecutive_failures"] == 0
            assert not window.call("automation_list")["tasks"][0]["enabled"]
        finally:
            release_steer.set()
        proc.terminate()
        assert proc.wait(timeout=12) == 0
        print("Stopped an active automation while preserving the disabled task setting")
        sys.exit(0)
    if cli.sandbox_plugins:
        import plugin_runtime
        upgrading = plugin_runtime.exercise(stack, Window, root, cfg, profile, plugin_requests,
                                           sandbox=True, require_wasm=cli.require_wasm)
        if not upgrading:
            proc.terminate()
        assert proc.wait(timeout=12)==0
        sys.exit(0)
    a = Window()
    check_editor_boundary(cfg)
    assert not a.call("workspace_info")["root"]
    assert a.call("workspace_info")["runtime"]["pid"] == proc.pid
    original_config = model_config.read_bytes()
    for directory in (home, profile, cfg, profile / "data"):
        assert a.call("workspace_setup", path=str(directory))["path"] == str(directory)
        # The project setup form can also save a directory grant on open.
        links = [dict(path=str(home), access="read")] if directory == cfg else []
        view = a.call("switch_workspace", path=str(directory),
                      payload={"links": dict(before=[], after=links)})
        assert view["root"] == str(directory) and view["active"] > 0, view
        assert a.call("workspace_info")["root"] == str(directory)
        restored = Window(root=str(directory), id=view["active"])
        assert restored.session["selection"]["root"] == str(directory)
        assert restored.call("linked_roots", path=str(directory)) == links
        restored.disconnect()
    assert model_config.read_bytes() == original_config
    a.call("switch_workspace", path=str(model_config), error=True)
    # Grant, change and revoke the same directories through desktop IPC.
    for directory in (home, profile, cfg):
        grant = dict(path=str(directory), access="read")
        assert a.call("link_root", path=str(root), payload=grant) == [grant]
        grant["access"] = "readwrite"
        assert a.call("set_link_access", path=str(root), payload=grant) == [grant]
        assert a.call("linked_roots", path=str(root)) == [grant]
        assert not a.call("unlink_root", path=str(root), payload=grant)
    empty = home / "empty-session-test"
    empty.mkdir()
    first = a.call("switch_workspace", path=str(empty))["active"]
    deleted = a.call("delete", path=str(empty), id=first)
    assert deleted["deleted"] == first and deleted["active"] == 0, deleted
    assert a.call("workspace_info")["active"] == 0
    second = a.call("new", path=str(empty))["active"]
    assert second > first
    archived = a.call("archive", path=str(empty), id=second, payload=dict(archived=True))
    assert archived["switched"] and archived["active"] == 0, archived
    # Leave a real next session, then fail only the post-delete last_active write.
    a.call("archive", path=str(empty), id=second, payload=dict(archived=False))
    doomed = a.call("new", path=str(empty))["active"]
    record, = (p for p in (profile / "data/conversations").rglob("workspace.json")
               if json.loads(p.read_text())["root"] == str(empty))
    with write_failure.block_replace(record):
        removed = a.call("delete", path=str(empty), id=doomed)
        assert removed["deleted"] == doomed and removed["active"] == 0 and removed["view_failed"], removed
        assert a.call("workspace_info")["active"] == 0
    a.call("open", path=str(empty), id=doomed, error=True)
    assert a.call("open", path=str(empty), id=second)["active"] == second
    active = a.call("switch_workspace", path=str(root))["active"]
    assert active > 0
    a.call("workspace_changes", path=str(profile), error=True)
    a.call("subagent_transcript", path=str(profile), id=active, payload={"child_id":1}, error=True)
    a.call("subagent_transcript", path=str(root), id=active + 99999, payload={"child_id":1}, error=True)
    b = Window()
    assert b.call("workspace_info")["active"] == active
    # Migrate once, without replacing newer keys or trusting a renderer path.
    op = "desktop_preferences"
    layout, dock = "husk.layout.v1", "husk.dock.v1"
    legacy = {"action": "load", "legacy": {layout: "old", dock: "saved"}}
    a.call(op, payload=dict(action="set", key=layout, value="new"))
    assert b.call(op, payload=legacy) == {layout: "new", dock: "saved"}
    conflict = b.call(op, payload=dict(action="set", key=layout, value="stale", base=dict(value=None)))
    assert conflict == {"conflict": "new"}
    b.call(op, payload=dict(action="set", key=dock, value=None, base=dict(value="saved")))
    assert a.call(op, payload=dict(action="set", key=dock, value="old", base=dict(value="saved"))) == {"conflict": None}
    a.call(op, payload=dict(action="set", key="../config/config.toml", value="bad"), error=True)
    assert a.call(op, payload=legacy) == {layout: "new"}
    prefs_path = profile / "native/preferences.json"
    stored = prefs_path.read_bytes()
    assert json.loads(stored) == {"imported": True, "values": {layout: "new"}}
    prefs_path.rename(prefs_path.with_suffix(".bak"))
    prefs_path.symlink_to(prefs_path.with_suffix(".bak"))
    a.call(op, payload=legacy, error=True)
    assert prefs_path.read_bytes() == stored
    prefs_path.unlink()
    prefs_path.with_suffix(".bak").rename(prefs_path)
    saved=a.call("get_default_prefs")
    enabled = saved["script_tool_enabled"]
    a.call("script_tool_default", payload=not enabled)
    assert b.call("get_default_prefs")["script_tool_enabled"] == (not enabled)
    b.call("execution_default", payload="code_mode" if enabled else "react")
    assert a.call("get_default_prefs") == saved
    b.call("set_default_prefs", payload={"script_tool_enabled": not enabled})
    assert a.call("get_default_prefs")["script_tool_enabled"] == (not enabled)
    a.call("set_default_prefs", payload={"script_tool_enabled": enabled})
    alternate="build" if saved["default_workspace_mode"]!="build" else "office"
    a.call("set_default_prefs",payload={"default_workspace_mode":alternate,"sandbox_network":"invalid"},error=True)
    assert b.call("get_default_prefs")==saved,"reject an invalid preference patch as a unit"
    a.call("set_default_prefs",payload={"approval_timeout_secs":43,"notification_sound":False})
    b.call("set_default_prefs",payload={"question_timeout_secs":54})
    prefs=a.call("get_default_prefs")
    assert prefs["approval_timeout_secs"]==43 and prefs["question_timeout_secs"]==54 and not prefs["notification_sound"]
    b.call("set_default_prefs",payload={name:saved[name] for name in ("approval_timeout_secs","question_timeout_secs","notification_sound")})
    assert saved==a.call("get_default_prefs")
    second = b.call("new", path=str(root))["active"]
    assert second != active
    assert a.call("workspace_info")["active"] == active
    assert a.call("sidebar")["active"]["row"]["id"] == active
    assert b.call("sidebar")["active"]["row"]["id"] == second
    a.call("command", path=str(root), id=second, payload={"Prompt": {"text": "wrong"}}, error=True)
    assert a.call("model_info")["active_model"] == "m"
    runtime=a.call("workspace_info")["runtime"]
    status=a.call("execution",path=str(root),id=active)
    if sys.platform == "linux" and not env.get("HUSK_CODE_MODE_CGROUP"):
        # The clean profile requests Code Mode. With no delegation this
        # must take the explicit fallback path, never an unconfined worker.
        assert "HUSK_CODE_MODE_CGROUP" in (runtime["worker_issue"] or ""), runtime
        assert status["script_tool_requested"] and status["requested_strategy"] == "code_mode", status
        assert status["fallback_reason"] == "runtime_unavailable", status
        print("Missing cgroup delegation reported before Worker startup")
    if runtime["worker_issue"]:
        assert not status["runtime_available"]
        if status["script_tool_requested"]:
            assert status["execution_strategy"]=="react" and status["fallback_detail"]==runtime["worker_issue"]
        a.call("strategy",path=str(root),id=active,payload={"strategy":"code_mode"},error=True)
    else:
        assert status["runtime_available"],status
    assert a.call("config_path") == str(model_config)
    assert a.call("get_app_config")["path"] == a.call("config_path")
    assert "local-test-secret" not in str(a.call("get_app_config"))
    b.call("open", path=str(root), id=active)
    msg = dict(path=str(root), id=active, payload={"Prompt": {"text": "from desktop"}}, request_id="one")
    b.call("window_focus")
    first = a.call("command", **msg)
    assert first["turn"] == a.call("command", **msg)["turn"]
    for w in [a, b]:
        ev = w.event("AssistantMessage")
        assert ev["root"] == str(root) and ev["session"] == active and "window reply" in str(ev)
        assert ev["native_feedback"]==(w is b)
    a.call("window_focus")
    for _ in range(100):
        if not b.call("stream_status", id=active, path=str(root))["stream"]["running"]:
            break
        time.sleep(.05)
    assert "window reply" in str(b.call("recover_view", id=active, path=str(root)))
    assert turns == ["m"], turns
    receipt = a.call("receipt", id=active, path=str(root), payload={"request_id":"one"})
    assert receipt["state"] == "completed" and receipt["turn"] == first["turn"]
    a.call("receipt", id=active, path=str(other), payload={"request_id":"one"}, error=True)
    a.call("command", **dict(msg, payload={"Prompt": {"text":"change"}}), error=True)
    # Open a real editor connection. The full desktop may follow its one
    # public transcript and only obtains a new actor after the editor exits.
    editor = stack.enter_context(subprocess.Popen([binary.with_name("husk-acp"), "--workspace",root],
        cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE))
    stack.callback(lambda: editor.kill() if editor.poll() is None else None)
    def rpc(method, **params):
        editor.stdin.write(line(dict(jsonrpc="2.0",id=1,method=method,params=params)))
        editor.stdin.flush()
        while True:
            answer=json.loads(editor.stdout.readline())
            if answer.get("id")==1:
                return answer["result"]
    rpc("initialize",protocolVersion=1)
    sid=rpc("session/new",cwd=str(root),mcpServers=[])["sessionId"]
    rpc("session/prompt",sessionId=sid,prompt=[dict(type="text",text="from editor")])
    summary=a.call("sidebar")
    row=next((r for r in summary["recents"] if r["row"]["title"].startswith("[ACP]")),None)
    assert row, "editor session must appear without waiting for the sidebar cache TTL"
    ed=row["row"]["id"]
    opened=b.call("open",path=str(root),id=ed)
    assert opened["editor_active"] and "window reply" in str(opened)
    assert opened["usage"]["session_cost"] == dict(total=.25, partial=False), opened["usage"]
    b.call("command",path=str(root),id=ed,payload={"Prompt":{"text":"occupied"}},error=True)
    b.call("delete",path=str(root),id=ed,error=True)
    edits = [("pin", dict(pinned=True)), ("pin_global", dict(pinned=True)),
             ("archive", dict(archived=True)), ("rename", dict(title="Desktop"))]
    for op, data in edits:
        b.call(op, path=str(root), id=ed, payload=data,error=True)
        a.call(op, path=str(root), id=ed, payload=data,error=True)
    rpc("session/prompt",sessionId=sid,prompt=[dict(type="text",text="editor second")])
    for _ in range(2):
        event=b.event("AssistantMessage")
        assert event["session"]==ed and event["editor"] and event["sequence"]>0
        assert not event["native_feedback"]
    editor.stdin.close()
    assert editor.wait(timeout=8)==0
    for _ in range(80):
        view=b.call("recover_view",path=str(root),id=ed)
        if not view["editor_active"]:
            break
        time.sleep(.05)
    assert not view["editor_active"] and "editor second" in str(view)
    assert view["usage"]["session_cost"] == dict(total=.50, partial=False), view["usage"]
    for op, data in edits:
        b.call(op,path=str(root),id=ed,payload=data)
    b.call("archive",path=str(root),id=ed,payload=dict(archived=False))
    b.call("open",path=str(root),id=ed)
    assert b.call("command",path=str(root),id=ed,payload={"Prompt":{"text":"take over"}},request_id="takeover")["state"]=="accepted"
    assert b.event("AssistantMessage")["session"]==ed
    for _ in range(100):
        if not b.call("stream_status", path=str(root), id=ed)["stream"]["running"]:
            break
        time.sleep(.05)
    usage = b.call("recover_view",path=str(root),id=ed)["usage"]
    assert usage["session_cost"] == dict(total=.75, partial=False), usage
    print("ACP costs persisted across two prompts and desktop takeover")
    b.call("switch_workspace", path=str(other))
    assert a.call("workspace_info")["root"] == str(root)
    assert b.call("workspace_info")["root"] == str(other)
    watcher=Window(root=str(other),id=b.call("workspace_info")["active"])
    subject=dict(id=watcher.session["selection"]["active"],path=str(other))
    watcher.call("window_focus")
    watcher.call("command",**subject,payload={"SetPermissionMode":{"mode":"default"}})
    a.call("set_default_prefs",payload={"approval_timeout_secs":1})
    time.sleep(.16)
    watcher.call("command",**subject,payload={"Prompt":{"text":"check-live-timeout"}},request_id="live-timeout")
    asked=watcher.event("ApprovalRequested")
    expired=watcher.event("ApprovalTimedOut")
    assert asked["root"]==expired["root"]==str(other)
    assert asked["native_feedback"] and expired["native_feedback"]
    assert not (other/"never-approved.txt").exists()
    a.call("set_default_prefs",payload={"approval_timeout_secs":saved["approval_timeout_secs"]})
    watcher.events.close()
    print("Cross-project timeout reached a live actor")
    if a.call("memory_overview")["semantic_available"]:
        assert not saved["semantic_recall"]
        a.call("set_default_prefs",payload={"semantic_recall":True, "memory_enabled":True})
        assert download_started.wait(5)
        draining=a.call("upgrade_begin")
        assert any(item["reason"]=="semantic model load" for item in draining["blockers"]),draining
        a.call("upgrade_commit",payload=draining,error=True)
        b.call("semantic_retry",error=True)
        b.call("semantic_cancel")
        download_release.set()
        for _ in range(100):
            if a.call("semantic_progress")["phase"]=="idle":break
            time.sleep(.03)
        assert a.call("semantic_progress")["phase"]=="idle"
        a.call("upgrade_abort",payload=draining)
        b.call("set_default_prefs",payload={"notification_sound":saved["notification_sound"]})
        Window(root=str(other)).events.close()
        time.sleep(.15)
        assert len(downloads)==1,"a cancelled model load was restarted by another window"
        b.call("set_default_prefs",payload={"semantic_recall":False,"memory_enabled":saved["memory_enabled"]})
        print("Semantic load blocks shutdown, cancellation and unrelated settings OK")
    original=a.call("get_app_config")
    stale=b.call("get_app_config")
    config=original["config"]
    config["providers"]["test"]["models"].append(dict(id="new",name="New"))
    alternate = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Provider))
    threading.Thread(target=alternate.serve_forever, daemon=True).start()
    stack.callback(alternate.shutdown)
    config["providers"]["alternate"] = dict(
        kind="openai_completions", base_url=f"http://127.0.0.1:{alternate.server_port}/v1",
        api_key="alternate-secret", models=[dict(id="m", name="m", cost=dict(input=500, output=1000))])
    saved=a.call("save_app_config",payload={"config":config,"revision":original["revision"]})
    assert saved["revision"]!=original["revision"]
    b.call("save_app_config",payload={"config":stale["config"],"revision":stale["revision"]},error=True)
    assert "new" in str(b.call("model_info"))
    assert "local-test-secret" in model_config.read_text()
    assert "alternate-secret" not in str(b.call("get_app_config"))
    assert not (cfg / "config.toml").exists()
    print("Cross-project model reload and stale settings rejection OK")
    import model_switch
    verify_billing = model_switch.exercise(Window, root, metered_calls)
    # Scoped grants bind to content, not the filename or the previous
    # desktop trust store. Pure commands do not launch a child.
    plugin=root/".husk"/"plugins/short"
    plugin.mkdir(parents=True)
    manifest=plugin/"manifest.json"
    info=dict(id="short",name="Short",capabilities={"commands":[dict(name="ask",description="Ask",action="prompt:original")]})
    manifest.write_bytes(line(info))
    def plugin_row(window):
        return next(p for p in window.call("agent_overview")["plugins"] if p["id"]=="short")
    def grant(window,row,scope="workspace",error=False,enabled=True):
        return window.call("set_plugin_enabled",payload=dict(id="short",grantTarget=row["grantTarget"],source=row["dir"],revision=row["revision"],epoch=row["epoch"],enabled=enabled,scope=scope),error=error)
    stale=plugin_row(a)
    assert not stale["enabled"] and not a.call("plugin_commands")
    manifest.write_bytes(line(dict(info,name="Edited")))
    grant(a,stale,error=True)
    previous=plugin_row(a)
    grant(b,previous,"client",error=True)
    a.call("open",path=str(root),id=second)
    grant(a,previous,"session",error=True)
    a.call("open",path=str(root),id=active)
    grant(a,plugin_row(a),"client")
    assert a.call("plugin_commands")[0]["qualified"]=="short:ask"
    b.call("switch_workspace",path=str(root))
    assert not b.call("plugin_commands")
    grant(b,plugin_row(b),enabled=False,error=True)
    grant(a,plugin_row(a),enabled=False)
    grant(a,plugin_row(a),"session")
    assert a.call("plugin_commands")
    b.call("open",path=str(root),id=second)
    assert not b.call("plugin_commands")
    grant(a,plugin_row(a),enabled=False)
    grant(a,plugin_row(a))
    assert b.call("plugin_commands")
    b.call("switch_workspace",path=str(other))
    assert not b.call("plugin_commands")
    import plugin_runtime
    plugin_runtime.exercise(stack, Window, root, cfg, profile, plugin_requests,
                            require_wasm=cli.require_wasm)
    public=a.call("device_settings",payload={"kind":"browser","action":"get"})
    assert public["legacy"] and public["config"]["disableCursor"] and "legacy.invalid" not in str(public)
    device_window.exercise(stack,Window,connect,root,native)
    stored=json.loads((native/"browser.json").read_text())
    assert stored["legacyAccount"]=="legacy.invalid" and "disableHighlight" not in stored
    computer=dict(kind="computer",action="get")
    previous=a.call("device_settings",payload=computer)["config"]
    disabled=a.call("device_settings",payload=dict(computer,action="save",config=dict(previous,enabled=False)))["config"]
    # Do not let a renderer choose an old credential to delete.
    a.call("device_settings",payload=dict(kind="browser",action="save",config=dict(a.call("device_settings",payload={"kind":"browser","action":"get"})["config"],endpoint="malicious")),error=True)
    # Navigation remains independent. Fork and delete use the actual window
    # dispatcher, including same-number stale targets and the final receipt.
    for op in ("new","open","fork","delete"):
        a.call(op,path=str(other),id=active,error=True)
    clone=a.call("fork",path=str(root),id=active)["id"]
    assert clone>active and "window reply" in str(a.call("recover_view",id=clone,path=str(root)))
    stale_view=Window(root=str(root),id=clone)
    removed=a.call("delete",path=str(root),id=clone)
    assert stale_view.call("workspace_info")["active"]==0
    stale_view.call("command",path=str(root),id=clone,payload={"Prompt":{"text":"stale"}},error=True)
    stale_view.events.close()
    # Rebinding must not silently select the last active conversation, or
    # create one. In particular, a stale command must not gain a new target.
    absent=Window(root=str(root),id=clone,resume=True)
    assert absent.call("workspace_info")["active"]==0
    assert absent.call("workspace_info")["root"]==str(root)
    absent.call("command",path=str(root),id=clone,payload={"Prompt":{"text":"stale"}},error=True)
    absent.events.close()
    empty=Window(resume=True)
    assert not empty.call("workspace_info")["root"]
    empty.events.close()
    missing=Window(root=str(home/"gone"),id=5,resume=True)
    assert not missing.call("workspace_info")["root"]
    missing.events.close()
    assert removed["deleted"]==clone and removed["active"]!=clone
    a.call("delete",path=str(root),id=clone,error=True)
    assert a.call("open",path=str(root),id=active)["active"]==active
    extra=Window(root=str(root),new_window=True)
    target=dict(path=str(root),id=extra.session["selection"]["active"])
    def settled(key, expected="completed"):
        until = time.monotonic() + 10
        while True:
            receipt = extra.call("receipt", **target, request_id=key)
            if receipt["state"] != "accepted":
                assert receipt["state"] == expected, (key, receipt)
                if expected in ("dispatched", "queued") or not extra.call("stream_status", **target)["stream"]["running"]:
                    return receipt
            assert time.monotonic() < until, (key, receipt)
            time.sleep(.04)

    def replay(key, command, expected="completed"):
        args=dict(**target,payload=command,request_id=key)
        first=extra.call("command",**args)
        assert first and first["turn"]==extra.call("command",**args)["turn"], (key,first)
        extra.call("command",**dict(args,payload={"Prompt":{"text":"different"}}),error=True)
        if expected is not None:
            assert settled(key, expected)["turn"] == first["turn"]
        return first
    # Four incomplete senders cannot reserve more memory or block controls.
    with ExitStack() as uploads:
        for _ in range(4):
            s=uploads.enter_context(connect())
            write_all(s, line(dict(op="upload",size=65536)))
            assert json.loads(s.readline())=={"ready":True}
        for size in [1,65536,4194305]:
            with connect() as s:
                write_all(s, line(dict(op="upload",size=size)))
                assert "error" in json.loads(s.readline())
        assert extra.call("workspace_info")["active"]==target["id"]
        s=uploads.enter_context(connect())
        write_all(s, line(dict(op="upload",size=4194305)))
        assert "error" in json.loads(s.readline())
    time.sleep(.1)
    with connect() as s:
        write_all(s, line(dict(op="upload",size=65536)))
        assert json.loads(s.readline())=={"ready":True}
        write_all(s, (32769).to_bytes(4,"big"))
        assert not s.read(1)
    huge="长粘贴\\\n"*8600+"end-of-message-661"
    controls.clear()
    replay("large",{"Prompt":{"text":huge}})
    assert any("end-of-message-661" in r for r in plugin_requests)
    replay("start",{"Prompt":{"text":"control-check"}})
    assert extra.call("recover_view", **target)["history"][-1]["content"] == "control reply 1"
    retry=replay("retry","Retry")
    after_retry = extra.call("recover_view", **target)["history"]
    assert [(m["role"], m["content"]) for m in after_retry if m["role"] != "system"] == [
        ("user", huge), ("assistant", "window reply"), ("user", "control-check"), ("assistant", "control reply 2")]
    undo_file = root / "undo-proof.txt"
    assert not undo_file.exists()
    patch = replay("patch", {"Prompt": {"text": "undo-proof"}}, expected=None)
    review = extra.event("ApprovalRequested")
    assert review["session"] == target["id"] and review["root"] == target["path"]
    assert not undo_file.exists()
    extra.call("command", **target, payload={"ToolDecision": {
        "request_id": review["event"]["ApprovalRequested"]["request_id"], "approved": True}})
    assert settled("patch")["turn"] == patch["turn"]
    assert undo_file.read_bytes() == b"undo me\n"
    replay("undo","UndoLastTurn")
    assert not undo_file.exists(), "undo did not remove the generated file"
    replay("idle-steer",{"Steer":{"text":"one idle steer"}})
    # A child that has already exited cannot accept steering. Once admitted,
    # its cancelled delivery is terminal, even across a Core replacement.
    def child_steer(child_id, text="follow up"):
        return dict(**target, request_id="missing-child",
                    payload={"SteerChild": {"child_id": child_id, "text": text}})

    extra.call("command", **child_steer(42), error=True)
    cancelled = extra.call("receipt", **target, request_id="missing-child")
    assert cancelled["operation"] == "steer_child" and cancelled["state"] == "cancelled"
    assert extra.call("command", **child_steer(42)) == cancelled
    extra.call("command", **child_steer(43), error=True)
    extra.call("command", **child_steer(42, "changed"), error=True)
    busy = replay("busy",{"Prompt":{"text":"hold-for-steer"}},expected=None)
    assert steer_started.wait(timeout=8), "model did not receive busy prompt"
    extra.call("command", **target, payload={"SteerChild":{"child_id":1,"text":"/clear"}},
               request_id="invalid-child", error=True)
    extra.call("receipt", **target, request_id="invalid-child", error=True)
    prompt = "promote only once"
    replay("to-steer", {"Enqueue":{"text":prompt}}, expected="queued")
    queued = extra.call("recover_view", **target)
    promote = dict(expected=[prompt], index=0, revision=queued["queue_revision"])
    extra.call("command", **target, payload={"PromoteQueued":dict(promote,revision=0)},
               request_id="stale-steer", error=True)
    assert extra.call("recover_view", **target)["queued_prompts"] == [prompt]
    promoted = replay("promote", {"PromoteQueued":promote}, expected="dispatched")
    assert promoted["state"]=="dispatched", promoted
    assert not extra.call("recover_view", **target)["queued_prompts"]
    live=replay("live-steer",{"Steer":{"text":"one live steer"}}, expected="dispatched")
    assert live["state"]=="dispatched",live
    release_steer.set()
    assert settled("busy")["turn"] == busy["turn"]
    expected_controls = [["control-check"], ["control-check"], ["undo-proof"], ["one idle steer"],
                         ["hold-for-steer"], [prompt, "The user interrupted: one live steer"]]
    assert controls == expected_controls, controls
    steered = extra.call("recover_view", **target)
    assert not steered["queued_prompts"]
    assert [m["content"] for m in steered["history"] if m["role"] == "user"] == [
        huge, "control-check", "undo-proof", "one idle steer", "hold-for-steer", *expected_controls[-1]]
    assert steered["history"][-1]["content"] == "window reply"
    extra.events.close()
    recovered_owner=Window(root=str(root),id=active)
    a.call("window_focus")
    recovered_owner.call("window_focus")
    recovered_owner.disconnect()
    # The previous focused subscriber takes over when the owner leaves.
    observer=Window(root=str(root),id=active)
    while not a.incoming.empty(): a.incoming.get_nowait()
    a.call("command",path=str(root),id=active,payload={"Prompt":{"text":"focus switch"}},request_id="focus")
    update=a.event("AssistantMessage")
    assert update["native_feedback"]
    other_copy=observer.event("AssistantMessage")
    assert not other_copy["native_feedback"] and update["sequence"]==other_copy["sequence"]
    observer.events.close()
    print("Retry, undo, steering duplicate delivery and notification handoff OK")
    assert a.call("upgrade_status")["phase"]=="ready"
    change=a.call("upgrade_begin",payload={"timeout_ms":2000})
    assert change["phase"]=="draining"
    with connect() as pending:
        write_all(pending, line(dict(op="join", new_window=True)))
        assert "error" in json.loads(pending.readline()), "missing join rejection during drain"
    assert a.call("device_settings",payload=computer)["config"]==disabled
    a.call("device_settings",payload=dict(computer,action="save",config=disabled),error=True)
    a.call("new",path=str(root),error=True)
    never_opened=home/"during-maintenance"
    never_opened.mkdir()
    count=a.call("workspace_info")["runtime"]["loaded_workspaces"]
    a.call("switch_workspace",path=str(never_opened),error=True)
    assert a.call("workspace_info")["runtime"]["loaded_workspaces"]==count
    b.call("upgrade_abort",payload=change,error=True)
    b.call("command",path=str(other),id=b.call("workspace_info")["active"],payload={"Enqueue":{"text":"no"}},error=True)
    a.call("switch_workspace",path=str(root),payload={"links":[]},error=True)
    a.call("open",path=str(root),id=active,payload={"discard_conflict":True},error=True)
    a.call("upgrade_commit",payload={"ticket":"stale"},error=True)
    a.call("upgrade_abort",payload=change)
    assert b.call("upgrade_status")["phase"]=="ready"
    a.call("upgrade_begin",payload={"timeout_ms":250})
    time.sleep(.5)
    assert b.call("upgrade_status")["phase"]=="ready"
    coordinator = Window(root=str(root), id=active)
    abandoned = coordinator.call("upgrade_begin", payload={"timeout_ms":30000})
    coordinator.disconnect()
    deadline = time.monotonic() + 5
    while b.call("upgrade_status")["phase"] != "ready":
        assert time.monotonic() < deadline, "disconnect did not cancel upgrade"
        time.sleep(.02)
    b.call("upgrade_commit", payload=abandoned, error=True)
    # The last view may reconnect before retirement. Only untouched, detached
    # reservations are reclaimed on clean release. Preferences are user data.
    unused = Window(root=str(root),new_window=True)
    empty_id = unused.session["selection"]["active"]
    unused.disconnect()
    rejoin = Window(root=str(root),id=empty_id,resume=True)
    assert rejoin.session["selection"]["active"] == empty_id
    rejoin.disconnect()
    configured = Window(root=str(root),new_window=True)
    preference_id = configured.session["selection"]["active"]
    configured.call("command", path=str(root),id=preference_id,
                    payload={"SetPermissionMode":{"mode":"readOnly"}})
    time.sleep(.2)
    configured.disconnect()
    verify_reconnect = plugin_runtime.prepare_reconnect(stack, a)
    a.drain()
    assert proc.wait(timeout=10)==0
    assert json.loads((cfg/"retired.json").read_text())["generation"]==ticket["generation"]
    assert not (cfg/"desktop.ticket").exists() and not (cfg/"editor.ticket").exists()
    # Owner and DB locks must be gone before replacement.
    again=stack.enter_context(subprocess.Popen([binary,"--managed"],env=env,cwd=home,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE))
    stack.callback(lambda:again.kill() if again.poll() is None else None)
    assert json.loads(again.stdout.readline())["generation"]!=ticket["generation"]
    ticket=json.loads((cfg/"desktop.ticket").read_text())
    fresh=Window(root=str(root),id=active)
    verify_reconnect(fresh)
    verify_billing()
    gone=Window(root=str(root),id=empty_id,resume=True)
    assert gone.session["selection"]["active"] == 0, "unused reservation leaked after retirement"
    gone.events.close()
    kept=Window(root=str(root),id=preference_id,resume=True)
    assert kept.session["selection"]["active"] == preference_id
    kept.events.close()
    assert fresh.call("device_settings",payload=computer)["config"]==disabled
    policy_file=native/"computer.json"
    saved=policy_file.read_bytes()
    try:
        policy_file.write_bytes(b'{')
        fresh.call("device_settings",payload=computer,error=True)
        policy_file.unlink()
        policy_file.symlink_to(native/"browser.json")
        fresh.call("device_settings",payload=computer,error=True)
    finally:
        policy_file.unlink(missing_ok=True)
        policy_file.write_bytes(saved)
    assert fresh.call("plugin_commands")[0]["name"]=="ask"
    manifest.write_bytes(line(info))
    assert not fresh.call("plugin_commands"),"changed command must lose its grant"
    assert not plugin_row(fresh)["trusted"]
    assert fresh.call("receipt",path=str(root),id=active,request_id="one")["state"]=="completed"
    assert fresh.call("command",**msg)["turn"]==first["turn"]
    resumed=Window(root=str(root),id=target["id"])
    assert resumed.call("command", **target, payload="UndoLastTurn", request_id="undo")["state"] == "completed"
    assert resumed.call("command", **child_steer(42)) == cancelled
    assert resumed.call("command", **target, payload={"PromoteQueued":promote},
                        request_id="promote") == promoted
    assert resumed.call("command",**target,payload="Retry",request_id="retry")["turn"]==retry["turn"]
    assert resumed.call("command",**target,payload={"Steer":{"text":"one live steer"}},request_id="live-steer")["turn"]==live["turn"]
    restored = resumed.call("recover_view", **target)
    assert not restored["queued_prompts"] and restored["history"] == steered["history"]
    assert controls == expected_controls and not undo_file.exists()
    resumed.events.close()
    assert turns==["m"]
    if cli.soak:
        from soak import exercise
        exercise(Window, fresh, home, again.pid, load_turns)
    # A separate request to stop the service is not rescinded by abandoning
    # an upgrade. Keep one subscription open until the signal has been handled.
    diagnostic = stack.enter_context(connect(str(root)))
    last_upgrade = fresh.call("upgrade_begin")
    again.terminate()
    until = time.monotonic() + 4
    while not fresh.call("upgrade_status")["shutdown_requested"]:
        assert time.monotonic() < until
        time.sleep(.025)
    assert fresh.call("upgrade_abort", payload=last_upgrade)["phase"] == "draining"
    assert fresh.call("upgrade_status")["phase"] == "draining"
    fresh.call("new", path=str(root), error=True)
    # Neither idle connections nor ongoing read-only polling may reset the
    # shutdown grace period. Keep sending status queries until Core closes.
    def observe_shutdown():
        end = time.monotonic() + 10
        count = 0
        while again.poll() is None and time.monotonic() < end:
            try:
                fresh.call("workspace_info")
                count += 1
            except (OSError, ValueError, AssertionError):
                # The listener can disappear during the handshake or reply.
                break
            time.sleep(.005)
        return count

    from concurrent.futures import ThreadPoolExecutor
    with ThreadPoolExecutor(max_workers=3) as readers:
        pending = [readers.submit(observe_shutdown) for _ in range(3)]
        assert again.wait(timeout=10)==0
        assert sum(thread.result() for thread in pending) > 0
    assert diagnostic.readline() == b""
    until = time.monotonic() + 2
    while fresh.incoming.get(timeout=max(.1,until-time.monotonic())).get("control") != "shutdown":
        assert time.monotonic() < until
    fresh.events.close()
    assert json.loads((cfg/"retired.json").read_text())["generation"] == ticket["generation"]
    print("Empty reservation cleanup, preference retention and shutdown under active polling OK")
    print("Full desktop window API, shared actor, fanout, isolation and restart safety OK")
