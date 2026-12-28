"""Debug and Release must share one owner, history, memory and preferences."""

import argparse
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import select
import socket
import subprocess
import sys
import tempfile
import threading
import time

from core_wire import write_all


def line(value):
    return json.dumps(value).encode() + b"\n"


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        model = request["model"]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta in ({"role": "assistant"}, {"content": "result-" + model}, {}):
            choice = dict(index=0, delta=delta, finish_reason=None if delta else "stop")
            data = dict(id="fixture", model=model, object="chat.completion.chunk", choices=[choice])
            self.wfile.write(b"data: " + line(data) + b"\n")
        self.wfile.write(b"data: [DONE]\n\n")


def stop(p):
    if p.poll() is None:
        p.terminate()
        try:
            p.wait(timeout=12)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
            raise


def rpc(client, op, **params):
    write_all(client, line(dict(op=op, **params)))
    reply = json.loads(client.readline())
    assert "result" in reply, reply
    return reply["result"]


def connect(ticket, **params):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(10)
        s.connect(ticket["socket"])
        client = stack.enter_context(s.makefile("rwb", buffering=0))
    hello = dict(version=1, generation=ticket["generation"], workspace=str(root))
    write_all(client, bytes(ticket["token"]) + line({**hello, **params}))
    return client


def start(binary_dir):
    config = data / "config"
    p = subprocess.Popen(
        [binary_dir / "husk-core", "--managed"], cwd=home, env=env,
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
    )
    stack.callback(stop, p)
    assert select.select([p.stdout], [], [], 20)[0]
    assert json.loads(p.stdout.readline())["pid"] == p.pid
    ticket = json.loads((config / "desktop.ticket").read_text())
    assert ticket["pid"] == p.pid and ticket["profile"] == "husk-core"
    for bad in (dict(min_format=999), dict(required_features=["missing"]), dict(version=999)):
        with connect(ticket, **bad) as peer:
            assert not peer.readline(), bad
    client = connect(ticket)
    assert json.loads(client.readline())["ok"]
    info = rpc(client, "info")
    assert info["profile"] == "husk-core" and info["pid"] == p.pid
    assert Path(info["database"]) == data / "data/memory.db"
    assert Path(info["config"]) == model_config
    assert not (config / "config.toml").exists()
    return p, client, ticket


def reject_second_owner(binary_dir, ticket):
    rival = subprocess.run(
        [binary_dir / "husk-core", "--managed"], env=env, cwd=home,
        stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
    )
    assert rival.returncode and not rival.stdout, rival
    assert json.loads((data / "config/desktop.ticket").read_text()) == ticket
    editor_ticket = json.loads((data / "config/editor.ticket").read_text())
    assert editor_ticket["generation"] == ticket["generation"]
    assert editor_ticket["pid"] == ticket["pid"]
    for nested in ("husk-core", "husk-core-dev", "dev"):
        assert not (data / nested).exists()


def editor(binary_dir, text, model, stable=False):
    flag = "--connect-stable" if stable else "--workspace"
    p = subprocess.Popen(
        [binary_dir / "husk-acp", flag, root], cwd=root, env=env,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0,
    )
    stack.callback(stop, p)

    def request(i, method, **params):
        write_all(p.stdin, line(dict(jsonrpc="2.0", method=method, params=params, id=i)))
        while True:
            assert select.select([p.stdout], [], [], 15)[0], method
            m = json.loads(p.stdout.readline())
            if m.get("method") == "session/update":
                continue
            assert m["id"] == i and "result" in m, m
            return m["result"]

    assert request(1, "initialize", protocolVersion=1)["protocolVersion"] == 1
    session = request(2, "session/new", cwd=str(root), mcpServers=[])
    opts = {o["id"]: o["currentValue"] for o in session["configOptions"]}
    assert opts["model"] == "test/" + model, opts
    result = request(3, "session/prompt", sessionId=session["sessionId"],
                     prompt=[dict(type="text", text=text)])
    assert result["stopReason"] == "end_turn"
    request(4, "session/close", sessionId=session["sessionId"])
    p.stdin.close()
    assert p.wait(timeout=12) == 0


