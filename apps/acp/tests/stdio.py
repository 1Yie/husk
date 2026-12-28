"""Offline ACP wire test. Uses a temporary workspace and loopback SSE provider."""
import argparse
import json
import os
import signal
import socket
from contextlib import ExitStack
import queue
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

if not __debug__:
    raise SystemExit("ACP integration checks require Python assertions")

parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
parser.add_argument("binary", type=Path)
parser.add_argument("--core", action="store_true")
cases = parser.add_mutually_exclusive_group()
for case in ("mcp", "crash", "drain", "replay"):
    cases.add_argument("--" + case, dest="case", action="store_const", const=case)
cli = parser.parse_args()
if cli.case in ("crash", "drain", "replay") and not cli.core:
    parser.error("--crash, --drain and --replay require --core")

MCP = """
import json, sys
# Even an explicitly granted stdio server cannot inspect another Husk profile.
for path in sys.argv[1:]:
    try:
        with open(path, "rb") as probe:
            probe.read(1)
    except OSError:
        continue
    raise RuntimeError("Private application state was visible")
for line in sys.stdin:
    req = json.loads(line)
    if "id" not in req:
        continue
    result = {}
    if req["method"] == "initialize":
        result = dict(protocolVersion=req["params"]["protocolVersion"],
                      capabilities={"tools": {}}, serverInfo=dict(name="fixture", version="1"))
    elif req["method"] == "tools/list":
        result = dict(tools=[dict(name="fixture_echo", description="Echo",
                                  inputSchema={"type":"object","properties":{}})])
    elif req["method"] == "tools/call":
        result = dict(content=[dict(type="text", text="fixture reply")])
    print(json.dumps(dict(id=req["id"], jsonrpc="2.0", result=result)), flush=True)
"""
grant = dict(command=sys.executable, args=["-I", "-c", MCP])
requests = []
waiting = threading.Event()


def prompt_calls(prompt):
    # Title and memory extraction are separate background model requests.
    def main_call(last):
        return last == prompt or (isinstance(last, list) and bool(last) and last[-1].get("text") == prompt)
    return sum(main_call(r["messages"][-1]["content"]) for r in requests)


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        requests.append(body)
        last = body["messages"][-1]
        prompt = last["content"] if last["role"] == "user" else ""
        if prompt == "wait" or (cli.case == "crash" and last["role"] == "tool"):
            waiting.set()
            self.connection.settimeout(8)
            self.connection.recv(1)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunks = [{"content": "hello "}, {"content": "world"}]
        stop = "stop"
        if prompt in ("write", "deny", "cancel", "escape", "mcp", "shell", "plan_write", "readonly", "accept", "noask", "auto", "full"):
            path = "../escaped" if prompt == "escape" else prompt
            patch = f"*** Begin Patch\n*** Add File: {path}\n+approved\n*** End Patch"
            fn = {"name": "apply_patch", "arguments": json.dumps({"patch": patch})}
            if prompt == "mcp":
                fn = {"name": "fixture__fixture_echo", "arguments": "{}"}
            if prompt == "shell":
                fn = {"name": "bash", "arguments": json.dumps({"command": "printf sandbox-ok"})}
            chunks = [{"tool_calls": [{"index": 0, "id": "call_" + prompt,
                                       "type": "function", "function": fn}]}]
            stop = "tool_calls"
        for delta in [{"role": "assistant"}, *chunks, {}]:
            choice = {"index": 0, "delta": delta, "finish_reason": None if delta else stop}
            data = {"id": "local", "object": "chat.completion.chunk", "created": 1,
                    "model": body["model"], "choices": [choice]}
            self.wfile.write(f"data: {json.dumps(data)}\n\n".encode())
            if prompt == "first" and delta.get("content") == "hello ":
                self.wfile.flush()
                time.sleep(0.2)
        self.wfile.write(b"data: [DONE]\n\n")


