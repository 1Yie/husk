"""Dedicated device channel, synthetic pixels only. Never invokes a native driver."""
from base64 import b64encode, b64decode
import hashlib
import json
import queue
import random
import re
import struct
import time
import zlib

from core_wire import write_all

calls=[]
vision=[]
projected=[]

def pixel_fixture(width=256):
    def chunk(kind,body):
        return struct.pack('>I',len(body))+kind+body+struct.pack('>I',zlib.crc32(kind+body))
    noise=random.Random(803)
    raw=b''.join(b'\0'+noise.randbytes(width*3) for _ in range(128))
    return (b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>2I5B',width,128,8,2,0,0,0))
        +chunk(b'IDAT',zlib.compress(raw))+chunk(b'IEND',b''))

def provider(request):
    tools={t["function"]["name"] for t in request.get("tools",[])}
    message=str(request["messages"][-1])
    if "data:image/png;base64," in str(request["messages"]):
        vision.append(True)
        if "snapshot_id=4902" in str(request["messages"]):
            payload = str(request["messages"])
            images = re.findall(r"data:image/png;base64,([A-Za-z0-9+/=]+)", payload)
            sizes = [struct.unpack(">II", b64decode(png)[16:24]) for png in images]
            projected.append(("snapshot_id=4901" in payload, "window_update" in payload, sizes))
    if not tools or request["messages"][-1]["role"]!="user":return
    if "auto-proof-" in message:
        hints = "\n".join(str(m["content"]) for m in request["messages"]
                          if "Host observations (" in str(m.get("content", "")))
        for tool, skill in (("computer", "computer-control"), ("browser_snapshot", "browser-control")):
            assert (f"`{skill}`" in hints) == (tool in tools and "skill" in tools), (skill, tools)
        calls.append(tools)
        if "auto-proof-load-" in message:
            name = "skill"
            args = {"name": next(s for s in ("computer-control", "browser-control")
                                 if "auto-proof-load-" + s in message)}
        elif "auto-proof-tabs" in message:
            name, args = "browser_tabs", {"action": "list"}
        elif "auto-proof-screen" in message:
            name, args = "screenshot", {}
        elif "auto-proof-revoke" in message:
            name, args = "computer", {"actions": [{"action": "type", "text": "fixture"},
                                                  {"action": "key", "text": "Return"}],
                                      "observe": "none"}
        elif "auto-proof-wait" in message:
            name, args = "computer", {"action": "wait", "duration_ms": 20}
        else:
            return
        if name not in tools:
            return
        return {"tool_calls": [dict(index=0, id=f"device_{len(calls)}", type="function",
                              function={"name": name, "arguments": json.dumps(args)})]}
    if "pixel-proof-" in message and "image_url" not in message:
        calls.append(tools)
        name="browser_screenshot" if "/browser" in message else "screenshot"
        if name not in tools:return
        args = {"app": "Reader"} if "pixel-proof-49" in message else {}
        return {"tool_calls":[dict(index=0,id="capture_"+str(len(calls)),type="function",
                     function={"name":name,"arguments":json.dumps(args)})]}

def send(s,op,error=False,**args):
    write_all(s, json.dumps(dict(op=op,**args)).encode()+b'\n')
    before=time.monotonic()
    line=s.readline()
    assert line,(op,args.get("offset"),time.monotonic()-before)
    reply=json.loads(line)
    assert ("error" in reply)==error,(op,reply)
    return reply.get("result")

def pending(conn):
    for _ in range(100):
        value=send(conn,"device_poll",wait=True)
        if value:return value["request"]
    raise AssertionError("no device intent")


def settle(peer, target, key, expected="completed"):
    deadline = time.monotonic() + 8
    while True:
        receipt = peer.call("receipt", **target, request_id=key)
        if receipt["state"] != "accepted":
            assert receipt["state"] == expected, (key, receipt)
            view = peer.call("recover_view", **target)
            if not view["stream"]["running"]:
                rows = view["history"]
                if expected == "completed":
                    assert rows[-1]["role"] == "assistant" and rows[-1]["content"] == "window reply", key
                return rows
        assert time.monotonic() < deadline, (key, receipt)
        time.sleep(.04)


def check_tool(rows, name, expected, failed):
    # A revoked tool can fail while the model still finishes that turn.
    request, result = rows[-3:-1]
    assert request["role"] == "assistant" and result["role"] == "tool", name
    call, = request["tool_calls"]
    assert call["function"]["name"] == name and call["id"] == result["tool_call_id"]
    assert result.get("is_error", False) == failed, (name, result["content"][:120])
    assert result["content"] == expected, (name, result["content"][:120])


