"""Compare the old embedded manager with the owner's real local IPC.

Uses the same bytes, workspace path and loopback provider. No real profiles,
credentials, displays or native inputs. See docs/goals/husk-core-daemon.md.
"""
import argparse
import ctypes
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import signal
import socket
from statistics import median
import subprocess
import sys
import tempfile
import threading
import time

from history_fixture import line, seed_history


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        msg = data["messages"][-1]
        delta, reason = {"content": "ok"}, "stop"
        if data.get("tools") and "bench-approve" in str(msg):
            assert "apply_patch" in {t["function"]["name"] for t in data["tools"]}
            delta = {"tool_calls": [dict(index=0, id="bench", type="function",
                     function=dict(name="apply_patch", arguments=json.dumps({
                        "patch": "*** Begin Patch\n*** Add File: denied.txt\n+rejected\n*** End Patch\n"})))]}
            reason = "tool_calls"
        elif data.get("tools") and "bench-cancel" in str(msg):
            waiting.set()
            release.wait(timeout=10)
        try:
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for part in ({"role": "assistant"}, delta, {}):
                record = dict(id="compare", object="chat.completion.chunk", model="m", created=1,
                              choices=[dict(index=0, delta=part, finish_reason=None if part else reason)])
                self.wfile.write(b"data: " + line(record) + b"\n")
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


def rpc(stream, op, **args):
    reader, writer = stream
    writer.write(line(dict(op=op, **args)))
    writer.flush()
    msg = json.loads(reader.readline())
    assert "result" in msg, (op, msg.get("error"))
    return msg["result"]


def read_stats(pid):
    rss = int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)]))
    flag = "-M" if sys.platform == "darwin" else "-L"
    count = len(subprocess.check_output(["ps", flag, "-p", str(pid)]).splitlines()) - 1
    if sys.platform == "darwin":
        usage = (ctypes.c_uint64 * 20)()
        assert ctypes.CDLL(None).proc_pid_rusage(pid, 2, ctypes.byref(usage)) == 0
        written = usage[19]
    else:
        counters = Path(f"/proc/{pid}/io").read_text().splitlines()
        written = int(dict(row.split(": ") for row in counters)["write_bytes"])
    return dict(rss_kib=rss, threads=count, disk_write_bytes=written)


def finish(proc):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
        if pid:
            proc.returncode = os.waitstatus_to_exitcode(status)
            assert proc.returncode == 0
            return usage.ru_maxrss // (1024 if sys.platform == "darwin" else 1)
        time.sleep(.03)
    raise AssertionError("process did not shut down")


def start(stack, owner):
    args = [core, home] if owner else [embedded]
    proc = stack.enter_context(subprocess.Popen(args, cwd=home, env=env,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE))
    stack.callback(lambda: proc.kill() if proc.poll() is None else None)
    if owner:
        key = os.urandom(32)
        proc.stdin.write(key)
        proc.stdin.close()
    result = json.loads(proc.stdout.readline())
    if not owner:
        return proc, (proc.stdout, proc.stdin), result["id"]
    connection = stack.enter_context(socket.socket(socket.AF_UNIX))
    connection.settimeout(15)
    connection.connect(result["socket"])
    reader = stack.enter_context(connection.makefile("rb"))
    writer = stack.enter_context(connection.makefile("wb"))
    writer.write(key + line(dict(version=1, generation=result["generation"], required_features=["receipts"])))
    writer.flush()
    assert json.loads(reader.readline())["ok"]
    connection.close()
    stream = reader, writer
    return proc, stream, rpc(stream, "attach", id=active)["id"]


