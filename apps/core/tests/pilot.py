"""Isolated core wire test. No desktop, installed providers or live accounts."""

import json
import os
import select
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, suppress
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from statistics import median
from history_fixture import seed_history

metrics = {}
result_seen = threading.Event()
release_provider = threading.Event()


def timed(label, function, *args, **kwargs):
    start = time.perf_counter()
    result = function(*args, **kwargs)
    metrics[label + "_ms"] = round(1000 * (time.perf_counter() - start), 2)
    return result


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        try:
            self.respond()
        except (BrokenPipeError, ConnectionResetError):
            # Cancellation and SIGKILL close the test model's response stream.
            pass

    def respond(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        names = {t["function"]["name"] for t in body.get("tools", [])}
        assert ("screenshot" in names)==("ui_snapshot" in names)
        device = next(
            (name for name in ("ui_snapshot", "browser_open") if name in names), None
        )
        if device:
            assert ("computer" in names) == (device == "ui_snapshot")
            assert ("browser_open" in names) == (device == "browser_open")
        else:
            assert not ({"computer","screenshot","browser_upload","browser_download","browser_screenshot"} & names)
        if "simulated response hold-after-result" in str(body["messages"]):
            # The next provider round starts after the checkpoint barrier.
            result_seen.set()
            release_provider.wait(timeout=15)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        time.sleep(0.3)
        delta_out = {"content": "shared reply"}
        stop = "stop"
        if device:
            if "approval-race" in str(body["messages"]) and any(
                m["role"] == "tool" for m in body["messages"]
            ):
                delta_out = {"content": "race finished"}
            elif "simulated response" in str(body["messages"]):
                delta_out = {"content": "device completed"}
            else:
                arguments = (
                    {} if device == "ui_snapshot" else {"url": "https://example.org/"}
                )
                delta_out = {
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": "call_device",
                            "type": "function",
                            "function": {
                                "name": device,
                                "arguments": json.dumps(arguments),
                            },
                        }
                    ]
                }
                stop = "tool_calls"
        elif "fixture__echo" in names:
            if "fixture tool reply" in str(body["messages"]):
                delta_out = {"content": "MCP completed"}
            else:
                delta_out = {
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": "call_1",
                            "type": "function",
                            "function": {"name": "fixture__echo", "arguments": "{}"},
                        }
                    ]
                }
                stop = "tool_calls"
        for delta in [{"role": "assistant"}, delta_out, {}]:
            choice = {
                "index": 0,
                "delta": delta,
                "finish_reason": None if delta else stop,
            }
            chunk = {
                "id": "test",
                "object": "chat.completion.chunk",
                "created": 1,
                "model": body["model"],
                "choices": [choice],
            }
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


def line(value):
    return json.dumps(value).encode() + b"\n"


def rpc(client, op, **params):
    client.write(line(dict(op=op, **params)))
    result = json.loads(client.readline())
    assert "result" in result, result
    return result["result"]


def launch(count):
    key = os.urandom(32)
    children = []
    for _ in range(count):
        proc = subprocess.Popen(
            [binary, base],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=base,
        )
        cleanup.callback(stop, proc)
        children.append(proc)
        # A contender can lose the profile lock and exit before reading stdin.
        # Verify its exact rejection below, even if closing the pipe races it.
        with suppress(BrokenPipeError):
            proc.stdin.write(key)
            proc.stdin.close()
    winners = []
    for proc in children:
        assert select.select([proc.stdout], [], [], 20)[0], "startup timeout"
        header = proc.stdout.readline()
        if header:
            winners.append((proc, json.loads(header), key))
        else:
            assert proc.wait(timeout=3) != 0
            error = proc.stderr.read()
            assert b"already in use" in error, error
    assert len(winners) == 1
    return winners[0]


def stop(proc):
    if proc.poll() is None:
        proc.kill()
        proc.wait(timeout=5)


