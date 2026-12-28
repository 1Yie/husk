"""Start the packaged main webview, restart the owner and observe the real RPCs.

Use a debug GUI with a debug core or --stable-core PATH. On macOS,
--release-copy checks an isolated copy of the release app. All data is synthetic.
The relay pauses delivery of EOF until the replacement core publishes its ticket.
"""
import argparse
import json
import os
import queue
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

from core_wire import write_all
from desktop_wire import WindowRelay, dial, line, macos_app_copy


def stop(p):
    if p.poll() is None:
        p.terminate()
        try:
            p.wait(timeout=6)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()


def start():
    core = subprocess.Popen([core_binary, "--managed"], cwd=home, env=env,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    stack.callback(stop, core)
    assert json.loads(core.stdout.readline())["pid"] == core.pid
    ticket = json.loads(path.read_text())
    assert ticket["pid"] == core.pid
    return core, ticket


def send(ticket, message):
    conn = dial(ticket)
    write_all(conn, bytes(ticket["token"]) + line(dict(version=1, generation=ticket["generation"], window=True)))
    assert json.loads(conn.readline())["ok"]
    write_all(conn, line(message))
    return conn, json.loads(conn.readline())["result"]


def check(ticket, required):
    seen = []
    end = time.monotonic() + 18
    while required and time.monotonic() < end:
        assert gui.poll() is None, gui.returncode
        try:
            gen, op, reply = relay.events.get(timeout=.5)
        except queue.Empty:
            continue
        if gen != ticket["generation"]:
            continue
        assert op != "relay_error", reply
        seen.append((op, reply.get("error")))
        if op not in required:
            continue
        assert "error" not in reply, (op, reply)
        data = reply["result"]
        if op == "join":
            data = data["selection"]
            assert data["root"] == str(workspace)
        if op == "workspace_info":
            assert data["runtime"]["pid"] == ticket["pid"]
            if sys.platform == "darwin":
                assert data["runtime"]["worker_issue"] is None, data["runtime"]["worker_issue"]
        if op == "device_settings":
            assert isinstance(data["config"]["enabled"], bool) and data["config"]["revision"]
        if op in ("join", "workspace_info", "open", "recover_view"):
            assert data["active"] == session, (op, data.get("active"))
        required.remove(op)
    assert not required, (required, seen)
    print("Main window verified", [s[0] for s in seen], flush=True)


with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bin_dir", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--explicit", action="store_true")
    mode.add_argument("--stable-core", type=Path)
    mode.add_argument("--release-copy", action="store_true")
    options = parser.parse_args()
    home = Path(tmp).resolve()
    bin_dir = options.bin_dir.resolve()
    if options.release_copy:
        bin_dir = macos_app_copy(bin_dir, home)
    elif "debug" not in bin_dir.parts:
        parser.error("Use a debug GUI or pass --release-copy for a local release bundle")
    core_binary = options.stable_core.resolve() if options.stable_core else bin_dir / "husk-core"
    env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp + "/cfg", XDG_DATA_HOME=tmp + "/data")
    if sys.platform == "darwin":
        env["CFFIXED_USER_HOME"] = str(home)
    env.pop("AGENT_SESSION_DB", None)
    workspace = home / "project"
    workspace.mkdir()
    path = home / ".husk/config/desktop.ticket"
    if options.stable_core:
        # The release Core must also find old embedded debug data.
        old_config = home / ("Library/Application Support" if sys.platform == "darwin" else "cfg") / "husk-dev"
        old_config.mkdir(parents=True, mode=0o700)
        (old_config / "config.toml").write_text("# development fixture")
        subprocess.run([core_binary, "--migrate-legacy"], cwd=home, env=env, check=True, timeout=15)
    core, first = start()
    joined, data = send(first, dict(op="join"))
    conn, selected = send(first, dict(op="call", window=data["window"],
                                      request=dict(op="switch_workspace", path=str(workspace))))
    session = selected["active"]
    conn.close()
    joined.close()
    relay = WindowRelay(stack, path, first)
    # An explicit workspace also bypasses the release single-instance plugin.
    args = ["--core-workspace", workspace] if options.explicit or options.release_copy else []
    if options.stable_core:
        args = ["--connect-stable", workspace]
    gui = subprocess.Popen([bin_dir / "husk", *args], cwd=home, env=env, stdin=subprocess.DEVNULL)
    stack.callback(stop, gui)
    check(first, {"join", "device_settings", "workspace_info", "open", "sidebar"})
    time.sleep(.4)
    core.kill()
    core.wait()
    replacement, second = start()
    stack.callback(stop, gui)
    assert second["generation"] != first["generation"]
    relay.publish(second)
    check(second, {"join", "device_settings", "workspace_info", "recover_view"})
    stop(gui)
    stop(replacement)
    assert replacement.returncode == 0, replacement.returncode
    assert not path.exists()
    if options.stable_core:
        assert (home / ".husk/config.toml").read_text() == "# development fixture"
        assert (old_config / "config.toml").read_text() == "# development fixture"
        assert not any((home / ".husk" / p).exists() for p in ("dev", "husk-core", "husk-core-dev"))
        print("Debug GUI reconnected to the same migrated data after a release Core restart")
