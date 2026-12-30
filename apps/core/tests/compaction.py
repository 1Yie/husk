"""Regression cases for Core's desktop and ACP compaction boundaries."""
from contextlib import closing
import json
import math
import subprocess
import threading
import time

# Leave room for the projected host guidance and tool schemas. LONG must
# exceed the retained quarter-window but stay below automatic pressure
# until the provider reports a high prompt count in the tool and ACP cases.
CONFIG = "context_window=24000\nmax_tokens=1200\nprompt_cache={short=13}"
LONG = "early-answer-" + "".join(f"sample-{i:04}-record-{i*i:07} " for i in range(970))
NOTE = "merged-note-OK"
arrived = threading.Event()
release = threading.Event()
replayed = threading.Event()
summaries = []
after_tool = []


def respond(request):
    messages = request["messages"]
    last = str(messages[-1])
    summary = "context compactor" in str(messages[0])
    if summary:
        summaries.append(str(messages))
        if request.get("max_completion_tokens", request.get("max_tokens")) == 1:
            replayed.set()
        if len(summaries) == 1:
            arrived.set()
            assert release.wait(10)
            return None  # client cancelled the pending stream
        answer = {"content": "  " if len(summaries) == 2 else NOTE}
        counts = 6000, 100
    elif "acp-hold" in last:
        assert NOTE in str(messages) and "early-original" not in str(messages)
        arrived.set()
        assert release.wait(10)
        return None
    elif "early-original" in last:
        answer, counts = {"content": LONG}, (21000, 200)
    elif "long-history" in last:
        answer, counts = {"content": LONG}, (8200, 6000)
    elif "auto-tool" in last and messages[-1]["role"] == "user":
        call = dict(index=0, id="call_read", type="function",
                    function=dict(name="list_dir", arguments=json.dumps({"path": "."})))
        answer, counts = {"tool_calls": [call]}, (21500, 30)
    elif "auto-tool" in str(messages):
        after_tool.append(messages)
        return {"content": "after summary"}, "stop", None
    else:
        answer, counts = {"content": "ok"}, (8200, 6000)
    usage = dict(prompt_tokens=counts[0], completion_tokens=counts[1], total_tokens=sum(counts))
    return answer, "tool_calls" if "tool_calls" in answer else "stop", usage


def check_original(view):
    texts = [row.get("content") for row in view["history"]]
    assert "early-original" in texts and LONG in texts, "lost original ACP transcript"


def check_transcript(view, case):
    notices = [json.loads(row["content"]) for row in view["history"] if row.get("notice") == "compacted"]
    assert len(notices) == 1 and notices[0]["manual"] == (case == "manual"), (case, notices)
    assert notices[0]["removed_messages"] == 2
    assert notices[0]["before_tokens"] > notices[0]["after_tokens"] > 0
    rows = [r for r in view["history"] if r["role"] != "system"]
    pairs = [(r["role"], r.get("content")) for r in rows]
    seed = "early-original" if case == "editor" else "long-history"
    assert pairs[:2] == [("user", seed), ("assistant", LONG)], case
    if case == "manual":
        assert pairs[2:] == [("user", "followup"), ("assistant", "ok")]
    elif case == "auto":
        assert pairs[2] == ("user", "auto-tool") and pairs[5:] == [("assistant", "after summary")]
        call, = rows[3]["tool_calls"]
        assert rows[3]["role"] == "assistant" and call["function"]["name"] == "list_dir"
        assert json.loads(call["function"]["arguments"]) == {"path": "."}
        result = rows[4]
        assert result["role"] == "tool" and result["tool_call_id"] == call["id"] == "call_read"
        assert not result.get("is_error") and "compaction-fixture.txt" in result["content"]
    else:
        assert pairs[2] == ("user", "acp-hold")
        assert pairs[3][0] == "assistant" and "Cancelled" in pairs[3][1]
        assert pairs[4:] == [("user", "final-confirm"), ("assistant", "ok")]
        assert not view["usage"].get("compacted_prompt")
        assert math.isclose(view["usage"]["session_cost"]["total"], 5.975)
    if case != "editor":
        assert notices[0]["after_tokens"] == view["usage"]["compacted_prompt"]


