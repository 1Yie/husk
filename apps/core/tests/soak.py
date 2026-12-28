"""Concurrent real subscriber load. Invoked by windows_ui.py --soak."""
import os
import queue
import statistics
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def check_history(view, target, prompts):
    page = view.call("recover_view", **target)
    end = total = page["history_total"]
    rows = []
    while end:
        assert page["history_total"] == total and 0 < len(page["history"]) <= end
        rows[:0] = page["history"]
        end -= len(page["history"])
        if end:
            page = view.call("history_page", **target, payload={"before": end})
    actual = [(r["role"], r["content"]) for r in rows if r["role"] != "system"]
    expected = [row for text in prompts for row in (("user", text), ("assistant", "reply to " + text))]
    assert actual == expected, (target, len(actual), len(expected))


def exercise(Window, owner, home, pid, samples):
    clients = []
    latencies = []
    count = int(os.environ.get("HUSK_SOAK_ROUNDS", "32"))
    assert 1 <= count <= 1000
    prompts = [[f"soak-task-{i}-{n}" for n in range(count)] for i in range(4)]
    for i in range(4):
        root = home / f"concurrent-{i}"
        root.mkdir()
        first = Window(root=str(root))
        sid = first.session["selection"]["active"]
        second = Window(root=str(root), id=sid)
        assert first.session["selection"]["instance"] == second.session["selection"]["instance"]
        clients.extend((w, {"path": str(root), "id": sid}) for w in (first, second))
    assert len({target["id"] for _, target in clients}) == 1
    barrier = threading.Barrier(len(clients), timeout=20)

    def job(i):
        w, target = clients[i]

        def call(op, **args):
            start = time.monotonic()
            reply = w.call(op, **args)
            latencies.append((time.monotonic() - start) * 1000)
            return reply

        turns = []
        for n in range(count):
            # The same request ID is submitted by both windows of each
            # project, and is valid again for the other three workspaces.
            key = f"turn-{n}"
            command = dict(**target, request_id=key,
                           payload={"Prompt": {"text": prompts[i//2][n]}})
            barrier.wait()
            accepted = call("command", **command)
            assert accepted["turn"] == call("command", **command)["turn"]
            turns.append(accepted["turn"])
            assert call("workspace_info")["root"] == target["path"]
            deadline = time.monotonic() + 15
            while True:
                receipt = call("receipt", **target, request_id=key)
                assert receipt["turn"] == accepted["turn"]
                if receipt["state"] == "completed":
                    if not call("stream_status", **target)["stream"]["running"]:
                        break
                else:
                    assert receipt["state"] == "accepted", receipt
                assert time.monotonic() < deadline, receipt
                time.sleep(.03)
            if n % 8 == 0:
                assert call("sidebar")["active"]["row"]["id"] == target["id"]
        return turns

    start = time.monotonic()
    with ThreadPoolExecutor(max_workers=len(clients)) as pool:
        results = list(pool.map(job, range(len(clients))))
    for i in range(0, len(clients), 2):
        assert results[i] == results[i + 1]
    assert len(set(sum(results, []))) == 4 * count
    assert sorted(samples) == sorted(sum(prompts, [])), len(samples)
    # Every subscriber must actually receive the final text once per turn,
    # with increasing cursor and the correct project/session identity.
    for i, (w, target) in enumerate(clients):
        received = []
        end = time.monotonic() + 10
        while time.monotonic() < end:
            try:
                msg = w.incoming.get(timeout=.1)
            except queue.Empty:
                if len(received) == count:
                    break
                continue
            assert msg.get("control") != "resync", "subscriber overflow"
            if msg.get("root") == target["path"] and "AssistantMessage" in msg.get("event", {}):
                assert msg["session"] == target["id"]
                assert msg["instance"] == w.session["selection"]["instance"]
                assert len(received) < count, ("extra reply", i)
                expected = "reply to " + prompts[i//2][len(received)]
                assert msg["event"]["AssistantMessage"] == expected, (i, expected, msg)
                received.append(msg["sequence"])
        assert len(received) == count and received == sorted(set(received)), received
        w.events.close()
    elapsed = time.monotonic() - start
    print(f"{len(clients)} subscribers, {len(latencies)} RPCs, {len(samples)} distinct turns in "
          f"{elapsed:.1f}s, median {statistics.median(latencies):.1f} ms, "
          f"p95 {sorted(latencies)[int(.95 * len(latencies))]:.1f} ms")
    # Churn through additional roots without any daemon restart. The single
    # owner remains attached, so normal process idle exit cannot mask leaks.
    for i in range(20):
        root = home / f"retire-{i}"
        root.mkdir()
        other = Window(root=str(root))
        other.events.close()
    end = time.monotonic() + 25
    while time.monotonic() < end:
        runtime = owner.call("workspace_info")["runtime"]
        assert runtime["pid"] == pid
        if runtime["loaded_workspaces"] == 1:
            break
        time.sleep(.3)
    assert runtime["loaded_workspaces"] == 1, runtime
    for i, (_, target) in enumerate(clients[::2]):
        view = Window(root=target["path"], id=target["id"])
        check_history(view, target, prompts[i])
        for n, turn in enumerate(results[2*i]):
            receipt = view.call("receipt", **target, request_id=f"turn-{n}")
            assert receipt["state"] == "completed" and receipt["turn"] == turn, (target, n, receipt)
        view.events.close()
    assert len(samples) == 4 * count, "reopening a workspace triggered a model call"
    if sys.platform == "linux":
        # Minimal Linux images can have BusyBox ps without column selection.
        lines = Path(f"/proc/{pid}/status").read_text().splitlines()
        rss = int(next(row for row in lines if row.startswith("VmRSS:")).split()[1])
    else:
        rss = int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)], text=True))
    print(f"Reclaimed 24 inactive workspaces, verified all four histories and receipts, RSS {rss} KiB")
