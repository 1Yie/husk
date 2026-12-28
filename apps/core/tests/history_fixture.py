"""Use a real metadata record and two message templates, including a torn tail."""
import json
import random

from core_wire import write_all


def line(value):
    return json.dumps(value).encode() + b"\n"


def seed_interrupted_edits(source):
    """Build deterministic torn journals offline. Model each committed view with a list."""
    records = [json.loads(row) for row in source.read_bytes().splitlines()]
    meta = next(r["meta"] for r in reversed(records) if r["type"] == "metadata")
    expected = {}
    for sid in range(101, 229):
        rng = random.Random(sid)
        history, rows = [], []

        def record(kind, **fields):
            rows.append(line(dict(type=kind, **fields)))

        def append():
            text = f'λ "\n {sid}/{len(rows)}'
            record("message", message=dict(role="user", content=text, ts=125))
            history.append(text)

        def batch(count):
            for _ in range(count):
                choice = rng.randrange(5)
                if choice == 0 and history:
                    index = rng.randrange(len(history))
                    text = f'replaced "{sid}/{len(rows)}"'
                    record("replace", index=index, message=dict(role="user", content=text, ts=125))
                    history[index] = text
                elif choice == 1 or len(history) >= 15:
                    start = rng.randrange(len(history) + 1)
                    record("history", **{"from": start})
                    del history[start:]
                elif choice == 2:
                    record("metadata", meta=dict(meta, id=sid, title=f"pending {len(history)}"))
                else:
                    append()

        for turn in range(1, 14):
            batch(rng.randrange(1, 12))
            if not history:
                append()
            title = f"fixture {sid} turn {turn}"
            record("metadata", meta=dict(meta, id=sid, title=title))
            receipt = dict(client_id="desktop", request_id=f"key-{turn}", operation="prompt",
                           fingerprint="fixture", generation="previous", turn=f"{sid:016x}{turn:016x}")
            for outcome in (dict(state="accepted", input=title), dict(state="completed")):
                record("commit", receipt={**receipt, **outcome}, has_history=True,
                       history_generation=turn)

        expected[sid] = (title, history.copy(), sum(map(len, rows)))
        batch(28)
        if sid % 2 == 0:
            record("deleted")
        # The last commit is never complete, even if all but the newline survives.
        end = line(dict(type="commit", has_history=False, history_generation=14))
        rows.append(end[:rng.randrange(len(end))])
        with source.with_name(f"{sid}.jsonl").open("xb") as out:
            out.writelines(rows)
    return expected


def seed_history(home, source_id, turns, message_size=512):
    """Offline synthetic journal, followed by an interrupted append."""
    (source,) = (home / "data" / "conversations").rglob(f"{source_id}.jsonl")
    records = [json.loads(row) for row in source.read_bytes().splitlines()]
    meta = next(r["meta"] for r in records[::-1] if r["type"] == "metadata")
    templates = {
        r["message"]["role"]: r["message"]
        for r in records
        if r["type"] == "message" and not r["message"].get("tool_calls")
    }
    target = 1000000
    with source.with_name(f"{target}.jsonl").open("xb") as out:
        out.write(line(dict(type="history", **{"from": 0})))
        for i in range(turns):
            for role in ("user", "assistant"):
                msg = dict(templates[role], content=f"fixture-{i} " + "x" * message_size)
                out.write(line({"type": "message", "message": msg}))
        out.write(
            line(
                {
                    "type": "metadata",
                    "meta": dict(meta, id=target, title="Long fixture"),
                }
            )
        )
        out.write(
            line({"type": "commit", "has_history": True, "history_generation": 1})
        )
        out.write(line(dict(type="history", **{"from": 0})))
        out.write(b'{"type":"message","message":')
        size = out.tell()
    return target, size


def verify_large_history(window, connect, root, sid, turns, width):
    """Walk every page using only the coordinates returned to a real client."""
    import io

    target = dict(path=root, id=sid)
    for mode in ("recover_view", "history_raw", "inspect", "history"):
        end = turns * 2
        anchor, revision = {}, None
        pages = 0
        while end:
            payload = dict(before=end, **anchor)
            if mode in ("inspect", "history"):
                with connect(root) as conn:
                    reader = io.BufferedReader(conn)
                    if mode == "history":
                        write_all(conn, line(dict(op="attach", id=sid)))
                        assert json.loads(reader.readline())["result"]["id"] == sid
                    req = dict(op=mode, before=end)
                    if mode == "inspect":
                        req["id"] = sid
                    write_all(conn, line(req))
                    reply = reader.readline(16 * 1024**2)
                    assert reply.endswith(b"\n"), "oversized diagnostic response"
                    page = json.loads(reply)["result"]
                assert page["total"] == turns * 2 and page["turns"] == turns
            else:
                if mode == "recover_view" and not pages:
                    page = window.call(mode, **target)
                else:
                    op = "history_page" if mode == "recover_view" else mode
                    page = window.call(op, **target, payload=payload)
                assert page["history_total"] == turns * 2 and page["turn_total"] == turns
            messages = page["history"]
            start = end - len(messages)
            assert 0 <= start < end
            assert page["turn_offset"] == (start + 1) // 2
            for i, message in enumerate(messages, start):
                assert message["role"] == ("user", "assistant")[i % 2]
                assert message["content"] == f"fixture-{i // 2} " + "x" * width
            if mode == "history_raw":
                assert page["history_start"] == start and page["history_end"] == end
                assert page["history_anchor_len"] == end - 1
                revision = revision or page["history_revision"]
                assert page["history_revision"] == revision
                anchor = dict(anchor_len=page["history_anchor_len"], anchor=page["history_anchor"])
                if not pages:
                    window.call(mode, error=True, **target, payload=dict(
                        before=start, anchor_len=anchor["anchor_len"], anchor="invalid"))
            pages += 1
            end = start
        assert pages > 1
        print(f"{mode} recovered all {2 * turns} large messages in {pages} pages")