def measure(owner):
    waiting.clear()
    release.clear()
    with ExitStack() as stack:
        stack.callback(release.set)
        start_time = time.perf_counter()
        proc, stream, sid = start(stack, owner)
        assert sid == active
        result = {"cold_ms": (time.perf_counter() - start_time) * 1000}

        def request(op, **args):
            return rpc(stream, op, **args)

        def timed(name, op, **args):
            before = time.perf_counter()
            value = request(op, **args)
            result[name] = (time.perf_counter() - before) * 1000
            return value

        def status():
            if not owner:
                return request("status")
            page = request("history")
            return {"approval": page["pending"][1], "running": page["status"]["running"]}

        assert fixture in [row["id"] for row in timed("sidebar_ms", "list")]
        page = timed("page_ms", "inspect", id=fixture)
        result["first_screen_ms"] = (time.perf_counter() - start_time) * 1000
        assert page["total"] == 10000 and page["turns"] == 5000 and len(page["history"]) == 50
        assert "fixture-4999 " in str(page)
        samples = []
        for _ in range(10):
            timed("warm", "inspect", id=fixture)
            samples.append(result.pop("warm"))
        result["warm_ms"] = median(samples)
        time.sleep(.15)
        result.update(read_stats(proc.pid))
        request("prompt", text="bench-approve")
        for _ in range(200):
            approval = status()["approval"]
            if approval:
                break
            time.sleep(.03)
        assert approval, status()
        timed("decision_ms", "decide", request_id=approval["ApprovalRequested"]["request_id"], approved=False)
        for _ in range(200):
            if not status()["running"]:
                break
            time.sleep(.03)
        time.sleep(.15)
        assert not (home / "workspace/denied.txt").exists()
        request("prompt", text="bench-cancel")
        assert waiting.wait(12), status()
        timed("cancel_ms", "cancel")
        release.set()
        for _ in range(150):
            if not status()["running"]:
                break
            time.sleep(.03)
        assert not status()["running"]
        time.sleep(.12)
        result["total_write_bytes"] = read_stats(proc.pid)["disk_write_bytes"]
        if owner:
            stream[0].close()
            stream[1].close()
            proc.send_signal(signal.SIGTERM)
        else:
            proc.stdin.close()
        result["peak_rss_kib"] = finish(proc)
        return {key: round(value, 3) for key, value in result.items()}


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("embedded", type=Path)
parser.add_argument("core", type=Path)
parser.add_argument("rounds", type=int, nargs="?", default=7)
parser.add_argument("--check", action="store_true", help="check paired median regression budgets")
options = parser.parse_args()
embedded, core = options.embedded.resolve(), options.core.resolve()
rounds = options.rounds
if rounds < (7 if options.check else 1):
    parser.error("use at least one round, or seven for --check")
waiting, release = threading.Event(), threading.Event()
with tempfile.TemporaryDirectory() as temp, ExitStack() as suite:
    server = suite.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Model))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    suite.callback(server.shutdown)
    root = Path(temp).resolve()
    home = root / "husk-core-ab"
    home.mkdir(mode=0o700)
    for name in ["config", "data", "workspace"]:
        (home / name).mkdir(mode=0o700)
    (home / "synthetic-only").touch()
    env = dict(TMPDIR=str(root), HOME=str(home), PATH=os.environ["PATH"], XDG_CONFIG_HOME=str(home / "cfg"),
               XDG_DATA_HOME=str(home / "xdg"))
    (home / "config/config.toml").write_text(f'''active_provider="test"
active_model="m"
[providers.test]
kind="openai_completions"
base_url="http://127.0.0.1:{server.server_port}/v1"
api_key="synthetic"
models=["m"]
''')
    with ExitStack() as seed:
        child, channel, active = start(seed, False)
        assert rpc(channel, "seed") == active
        child.stdin.close()
        finish(child)
    fixture, size = seed_history(home, active, 5000)
    print(json.dumps(dict(turns=5000, journal_bytes=size)))
    # Keep only the conversations. Both processes initialize an empty
    # memory store and rebuild the long fixture's index for the first time.
    pristine = root / "pristine"
    pristine.mkdir(mode=0o700)
    for name in ["config", "data/conversations", "workspace"]:
        shutil.copytree(home / name, pristine / name)
    (pristine / "synthetic-only").touch()
    rows = {"owner": [], "embedded": []}
    for trial in range(rounds):
        for is_core in (bool(trial % 2), not trial % 2):
            shutil.rmtree(home)
            shutil.copytree(pristine, home)
            name = "owner" if is_core else "embedded"
            values = measure(is_core)
            rows[name].append(values)
            print(json.dumps(dict(trial=trial + 1, mode=name, **values)))
    summaries = {}
    for name, values in rows.items():
        summaries[name] = {key: median(row[key] for row in values) for key in values[0]}
        print(json.dumps(dict(median=name, **summaries[name])))

if options.check:
    # Compare only alternating samples from this host. Tiny baseline delays
    # and noisy write counters need an absolute allowance for local IPC.
    old, new = summaries["embedded"], summaries["owner"]
    limits = {
        "cold_ms": old["cold_ms"] * 1.10,
        "first_screen_ms": old["first_screen_ms"] * 1.10,
        "warm_ms": old["warm_ms"] * 1.10,
        "decision_ms": old["decision_ms"] + 25,
        "cancel_ms": old["cancel_ms"] + 5,
        "peak_rss_kib": old["peak_rss_kib"] * 1.25,
        "rss_kib": old["rss_kib"] * 1.25,
        "threads": old["threads"] + 2,
        "disk_write_bytes": old["disk_write_bytes"] + 256 * 1024,
        "total_write_bytes": old["total_write_bytes"] + 256 * 1024,
    }
    exceeded = {key: dict(actual=new[key], limit=round(limit, 3))
                for key, limit in limits.items() if new[key] > limit}
    print(json.dumps(dict(exceeded=exceeded)))
    if exceeded:
        raise SystemExit("Paired Core regression budgets exceeded")