def check_history(client, model, titles, desktop_sessions=()):
    rows = rpc(client, "list")
    if desktop_sessions:
        # Each open window can reserve an empty draft.
        drafts = [r for r in rows if not r["title"].startswith("[ACP] ")]
        for row in drafts:
            assert row["id"] in desktop_sessions
            assert not rpc(client, "inspect", id=row["id"])["history"]
        rows = [r for r in rows if r not in drafts]
    assert sorted(r["title"] for r in rows) == sorted("[ACP] " + t for t in titles), rows
    for row in rows:
        snapshot = rpc(client, "inspect", id=row["id"])
        assert "result-" + model in str(snapshot["history"])
        assert not snapshot["editor_active"]


def no_owner():
    failed = subprocess.run(
        [debug / "husk-acp", "--connect-stable", root], cwd=root,
        env=env, input=b"", capture_output=True, timeout=10,
    )
    assert failed.returncode and not failed.stdout


def check_shared_settings(ticket, *, restarted=False):
    workspace = home / "settings-check"
    workspace.mkdir(exist_ok=True)
    with ExitStack() as subscriptions:
        def settings():
            def window():
                peer = connect(ticket, workspace=None, window=True)
                assert json.loads(peer.readline())["ok"]
                return peer

            events = subscriptions.enter_context(window())
            key = rpc(events, "join", root=str(workspace))["window"]

            def call(op, error=False, **params):
                with window() as peer:
                    request = dict(op=op, **params)
                    write_all(peer, line(dict(op="call", window=key, request=request)))
                    reply = json.loads(peer.readline())
                    assert ("error" in reply) == error, (op, reply)
                    return reply.get("result")

            return call

        development, production = settings(), settings()
        if restarted:
            assert development("get_default_prefs")["approval_timeout_secs"] == 43
            assert "additional" in str(production("get_app_config")["config"]["providers"]["test"]["models"])
            return
        development("set_default_prefs", payload=dict(approval_timeout_secs=43))
        assert production("get_default_prefs")["approval_timeout_secs"] == 43
        original, stale = (call("get_app_config") for call in (development, production))
        assert original["path"] == stale["path"] == str(model_config)
        assert original["revision"] == stale["revision"]
        config = original["config"]
        config["providers"]["test"]["models"].append(dict(id="additional", name="Additional"))
        saved = development("save_app_config", payload=dict(config=config, revision=original["revision"]))
        assert saved["revision"] != original["revision"]
        production("save_app_config", payload=dict(config=stale["config"], revision=stale["revision"]), error=True)
        current = production("get_app_config")
        assert current["revision"] == saved["revision"]
        assert "additional" in str(current["config"]["providers"]["test"]["models"])
        assert "loopback" in model_config.read_text()
    print("Shared preferences visible, stale model changes rejected across windows")


def open_gui(binary_dir):
    from desktop_wire import macos_app_copy

    install = macos_app_copy(binary_dir, home, debug=binary_dir == debug)
    gui = subprocess.Popen([install / "husk", "--core-workspace", root],
                           cwd=home, env=env, stdin=subprocess.DEVNULL)
    stack.callback(stop, gui)
    return gui


def check_guis(guis, relay, ticket, titles, windows=None):
    """Verify each real webview independently on the same discovery socket."""
    expected = {"[ACP] " + t for t in titles}
    initial = windows is None
    active = {} if initial else dict(windows)
    observed, refreshed = set(), set()
    end = time.monotonic() + 25
    while time.monotonic() < end:
        assert all(gui.poll() is None for gui in guis)
        if (len(active) == len(guis) and refreshed == active.keys()
                and (not initial or observed == active.keys())):
            print("Live desktop sidebars", len(active), sorted(expected), flush=True)
            return active
        try:
            generation, op, reply = relay.events.get(timeout=.5)
        except queue.Empty:
            continue
        assert generation == ticket["generation"] and op != "relay_error", (op, reply)
        if op not in ("join", "workspace_info", "sidebar"):
            continue
        assert "error" not in reply, (op, reply)
        result = reply["result"]
        if op == "join":
            assert result["selection"]["root"] == str(root)
            active[result["window"]] = result["selection"]["active"]
        elif op == "workspace_info":
            assert result["runtime"]["pid"] == ticket["pid"]
            observed.add(reply["observed_window"])
        else:
            seen = {r["row"]["title"] for r in result["recents"]
                    if r["row"]["title"].startswith("[ACP] ")}
            assert seen <= expected, (seen, expected)
            if seen == expected:
                refreshed.add(reply["observed_window"])
    raise AssertionError((len(active), len(observed), len(refreshed), expected))