def exercise(window, root, binary, env, line):
    path = str(root)
    manual = window.session["selection"]["active"]
    target = dict(path=path, id=manual)

    def send(key, text):
        window.call("command", **target, request_id=key, payload={"Prompt": {"text": text}})

    def settle(key, expected="completed"):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            receipt = window.call("receipt", **target, request_id=key)
            status = window.call("stream_status", **target)["stream"]
            if receipt["state"] != "accepted" and not status["running"]:
                assert receipt["state"] == expected and not status["compacting"], (key, receipt, status)
                return window.call("recover_view", **target)
            time.sleep(.04)
        raise AssertionError((key, receipt, status))

    send("first", "long-history")
    settle("first")
    send("second", "followup")
    before = settle("second")
    assert not summaries, "automatic compaction ran before the manual scenario"
    send("cancel", "/compact")
    assert arrived.wait(10)
    try:
        stream = window.call("recover_view", **target)["stream"]
        assert stream["running"] and stream["compacting"], stream
        window.call("command", **target, payload="Cancel")
        cancelled = settle("cancel", "cancelled")
        assert cancelled["history"] == before["history"]
        assert not cancelled["usage"].get("compacted_prompt")
    finally:
        release.set()

    send("empty", "/compact")
    failed = settle("empty", "failed")
    assert not failed["usage"].get("compacted_prompt")
    assert math.isclose(failed["usage"]["session_cost"]["total"], 5.825)
    send("success", "/compact")
    manual_view = settle("success")
    check_transcript(manual_view, "manual")
    usage = manual_view["usage"]
    assert usage["compacted_prompt"] > 0
    assert usage["prompt"] == 8200 and usage["completion"] == 6000
    assert math.isclose(usage["session_cost"]["total"], 6.6)
    assert not replayed.wait(4.5) and len(summaries) == 3, "summary was warmed"
    phases = []
    while not window.incoming.empty():
        event = window.incoming.get_nowait().get("event")
        if isinstance(event, dict) and "StateChanged" in event:
            phases.append(event["StateChanged"])
    assert phases[phases.index("Compacting"):] == ["Compacting", "Idle"] * 3, phases

    auto = window.call("new", path=path)["active"]
    target["id"] = auto
    (root / "compaction-fixture.txt").write_text("local test")
    send("seed", "long-history")
    settle("seed")
    send("auto", "auto-tool")
    auto_view = settle("auto")
    check_transcript(auto_view, "auto")
    continuation, = after_tool
    assert NOTE in str(continuation) and "long-history" not in str(continuation)
    tool, = [message for message in continuation if message["role"] == "tool"]
    assert tool["tool_call_id"] == "call_read" and "compaction-fixture.txt" in tool["content"]
    auto_usage = auto_view["usage"]
    assert auto_usage["session_cost"]["partial"]
    assert auto_usage["prompt"] == 21500 and auto_usage["completion"] == 30
    assert 0 < auto_usage["compacted_prompt"] < 21500
    assert math.isclose(auto_usage["session_cost"]["total"], 5.995)

    # The editor is still attached while the desktop follows its public history.
    arrived.clear()
    release.clear()
    with subprocess.Popen([binary.with_name("husk-acp"), "--workspace", root], cwd=root,
                          env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as editor:
        def rpc(method, notify=False, **params):
            data = dict(jsonrpc="2.0", method=method, params=params)
            if not notify:
                data["id"] = 1
            editor.stdin.write(line(data))
            editor.stdin.flush()

        def result():
            while True:
                frame = json.loads(editor.stdout.readline())
                if frame.get("id") == 1:
                    return frame["result"]

        def ask(text):
            rpc("session/prompt", sessionId=sid, prompt=[dict(type="text", text=text)])

        with closing(editor.stdin):
            rpc("initialize", protocolVersion=1)
            assert result()["protocolVersion"] == 1
            rpc("session/new", cwd=path, mcpServers=[])
            sid = result()["sessionId"]
            ask("early-original")
            assert result()["stopReason"] == "end_turn"
            ed = next(r["row"]["id"] for r in window.call("sidebar")["recents"]
                      if r["row"]["title"].startswith("[ACP]"))
            check_original(window.call("open", path=path, id=ed))
            ask("acp-hold")
            try:
                assert arrived.wait(10)
                check_original(window.call("recover_view", path=path, id=ed))
                rpc("session/cancel", notify=True, sessionId=sid)
                assert result()["stopReason"] == "cancelled"
            finally:
                release.set()
            cancelled = window.call("recover_view", path=path, id=ed)
            check_original(cancelled)
            assert cancelled["usage"]["compacted_prompt"] > 0
            ask("final-confirm")
            assert result()["stopReason"] == "end_turn"
        assert editor.wait(timeout=8) == 0
    editor_view = window.call("recover_view", path=path, id=ed)
    check_transcript(editor_view, "editor")
    return [(manual, "manual", manual_view), (auto, "auto", auto_view), (ed, "editor", editor_view)]


def recover(window, root, cases):
    for session, case, saved in cases:
        view = window.call("open", path=str(root), id=session)
        assert view["active"] == session and not view["editor_active"], case
        check_transcript(view, case)
        assert view["history"] == saved["history"], (case, "transcript changed after restart")
        assert view["usage"] == saved["usage"], (case, view["usage"])
