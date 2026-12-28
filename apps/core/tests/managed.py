"""Real auto-start, workspace isolation and abrupt restart with a disposable HOME."""

import fcntl
import json
import os
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from core_wire import write_all

binary = Path(sys.argv[1]).resolve()


def line(obj):
    return json.dumps(obj).encode() + b"\n"


def rpc(client, op, **args):
    write_all(client, line(dict(op=op, **args)))
    reply = json.loads(client.readline())
    assert "result" in reply, reply
    return reply["result"]


def desktop(root):
    ticket = json.loads(path.read_text())
    sock = stack.enter_context(socket.socket(socket.AF_UNIX))
    sock.settimeout(6)
    sock.connect(ticket["socket"])
    c = stack.enter_context(sock.makefile("rwb", buffering=0))
    write_all(c,
        bytes(ticket["token"])
        + line(
            {"version": 1, "generation": ticket["generation"], "workspace": str(root)}
        )
    )
    assert json.loads(c.readline())["ok"]
    sock.close()
    return c


def connect_many(count):
    processes = []
    for i in range(count):
        root = roots[i % 2]
        proc = subprocess.Popen(
            [binary, "--core-workspace", root],
            env=env,
            cwd=root,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        processes.append(proc)
        stack.callback(lambda p=proc: p.kill() if p.poll() is None else None)
        proc.stdin.write(
            line(
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {"protocolVersion": 1},
                }
            )
        )
        proc.stdin.close()
    for proc in processes:
        assert proc.wait(timeout=25) == 0, proc.stderr.read()
        assert json.loads(proc.stdout.readline())["result"]["protocolVersion"] == 1
    return json.loads(path.read_text())


