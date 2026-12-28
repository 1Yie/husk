"""Run the actual Tauri application against a disposable Core and loopback model.

The driver is served only by this test server, alongside a Vite production build.
There is no application test hook, IPC mock or connection to the developer's Vite.
"""
import argparse
import json
import os
from pathlib import Path
import plistlib
import queue
import secrets
import select
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, SimpleHTTPRequestHandler, ThreadingHTTPServer

if not __debug__:
    raise SystemExit("Desktop flow requires assertions")
if sys.platform != "darwin":
    raise SystemExit("Run this WKWebView test on a macOS desktop")

repo = Path(__file__).resolve().parents[1]
frontend = repo / "apps/desktop/frontend"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("bin_dir", type=Path, help="directory containing the built Core and its siblings")
bins = parser.parse_args().bin_dir.resolve()
driver = (repo / "apps/core/tests/fixtures/desktop-flow.js").read_text()
events = queue.Queue()
calls = []
nonce = secrets.token_hex(16)


class Site(SimpleHTTPRequestHandler):
    def __init__(self, *args):
        super().__init__(*args, directory=str(dist))

    def log_message(self, *args):
        pass

    def end_headers(self):
        self.send_header("Cache-Control", "no-store")
        super().end_headers()

    def do_POST(self):
        if self.path != "/result/" + nonce:
            return self.send_error(404)
        events.put(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        self.send_response(204)
        self.end_headers()


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        last = req["messages"][-1]
        stop = "stop"
        chunks = [{"content": "Desktop fixture"}]
        if req.get("tools"):
            assert req["model"] == "fixture"
            if last["role"] == "user":
                case = next(c for c in ("accept", "refuse") if f"proof-{c}" in str(last))
                assert "apply_patch" in {t["function"]["name"] for t in req["tools"]}
                patch = f"*** Begin Patch\n*** Add File: {case}.txt\n+verified {case}\n*** End Patch\n"
                chunks = [{"tool_calls": [dict(index=0, id=case, type="function", function={
                    "name": "apply_patch", "arguments": json.dumps({"patch": patch})})]}]
                stop = "tool_calls"
            else:
                assert last["role"] == "tool", last
                case = last["tool_call_id"]
                assert case in ("accept", "refuse")
                assert (workspace / f"{case}.txt").exists() == (case == "accept")
                chunks = [{"content": "finished-"}, {"content": case}]
            calls.append((case, last["role"]))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta in [{"role": "assistant"}, *chunks, {}]:
            choice = dict(index=0, delta=delta, finish_reason=None if delta else stop)
            event = dict(id="local", object="chat.completion.chunk", model="fixture", choices=[choice])
            if not delta:
                event["usage"] = dict(prompt_tokens=100, completion_tokens=50, total_tokens=150)
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
            self.wfile.flush()
        self.wfile.write(b"data: [DONE]\n\n")


def serve(handler):
    server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), handler))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    return f"http://127.0.0.1:{server.server_port}"


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=12)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise


def check_display():
    # The real splash waits for two animation frames. macOS suspends those
    # frames on lock. Never bypass that handoff or count a locked run as a pass.
    root = plistlib.loads(subprocess.check_output(
        ["/usr/sbin/ioreg", "-a", "-n", "Root", "-d", "1"]))
    if isinstance(root, list):
        root = root[0]
    for session in root.get("IOConsoleUsers", []):
        if session.get("kCGSSessionOnConsoleKey") and session.get("CGSSessionScreenIsLocked"):
            raise SystemExit("Desktop flow incomplete: macOS screen locked, WebView frames suspended")


def run(phase):
    # Install the driver only in this test's served copy of index.html.
    source = driver.replace("PHASE", json.dumps(phase)).replace("RESULT_PATH", json.dumps("/result/" + nonce))
    (dist / "index.html").write_text(index.replace("</body>", f"<script>{source}</script></body>"))
    with ExitStack() as processes:
        core = subprocess.Popen([bins / "husk-core", "--managed"], cwd=home, env=env,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
        processes.callback(stop, core)
        assert select.select([core.stdout], [], [], 30)[0], "Core did not announce readiness"
        ready = json.loads(core.stdout.readline())
        assert ready["pid"] == core.pid
        gui = subprocess.Popen([gui_bin, "--core-workspace", workspace], cwd=home, env=env,
                               stdin=subprocess.DEVNULL)
        processes.callback(stop, gui)
        deadline = time.monotonic() + 50
        while True:
            if time.monotonic() >= deadline:
                check_display()
                raise AssertionError((phase, calls, "no WebView result"))
            assert gui.poll() is None and core.poll() is None, (phase, gui.returncode, core.returncode)
            try:
                event = events.get(timeout=.25)
            except queue.Empty:
                continue
            assert event == {"phase": phase, "ok": True}, (event, calls)
            break
    assert core.returncode == 0, core.returncode
    assert (workspace / "accept.txt").read_bytes() == b"verified accept\n"
    assert not (workspace / "refuse.txt").exists()
    assert calls == [(case, role) for case in ("refuse", "accept") for role in ("user", "tool")], calls
    print("Desktop flow verified:", phase, calls, flush=True)
    return ready["generation"]


check_display()
with tempfile.TemporaryDirectory(dir="/private/tmp") as tmp, ExitStack() as stack:
    base = Path(tmp)
    home, dist = base / "home", base / "dist"
    workspace = home / "project"
    workspace.mkdir(parents=True)
    profile = home / ".husk"
    profile.mkdir(mode=0o700)
    subprocess.run(["node_modules/.bin/vite", "build", "--outDir", dist], cwd=frontend, check=True)
    index = (dist / "index.html").read_text()
    origin = serve(Site)
    model = serve(Model)
    # Keep the private dev URL out of normal desktop builds.
    target_dir = repo / "target/desktop-e2e"
    config = json.dumps({"identifier": "im.ingstar.husk.e2e", "build": {"devUrl": origin}})
    subprocess.run(["nice", "-n", "10", "cargo", "build", "--locked", "-p", "husk-desktop",
                    "--bin", "husk", "--target-dir", target_dir], cwd=repo, check=True,
                   env=dict(os.environ, TAURI_CONFIG=config))
    package = base / "bin"
    package.mkdir()
    gui_bin = package / "husk"
    # The launcher is only valid while this loopback port is owned by the test.
    shutil.move(target_dir / "debug/husk", gui_bin)
    for helper in ("husk-core", "husk-acp", "husk-code-mode-worker"):
        shutil.copy2(bins / helper, package / helper)
    env = dict(HOME=str(home), CFFIXED_USER_HOME=str(home), TMPDIR=str(home) + "/",
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", HTTPS_PROXY="http://127.0.0.1:1",
               NO_PROXY="localhost,127.0.0.1")
    (profile / "config.toml").write_text(f"""active_provider="local"
active_model="fixture"
[providers.local]
kind="openai_completions"
base_url="{model}/v1"
api_key="fixture-only"
[[providers.local.models]]
id="fixture"
name="fixture"
[providers.local.models.cost]
input=1250.0
output=2500.0
""")
    (profile / "config.toml").chmod(0o600)
    first = run("send")
    assert run("reopen") != first
    print("Real main WebView, approval, exact file bytes and cold history passed")