def change_mode(window, target, command, mode):
    window.call("command", **target, payload={command: {"mode": mode}})
    info = window.call("model_info", **target, payload={"after_changes": True})
    field = "active_agent_mode" if command == "SetAgentMode" else "active_permission_mode"
    assert info[field] == mode, (field, mode, info[field])


def exercise(stack,Window,connect,root,native):
    owner=Window(root=str(root),new_window=True)
    sel=owner.session["selection"]
    sid=sel["active"]
    target=dict(path=str(root),id=sid)
    peer=Window(root=str(root),id=sid)
    change_mode(owner, target, "SetPermissionMode", "bypassPermissions")
    def start(index,mode="computer",error=False,**extra):
        params=dict(window=owner.id,id=sid,root=str(root),instance=sel["instance"],
            revision=sel["revision"],request_id="device-"+str(index),text=f"/{mode} pixel-proof-{index}")
        conn=stack.enter_context(connect())
        params.update(extra)
        res=send(conn,"device",error=error,**params)
        return conn,res
    def complete(index, mode="computer", result="Desktop disconnected", failed=True):
        rows = settle(peer, target, f"device-{index}")
        prompt = 2 if index == 21 else index
        assert rows[-4]["role"] == "user" and rows[-4]["content"] == f"/{mode} pixel-proof-{prompt}"
        check_tool(rows, "screenshot" if mode == "computer" else "browser_screenshot", result, failed)
        return rows
    def settings(window,kind,action="get",config=None,error=False):
        return window.call("device_settings",payload=dict(kind=kind,action=action,config=config),error=error)
    initial=settings(owner,"computer")["config"]
    assert initial["enabled"] and initial["revision"]
    disabled=settings(peer,"computer","save",dict(initial, enabled=False))["config"]
    settings(owner,"computer","save",initial,error=True)
    assert settings(owner,"computer")["config"]==disabled
    start(0,error=True)
    with connect(str(root)) as diagnostic:
        send(diagnostic,"attach",id=sid)
        send(diagnostic,"device_prompt",text="/computer pixel-proof-denied",error=True)
    settings(peer,"computer","save",dict(disabled, enabled=True))
    start(0,error=True,revision=sel["revision"]+1)
    start(0,error=True,instance=sel["instance"]+1)
    conn,first=start(1)
    assert first["attached"]
    token=pending(conn)
    assert {"screenshot","ui_snapshot","computer"}<=calls[-1] and "browser_upload" not in calls[-1]
    assert not start(1)[1]["attached"]
    # Selecting the active sidebar row again must leave this turn's channel usable.
    assert owner.call("open", **target)["active"] == sid
    assert send(conn, "device_poll")["request"] == token
    send(conn,"device_chunk",error=True,request=token,offset=0,data="aA==")
    send(conn,"device_poll",claim=token)
    send(conn,"device_poll",claim=token,error=True)
    send(conn,"device_chunk",error=True,request=token+1,offset=0,data="aA==")
    send(conn,"device_chunk",error=True,request=token,offset=1,data="aA==")
    send(conn,"device_chunk",error=True,request=token,offset=0,data="not base64")
    send(conn,"new",error=True)
    # An in-flight claim must block an upgrade and a truncated barrier must
    # thaw every participant. The existing device can still deliver a reply.
    change=peer.call("upgrade_begin")
    assert change["blockers"]
    peer.call("upgrade_commit",payload=change,error=True)
    peer.call("upgrade_abort",payload=change)
    image=pixel_fixture()
    for offset in range(0,len(image),32768):
        send(conn,"device_chunk",request=token,offset=offset,data=b64encode(image[offset:offset+32768]).decode())
    send(conn,"device_reply",request=token,result={"Ok":"capture-908"},digest=hashlib.sha256(image).hexdigest())
    send(conn,"device_reply",error=True,request=token,result={"Ok":"double"})
    history = complete(1, result="capture-908", failed=False)
    assert vision,"image did not reach the local vision provider"
    assert [r["content"] for r in history if r["role"] == "user"] == ["/computer pixel-proof-1"]
    screenshot = next(i["path"] for r in history for i in r.get("images") or [])
    name = screenshot.rsplit("/", 1)[-1]
    assert name.startswith("husk-observation-")
    probe = dict(name=name, check_only=True)
    assert peer.call("device_image", **target, payload=probe) == {
        "kind": "image", "name": name, "mime": "image/png"
    }
    preview = peer.call("device_image", **target, payload=dict(name=name))
    assert preview["kind"] == "image" and preview["mime"] == "image/png"
    assert b64decode(preview["data"]).startswith(b"\x89PNG\r\n\x1a\n")
    for invalid in (screenshot, "../" + name, "husk-observation-unknown.png"):
        assert peer.call("device_image", **target, payload=dict(name=invalid, check_only=True)) is None
        peer.call("device_image", **target, payload=dict(name=invalid), error=True)
    unrelated = Window(root=str(root),new_window=True)
    unrelated.call("device_image", **target, payload=probe, error=True)
    assert unrelated.call("device_image", path=str(root), id=unrelated.session["selection"]["active"],
                          payload=probe) is None
    unrelated.call("device_image", **target, payload=dict(name=name), error=True)
    unrelated.call("device_image", path=str(root),id=unrelated.session["selection"]["active"],
                   payload=dict(name=name), error=True)
    unrelated.events.close()
    owner.call("command", **target, payload="Retry", request_id="unsafe-retry", error=True)
    assert peer.call("recover_view", **target)["history"] == history
    conn,res=start(2,"browser")
    token=pending(conn)
    assert {"browser_tabs","browser_screenshot","browser_download","browser_upload"}<=calls[-1] and "computer" not in calls[-1]
    send(conn,"device_poll",claim=token)
    send(conn,"device_chunk",request=token,offset=0,data="aA==")
    send(conn,"device_reply",error=True,request=token,result={"Ok":"invalid image"},digest="0"*64)
    history = complete(2, "browser", "截图校验失败")
    owner.call("command", **target, payload="Retry", request_id="unsafe-browser", error=True)
    start(20, "browser", retry=True, error=True)
    assert peer.call("recover_view", **target)["history"] == history
    # The same confirmed input may be regenerated only on a fresh device channel.
    retry, ack = start(21, "browser", retry=True, text="/browser pixel-proof-2")
    assert ack["attached"]
    token = pending(retry)
    send(retry, "device_poll", claim=token)
    # UTF-8 byte positions, ordered fragments and a final frame. Never deliver a prefix.
    long_text = json.dumps({"status":"completed","observation":'界"' * 17600,
                            "next":"retry accepted"},ensure_ascii=False)
    send(retry,"device_reply",request=token,result={"Ok":"wrong"},offset=1,more=True,error=True)
    offset = 0
    for pos in range(0,len(long_text),3500):
        part = long_text[pos:pos+3500]
        send(retry,"device_reply",request=token,result={"Ok":part},offset=offset,more=pos+len(part)<len(long_text))
        offset += len(part.encode())
        if pos == 0:
            send(retry,"device_reply",request=token,result={"Ok":"early"},error=True)
    rows = complete(21, "browser", long_text, failed=False)
    assert not start(21, "browser", retry=True, text="/browser pixel-proof-2")[1]["attached"]
    assert [r["content"] for r in rows if r["role"] == "user"].count("/browser pixel-proof-2") == 1
    # A late render replaces the projection only. The model must see its
    # new grid and ID together without issuing a second screenshot tool.
    conn, _ = start(49)
    origin = pending(conn)
    claim = send(conn, "device_poll", claim=origin)
    assert claim["name"] == "screenshot" and claim["autoObserve"]
    assert "window_update" not in calls[-1]
    def deliver(request, snapshot, width):
        image = pixel_fixture(width)
        content = (f'[device screenshot]\nwindow_id="49". window of "Reader", image: {width}x128. '
                   f'Use app="Reader" and snapshot_id={snapshot} with computer at window pixel coordinates.')
        descriptor = dict(window_frame=1, app="Reader", window_id=49, view="full",
                          snapshot_id=snapshot, grid=[width, 128])
        content += "\n" + json.dumps(descriptor, separators=(",", ":"))
        for offset in range(0, len(image), 32768):
            send(conn, "device_chunk", request=request, offset=offset,
                 data=b64encode(image[offset:offset+32768]).decode())
        digest = hashlib.sha256(image).hexdigest()
        assert send(conn, "device_stage", request=request, digest=digest) is True
        assert not projected, "staging must not publish a replacement"
        assert send(conn, "device_reply", request=request, result={"Ok":content}, digest=digest) is True
        return content
    original = deliver(origin, 4901, 240)
    update = pending(conn)
    claim = send(conn, "device_poll", claim=update)
    assert claim["name"] == "window_update" and claim["autoObserve"]
    assert claim["args"] == dict(app="Reader", origin=origin, repair=False, replace=True)
    selected = deliver(update, 4902, 272)
    rows = complete(49, result=selected, failed=False)
    assert original != selected
    path = rows[-2]["images"][0]["path"]
    preview = peer.call("device_image", **target, payload=dict(name=path.rsplit("/", 1)[-1]))
    assert struct.unpack(">II", b64decode(preview["data"])[16:24]) == (272, 128)
    assert len(projected) == 1, projected
    stale_id, leaked_request, sizes = projected[0]
    assert not stale_id and not leaked_request and (272, 128) in sizes and (240, 128) not in sizes, projected
    print("Latest screenshot and coordinate grid reached the provider and live tool preview")
    conn,res=start(3)
    token=pending(conn)
    peer.call("command",**target,payload={"SetPermissionMode":{"mode":"readOnly"}})
    send(conn,"device_poll",claim=token,error=True)
    complete(3)
    change_mode(peer, target, "SetPermissionMode", "bypassPermissions")
    conn,_=start(5,"browser")
    token=pending(conn)
    send(conn,"device_poll",claim=token)
    original=settings(owner,"browser")["config"]
    drain=peer.call("upgrade_begin")
    # A drain must allow revocation, but never permit a stale snapshot,
    # unrelated edits or a grant hidden behind a second, stricter switch.
    settings(peer,"browser","save",dict(original,blockAgent=True,revision="stale"),error=True)
    settings(peer,"browser","save",dict(original,blockAgent=True,disableSmooth=not original["disableSmooth"]),error=True)
    assert settings(owner,"browser")["config"]==original
    assert send(conn,"device_poll") is None  # rejected settings did not revoke the claim
    denied=settings(peer,"browser","save",dict(original,blockAgent=True))["config"]
    send(conn,"device_reply",request=token,result={"Ok":"late"},error=True)
    complete(5, "browser")
    settings(owner,"browser","save",dict(denied,blockAgent=False),error=True)
    settings(owner,"browser","save",dict(denied,enabled=False,blockAgent=False),error=True)
    assert settings(owner,"browser")["config"]==denied
    peer.call("upgrade_abort",payload=drain)
    start(6,"browser",error=True)
    conn,_=start(7)
    token=pending(conn)
    # A competing desktop cannot interleave keystrokes. Browser settings
    # have no authority over the desktop channel.
    competitor=Window(root=str(root),new_window=True)
    other=competitor.session["selection"]
    start(8,error=True,window=competitor.id,id=other["active"],instance=other["instance"],revision=other["revision"])
    competitor.events.close()
    settings(peer,"browser","save",dict(denied,blockAgent=False))
    send(conn,"device_poll",claim=token)
    current=settings(peer,"computer")["config"]
    drain=peer.call("upgrade_begin")
    settings(peer,"computer","save",dict(current,enabled=False,smooth=not current["smooth"]),error=True)
    disabled=settings(peer,"computer","save",dict(current,enabled=False))["config"]
    send(conn,"device_poll",error=True)
    complete(7)
    settings(owner,"computer","save",dict(disabled,enabled=True),error=True)
    assert settings(owner,"computer")["config"]==disabled
    peer.call("upgrade_abort",payload=drain)
    assert not start(7)[1]["attached"]
    settings(owner,"computer","save",dict(disabled,enabled=True))
    # A valid but full document cannot be rewritten with a new revision.
    # The user gets a save error, but the active claim must still stop.
    path=native/"computer.json"
    prior=path.read_bytes()
    try:
        data=json.dumps(dict(enabled=True,padding="")).encode()
        path.write_bytes(data.replace(b'""',b'"'+b'x'*(65536-len(data))+b'"'))
        conn,_=start(9)
        token=pending(conn)
        send(conn,"device_poll",claim=token)
        current=settings(peer,"computer")["config"]
        settings(peer,"computer","save",dict(current,enabled=False),error=True)
        send(conn,"device_reply",request=token,result={"Ok":"late"},error=True)
        complete(9)
        assert settings(owner,"computer")["config"]==current
    finally:
        path.write_bytes(prior)
    # User cancellation ends the turn itself. A claimed device cannot deliver
    # a late success or cause the model to emit another final answer.
    conn, _ = start(10)
    token = pending(conn)
    send(conn, "device_poll", claim=token)
    peer.call("command", **target, payload="Cancel")
    rows = settle(peer, target, "device-10", expected="cancelled")
    send(conn, "device_reply", request=token, result={"Ok": "late"}, error=True)
    last = max(i for i, row in enumerate(rows) if row["role"] == "user")
    assert rows[last]["content"] == "/computer pixel-proof-10"
    for row in rows[last+1:]:
        if row["role"] == "assistant":
            assert row.get("tool_calls") and not row.get("content")
        if row["role"] == "tool":
            assert row.get("is_error") and not row.get("images")
    assert peer.call("recover_view", **target)["history"] == rows
    exercise_auto(Window, connect, root)
    conn,_=start(4)
    token=pending(conn)
    owner.call("draft",path=str(root))
    assert owner.call("workspace_info")["active"] == 0
    send(conn,"device_poll",claim=token,error=True)
    complete(4)
    owner.call("new",path=str(root))
    owner.events.close()
    peer.events.close()
    print("Device stream, vision, competing windows, stale claims and revocation during drain or save failure OK")


