"""Interrupt persistence only after the device has claimed an admitted request."""

import json
import threading
import time
from contextlib import contextmanager

from disk_fixture import full_disk
from device_window import calls, pending, send

unsaved_seen = threading.Event()
queue_started = threading.Event()
release_queue = threading.Event()


@contextmanager
def block_replace(draft):
    # Portable failure for CI, even as root. Preserve the last good draft and
    # leave room for a small, erroneous standalone terminal receipt.
    saved = draft.with_suffix(".saved")
    draft.rename(saved)
    try:
        draft.mkdir()
        yield
    finally:
        draft.rmdir()
        saved.rename(draft)


def exercise(Window, connect, root, profile, mount, queue=False):
    previous = len(calls)
    owner = Window(root=str(root), new_window=True)
    selection = owner.session["selection"]
    sid = selection["active"]
    target = dict(path=str(root), id=sid)
    request = "device-lost-result"
    text = "/computer pixel-proof-uncertain"
    owner.call("command", **target, payload={"SetPermissionMode": {"mode": "bypassPermissions"}})
    until = time.monotonic() + 8
    while owner.call("stream_status", **target)["stream"]["running"]:
        assert time.monotonic() < until
        time.sleep(.02)
    args = dict(window=owner.id, root=str(root), id=sid, instance=selection["instance"],
                revision=selection["revision"], request_id=request, text=text)
    with connect() as conn:
        first = send(conn, "device", **args)
        assert first["attached"]
        token = pending(conn)
        send(conn, "device_poll", claim=token)
        row = first["receipt"]
        assert row["state"] == "accepted"
        check = {k: row[k] for k in ("client_id", "request_id", "turn")}
        owner.call("ack_request", **target, payload=check, error=True)
        assert not owner.call("recover_view", **target)["interrupted_requests"]
        if queue:
            queued = owner.call("command", **target, payload={"Enqueue": {"text": "stay parked"}},
                             request_id="behind-conflict")
            assert queued["state"] == "queued"
        (draft,) = (profile / "data/conversations").rglob(f"{sid}.recovery.json")
        with full_disk(mount) if mount else block_replace(draft):
            send(conn, "device_reply", request=token, result={"Ok": "claimed-result-" + "z" * 26000})
            until = time.monotonic() + 12
            while True:
                seen = owner.call("receipt", **target, request_id=request)
                if seen["state"] != "accepted":
                    break
                assert time.monotonic() < until, seen
                time.sleep(.03)
            assert seen["state"] == "interrupted", seen
            assert seen["turn"] == row["turn"] and seen["input"] == text
            changed = owner.call("stream_status", **target, payload={"review_turns": []})
            assert changed["interrupted_requests"] == [seen]
            same = owner.call("stream_status", **target, payload={"review_turns": [seen["turn"]]})
            assert "interrupted_requests" not in same
    view = owner.call("recover_view", **target)
    assert view["stream"]["conflict"] and view["interrupted_requests"] == [seen]
    assert not unsaved_seen.is_set(), "An unsaved device result reached the model"
    drain = owner.call("upgrade_begin")
    assert any(b["reason"] == "history conflict" for b in drain["blockers"])
    owner.call("upgrade_commit", payload=drain, error=True)
    owner.call("upgrade_abort", payload=drain)
    with connect() as conn:
        repeated = send(conn, "device", **args)
        assert not repeated["attached"] and repeated["receipt"] == seen
    with connect() as conn:
        send(conn, "device", error=True, **dict(args, text=text + "-changed"))
    with connect(str(root)) as diagnostic:
        state = send(diagnostic, "inspect", id=sid)
        assert state["recovery_unknown_tools"] == 1, state
    assert len(calls) == previous + 1
    return owner, seen


def recover(Window, connect, root, sid, row):
    owner = Window(root=str(root), id=sid)
    target = dict(path=str(root), id=sid)
    view = owner.call("recover_view", **target)
    assert not view["stream"]["running"] and view["interrupted_requests"] == [row]
    assert "claimed-result-" not in str(view["history"])
    selection = owner.session["selection"]
    with connect() as conn:
        replay = send(conn, "device", window=owner.id, root=str(root), id=sid,
                      instance=selection["instance"], revision=selection["revision"],
                      request_id=row["request_id"], text=row["input"])
        assert not replay["attached"] and replay["receipt"] == row
    check = {k: row[k] for k in ("client_id", "request_id", "turn")}
    owner.call("ack_request", **target, payload=check)
    owner.call("ack_request", **target, payload=check, error=True)
    assert not owner.call("recover_view", **target)["interrupted_requests"]
    with connect() as conn:
        after = send(conn, "device", window=owner.id, root=str(root), id=sid,
                     instance=selection["instance"], revision=selection["revision"],
                     request_id=row["request_id"], text=row["input"])
        assert not after["attached"]
        assert after["receipt"] == dict(row, input=None)
    assert len(calls) == 1
    owner.events.close()
    print("Unsaved device result preserved for review, one claim, no replay before or after restart")