with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("debug", type=Path)
    parser.add_argument("release", type=Path)
    parser.add_argument("--desktops", action="store_true",
                        help="Also verify both macOS application bundles in temporary signed copies")
    options = parser.parse_args()
    if options.desktops and sys.platform != "darwin":
        parser.error("--desktops needs two local macOS application bundles")
    debug, release = options.debug.resolve(), options.release.resolve()
    assert debug != release and os.name == "posix"
    home = Path(tmp).resolve()
    root = home / "same-project"
    root.mkdir()
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "cfg"),
               XDG_DATA_HOME=str(home / "data"))
    env.pop("AGENT_SESSION_DB", None)
    if sys.platform == "darwin":
        env["CFFIXED_USER_HOME"] = str(home)
    data = home / ".husk"
    data.mkdir(mode=0o700)
    http = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Provider))
    threading.Thread(target=http.serve_forever, daemon=True).start()
    stack.callback(http.shutdown)
    model = "sharedmodel"
    model_config = data / "config.toml"
    model_config.write_text(f"""active_provider="test"
active_model="{model}"
[providers.test]
kind="openai_completions"
base_url="http://127.0.0.1:{http.server_port}/v1"
api_key="loopback"
models=["{model}"]
""")
    model_config.chmod(0o600)
    no_owner()
    assert not (data / "config").exists()
    owner, client, ticket = start(debug)
    reject_second_owner(release, ticket)
    check_shared_settings(ticket)
    rpc(client, "remember", text="I prefer tea")
    with connect(ticket) as peer:
        assert json.loads(peer.readline())["ok"]
        (note,) = rpc(peer, "memory")["notes"]
        rpc(peer, "replace_note", scope=note["scope"], key=note["key"],
            expected=note["value"], text="I prefer green tea")
        assert "green" in rpc(client, "recall", query="tea")
    titles = ["development", "production"]
    editor(debug, titles[0], model)
    editor(release, titles[1], model)
    check_history(client, model, titles)
    windows = {}
    if options.desktops:
        from desktop_wire import WindowRelay
        relay = WindowRelay(stack, data / "config/desktop.ticket", ticket)
        guis = [open_gui(debug), open_gui(release)]
        windows = check_guis(guis, relay, ticket, titles)
    editor(debug, "explicit", model, stable=True)
    titles.append("explicit")
    if options.desktops:
        check_guis(guis, relay, ticket, titles, windows)
        for gui in guis:
            stop(gui)
    check_history(client, model, titles, windows.values())
    client.close()
    stop(owner)
    assert owner.returncode == 0
    no_owner()
    assert not (data / "config/editor.ticket").exists()

    # Reverse the build which owns the database, keeping the same home and
    # project. Both clients must still reach every previous session.
    replacement, client, next_ticket = start(release)
    assert next_ticket["generation"] != ticket["generation"]
    reject_second_owner(debug, next_ticket)
    check_shared_settings(next_ticket, restarted=True)
    assert "green" in rpc(client, "recall", query="tea")
    check_history(client, model, titles, windows.values())
    editor(debug, "after restart", model)
    titles.append("after restart")
    check_history(client, model, titles, windows.values())
    client.close()
    stop(replacement)
    assert replacement.returncode == 0
    no_owner()
    print("Debug and Release shared one owner, memory, preferences and history across restart")