def verify_crash_recovery(sid, state, written):
    assert not state["editor_active"]
    history = state["history"]
    assert [m["role"] for m in history] == ["user", "assistant", "tool"], history
    assert history[0]["content"] == "write"
    call, = history[1]["tool_calls"]
    assert call["function"]["name"] == "apply_patch"
    result = history[2]
    assert result["tool_call_id"] == call["id"] == "call_write"
    assert not result.get("is_error") and "+approved" in result["content"]
    transmitted, = [r["messages"][-1] for r in requests if r["messages"][-1]["role"] == "tool"]
    assert transmitted["tool_call_id"] == call["id"] and transmitted["content"] == result["content"]
    assert (root / "write").read_bytes() == b"approved\n"
    assert prompt_calls("write") == 1

    # The desktop can continue the interrupted transcript without running
    # the saved patch again, even when it replays its own new request.
    assert request("attach", id=sid)["result"]["id"] == sid
    args = dict(text="continue-after-crash", request_id="takeover")
    turn = request("prompt", **args)["result"]["turn"]
    deadline = time.monotonic() + 10
    while True:
        receipt = request("receipt", request_id=args["request_id"])["result"]
        if receipt["state"] != "accepted":
            break
        assert time.monotonic() < deadline, receipt
        time.sleep(.04)
    assert receipt["state"] == "completed" and receipt["turn"] == turn
    assert request("prompt", **args)["result"] == receipt
    # Desktop prepends its own system prompt and adds an interruption notice.
    after = [row for row in request("inspect", id=sid)["result"]["history"]
             if row["role"] != "system"]
    assert after[:len(history)] == history
    assert [(row["role"], row["content"]) for row in after[len(history):]] == [
        ("user", args["text"]), ("assistant", "hello world")]
    assert prompt_calls("write") == prompt_calls(args["text"]) == 1
    assert sum(r["messages"][-1]["role"] == "tool" for r in requests) == 1
    current = (root / "write").stat()
    assert (current.st_ino, current.st_mtime_ns) == (written.st_ino, written.st_mtime_ns)
    assert (root / "write").read_bytes() == b"approved\n"