with tempfile.TemporaryDirectory() as temp, ExitStack() as stack:
    home = Path(temp).resolve()
    env = dict(
        os.environ,
        HOME=str(home),
        CFFIXED_USER_HOME=str(home),
        XDG_DATA_HOME=str(home / "data"),
        XDG_CONFIG_HOME=str(home / "config"),
    )
    env.pop("AGENT_SESSION_DB", None)
    data = home / ".husk"
    model_config = data / "config.toml"
    path = data / "config/desktop.ticket"
    roots = [home / "first", home / "second"]
    for root in roots:
        root.mkdir()

    def offline(*args, environment=env, success=True):
        result = subprocess.run(
            [binary.with_name("husk-core"), *args],
            env=environment,
            check=False,
            capture_output=True,
            timeout=10,
        )
        assert (result.returncode == 0) == success, result.stderr

    result = subprocess.run(
        [binary, "--connect-stable", roots[0]],
        env=env,
        input=b"",
        check=False,
        capture_output=True,
        timeout=8,
    )
    assert result.returncode and not data.exists()
    plugin = roots[0] / ".husk" / "mcp" / "fixture"
    plugin.mkdir(parents=True)
    manifest = plugin / "manifest.json"
    from mcp_fixture import spec

    manifest.write_bytes(line(spec))
    # Neither response can be produced until both same-numbered sessions
    # are executing. Each root must receive only its own result.
    rendezvous = threading.Barrier(2)

    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            message = str(request["messages"][-1])
            label = next(m for m in ("alpha-39", "beta-39") if m in message)
            rendezvous.wait(timeout=10)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for delta in [{"role": "assistant"}, {"content": "result-" + label}, {}]:
                choice = {
                    "index": 0,
                    "delta": delta,
                    "finish_reason": None if delta else "stop",
                }
                self.wfile.write(
                    b"data: "
                    + line(
                        {
                            "id": "fixture",
                            "model": "m",
                            "object": "chat.completion.chunk",
                            "created": 1,
                            "choices": [choice],
                        }
                    )
                    + b"\n"
                )
            self.wfile.write(b"data: [DONE]\n\n")

    http = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Provider))
    threading.Thread(target=http.serve_forever, daemon=True).start()
    stack.callback(http.shutdown)
    data.mkdir(mode=0o700, exist_ok=True)
    path.parent.mkdir(mode=0o700)
    model_config.write_text(f"""active_provider="test"
active_model="m"
[providers.test]
kind="openai_completions"
base_url="http://127.0.0.1:{http.server_port}/v1"
api_key="local-fixture"
models=["m"]
""")
    model_config.chmod(0o600)
    # Simulate a retiring owner that removed tickets before final DB close.
    fd = os.open(path.parent.parent, os.O_RDONLY)
    fcntl.flock(fd, fcntl.LOCK_EX)
    release = threading.Timer(0.45, os.close, args=(fd,))
    release.start()
    first = connect_many(10)
    release.join()
    offline("--backup", home / "busy", success=False)
    a, b = map(desktop, roots)
    assert rpc(a, "info")["pid"] == rpc(b, "info")["pid"] == first["pid"]
    assert rpc(a, "info")["config"] == rpc(b, "info")["config"] == str(model_config)
    for directory in (home, data, path.parent):
        for flag in ("--core-workspace", "--connect-stable"):
            init = subprocess.run(
                [binary, flag, directory], env=env, cwd=directory, timeout=10, check=True,
                input=line(dict(jsonrpc="2.0", id=1, method="initialize", params={"protocolVersion": 1})),
                stdout=subprocess.PIPE,
            )
            assert json.loads(init.stdout)["result"]["protocolVersion"] == 1
        with desktop(directory) as client:
            assert rpc(client, "info")["pid"] == first["pid"]

    def reject(client, **args):
        write_all(client, line(dict(op="change_connector", **args)))
        assert "error" in json.loads(client.readline())

    def change(client, action):
        view = rpc(client, "connectors")
        (item,) = view["items"]
        return {
            "action": action,
            "epoch": view["epoch"],
            "generation": view["generation"],
            "revision": item["revision"],
            "source": item["source"],
        }

    assert not rpc(b, "connectors")["items"]
    seen = rpc(a, "connectors")
    assert not seen["items"][0]["enabled"] and "serverInfo" not in str(seen)
    grant = change(a, "enable")
    reject(b, **grant)
    manifest.write_bytes(
        line(dict(spec, entry=dict(spec["entry"], env={"TOKEN": "private-value"})))
    )
    reject(a, **grant)
    assert "private-value" not in str(rpc(a, "connectors"))
    reject(a, **change(a, "enable"))
    manifest.write_bytes(line(spec))
    if sys.platform == "darwin":
        peer = desktop(roots[0])
        assert rpc(a, "change_connector", **grant)
        reject(peer, **grant)
        assert rpc(peer, "connectors")["items"][0]["tools"] == 1
        assert rpc(peer, "change_connector", **change(peer, "reconnect"))
        manifest.unlink()
        assert rpc(a, "connectors")["items"][0]["changed"]
        reject(a, **change(a, "reconnect"))
        assert rpc(a, "change_connector", **change(a, "disable"))
        assert not rpc(peer, "connectors")["items"]
        manifest.write_bytes(line(spec))
        peer.close()
    version = rpc(b, "tick")
    rpc(a, "remember", text="I like tea")
    assert version != rpc(b, "tick") and "tea" in str(rpc(b, "memory"))
    note = rpc(b, "memory")["notes"][0]
    edit = {
        "scope": note["scope"],
        "key": note["key"],
        "expected": note["value"],
        "text": "I like oolong tea",
    }
    rpc(b, "replace_note", **edit)
    write_all(a, line(dict(op="replace_note", **edit)))
    assert "error" in json.loads(a.readline())
    assert "oolong" in rpc(a, "recall", query="tea")
    session = rpc(a, "create")
    assert rpc(b, "list") == []
    assert rpc(b, "create")["id"] == session["id"]
    assert rpc(a, "list")[0]["id"] == session["id"]
    assert rpc(a, "prompt", text="alpha-39")
    assert rpc(b, "prompt", text="beta-39")
    for client, own, other in [(a, "alpha-39", "beta-39"), (b, "beta-39", "alpha-39")]:
        for _ in range(150):
            view = rpc(client, "inspect", id=session["id"])
            if not view["status"]["running"] and "result-" + own in str(
                view["history"]
            ):
                assert "result-" + other not in str(view["history"])
                break
            time.sleep(0.1)
        else:
            raise AssertionError("parallel workspace turn did not finish")
    print("Parallel equal session IDs stayed in their own workspaces")
    for action, value in [
        ("rename", "Test title"),
        ("pin", "true"),
        ("archive", "true"),
    ]:
        assert rpc(a, "edit", action=action, value=value)
    row = rpc(a, "list")[0]
    assert row["archived"] and not row["pinned"] and row["title"] == "Test title"
    assert rpc(a, "edit", action="archive", value="false")
    # A parked queue prevents shutdown. The owner must remain reachable
    # even if the last client leaves before the operator sends SIGTERM.
    queue = ["hold"] * 64
    assert rpc(a, "queue", expected=[], items=queue, revision=0)
    write_all(a, line({"op": "enqueue", "text": "overflow"}))
    assert "队列已满" in json.loads(a.readline())["error"]
    a.close()
    b.close()
    os.kill(first["pid"], signal.SIGTERM)
    time.sleep(0.3)
    with desktop(roots[0]) as reattached:
        rpc(reattached, "attach", id=session["id"])
        write_all(reattached, line({"op": "create"}))
        assert "正在退出" in json.loads(reattached.readline())["error"]
        state = rpc(reattached, "inspect", id=session["id"])
        assert state["queue"] == queue and state["queue_revision"] == 1
        assert rpc(reattached, "queue", expected=queue, items=[], revision=1)
        write_all(reattached,
            line({"op": "queue", "expected": [], "items": ["stale"], "revision": 0})
        )
        assert "error" in json.loads(reattached.readline())
        os.kill(first["pid"], signal.SIGKILL)
    print("Queue capacity, shutdown reattachment and stale edit rejection passed")
    time.sleep(0.3)
    second = connect_many(2)
    assert second["generation"] != first["generation"]
    assert not Path(first["socket"]).exists()
    c = desktop(roots[0])
    reject(c, **grant)
    assert not rpc(c, "connectors")["items"][0]["enabled"]
    assert rpc(c, "list")[0]["id"] == session["id"]
    assert "oolong" in rpc(c, "recall", query="tea")
    disposable = rpc(c, "create")
    assert not rpc(c, "edit", action="delete", value="")["warnings"]
    assert all(row["id"] != disposable["id"] for row in rpc(c, "list"))
    c.close()
    os.kill(second["pid"], signal.SIGTERM)
    for _ in range(80):
        if not path.exists():
            break
        time.sleep(0.05)
    assert not path.exists()
    # Ticket removal precedes the final DB close. Observe the owner lock.
    fd = os.open(path.parent.parent, os.O_RDONLY)
    try:
        for _ in range(150):
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                time.sleep(0.05)
        else:
            raise AssertionError("owner still holds the profile after shutdown")
    finally:
        os.close(fd)
    backup = home / "snapshot"
    profile=path.parent.parent
    assert (profile/"native").is_dir() and not (profile/"native").is_symlink()
    (profile/"native/computer.json").write_text('{"enabled":false}')
    (profile/"data/office").mkdir(exist_ok=True)
    (profile/"data/office/report.md").write_text("original document")
    offline("--backup", backup)
    assert not list(backup.rglob("*.ticket"))
    assert (backup/"config/config.toml").read_bytes() == model_config.read_bytes()
    assert (backup/"native/computer.json").is_file()
    assert (backup/"data/office/report.md").read_text()=="original document"
    assert json.loads((backup/"snapshot.json").read_text())["format"]==2
    offline("--restore", backup, success=False)
    fresh = home / "restore"
    fresh.mkdir()
    other = dict(
        env,
        HOME=str(fresh),
        CFFIXED_USER_HOME=str(fresh),
        XDG_DATA_HOME=str(fresh / "data"),
        XDG_CONFIG_HOME=str(fresh / "config"),
    )
    (backup/"data/office/report.md").write_text("tampered")
    offline("--restore",backup,environment=other,success=False)
    (backup/"data/office/report.md").write_text("original document")
    offline("--restore", backup, environment=other)
    assert (fresh / ".husk/config.toml").read_bytes() == model_config.read_bytes()
    offline("--backup", fresh / "checked", environment=other)
    assert json.loads((backup / "snapshot.json").read_text()) == json.loads(
        (fresh / "checked/snapshot.json").read_text()
    )
    print("Managed startup, workspace identity, crash recovery and clean exit passed")

    # An editor can be the first normal client on an upgraded installation.
    # Both clients use the same priority and leave the old trees intact.
    home = home / "editor-first"
    home.mkdir()
    env = dict(env, HOME=str(home), CFFIXED_USER_HOME=str(home),
               XDG_DATA_HOME=str(home / "data"), XDG_CONFIG_HOME=str(home / "config"))
    previous = home / ("Library/Application Support" if sys.platform == "darwin" else "data")
    for name in ["husk-dev", "agent-rs", "husk"]:
        source = previous / name
        source.mkdir(parents=True, mode=0o700)
        (source / "office").mkdir()
        (source / "office/note.md").write_text(name)
    roots = [home / "a", home / "b"]
    for root in roots:
        root.mkdir()
    path = home / ".husk/config/desktop.ticket"
    upgraded = connect_many(2)
    try:
        assert (home / ".husk/data/office/note.md").read_text() == "husk"
        assert (home / ".husk/legacy-snapshot").is_dir()
        for name in ["husk-dev", "agent-rs", "husk"]:
            assert (previous / name / "office/note.md").read_text() == name
    finally:
        os.kill(upgraded["pid"], signal.SIGTERM)
        for _ in range(100):
            if not path.exists():
                break
            time.sleep(.05)
        assert not path.exists()
    print("Editor-first automatic migration selected one verified source without changing old files")