def queue_failure(Window, root, profile, requests):
    owner = Window(root=str(root), new_window=True)
    sel = owner.session["selection"]
    target = dict(path=str(root), id=sel["active"])
    text = "queue-save-fault"
    # A preserved transcript must keep an explicit strategy even when the
    # global default differs or the Worker is temporarily unavailable.
    chosen = owner.call("strategy", **target, payload={"strategy": "react"})
    assert chosen["requested_strategy"] == "react"
    args = dict(**target, payload={"Enqueue": {"text": text}}, request_id="queue-fault")
    first = owner.call("command", **args)
    assert first["state"] == "queued"
    assert queue_started.wait(timeout=8)
    (draft,) = (profile / "data/conversations").rglob(f"{sel['active']}.recovery.json")
    with block_replace(draft):
        release_queue.set()
        deadline = time.monotonic() + 10
        while True:
            status = owner.call("stream_status", **target)
            if status["interrupted"]:
                break
            assert time.monotonic() < deadline, status
            time.sleep(.03)
    assert status["stream"]["conflict"] and not status["stream"]["running"], status
    assert status["interrupted"]["text"] == text
    owner.disconnect()
    owner = Window(root=str(root), id=sel["active"], resume=True)
    resumed = owner.call("recover_view", **target)
    assert resumed["stream"]["conflict"] and "window reply" in str(resumed["history"]), resumed
    older = owner.call("history_page", **target, payload={"before":resumed["history_total"]})
    assert older["history"] == resumed["history"]
    # The queued receipt describes admission, not a successful turn.
    assert owner.call("command", **args) == first
    owner.call("ack_queue", **target, payload={"claim": status["interrupted"]["id"]})
    owner.call("fork", **target, instance=sel["instance"], error=True,
               payload={"preserve_conflict": True, "conflict_id": f"old:{sel['instance']}"})
    review = status["stream"]["conflict_id"]
    assert review == f"{owner.session['generation']}:{sel['instance']}"
    peer = Window(root=str(root), id=sel["active"])
    owner.call("fork", **target, instance=sel["instance"], error=True,
               payload={"preserve_conflict": True, "conflict_id": review})
    peer.disconnect()
    applied = owner.call("fork", **target, instance=sel["instance"],
                         payload={"preserve_conflict": True, "conflict_id": review})
    assert "window reply" in str(applied["history"])
    copied = owner.call("execution", path=str(root), id=applied["active"])
    assert copied["requested_strategy"] == "react", copied
    assert not owner.call("open", **target)["interrupted"]
    assert sum(text in row for row in requests) == 1
    owner.events.close()
    print("Failed queued turn can be reviewed and saved without a second provider call")


def settings_failure(Window, root, profile):
    owner = Window(root=str(root), new_window=True)
    sid = owner.session["selection"]["active"]
    target = dict(path=str(root), id=sid)
    (lock,) = (profile / "data/conversations").rglob(f"{sid}.lock")
    with block_replace(lock):
        owner.call("command", **target, payload={"SetPermissionMode": {"mode": "default"}})
        assert "保存会话设置失败" in owner.event("SystemMessage")["event"]["SystemMessage"]
        # Live values alone cannot confirm a first send during a failed save.
        owner.call("model_info", **target, payload={"after_changes": True}, error=True)
        drain = owner.call("upgrade_begin")
        assert any(b.get("session") == sid for b in drain["blockers"]), drain
        # Leave the failure active through the first retry. Repeated writes
        # must not flood the transcript or slip through the shutdown gate.
        time.sleep(1.25)
        assert any(b.get("session") == sid and b["reason"] == "unsaved settings"
                   for b in owner.call("upgrade_status")["blockers"])
        owner.call("upgrade_commit", payload=drain, error=True)
    # The gate is still closed. A user should never have to send another
    # command or restart Core to get a setting persisted after disk recovery.
    deadline = time.monotonic() + 8
    while True:
        status = owner.call("upgrade_status")
        if not status["blockers"]:
            break
        assert time.monotonic() < deadline, status
        # A visible execution panel can keep asking the actor for status
        # throughout a drain. Reads must not restart the retry countdown.
        owner.call("execution", **target)
        time.sleep(.1)
    index = json.loads(lock.with_suffix(".index.json").read_text())
    assert index["meta"]["permission_mode"] == "default", index
    assert owner.event("SystemMessage")["event"]["SystemMessage"] == "会话设置已保存"
    assert not owner.call("stream_status", **target)["stream"]["running"]
    owner.call("upgrade_abort", payload=drain)
    assert owner.call("model_info", **target, payload={"after_changes": True})["active_permission_mode"] == "default"
    owner.events.close()
    print("Pending settings saved after disk recovery while admission remained closed")