def check(proc, root):
    inbox = queue.Queue()
    def read():
        for line in proc.stdout:
            inbox.put(line)
        inbox.put(None)
    threading.Thread(target=read, daemon=True).start()

    def send(**data):
        print(json.dumps(dict(jsonrpc="2.0", **data)), file=proc.stdin, flush=True)

    def recv():
        line = inbox.get(timeout=10)
        assert line and "local-test-secret" not in line, line
        return json.loads(line)

    def rpc(method, error=False, **params):
        send(id=1, method=method, params=params)
        reply = recv()
        assert reply.get("id") == 1 and ("error" in reply) == error, reply
        return reply.get("result")

    def start(sid, text, id=2):
        send(id=id, method="session/prompt", params=dict(
            sessionId=sid, prompt=[dict(type="text", text=text)]))

    def finish(sid, permission=None, id=2, streaming=False):
        chunks, statuses, asked = [], [], False
        while True:
            msg = recv()
            if "method" not in msg:
                assert msg["id"] == id and "result" in msg, msg
                assert msg["result"]["stopReason"] == ("cancelled" if permission == "cancel" else "end_turn"), msg
                if permission != "cancel":
                    assert "".join(chunks) == "hello world", chunks
                if streaming:
                    assert len(chunks) >= 2, chunks
                if permission:
                    assert asked, statuses
                return statuses
            if msg["method"] == "$/cancel_request":
                assert permission == "cancel"
                continue
            params = msg["params"]
            assert params["sessionId"] == sid, params
            if msg["method"] == "session/request_permission":
                assert permission and not asked, msg
                asked = True
                assert not (root / "write").exists()
                if permission == "cancel":
                    send(method="session/cancel", params=dict(sessionId=sid))
                else:
                    send(id=msg["id"], result=dict(outcome=dict(outcome="selected", optionId=permission)))
                continue
            update = params["update"]
            if update["sessionUpdate"] == "agent_message_chunk":
                chunks.append(update["content"]["text"])
            if update["sessionUpdate"] == "tool_call":
                statuses.append(update.get("status", "pending"))
            elif "status" in update:
                statuses.append(update["status"])

    assert rpc("initialize", protocolVersion=1)["protocolVersion"] == 1
    new = dict(cwd=str(root), mcpServers=[])
    if cli.case == "crash":
        sid = rpc("session/new", **new)["sessionId"]
        start(sid, "write")
        while True:
            message = recv()
            assert "method" in message, message
            if message["method"] == "session/request_permission":
                assert message["params"]["sessionId"] == sid and not (root / "write").exists()
                send(id=message["id"], result=dict(outcome=dict(outcome="selected", optionId="allow")))
                break
        assert waiting.wait(8)
        assert (root / "write").read_bytes() == b"approved\n"
        written = (root / "write").stat()
        core.kill()
        assert core.wait(5) == -signal.SIGKILL
        return written
    if cli.case == "drain":
        sid = rpc("session/new", **new)["sessionId"]
        desktop_id = request("create")["result"]["id"]
        assert request("queue", expected=[], items=["a", "b", "a"], revision=0)["result"]
        core.send_signal(signal.SIGTERM)
        for _ in range(100):
            if "error" in request("configure", key="mode", value="build"):
                break
            time.sleep(.02)
        assert "error" in request("create")
        rpc("session/new", error=True, **new)
        rpc("session/prompt", error=True, sessionId=sid, prompt=[dict(type="text", text="first")])
        rpc("session/set_mode", error=True, sessionId=sid, modeId="plan")
        rpc("session/close", sessionId=sid)
        assert "error" in request("remember", text="new")
        assert "error" in request("edit", action="rename", value="new")
        for items in [["changed"], ["b", "b"], ["a", "a", "b"]]:
            assert "error" in request("queue", expected=["a", "b", "a"], items=items, revision=1)
        assert request("queue", expected=["a", "b", "a"], items=["b", "a"], revision=1)["result"]
        assert request("queue", expected=["b", "a"], items=[], revision=2)["result"]
        assert not requests
        return
    if cli.case == "replay":
        global desktop_id_for_replay
        desktop_id_for_replay = request("create")["result"]["id"]
        for i in (1, 2):
            args = dict(request_id=f"local-test-{i}", text="replay")
            for _ in range(100):
                admission = request("prompt", **args)
                if admission.get("error") != "session busy":
                    break
                time.sleep(.02)
            first = admission["result"]
            assert first["request_id"] == args["request_id"]
            assert request("prompt", **args)["result"]["turn"] == first["turn"]
            assert "error" in request("prompt", request_id=args["request_id"], text="conflict")
            for _ in range(200):
                state = request("receipt", request_id=args["request_id"])["result"]
                if state["state"] == "completed":
                    break
                time.sleep(.05)
            else:
                raise AssertionError(state)
            assert request("prompt", **args)["result"] == state
            assert prompt_calls("replay") == i
        return
    rpc("session/new", error=True, cwd=str(root.parent), mcpServers=[])
    rpc("session/new", error=True, cwd=str(root), mcpServers=[
        dict(name="bad", command="/bin/echo", args=[], env=[])])
    if cli.case == "mcp":
        wanted = [dict(name="fixture", env=[], **grant)]
        policy = cfg / "editor-mcp.json" if cli.core else grants
        original = policy.read_bytes()
        policy.write_text("{}")
        rpc("session/new", error=True, cwd=str(root), mcpServers=wanted)
        policy.write_bytes(original)
        if not cli.core:
            other = root.parent / "other"
            other.mkdir()
            # A second adapter may use ordinary sessions. It cannot inherit
            # grants implicitly or move them to another workspace.
            # The profile and its parent can also open sessions. Containing
            # the grant file does not confer the original editor's grants.
            for folder,extra in [(root,[]),(other,["--mcp-config",grants]),
                                 (cfg,[]),(cfg / "data",[]),(cfg.parent,[])]:
                with subprocess.Popen([binary,"--config-dir",cfg,*extra],cwd=folder,
                        text=True,stdin=subprocess.PIPE,stdout=subprocess.PIPE) as peer:
                    try:
                        for method,params in [("initialize",dict(protocolVersion=1)),
                                               ("session/new",dict(cwd=str(folder),mcpServers=[])),
                                               ("session/new",dict(cwd=str(folder),mcpServers=wanted))]:
                            print(json.dumps(dict(jsonrpc="2.0",id=1,method=method,params=params)),file=peer.stdin,flush=True)
                            reply = json.loads(peer.stdout.readline())
                            assert ("error" in reply) == bool(params.get("mcpServers")), reply
                        peer.stdin.close()
                        assert peer.wait(timeout=5)==0
                    finally:
                        if peer.poll() is None: peer.kill()
        c = rpc("session/new", cwd=str(root), mcpServers=wanted)["sessionId"]
        start(c, "mcp")
        assert finish(c, "allow")[-1] == "completed"
        assert "fixture reply" in str(requests[-1]["messages"])
        start(c, "shell")
        assert finish(c, "allow")[-1] == "completed"
        assert "sandbox-ok" in str(requests[-1]["messages"][-1])
        assert "fixture_echo" in str(requests[-1]["tools"]), requests[-1]["tools"]
        rpc("session/close", sessionId=c)
    def configure(sid, key, value):
        result = rpc("session/set_config_option", sessionId=sid, configId=key, value=value)
        options = {item["id"]: item for item in result["configOptions"]}
        assert options[key]["currentValue"] == value, options
        return options

    session = rpc("session/new", **new)
    a = session["sessionId"]
    options = {item["id"]: item for item in session["configOptions"]}
    assert options["permission"]["currentValue"] == "default"
    assert [(o["value"], o["name"]) for o in options["permission"]["options"]] == [
        ("default", "Default"), ("readOnly", "Read Only"), ("acceptEdits", "Accept Edits"),
        ("auto", "Auto"), ("dontAsk", "Don't Ask"), ("bypassPermissions", "Full Access"),
    ]
    assert options["thought_level"]["currentValue"] == "medium", options
    assert options["speed"]["currentValue"] == "off"
    configure(a, "thought_level", "high")
    configure(a, "speed", "fast")
    rpc("session/set_config_option", error=True, sessionId=a, configId="thought_level", value="max")
    config_path = cfg / "config.toml"
    original = config_path.read_text()
    try:
        config_path.write_text(original.replace('active_provider="test"', 'active_provider="other"').replace('[providers.test]', '[providers.other]'))
        changed = rpc("session/new", **new)
        model = next(item for item in changed["configOptions"] if item["id"] == "model")
        assert model["currentValue"] == "other/m", model
        rpc("session/set_config_option", error=True, sessionId=a, configId="model", value="test/m")
        rpc("session/close", sessionId=changed["sessionId"])
    finally:
        config_path.write_text(original)
    b = rpc("session/new", **new)["sessionId"]
    assert a != b
    start(a, "first")
    finish(a, streaming=True)
    if cli.core:
        global editor_session
        editor_session = next(row["id"] for row in request("list")["result"] if row["title"] == "[ACP] first")
        snapshot = request("inspect",id=editor_session)["result"]
        assert snapshot["editor_active"] and "hello world" in str(snapshot["history"])
        assert "error" in request("attach",id=editor_session)
        for method in ("memory", "session/list", "list", "device_prompt"):
            rpc(method, error=True)
        rpc("session/load", error=True, sessionId=str(editor_session), **new)
        unchanged = request("inspect", id=editor_session)["result"]
        assert unchanged["editor_active"] and unchanged["history"] == snapshot["history"]

    assert requests[-1]["model"] == "m"
    assert requests[-1].get("reasoning_effort") == "high", requests[-1].keys()
    assert requests[-1]["service_tier"] == "priority"
    configure(a, "speed", "ultraFast")
    configure(a, "thought_level", "off")
    start(a, "ultra")
    finish(a)
    assert requests[-1]["service_tier"] == "ultrafast"
    assert not requests[-1].get("reasoning_effort")
    options = configure(a, "model", "test/m2")
    assert "speed" not in options and "thought_level" not in options
    rpc("session/set_config_option", error=True, sessionId=a, configId="speed", value="fast")
    rpc("session/set_mode", sessionId=a, modeId="plan")
    start(a, "second")
    finish(a)
    assert requests[-1]["model"] == "m2"
    assert "first" in str(requests[-1]["messages"])
    assert {t["function"]["name"] for t in requests[-1]["tools"]} <= {"smart_grep", "list_dir", "smart_read"}
    assert "service_tier" not in requests[-1]
    configure(a, "permission", "auto")
    start(a, "plan_write")
    assert finish(a)[-1] == "failed"
    assert not (root / "plan_write").exists()
    start(b, "wait")
    assert waiting.wait(4)
    assert "first" not in str(requests[-1]["messages"])
    assert "service_tier" not in requests[-1]
    assert requests[-1].get("reasoning_effort") == "medium"
    rpc("session/set_config_option", error=True, sessionId=b, configId="permission", value="auto")
    rpc("session/prompt", error=True, sessionId=b, prompt=[dict(type="text", text="busy")])
    start(a, "parallel", 3)
    finish(a, id=3)
    send(method="session/cancel", params=dict(sessionId=b))
    assert recv()["result"]["stopReason"] == "cancelled"
    start(b, "escape")
    assert finish(b)[-1] == "failed"
    assert not (root.parent / "escaped").exists()
    for prompt, decision in [("deny", "deny"), ("cancel", "cancel"), ("write", "allow")]:
        start(b, prompt)
        statuses = finish(b, decision)
        assert (root / prompt).exists() == (prompt == "write"), statuses
    assert (root / "write").read_bytes() == b"approved\n"
    assert statuses[0] == "pending" and statuses[-1] == "completed", statuses
    for mode, name, allowed in [("readOnly", "readonly", False), ("acceptEdits", "accept", True),
                                ("dontAsk", "noask", False), ("auto", "auto", True),
                                ("bypassPermissions", "full", True)]:
        configure(b, "permission", mode)
        start(b, name)
        statuses = finish(b)
        assert statuses[-1] == ("completed" if allowed else "failed"), (mode, statuses)
        if allowed:
            assert (root / name).read_bytes() == b"approved\n", mode
        else:
            assert not (root / name).exists(), mode
    if cli.core:
        # Only a and b are still active. Explicit close must release b before
        # acknowledging it, even while a keeps the connection alive.
        (other,) = [row["id"] for row in request("list")["result"]
                    if row["id"] != editor_session and request("inspect", id=row["id"])["result"]["editor_active"]]
    rpc("session/close", sessionId=b)
    if cli.core:
        assert not request("inspect", id=other)["result"]["editor_active"]
    rpc("session/set_mode", sessionId=b, modeId="plan", error=True)
    if cli.core:
        # Leave a turn awaiting approval while closing the stdio bridge.
        configure(a, "mode", "build")
        configure(a, "permission", "default")
        start(a, "deny")
        while True:
            message = recv()
            assert "method" in message, message
            if message["method"] == "session/request_permission":
                break