def signal_at_discovery(sig):
    # A launcher can see the ticket before it reads the startup banner.
    # Back-pressure stdout to hold the process at that exact boundary.
    ticket = base / "config" / "editor.ticket"
    assert not ticket.exists()
    reader, writer = socket.socketpair()
    with reader, writer:
        writer.setblocking(False)
        with suppress(BlockingIOError):
            while True:
                writer.sendall(b" " * 4096)
        writer.setblocking(True)
        proc = subprocess.Popen(
            [binary, base], cwd=base, stdin=subprocess.PIPE, stdout=writer,
            stderr=subprocess.PIPE,
        )
        cleanup.callback(stop, proc)
        writer.close()
        proc.stdin.write(os.urandom(32))
        proc.stdin.close()
        deadline = time.monotonic() + 6
        while not ticket.exists():
            assert proc.poll() is None and time.monotonic() < deadline, sig
            time.sleep(0.01)
        proc.send_signal(sig)
        reader.settimeout(6)
        while reader.recv(65536):
            pass
        assert proc.wait(timeout=6) == 0, (sig, proc.returncode, proc.stderr.read())
        assert not ticket.exists(), sig


def connect(header, key, version=1, accepted=True, **features):
    sock = cleanup.enter_context(socket.socket(socket.AF_UNIX))
    sock.settimeout(8)
    sock.connect(header["socket"])

    # Buffered reads avoid a syscall per byte for the history benchmark.
    class Client:
        def __init__(self):
            self.reader = sock.makefile("rb")

        def readline(self):
            return self.reader.readline()

        def write(self, data):
            sock.sendall(data)

        def close(self):
            self.reader.close()
            sock.close()

    client = Client()
    cleanup.callback(client.close)
    client.write(key + line({"version": version, "generation": header["generation"], **features}))
    try:
        response = client.readline()
    except ConnectionResetError:
        response = b""
    assert bool(response) == accepted
    if accepted:
        assert json.loads(response)["ok"]
    return client


binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix="husk-core-") as temp, ExitStack() as cleanup:
    base = Path(temp)
    # No provider, preference, workspace or desktop state outside the fixture.
    os.environ.update(
        HOME=str(base),
        CFFIXED_USER_HOME=str(base.resolve()),
        XDG_DATA_HOME=str(base / "xdg-data"),
        XDG_CONFIG_HOME=str(base / "xdg-config"),
    )
    os.environ.pop("AGENT_SESSION_DB", None)
    http = cleanup.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Provider))
    threading.Thread(target=http.serve_forever, daemon=True).start()
    config = base / "config"
    config.mkdir()
    (config / "config.toml").write_text(f"""active_provider="test"
active_model="m"
[providers.test]
kind="openai_completions"
base_url="http://127.0.0.1:{http.server_port}/v1"
api_key="test"
models=["m"]
""")
    redirect = base / "data"
    redirect.symlink_to(config, target_is_directory=True)
    denied = subprocess.run(
        [binary, base],
        input=os.urandom(32),
        check=False,
        capture_output=True,
        timeout=5,
    )
    assert denied.returncode != 0 and b"unsafe pilot storage" in denied.stderr
    redirect.unlink()
    proc, header, key = launch(10)
    connect(header, key, version=2, accepted=False).close()
    connect(header, os.urandom(32), accepted=False).close()
    a, b = connect(header, key), connect(header, key)
    note = "Prefer green tea"
    rpc(a, "remember", text=note)
    assert note in str(rpc(b, "memory"))
    connect(header, key, accepted=False, min_version=2)
    connect(header, key, accepted=False, min_format=100)
    connect(header, key, accepted=False, required_features=["future"])
    negotiated = connect(header, key, min_version=1, max_version=2, min_format=1, max_format=1,
                         required_features=["receipts", "drain"])
    assert "receipts" in rpc(negotiated, "info")["features"]
    negotiated.close()
    session = rpc(a, "create")
    assert session == rpc(b, "attach", id=session["id"])
    assert session["id"] in [s["id"] for s in rpc(b, "list")]
    assert rpc(a, "options")["active_model"] == "m"
    rpc(a, "configure", key="permission", value="readOnly")
    assert rpc(b, "options")["active_permission_mode"] == "readOnly"
    assert rpc(a, "execution")["execution_strategy"] == "react"
    b.write(line({"op": "configure", "key": "permission", "value": "unknown"}))
    assert "error" in json.loads(b.readline())
    # A slow journal must not hold the workspace registry and block Cancel.
    # Cover a cancellation between reserving a turn and durable admission.
    import fcntl
    (journal_lock,)=(base/"data"/"conversations").rglob(str(session["id"])+".lock")
    with ThreadPoolExecutor(max_workers=2) as pool:
        with journal_lock.open("rb+") as locked:
            fcntl.flock(locked,fcntl.LOCK_EX)
            pending=pool.submit(rpc,a,"prompt",text="never run while admitting",request_id="blocked")
            time.sleep(.2)
            assert not pending.done()
            cancel=pool.submit(rpc,b,"cancel")
            try:
                cancel.result(timeout=1.0)
                # A second window can still inspect the last complete
                # snapshot while the admission is waiting on its writer.
                observed = pool.submit(rpc, b, "inspect", id=session["id"])
                assert not observed.result(timeout=1.0)["interrupted_requests"]
                # Losing the disposable index must not turn a read into a
                # blocking write while another process holds the journal lock.
                index = journal_lock.with_suffix(".index.json")
                index.unlink()
                observed = pool.submit(rpc, b, "inspect", id=session["id"])
                assert not observed.result(timeout=1.0)["interrupted_requests"]
                assert not index.exists()
            finally:
                fcntl.flock(locked,fcntl.LOCK_UN)
        pending.result(timeout=4)
        for _ in range(100):
            outcome=rpc(b,"receipt",request_id="blocked")
            if outcome["state"]!="accepted":break
            time.sleep(.03)
        assert outcome["state"]=="cancelled",outcome
        assert index.is_file()
        assert not rpc(b,"history")["history"]
        time.sleep(.1)
        with journal_lock.open("rb+") as locked:
            fcntl.flock(locked,fcntl.LOCK_EX)
            pending=pool.submit(rpc,a,"queue",expected=[],items=["held"],revision=0)
            time.sleep(.2)
            assert not pending.done()
            cancel=pool.submit(rpc,b,"cancel")
            try:
                cancel.result(timeout=1.0)
            finally:
                fcntl.flock(locked,fcntl.LOCK_UN)
        assert pending.result(timeout=4)
        assert rpc(a,"queue",expected=["held"],items=[],revision=1)
    print("Direct cancellation during blocked admission and queue edits OK")
    barrier = threading.Barrier(2)

    def prompt(client):
        barrier.wait(timeout=5)
        client.write(line({"op": "prompt", "text": "hello"}))
        return json.loads(client.readline())

    with ThreadPoolExecutor(max_workers=2) as pool:
        replies = list(pool.map(prompt, (a, b)))
    assert {"result": True} in replies and {"error": "session busy"} in replies, replies
    for _ in range(100):
        history = rpc(b, "history")
        if (
            "shared reply" in str(history["history"])
            and not history["status"]["running"]
        ):
            break
        time.sleep(0.1)
    else:
        raise AssertionError(history)
    for c in (a, b):
        events = []
        while event := rpc(c, "event"):
            assert event["instance"] == session["instance"]
            events.append(event)
        assert "shared reply" in str(events), events

    # Concurrent retry after losing the ack must return one identity.
    race = rpc(a, "create")
    rpc(b, "attach", id=race["id"])
    args = dict(text="same input", request_id="same-id", client_id="same-window")
    def repeat(client):
        barrier.wait(timeout=5)
        return rpc(client, "prompt", **args)
    with ThreadPoolExecutor(max_workers=2) as pool:
        replies = list(pool.map(repeat, (a, b)))
    assert replies[0]["turn"] == replies[1]["turn"]
    for _ in range(100):
        if rpc(a, "receipt", request_id="same-id", client_id="same-window")["state"] == "completed":
            break
        time.sleep(.05)
    else:
        raise AssertionError("receipt absent")
    assert sum(r["role"] == "user" for r in rpc(a, "history")["history"]) == 1
    queued = rpc(a, "enqueue", text="queue once", request_id="queue-1")
    assert queued["state"] == "queued" and rpc(b, "enqueue", text="queue once", request_id="queue-1") == queued
    rpc(a, "attach", id=session["id"])
    rpc(b, "attach", id=session["id"])
    # Never run a device driver in this test. Only the requesting
    # connection receives calls, and it can claim a request exactly once.
    def rejected(client, op, **params):
        client.write(line(dict(op=op, **params)))
        assert "error" in json.loads(client.readline())

    for command, tool, disconnect in [
        ("/computer", "ui_snapshot", False),
        ("/browser", "browser_open", False),
        ("/computer", "ui_snapshot", True),
    ]:
        owner = connect(header, key)
        target = rpc(owner, "create")
        observer = connect(header, key)
        rpc(observer, "attach", id=target["id"])
        rejected(owner, "device_prompt", text="not an explicit command")
        rpc(owner, "device_prompt", text=command + " test")
        approved = False
        for _ in range(100):
            snapshot = rpc(observer, "inspect", id=target["id"])
            if snapshot["approval"] and not approved:
                approval = snapshot["approval"]["ApprovalRequested"]
                rpc(
                    observer, "decide", request_id=approval["request_id"], approved=True
                )
                approved = True
            pending = rpc(owner, "device_poll")
            if pending:
                break
            time.sleep(0.05)
        else:
            raise AssertionError(str(snapshot)[-1500:])
        assert pending["name"] == tool
        token = pending["request"]
        rejected(observer, "device_poll", claim=token)
        rejected(owner, "device_reply", request=token, result={"Ok": "unclaimed"})
        assert pending == rpc(owner, "device_poll", claim=token)
        rejected(owner, "device_poll", claim=token)
        if disconnect:
            owner.close()
            for _ in range(100):
                snapshot = rpc(observer, "inspect", id=target["id"])
                if (
                    "shared reply" in str(snapshot["history"])
                    and not snapshot["status"]["running"]
                ):
                    break
                time.sleep(0.05)
            else:
                raise AssertionError("device call remained live after disconnect")
            rpc(observer, "configure", key="mode", value="plan")
            rejected(observer, "device_prompt", text="/computer test")
            observer.close()
            continue
        if command == "/computer":
            rpc(
                owner,
                "device_reply",
                request=token,
                result={"Ok": "simulated response"},
            )
            for _ in range(100):
                snapshot = rpc(observer, "inspect", id=target["id"])
                if (
                    "device completed" in str(snapshot["history"])
                    and not snapshot["status"]["running"]
                ):
                    break
                time.sleep(0.05)
            else:
                raise AssertionError(snapshot)
        else:
            rpc(observer, "configure", key="permission", value="readOnly")
            rejected(owner, "device_reply", request=token, result={"Ok": "late"})
            timed("cancel_ack", rpc, observer, "cancel")
        rejected(owner, "device_poll")
        owner.close()
        observer.close()
    if "--faults" in sys.argv:
        owner, observer = connect(header, key), connect(header, key)
        target = rpc(owner, "create")
        rpc(observer, "attach", id=target["id"])
        rpc(owner, "device_prompt", text="/computer approval-race")
        for _ in range(100):
            state = rpc(observer, "inspect", id=target["id"])
            if state["approval"]:
                request_id = state["approval"]["ApprovalRequested"]["request_id"]
                break
            time.sleep(0.05)
        else:
            raise AssertionError("missing approval for race")
        barrier = threading.Barrier(2)

        def decide(pair):
            client, approved = pair
            barrier.wait(timeout=5)
            client.write(
                line({"op": "decide", "request_id": request_id, "approved": approved})
            )
            return json.loads(client.readline())

        with ThreadPoolExecutor(max_workers=2) as pool:
            votes = list(pool.map(decide, [(owner, True), (observer, False)]))
        assert (
            sum("result" in v for v in votes) == 1
            and sum("error" in v for v in votes) == 1
        ), votes
        rejected(observer, "decide", request_id=request_id, approved=True)
        calls = 0
        for _ in range(100):
            state = rpc(observer, "inspect", id=target["id"])
            if not state["status"]["running"] and "race finished" in str(
                state["history"]
            ):
                break
            owner.write(line({"op": "device_poll"}))
            pending = json.loads(owner.readline()).get("result")
            if pending:
                calls += 1
                token = pending["request"]
                assert rpc(owner, "device_poll", claim=token) == pending
                rpc(
                    owner,
                    "device_reply",
                    request=token,
                    result={"Ok": "simulated response"},
                )
            time.sleep(0.05)
        else:
            raise AssertionError("approval race never settled")
        assert calls == int("result" in votes[0])
        owner.close()
        observer.close()
        print("Competing decisions accepted once and rejected replay")
    if sys.platform == "darwin":
        from mcp_fixture import spec

        folder = config / "mcp" / "fixture"
        folder.mkdir(parents=True)
        (folder / "manifest.json").write_bytes(line(spec))
        view = rpc(b, "connectors")
        (item,) = view["items"]
        # The actor may still be committing its turn after the final delta.
        for _ in range(80):
            b.write(
                line(
                    {
                        "op": "change_connector",
                        "action": "enable",
                        "source": item["source"],
                        "generation": view["generation"],
                        "epoch": view["epoch"],
                        "revision": item["revision"],
                    }
                )
            )
            reply = json.loads(b.readline())
            if reply == {"result": True}:
                break
            assert "空闲" in reply["error"], reply
            time.sleep(0.05)
        else:
            raise AssertionError("session did not settle")
        rpc(a, "configure", key="permission", value="default")
        assert rpc(b, "options")["active_permission_mode"] == "default"
        # Configuration updates can still be settling after options are visible.
        for _ in range(40):
            a.write(line({"op": "prompt", "text": "test connector"}))
            reply = json.loads(a.readline())
            if reply == {"result": True}:
                break
            assert reply == {"error": "session busy"}, reply
            time.sleep(0.05)
        else:
            raise AssertionError("permission change did not settle")
        approved = False
        for _ in range(100):
            history = rpc(b, "inspect", id=session["id"])
            if history["approval"] and not approved:
                request = history["approval"]["ApprovalRequested"]
                assert request["tool_name"] == "fixture__echo", request
                a.write(
                    line(
                        {
                            "op": "change_connector",
                            "action": "reconnect",
                            "source": item["source"],
                            "generation": view["generation"],
                            "epoch": view["epoch"] + 1,
                            "revision": item["revision"],
                        }
                    )
                )
                assert "空闲" in json.loads(a.readline())["error"]
                timed(
                    "approval_ack",
                    rpc,
                    b,
                    "decide",
                    request_id=request["request_id"],
                    approved=True,
                )
                approved = True
            if (
                "MCP completed" in str(history["history"])
                and not history["status"]["running"]
            ):
                break
            time.sleep(0.1)
        else:
            raise AssertionError(str(history)[-1200:])
        assert approved
    for c in (a, b):
        c.close()
    time.sleep(0.2)
    proc.send_signal(signal.SIGINT)
    assert proc.wait(timeout=6) == 0, proc.stderr.read()
    assert not Path(header["socket"]).exists()
    if "--measure" in sys.argv:
        fixture, metrics["journal_bytes"] = seed_history(base, session["id"], 5000)
    proc, new_header, new_key = timed("process_ready", launch, 1)
    assert new_header["generation"] != header["generation"]
    c = timed("workspace_open", connect, new_header, new_key)
    if "--measure" in sys.argv:
        rows = timed("sidebar", rpc, c, "list")
        assert any(r["id"] == fixture for r in rows)
        page = timed("first_page", rpc, c, "inspect", id=fixture)
        assert (
            page["total"] == 10000
            and page["turns"] == 5000
            and len(page["history"]) == 50
        ), (page["turns"], len(page["history"]))
        assert "fixture-4999" in str(page)
        before = page["total"] - len(page["history"])
        previous = rpc(c, "inspect", id=fixture, before=before)
        assert "fixture-4974 " in previous["history"][-1]["content"]
        assert "fixture-4975 " in page["history"][0]["content"]
        samples = []
        for _ in range(10):
            timed("warm_page", rpc, c, "inspect", id=fixture)
            samples.append(metrics.pop("warm_page_ms"))
        metrics["median_warm_page_ms"] = round(median(samples), 2)
        metrics["rss_kib"] = int(
            subprocess.check_output(["ps", "-o", "rss=", "-p", str(proc.pid)])
        )
        thread_flag = "-M" if sys.platform == "darwin" else "-L"
        metrics["threads"] = (
            len(
                subprocess.check_output(
                    ["ps", thread_flag, "-p", str(proc.pid)]
                ).splitlines()
            )
            - 1
        )
        if sys.platform == "darwin":
            import ctypes

            # Darwin rusage_info_v2: UUID, sixteen u64 counters, read/write bytes.
            usage = (ctypes.c_uint64 * 20)()
            if ctypes.CDLL(None).proc_pid_rusage(proc.pid, 2, ctypes.byref(usage)) == 0:
                metrics["disk_write_bytes"] = usage[19]
        elif sys.platform == "linux":
            io = Path(f"/proc/{proc.pid}/io").read_text().splitlines()
            metrics["disk_write_bytes"] = int(
                dict(row.split(": ") for row in io)["write_bytes"]
            )
        c.close()
        proc.send_signal(signal.SIGTERM)
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
            if pid:
                proc.returncode = os.waitstatus_to_exitcode(status)
                assert proc.returncode == 0
                metrics["peak_rss_kib"] = usage.ru_maxrss // (
                    1024 if sys.platform == "darwin" else 1
                )
                break
            time.sleep(0.05)
        else:
            raise AssertionError("benchmark core did not exit")
        print(json.dumps(metrics, sort_keys=True))
        proc, new_header, new_key = launch(1)
        c = connect(new_header, new_key)
    rpc(c, "attach", id=session["id"])
    assert "shared reply" in str(rpc(c, "history"))
    assert note in str(rpc(c, "memory"))
    if "--faults" in sys.argv:
        # The acknowledgement guarantees durable input, never autonomous retry.
        pending_session = rpc(c, "create")
        args = dict(text="accepted-before-crash", request_id="crash-admit")
        ack = rpc(c, "prompt", **args)
        assert ack["state"] == "accepted"
        stop(proc)
        c.close()
        proc, recovered, secret = launch(1)
        assert recovered["generation"] != new_header["generation"]
        new_header = recovered
        c = connect(recovered, secret)
        rpc(c, "attach", id=pending_session["id"])
        state = rpc(c, "inspect", id=pending_session["id"])
        assert not state["status"]["running"] and not state["queue"]
        assert "shared reply" not in str(state["history"])
        replay = rpc(c, "prompt", **args)
        assert replay["turn"] == ack["turn"] and replay["state"] == "interrupted"
        assert replay["input"] == args["text"]
        assert state["interrupted_requests"] == [replay], state
        print("Crash recovery passed: accepted")
        # Crash before a result, after its checkpoint, and after commit
        # without draining the event stream. No physical input is sent.
        for phase, expected in [
            ("claimed", 1),
            ("hold-after-result", 0),
            ("committed", None),
        ]:
            target = rpc(c, "create")
            device = dict(text="/computer interrupted", request_id="crash-" + phase)
            ack = rpc(c, "device_prompt", **device)
            approved = False
            for _ in range(100):
                state = rpc(c, "inspect", id=target["id"])
                if state["approval"] and not approved:
                    approval = state["approval"]["ApprovalRequested"]
                    assert approval["tool_name"] == "ui_snapshot"
                    rpc(c, "decide", request_id=approval["request_id"], approved=True)
                    approved = True
                pending = rpc(c, "device_poll")
                if pending:
                    break
                time.sleep(0.05)
            else:
                raise AssertionError(str(state)[-1000:])
            token = pending["request"]
            assert rpc(c, "device_poll", claim=token) == pending
            assert rpc(c, "inspect", id=target["id"])["recovery_unknown_tools"] is None
            marker = "unacknowledged-device-" + os.urandom(16).hex()
            saved = "simulated response " + phase
            if phase != "claimed":
                rpc(c, "device_reply", request=token, result={"Ok": saved})
                if phase == "hold-after-result":
                    assert result_seen.wait(timeout=10)
                else:
                    for _ in range(100):
                        state = rpc(c, "inspect", id=target["id"])
                        if not state["status"]["running"] and "device completed" in str(
                            state["history"]
                        ):
                            break
                        time.sleep(0.05)
                    else:
                        raise AssertionError("turn did not commit")
            stop(proc)
            if phase == "hold-after-result":
                release_provider.set()
            c.close()
            proc, recovered, secret = launch(1)
            assert recovered["generation"] != new_header["generation"]
            c = connect(recovered, secret)
            rpc(c, "attach", id=target["id"])
            before = rpc(c, "inspect", id=target["id"])["history"]
            seen = rpc(c, "device_prompt", **device)
            assert ack["turn"] == seen["turn"]
            assert seen["state"] == ("completed" if phase == "committed" else "interrupted"), seen
            rejected(c, "device_reply", request=token, result={"Ok": marker})
            rejected(c, "device_poll", claim=token)
            state = rpc(c, "inspect", id=target["id"])
            assert not state["status"]["running"]
            assert marker not in str(state["history"])
            assert state["history"] == before
            rejected(c, "device_poll")
            assert state["recovery_unknown_tools"] == expected
            contents = [row.get("content") or "" for row in before]
            assert sum(saved in text for text in contents) == int(phase != "claimed")
            assert contents.count("device completed") == int(phase == "committed")
            new_header = recovered
            assert "shared reply" in str(rpc(c, "inspect", id=session["id"])["history"])
            print("Crash recovery passed:", phase)
    c.close()
    time.sleep(0.2)
    proc.send_signal(signal.SIGINT)
    assert proc.wait(timeout=6) == 0
    print("Core ownership, handshake, shared memory, turn, fanout and restart passed")
    if "--faults" in sys.argv:
        for sig in (signal.SIGINT, signal.SIGTERM):
            signal_at_discovery(sig)
        print("Orderly shutdown at ticket publication for SIGINT and SIGTERM")