def seed_pending(home, sid):
    """Append unacknowledged receipts to the small source journal, offline."""
    (source,) = (home / "data" / "conversations").rglob(f"{sid}.jsonl")
    commits = [r for r in map(json.loads, source.read_bytes().splitlines()) if r["type"] == "commit"]
    original = next(r["receipt"] for r in commits if r.get("receipt"))
    with source.open("ab") as out:
        for i in (3, 2, 4, 1):
            receipt = dict(original, state="accepted", turn=f"{i:032x}",
                           request_id=f"check-{i}", input=f"pending-{i}")
            out.write(line(dict(commits[-1], receipt=receipt)))


def verify_pending(window, root, sid):
    target = dict(path=root, id=sid)
    def pending():
        return window.call("recover_view", **target)["interrupted_requests"]
    def keys():
        return window.call("stream_status", **target)["interrupted_request_turns"]
    def ack(row, error):
        args = {k: row[k] for k in ("turn", "request_id", "client_id")}
        window.call("ack_request", **target, payload=args, error=error)
    rows = pending()
    assert [r["input"] for r in rows] == ["pending-1", "pending-2", "pending-3"]
    assert rows[-1]["remaining"] == 1
    for _ in range(4):
        assert keys() == [r["turn"] for r in rows]
    ack(dict(rows[0], turn=rows[1]["turn"]), True)
    assert pending() == rows
    ack(rows[0], False)
    ack(rows[0], True)
    rest = pending()
    assert [r["input"] for r in rest] == ["pending-2", "pending-3", "pending-4"]
    assert all("remaining" not in row for row in rest)
    for row in rest:
        ack(row, False)
    assert not keys() and not pending()
    print("Four pending receipts reviewed once in a stable order without resubmission")


def seed_large_tools(home, sid):
    """A standalone log whose selected results alone exceed 32 MiB."""
    (source,) = (home / "data" / "conversations").rglob(f"{sid}.jsonl")
    records = [json.loads(row) for row in source.read_bytes().splitlines()]
    meta = next(r["meta"] for r in records[::-1] if r["type"] == "metadata")
    name = 1000001
    count, width = 20, 1776 * 1024
    with source.with_name(f"{name}.jsonl").open("xb") as f:
        def add(**message):
            f.write(line({"type": "message", "message": message}))
        f.write(line(dict(type="history", **{"from": 0})))
        add(role="user", content="tool request")
        for i in range(count):
            call = dict(id=f"call-{i}", type="function",
                        function=dict(name="apply_patch", arguments=json.dumps({"path": f"document-{i}"})))
            add(role="assistant", content="", tool_calls=[call])
            add(role="tool", tool_call_id=call["id"], content=f"data-{i} " + "x" * width, is_error=(i == 2))
        add(role="assistant", content="final")
        f.write(line({"type":"metadata", "meta":dict(meta, id=name, title="Large tool feed")}))
        f.write(line(dict(type="commit", has_history=True, history_generation=1)))
    return name, count, width


def verify_large_tools(window, root, sid, count, width):
    target = dict(path=root, id=sid)
    end = 2 * count + 2
    while end:
        page = window.call("history_page", **target, payload={"before": end})
        messages = page["history"]
        assert messages and page["history_total"] == 2 * count + 2
        calls = {c["id"] for m in messages for c in m.get("tool_calls", [])}
        assert {m["tool_call_id"] for m in messages if m["role"] == "tool"} == calls
        end -= len(messages)
    for mode in ("changes_feed", "tool_rows_feed"):
        # Older callers cannot force the unbounded full-log path by omitting paged.
        legacy = window.call(mode, **target, payload=dict(tools=["apply_patch"]))
        assert legacy.get("next_cursor") and len(legacy["rows"]) < count
        payload = dict(tools=["apply_patch"], paged=True)
        seen = []
        pages = 0
        while True:
            result = window.call(mode, **target, payload=payload)
            pages += 1
            assert result["rows"] and pages <= count
            for row in result["rows"]:
                i = int(json.loads(row["args"])["path"].split("-")[1])
                seen.append(i)
                assert row["content"] == f"data-{i} " + "x" * width
                if mode == "tool_rows_feed":
                    assert row["index"] == 2 * i + 2 and row["is_error"] == (i == 2)
            if not result.get("next_cursor"):
                break
            payload["cursor"] = result["next_cursor"]
            if pages == 1:
                window.call(mode, **target, payload=dict(payload, tools=["delegate"]), error=True)
        assert pages > 1
        assert seen == [i for i in range(count) if mode == "tool_rows_feed" or i != 2]
        print(f"{mode} recovered {len(seen)} results in {pages} pages")