with ExitStack() as stack, tempfile.TemporaryDirectory(prefix="husk-core-") as temp, ThreadingHTTPServer(("127.0.0.1", 0), Provider) as http:
    threading.Thread(target=http.serve_forever, daemon=True).start()
    home = stack.enter_context(tempfile.TemporaryDirectory())
    os.environ.update(HOME=home, XDG_CONFIG_HOME=home + "/cfg", XDG_DATA_HOME=home + "/data")
    if sys.platform == "darwin":
        os.environ["CFFIXED_USER_HOME"] = str(Path(home).resolve())
    os.environ.pop("AGENT_SESSION_DB", None)
    for key in list(os.environ):
        if key.lower() in ("http_proxy", "https_proxy", "all_proxy"):
            os.environ.pop(key)
    # Explicit --config-dir and temporary --core-ticket owners must neither
    # load the managed model file nor modify it when an editor changes model.
    shared = Path(home).resolve() / ".husk/config.toml"
    shared.parent.mkdir(mode=0o700)
    shared.write_text('active_provider = "unrelated"\n')
    shared.chmod(0o600)
    before = shared.read_bytes()
    root = Path(temp).resolve() / "workspace"
    root.mkdir()
    cfg = root.parent / "config"
    cfg.mkdir()
    (cfg / "config.toml").write_text(f'''active_provider="test"
active_model="m"
[providers.test]
kind="openai_completions"
base_url="http://127.0.0.1:{http.server_port}/v1"
api_key="local-test-secret"
models=[{{id="m",reasoning=true,thinking_level_map={{medium="medium", high="high"}},fast_mode={{mode="priority"}},ultra_fast_mode={{mode="ultrafast"}}}},"m2"]
''')
    binary = cli.binary.resolve()
    if cli.case == "mcp":
        private = Path(home).resolve() / ".config" / "husk"
        private.mkdir(parents=True)
        marker = private / "private-fixture"
        marker.write_text("test-only")
        grant["args"].extend([str(marker), str(shared), str(cfg / "config.toml")])
    grants = cfg / "mcp.json"
    grants.write_text(json.dumps({"fixture": grant}))
    args = [binary, "--config-dir", cfg, "--mcp-config", grants]
    storage = cfg / "data"
    if cli.core:
        key = os.urandom(32)
        core_args = [binary.with_name("husk-core"), temp]
        if cli.case == "mcp":
            (cfg / "editor-mcp.json").write_bytes(grants.read_bytes())
            core_args.append("--editor-mcp")
        core = stack.enter_context(subprocess.Popen(core_args,
            cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE))
        stack.callback(lambda: core.kill() if core.poll() is None else None)
        core.stdin.write(key)
        core.stdin.close()
        header = json.loads(core.stdout.readline())
        desktop = stack.enter_context(socket.socket(socket.AF_UNIX))
        desktop.settimeout(6)
        desktop.connect(header["socket"])
        wire = stack.enter_context(desktop.makefile("rb"))
        desktop.sendall(key + json.dumps(dict(version=1,generation=header["generation"])).encode() + b"\n")
        assert json.loads(wire.readline())["ok"]

        def request(op, **params):
            desktop.sendall(json.dumps(dict(op=op, **params)).encode() + b"\n")
            return json.loads(wire.readline())

        args = [binary, "--core-ticket", cfg / "editor.ticket"]
        storage = root.parent / "data"
    with subprocess.Popen(args, cwd=root, text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        try:
            written = check(proc, root)
            if cli.case == "crash":
                # A blocking editor stdin must not keep the relay alive when
                # its Core dies. Unix sockets may return EOF or a reset.
                assert proc.wait(timeout=4) in (0, 1), proc.returncode
            else:
                proc.stdin.close()
                assert proc.wait(timeout=4) == 0, proc.returncode
        finally:
            if proc.poll() is None:
                proc.kill()
    assert shared.read_bytes() == before
    for part in ("data", "config", "native", "husk-core", "husk-core-dev", "dev"):
        assert not (shared.parent / part).exists(), "An explicit ACP profile initialized managed storage"
    if cli.case in ("crash", "drain", "replay"):
        wire.close()
        desktop.close()
        if core.poll() is None:
            core.terminate()
            assert core.wait(timeout=6) == 0
        if cli.case != "drain":
            key = os.urandom(32)
            restarted = stack.enter_context(subprocess.Popen(core_args, cwd=root,
                stdin=subprocess.PIPE, stdout=subprocess.PIPE))
            stack.callback(lambda: restarted.kill() if restarted.poll() is None else None)
            restarted.stdin.write(key)
            restarted.stdin.close()
            header = json.loads(restarted.stdout.readline())
            with socket.socket(socket.AF_UNIX) as desktop:
                desktop.settimeout(6)
                desktop.connect(header["socket"])
                with desktop.makefile("rb") as wire:
                    desktop.sendall(key + json.dumps(dict(version=1,generation=header["generation"])).encode() + b"\n")
                    assert json.loads(wire.readline())["ok"]
                    sessions = request("list")["result"]
                    assert len(sessions) == 1, sessions
                    sid = sessions[0]["id"]
                    state = request("inspect", id=sid)["result"]
                    if cli.case == "crash":
                        assert sessions[0]["title"] == "[ACP] write", sessions
                        verify_crash_recovery(sid, state, written)
                    else:
                        assert sid == desktop_id_for_replay
                        assert request("attach", id=sid)["result"]
                        assert request("prompt", text="replay", request_id="local-test-1")["result"]["state"] == "completed"
                        assert "error" in request("prompt", text="conflict", request_id="local-test-1")
                        assert prompt_calls("replay") == 2
                        assert [(m["role"], m["content"]) for m in state["history"]
                                if m["role"] != "system"] == [("user", "replay"), ("assistant", "hello world")] * 2
            restarted.terminate()
            assert restarted.wait(timeout=12) == 0
        http.shutdown()
        print("Core fault case OK", "--" + cli.case)
        sys.exit(0)
    if cli.core:
        assert not (root / "deny").exists()
        for _ in range(50):
            if not request("inspect", id=editor_session)["result"]["editor_active"]:
                break
            time.sleep(.05)
        else:
            raise AssertionError("editor still owns the session after disconnect")
        attached = request("attach", id=editor_session)
        assert "result" in attached, attached
        wire.close()
        desktop.close()
        time.sleep(.2)
        core.send_signal(signal.SIGINT)
        assert core.wait(timeout=6) == 0
    metas = [json.loads(path.read_text())["meta"] for path in storage.rglob("*.index.json")]
    assert len(metas) == (3 if cli.case == "mcp" else 2), metas
    first = next(m for m in metas if m["title"] == "[ACP] first")
    assert first["model"] == "m2" and first["agent_mode"] == "plan"
    assert first["runs"] >= 4 and first["tasks"] >= 1
    assert all(m["permission_mode"] == "default" for m in metas)
    http.shutdown()
print("ACP stdio OK")