def shutdown(proc, Window, connect, root, profile, resolved):
    # Two independent conflicts. One user reloads the saved transcript, the
    # other saves a copy. Neither decision should dispatch another turn.
    discard, lost = exercise(Window, connect, root, profile, None)
    keep, saved = exercise(Window, connect, root, profile, None, queue=True)
    original = Window(root=str(root), id=resolved)
    shared = Window(root=str(root), id=lost["session"])
    proc.terminate()
    deadline = time.monotonic() + 5
    while not discard.call("upgrade_status")["shutdown_requested"]:
        assert time.monotonic() < deadline
        time.sleep(.02)
    target = dict(path=str(root), id=lost["session"])
    instance = discard.session["selection"]["instance"]
    discard_id = discard.call("stream_status", **target)["stream"]["conflict_id"]
    keep_id = keep.call("stream_status", path=str(root), id=saved["session"])["stream"]["conflict_id"]
    reload = dict(payload={"discard_conflict": True, "conflict_id": discard_id}, **target)
    copy = dict(payload={"preserve_conflict": True, "conflict_id": keep_id}, path=str(root), id=saved["session"])
    keep_instance = keep.session["selection"]["instance"]
    original.call("new", path=str(root), error=True)
    original.call("fork", path=str(root), id=resolved, error=True)
    original.call("command", path=str(root), id=resolved, payload={"Prompt": {"text": "blocked"}}, error=True)
    original.call("open", **reload, instance=instance, error=True)
    original.call("fork", **copy, instance=keep_instance, error=True)
    discard.call("open", **reload, instance=instance, error=True)
    shared.disconnect()
    (workspace,) = (profile / "data/conversations").rglob("workspace.json")
    with block_replace(workspace):
        discard.call("open", **reload, instance=instance, error=True)
        keep.call("fork", **copy, instance=keep_instance, error=True)
    assert discard.call("stream_status", **target)["stream"]["conflict"]
    discard.call("open", **reload, error=True)
    discard.call("open", **reload, instance=instance + 1, error=True)
    discard.call("open", **target, instance=instance, payload={"discard_conflict": True}, error=True)
    discard.call("open", **target, instance=instance, error=True,
                 payload={"discard_conflict": True, "conflict_id": keep_id})
    keep.call("fork", **copy, instance=keep_instance + 1, error=True)
    result = discard.call("open", **reload, instance=instance)
    assert not result["stream"]["conflict"] and result["stream"]["instance"] != instance
    assert result["interrupted_requests"] == [lost] and "claimed-result-" not in str(result["history"])
    discard.call("open", **reload, instance=result["stream"]["instance"], error=True)
    result = keep.call("fork", **copy, instance=keep_instance)
    assert result["active"] != saved["session"] and not result["stream"]["conflict"]
    assert "claimed-result-" in str(result["history"]), result["history"]
    assert not result["interrupted_requests"] and not result["queued_prompts"]
    assert any(b["reason"] == "pending queue" and b["session"] == saved["session"]
               for b in keep.call("upgrade_status")["blockers"])
    for owner, row in ((discard, lost), (keep, saved)):
        source = dict(path=str(root), id=row["session"])
        if owner is keep:
            result = owner.call("open", **source)
            assert not result["stream"]["conflict"]
            assert result["interrupted_requests"] == [row]
            assert result["queued_prompts"] == ["stay parked"]
            edit = dict(expected=result["queued_prompts"], items=[], revision=result["queue_revision"])
            owner.call("command", **source, payload={"SetQueuedAt": edit})
        check = {k: row[k] for k in ("client_id", "request_id", "turn")}
        owner.call("ack_request", **source, payload=check)
        assert not owner.call("recover_view", **source)["interrupted_requests"]
        owner.events.close()
    assert not any(b["reason"] == "history conflict" for b in original.call("upgrade_status")["blockers"])
    original.events.close()
    assert len(calls) == 3 and not unsaved_seen.is_set()
    print("System shutdown settled both conflicts explicitly, preserving the selected copy without replay")