def exercise_auto(Window, connect, root):
    # Use a fresh conversation so retries, selected modes and receipt history
    # remain independent of the explicit-device tests.
    owner = Window(root=str(root), new_window=True)
    selection = owner.session["selection"]
    target = dict(path=str(root), id=selection["active"], instance=selection["instance"])
    peer = Window(root=str(root), id=selection["active"])
    native = dict(browser=True, computer=True, revision=selection["revision"])
    desktop = {"ui_snapshot", "screenshot", "computer"}
    browser = {"browser_tabs", "browser_open", "browser_upload"}
    assert {"device_auto", "device_delivery"} <= set(owner.session["features"])

    def settings(kind, **changes):
        current = owner.call("device_settings", payload=dict(kind=kind, action="get"))["config"]
        owner.call("device_settings", payload=dict(kind=kind, action="save",
                                                    config=dict(current, **changes)))

    def submit(key, text=None, error=False, offered=None, op="Prompt"):
        before = len(calls)
        payload = {op: {"text": text}} if text is not None else "Retry"
        receipt = owner.call("command", **target, payload=payload, request_id=key,
                             native=native if offered is None else offered, error=error)
        if error:
            return
        assert receipt["operation"] == ("retry" if text is None else "prompt"), receipt
        assert "device" not in receipt
        end = time.monotonic() + 6
        while len(calls) == before:
            assert time.monotonic() < end, key
            time.sleep(.02)
        return calls[-1]

    def complete(key):
        return settle(peer, target, key)

    def ready(window, wait):
        end = time.monotonic() + (6 if wait else .1)
        while time.monotonic() < end:
            try:
                item = window.incoming.get(timeout=max(0, end - time.monotonic()))
            except queue.Empty:
                break
            if item.get("control") == "device_ready":
                assert wait, "unexpected device activation"
                return item
        assert not wait, "missing device event"

    def attach(conn, event, error=False, **extra):
        params = dict(ticket=event["ticket"], window=owner.id,
                      revision=selection["revision"], instance=selection["instance"])
        return send(conn, "attach_device", error=error, **dict(params, **extra))

    def permission(mode):
        change_mode(owner, target, "SetPermissionMode", mode)

    permission("bypassPermissions")
    submit("bad-revision", "auto-proof-text", error=True, offered=dict(native, revision=100))
    submit("invalid-command", "/browser auto-proof-tabs", error=True)
    submit("queued-offer", "auto-proof-screen", error=True, op="Enqueue")
    names = submit("ordinary", "只解释如何打开 Chrome 和百度 auto-proof-text")
    assert (desktop | browser) <= names, names
    complete("ordinary")
    ready(owner, False)

    # Loading procedures alone cannot open a window or claim device input.
    for skill in ("computer-control", "browser-control"):
        names = submit("learn-" + skill, "auto-proof-load-" + skill)
        assert "skill" in names
        complete("learn-" + skill)
        result = owner.event("ToolCallFinished")["event"]["ToolCallFinished"]
        assert result["ok"] and f"Skill `{skill}`" in result["content"], result
        ready(owner, False)

    # Device settings from the owner are authoritative even if a foreground
    # client still offers a stale snapshot of both families.
    settings("computer", enabled=False)
    settings("browser", blockAgent=True)
    names = submit("disabled", "打开 https://example.org auto-proof-tabs")
    assert not names & (desktop | browser), names
    complete("disabled")
    ready(owner, False)
    settings("browser", blockAgent=False)
    names = submit("browser-only", "继续 auto-proof-text")
    assert browser <= names and not names & desktop, names
    complete("browser-only")
    settings("computer", enabled=True)
    names = submit("limited", "auto-proof-text", offered=dict(native, browser=False))
    assert desktop <= names and not names & browser, names
    complete("limited")

    for mode in ["plan", "build"]:
        change_mode(owner, target, "SetAgentMode", mode)
        if mode == "plan":
            names = submit("planning", "auto-proof-screen")
            assert not names & (desktop | browser), names
            complete("planning")
            ready(owner, False)

    # A pending approval, including a declined one, cannot start a driver.
    permission("default")
    submit("review", "查看标签 auto-proof-tabs")
    card = owner.event("ApprovalRequested")["event"]["ApprovalRequested"]
    ready(owner, False)
    owner.call("command", **target, payload={"ToolDecision": {
        "request_id": card["request_id"], "approved": False,
    }})
    check_tool(complete("review"), "browser_tabs", "user denied browser_tabs", failed=True)
    ready(owner, False)
    permission("bypassPermissions")

    for key, text, expected in [
        ("tabs", "核对网页 auto-proof-tabs", "browser_tabs"),
        ("retry", None, "browser_tabs"),
        ("desktop", "等待桌面状态 auto-proof-wait", "computer"),
        ("screen", "查看当前工作区 auto-proof-screen", "screenshot"),
    ]:
        names = submit(key, text)
        assert (desktop | browser) <= names, names
        event = ready(owner, True)
        assert event["browser"] == (expected == "browser_tabs")
        ready(peer, False)
        if key == "desktop":
            # A refresh between Auto's offer and attachment must preserve
            # the original revision and the single-use ticket.
            assert owner.call("open", **target)["active"] == target["id"]
        with connect() as other:
            attach(other, event, error=True, window=peer.id)
        with connect() as wrong:
            attach(wrong, event, error=True, revision=selection["revision"]+1)
        with connect() as conn:
            assert attach(conn, event)
            with connect() as replay:
                attach(replay, event, error=True)
            token = pending(conn)
            claim = send(conn, "device_poll", claim=token)
            assert claim["name"] == expected
            if key == "desktop":
                assert claim["args"] == {"action": "wait", "duration_ms": 20}
                send(conn, "device_reply", request=token, result={"Ok": "waited"})
            elif key == "screen":
                settings("computer", enabled=False)
                send(conn, "device_reply", error=True, request=token, result={"Ok": "revoked"})
                settings("computer", enabled=True)
            else:
                assert claim["args"]["action"] == "list"
                send(conn, "device_reply", request=token, result={"Ok": "[]"})
        outcome = {"desktop": "waited", "screen": "Desktop disconnected"}.get(key, "[]")
        check_tool(complete(key), expected, outcome, failed=key == "screen")

    # Drive the real managed Core from a second client process. Count
    # approvals at the native boundary without sending system input.
    submit("revoke", "核对输入授权 auto-proof-revoke")
    event = ready(owner, True)
    with connect() as conn:
        assert attach(conn, event)
        token = pending(conn)
        send(conn, "device_check", request=token, error=True)
        claim = send(conn, "device_poll", claim=token)
        assert [step["action"] for step in claim["args"]["actions"]] == ["type", "key"]
        assert send(conn, "device_check", request=token) is True
        send(conn, "device_check", request=token + 1, error=True)
        start = time.monotonic()
        peer.call("command", **target, payload="Cancel")
        # No watchdog or intermediate poll after revocation. Enter must fail.
        send(conn, "device_check", request=token, error=True)
        elapsed = 1000 * (time.monotonic() - start)
        send(conn, "device_reply", request=token, result={"Ok":"late"}, error=True)
    settle(peer, target, "revoke", expected="cancelled")
    print(f"Peer cancellation blocked the next key without a heartbeat ({elapsed:.1f} ms including cancel)")

    submit("stale", "auto-proof-tabs")
    stale = ready(owner, True)
    owner.call("draft", path=str(root))
    assert owner.call("workspace_info")["active"] == 0
    with connect() as conn:
        attach(conn, stale, error=True)
    check_tool(complete("stale"), "browser_tabs", "Desktop disconnected", failed=True)
    owner.events.close()
    peer.events.close()
    print("Auto foreground capabilities, consent, one-shot attachment, retry and isolation OK")
