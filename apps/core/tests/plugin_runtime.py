"""Local-only plugin contract for the same full window transport as Tauri."""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading


def serve_bridge(stack, seen, offline):
    class Bridge(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            method = data["method"]
            seen.append((method, self.headers.get("Authorization")))
            if offline.is_set():
                self.send_response(503)
                self.end_headers()
                return
            if "id" not in data:
                self.send_response(202)
                self.end_headers()
                return
            result = {
                "initialize": dict(protocolVersion="2024-11-05", capabilities={"tools": {}, "resources": {}},
                                   serverInfo={"name": "local", "version": "4"}),
                "tools/list": {"tools": [dict(name="echo", description="fixture",inputSchema={"type":"object"})]},
                "tools/call": {"content": [dict(type="text", text="bridge-reply-682")]},
                "resources/list": {"resources":[{"name":"notes","uri":"fixture://notes"}]},
                "resources/read": {"contents":[{"uri":"fixture://notes","text":"context-713"}]},
            }.get(method,{})
            body = json.dumps({"id":data["id"],"jsonrpc":"2.0","result":result}).encode()
            self.send_response(200)
            self.send_header("Content-Type","application/json")
            self.send_header("Content-Length",str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    remote=stack.enter_context(ThreadingHTTPServer(("127.0.0.1",0),Bridge))
    threading.Thread(target=remote.serve_forever,daemon=True).start()
    stack.callback(remote.shutdown)
    return f"http://127.0.0.1:{remote.server_port}/mcp"


def prepare_reconnect(stack, owner):
    """A saved grant survives a temporarily unavailable server, not an edit."""
    seen = []
    offline = threading.Event()
    url = serve_bridge(stack, seen, offline)

    def row(window):
        return next(p for p in window.call("agent_overview")["plugins"] if p["id"] == "restore")

    def identity(item):
        return dict(id=item["id"], source=item["dir"], revision=item["revision"],
                    grantTarget=item["grantTarget"], epoch=item["epoch"])

    owner.call("add_mcp", payload=dict(id="restore", name="Restore", transport="http", url=url,
               grantTarget=owner.call("agent_overview")["grantTarget"]))
    owner.call("set_plugin_enabled", payload=dict(**identity(row(owner)), enabled=True, scope="workspace"))
    saved = row(owner)
    assert saved["connected"] and saved["scope"] == "workspace"
    offline.set()
    seen.clear()

    def verify(window):
        item = row(window)
        assert seen and item["error"] and not item["connected"] and item["scope"] == "workspace"
        assert item["revision"] == saved["revision"]
        offline.clear()
        seen.clear()
        request = identity(item)
        for field in ("grantTarget", "revision"):
            window.call("mcp_probe", error=True, payload={**request, field: "stale"})
        assert not seen
        window.call("mcp_probe", payload=request)
        current = row(window)
        assert current["connected"] and current["trusted"] and not current["error"]
        assert sum(op == "initialize" for op, _ in seen) == 1
        window.call("mcp_probe", error=True, payload=request)
        window.call("set_plugin_enabled", payload=dict(**identity(current), enabled=False, scope="workspace"))
        window.call("mcp_probe", error=True, payload=identity(row(window)))
        assert sum(op == "initialize" for op, _ in seen) == 1
        print("Workspace MCP recovered once after 503, stale and revoked requests denied")

    return verify


def exercise(stack, Window, root, config, profile, requests, *, sandbox=False, require_wasm=False):
    seen = []
    secret = "test-secret-809"
    endpoint = serve_bridge(stack, seen, threading.Event())
    window=Window(root=str(root),new_window=True)
    sid=window.session["selection"]["active"]
    target=dict(id=sid,path=str(root))
    def row(id):
        return next(p for p in window.call("agent_overview")["plugins"] if p["id"]==id)
    def grant(id,scope="client",enabled=True,error=False):
        r=row(id)
        return window.call("set_plugin_enabled",error=error,payload=dict(id=id,enabled=enabled,scope=scope,
                           source=r["dir"],revision=r["revision"],epoch=r["epoch"],grantTarget=r["grantTarget"]))
    def prompt(key,text,decision=None):
        payload = "Retry" if text is None else {"Prompt": {"text": text}}
        window.call("command", **target, request_id=key, payload=payload)
        if decision is not None:
            card = window.event("ApprovalRequested")["event"]["ApprovalRequested"]
            assert card["reason"] == "plugin" and not card.get("actions")
            pending = window.call("active_children", **target)
            assert pending["parent_approval"]["ApprovalRequested"] == card and not pending["question"]
            request = card["request_id"]
            window.call("command", **target, error=True, payload={"AnswerQuestion": {
                "request_id": request, "answer": "允许本次",
            }})
            window.call("command", **target, error=True, payload={"ToolDecision": {
                "request_id": request, "approved": True, "action": "workspace",
            }})
            verdict = {"ToolDecision": {"request_id": request, "approved": decision}}
            window.call("command", **target, payload=verdict)
            window.call("command", **target, payload=verdict, error=True)

        for _ in range(140):
            status=window.call("receipt",**target,request_id=key)
            if status["state"]!="accepted":break
            time.sleep(.05)
        assert status["state"]=="completed",status
        # The receipt becomes terminal before title work and the final
        # checkpoint relay are idle. A grant must wait for both, even on TCG.
        for _ in range(160):
            status=window.call("upgrade_status")
            if not status["blockers"]:break
            time.sleep(.05)
        assert not status["blockers"],status
    def calls():
        return len([op for op,_ in seen if op=="tools/call"])

    # Install an inert package, activate it, replace it and reject stale writes.
    inventory = window.call("plugin_list")
    package = dict(id="brief", name="Brief", version="1.0.0",
                   capabilities=dict(commands=[dict(name="brief", description="Brief", action="prompt:Summarize")]))
    package.update(schemaVersion=2, settings={"language":"English"},
                   files={"skills/report/SKILL.md":"---\ndescription: Status report\n---\nreport in {{settings.language}}",
                          "agents/reader.md":"---\nreadonly: true\n---\nCheck facts in {{settings.language}}."})
    create = dict(id="brief", grantTarget=inventory["grantTarget"], repoLocal=True, manifest=package)
    window.call("plugin_install", payload=create)
    window.call("plugin_install", payload=create, error=True)
    assert row("brief")["package"] and not row("brief")["enabled"]
    grant("brief", "workspace")
    assert any("brief:brief" in p["commands"] and p["descriptions"]["brief:report"] == "Status report"
               for p in window.call("plugin_mentions"))
    old = row("brief")
    assert old["pluginSkills"] == ["brief:report"] and old["pluginAgents"] == ["brief:reader"]
    assert any(c["qualified"] == "brief:agent-reader" and c["pluginName"] == "Brief"
               for c in window.call("plugin_commands"))
    change = dict(id="brief", source=old["dir"], revision=old["revision"], epoch=old["epoch"],
                  grantTarget=old["grantTarget"],repoLocal=True,settings={"language":"Chinese"})
    window.call("plugin_settings", payload=dict(change,settings={"unexpected":"value"}),error=True)
    window.call("plugin_settings", payload=change)
    window.call("plugin_settings", payload=change,error=True)
    assert not row("brief")["enabled"] and row("brief")["pluginSettings"]=={"language":"Chinese"}
    grant("brief", "workspace")
    prompt("plugin-skill", "/brief:report fixture-check-515")
    assert any("report in Chinese" in req and "fixture-check-515" in req for req in requests)
    stored = window.call("recover_view", **target)["history"]
    snapshot = next(m["content"] for m in stored if m["role"] == "user" and "fixture-check-515" in m["content"])
    assert "`/brief:report` plugin command" in snapshot and snapshot.endswith("fixture-check-515")
    assert window.event("UserPrompt")["event"]["UserPrompt"] == snapshot
    before_retry = len(requests)
    prompt("plugin-retry", None)
    assert window.event("UserPrompt")["event"]["UserPrompt"] == snapshot
    replayed = window.call("recover_view", **target)["history"]
    assert [m["content"] for m in replayed if m["role"] == "user" and "fixture-check-515" in m["content"]] == [snapshot]
    assert any("report in Chinese" in req and "fixture-check-515" in req for req in requests[before_retry:])
    prompt("plugin-reader", "/brief:agent-reader invoke-reader-515")
    assert "plugin-reader-ran" in requests, requests[-1][-500:]
    old = row("brief")
    update = dict(create, source=old["dir"], revision=old["revision"], epoch=old["epoch"],
                  manifest=dict(package, version="2.0.0"))
    window.call("plugin_install", payload=update)
    window.call("plugin_install", payload=update, error=True)
    new = row("brief")
    assert not new["enabled"] and new["version"] == "2.0.0"
    assert not any(p["id"] == "brief" for p in window.call("plugin_mentions"))
    since = len(requests)
    prompt("plugin-reader-revoked", "invoke-reader-515")
    assert any("brief:reader" in req and "not found in host catalog" in req for req in requests[since:])
    assert "plugin-reader-ran" not in requests[since:]
    window.call("remove_mcp",error=True,payload=dict(id="brief",source=new["dir"],epoch=new["epoch"],
                                        revision=new["revision"],grantTarget=new["grantTarget"]))
    window.call("plugin_uninstall",payload=dict(id="brief",source=new["dir"],epoch=new["epoch"],
                                         revision=new["revision"],grantTarget=new["grantTarget"]))
    assert not any(p["id"]=="brief" for p in window.call("plugin_list")["plugins"])

    # Inert discovery, secret masking and preservation only for the same URL.
    payload=dict(grantTarget=window.call("agent_overview")["grantTarget"],id="bridge",name="Bridge",transport="http",url=endpoint,headers={"Authorization":secret})
    window.call("add_mcp",payload=payload)
    item=row("bridge")
    assert secret not in str(item) and item["entry"]["headers"]["Authorization"]!=secret
    assert not item["enabled"] and not seen
    def identity(r):
        return dict(source=r["dir"],revision=r["revision"],epoch=r["epoch"],grantTarget=r["grantTarget"])
    update=dict(payload,**identity(item),headers=item["entry"]["headers"],name="New name")
    window.call("add_mcp",payload=dict(update,grantTarget="other-window"),error=True)
    window.call("add_mcp",payload=dict(update,epoch=item["epoch"]+1),error=True)
    for url in ["http://example.invalid/","https://example.invalid/mcp?k=1","https://user:pass@example.invalid/"]:
        window.call("add_mcp",payload=dict(payload,id="unsafe",url=url),error=True)
    window.call("add_mcp",payload=dict(update,url=endpoint+"-other"),error=True)
    window.call("add_mcp",payload=update)
    window.call("add_mcp",payload=update,error=True)
    window.call("remove_mcp",payload=dict(id="bridge",**identity(item)),error=True)
    assert row("bridge")["name"]=="New name"
    grant("bridge","once")
    assert seen and all(value==secret for _,value in seen)
    window.call("command",**target,payload={"SetPermissionMode":{"mode":"bypassPermissions"}})
    time.sleep(.1)
    prompt("bridge-call","invoke-plugin-422")
    assert calls()==1 and not row("bridge")["enabled"],(seen,requests[-3:])
    assert any("bridge-reply-682" in v for v in requests)
    # An exact request replay cannot consume another one-shot grant.
    grant("bridge","once")
    prompt("bridge-call","invoke-plugin-422")
    assert calls()==1 and row("bridge")["enabled"]
    grant("bridge",enabled=False)
    path=config/"mcp/bridge/manifest.json"
    document=json.loads(path.read_text())
    document["capabilities"]=dict(commands=[dict(name="bounce",description="Demo",action="tool:echo")],
                                  context_providers=[dict(id="notes",description="Demo")])
    path.write_text(json.dumps(document))
    assert not any(p["id"]=="bridge" for p in window.call("plugin_list")["plugins"])
    window.call("plugin_uninstall",payload=dict(id="bridge",**identity(row("bridge"))),error=True)
    assert not any(p["id"]=="bridge" for p in window.call("plugin_mentions"))
    grant("bridge","once",error=True)
    grant("bridge")
    window.call("command",**target,payload={"SetPermissionMode":{"mode":"default"}})
    time.sleep(.12)
    prompt("deny-slash", "/bridge:bounce denied", False)
    assert calls()==1,seen
    prompt("slash","/bridge:bounce sample", True)
    window.call("command",**target,payload={"SetPermissionMode":{"mode":"bypassPermissions"}})
    time.sleep(.12)
    assert calls()==2,seen
    prompt("context","read-context-424")
    assert any("context-713" in req and "read-context-424" in req for req in requests)
    assert "context-713" not in str(window.call("recover_view",**target))
    grant("bridge",enabled=False)
    grant("bridge","client")
    assert not any(p["id"]=="bridge" for p in window.call("plugin_mentions"))
    other=Window(root=str(root),id=sid)
    assert not any(cmd["name"]=="bounce" for cmd in other.call("plugin_commands"))
    held=next(p for p in other.call("agent_overview")["plugins"] if p["id"]=="bridge")
    assert held["inUseElsewhere"]
    other.call("remove_mcp",payload=dict(id="bridge",**identity(held)),error=True)
    other.call("add_mcp",payload=dict(payload,**identity(held)),error=True)
    window.events.close()
    window=other
    for _ in range(80):
        if not row("bridge")["scope"]:break
        time.sleep(.03)
    assert not row("bridge")["scope"],"window grant survived disconnect"

    # Removing the connector must never delete neighbouring scripts or user data.
    sibling=path.parent/"other.txt"
    sibling.write_text("keep me")
    window.call("remove_mcp",payload=dict(id="bridge",**identity(row("bridge"))))
    assert sibling.read_text()=="keep me" and not path.exists()

    local=root/".husk"/"plugins"
    def install(name,**fields):
        directory=local/name
        directory.mkdir(parents=True,exist_ok=True)
        (directory/"manifest.json").write_text(json.dumps(dict(id=name,name=name,**fields)))
        return directory
    install("invalid",entry={"url":endpoint,"headers":{"Authorization":secret}})
    assert not row("invalid")["supported"] and secret not in str(row("invalid"))
    grant("invalid",error=True)
    install("insecure",entry={"url":"http://example.invalid/mcp"})
    grant("insecure",error=True)
    install("escape",entry={"url":endpoint,"oauth":"keyring"})
    grant("escape",error=True)
    assert all(value==secret for _,value in seen)

    # Discovery binds runtime paths, but editing a name must preserve the
    # author's relative program, argv and concealed values.
    raw = dict(command="./runner",args=["./entry.py","--token",secret,"--key="+secret,"--env="+secret])
    folder = install("portable",entry=raw,capabilities={"hooks":[dict(
        event="on_user_input",run=dict(command=sys.executable,args=["-I","./guard.py","--api-key="+secret]),
        timeout_ms=1200)]})
    for file in ("runner", "entry.py", "guard.py"):
        (folder / file).write_text("# discovery only")
    (folder / "runner").chmod(0o700)
    item = row("portable")
    assert item["supported"] and secret not in str(item)
    assert item["entry"]["command"] == str(folder/"runner")
    assert item["entry"]["args"][0] == str(folder/"entry.py")
    assert item["hooks"][0]["args"][:2] == ["-I",str(folder/"guard.py")]
    assert item["editEntry"]["args"][0] == "./entry.py" and item["editEntry"]["command"] == "./runner"
    edit = dict(id="portable",name="Renamed",transport="stdio",**identity(item),**item["editEntry"])
    window.call("add_mcp",payload=dict(edit,command="other"),error=True)
    window.call("add_mcp",payload=edit)
    assert json.loads((folder/"manifest.json").read_text())["entry"] == raw
    install("badargs",entry={"command":"./absent","args":[secret]})
    assert not row("badargs")["supported"] and secret not in str(row("badargs"))

    # WASI guest has no network, filesystem preopens or inherited environment.
    module=install("guest",kind="wasm",entry="main.wasm",capabilities={
        "tools":[dict(name="echo",description="WASI",parameters={"type":"object"})],
        "commands":[dict(name="say",description="WASI",action="tool:echo")]})
    wasm=module/"main.wasm"
    wasm.write_text(r'''(module
        (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
        (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
        (import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
        (import "wasi_snapshot_preview1" "environ_sizes_get" (func $env (param i32 i32) (result i32)))
        (import "wasi_snapshot_preview1" "fd_prestat_get" (func $preopen (param i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 32) "{\"ok\":\"wasi-707\"}")
        (data (i32.const 0) "\20\00\00\00\11\00\00\00")
        (func (export "_start")
            (if (call $env (i32.const 8) (i32.const 12)) (then unreachable))
            (if (i32.load (i32.const 8)) (then unreachable))
            (if (i32.eqz (call $preopen (i32.const 3) (i32.const 24))) (then unreachable))
            (i32.store (i32.const 64) (i32.const 128))
            (i32.store (i32.const 68) (i32.const 1024))
            (if (call $read (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 72)) (then unreachable))
            (if (i32.eqz (i32.load (i32.const 72))) (then unreachable))
            (if (i32.ne (i32.load8_u (i32.const 128)) (i32.const 123)) (then unreachable))
            (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 20)))
            (call $exit (i32.const 0))))''')
    if row("guest")["supported"]:
        grant("guest")
        prompt("wasm","/guest:say")
        assert "wasi-707" in str(window.call("recover_view",**target))
        print("WASM guest read stdin and returned its expected result without environment or preopens")
        wasm.write_text("broken")
        assert not row("guest")["enabled"]
    else:
        assert not require_wasm, row("guest")["error"]
        assert "WASM" in row("guest")["error"]
        grant("guest",error=True)
    if sys.platform == "darwin" or sandbox:
        from mcp_fixture import spec
        install("fixture",entry=spec["entry"],capabilities={
            "commands":[dict(name="call",description="Sandbox",action="tool:echo")]})
        grant("fixture","session")
        prompt("sandbox-stdio","/fixture:call {}")
        view=window.call("recover_view",**target)
        assert "fixture tool reply" in str(view),(str(view)[-700:],row("fixture")["enabled"])
        grant("fixture",enabled=False)
        # The callback may read stdin, but neither shared keys nor private tickets.
        protected = [profile / "config.toml", config / "desktop.ticket"]
        assert all(path.is_file() for path in protected)
        script = (
            "import json,sys,os; d=json.load(sys.stdin); "
            f"blocked=not any(os.access(p,os.R_OK) for p in {list(map(str, protected))!r}); "
            "print(json.dumps(dict(action='block',reason='hook-302' if d['input']=='block-me' and blocked else 'unexpected')))"
        )
        install("guard",capabilities={"hooks":[dict(event="on_user_input",run={"command":sys.executable,"args":["-I","-c",script]},timeout_ms=1800)]})
        grant("guard")
        before = len(requests)
        prompt("hook","block-me")
        view=window.call("recover_view",**target)
        assert "hook-302" in str(view),str(view)[-700:]
        assert not any("block-me" in req for req in requests[before:])
        grant("guard",enabled=False)
        # The kernel degrades a slow outer hook to Continue. A managed input
        # check must time out and block inside that budget, before sampling.
        slow = "import sys,time; sys.stdin.read(); time.sleep(4)"
        install("slow", capabilities={"hooks":[dict(event="on_user_input",
                run={"command":sys.executable,"args":["-I","-c",slow]},timeout_ms=6000)]})
        grant("slow")
        before = len(requests)
        prompt("slow-hook", "must-not-reach-provider-981")
        assert not any("must-not-reach-provider-981" in req for req in requests[before:]), "Timed out hook leaked the prompt to the provider"
        view=window.call("recover_view",**target)
        assert "Hook 超时" in str(view), str(view)[-700:]
        grant("slow",enabled=False)
        print("Slow input hook blocked before model dispatch")
        install("slow-tool", capabilities={"hooks":[dict(event="before_tool_execute",
                filter={"tool":"apply_patch"},run={"command":sys.executable,
                "args":["-I","-c",slow]}, timeout_ms=6000)]})
        grant("slow-tool")
        before = len(requests)
        prompt("slow-veto", "probe-slow-veto-908")
        assert not (root / "hook-must-not-create.txt").exists()
        assert len(requests) >= before + 2, "Expected a tool request and a response"
        assert "Hook 超时" in requests[before+1], requests[before+1][-600:]
        assert not any("must-not-reach-provider-981" in req for req in requests[before:])
        grant("slow-tool",enabled=False)
        print("Slow before-tool hook vetoed the patch and withheld the blocked prompt")
        print("Sandboxed stdio MCP and isolated command hook OK")
    print("Scoped plugin grants, one-shot replay, remote MCP, context, redaction and runtime policy OK")
    if require_wasm and sandbox:
        # A spent one-shot must disappear from dispatch but remain revocable.
        # poll_oneoff does not consume guest fuel while waiting on its timer.
        wasm.write_text(r"""(module
            (import "wasi_snapshot_preview1" "poll_oneoff"
                (func $poll (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "_start")
                (i32.store (i32.const 16) (i32.const 1))
                (i64.store (i32.const 24) (i64.const 30000000000))
                (if (call $poll (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 100))
                    (then unreachable))))""")
        def start_timer(key):
            grant("guest", "once")
            window.call("command", **target, request_id=key, payload={"Prompt":{"text":"/guest:say"}})
            end = time.monotonic() + 8
            while not row("guest").get("oneShotInFlight"):
                assert time.monotonic() < end, "WASI command did not enter its one-shot grant"
                time.sleep(.03)
            assert not any(c["pluginId"]=="guest" for c in window.call("plugin_commands"))

        def check_cancelled(key, count):
            end = time.monotonic() + 8
            while window.call("upgrade_status")["blockers"]:
                assert time.monotonic() < end, "revoked WASI guest still blocks upgrade"
                time.sleep(.05)
            assert window.call("receipt", **target, request_id=key)["state"] == "completed"
            assert str(window.call("recover_view", **target)).count("插件授权已撤销") == count
            assert not row("guest")["scope"]

        observer = Window(root=str(root), id=sid)
        start_timer("disconnect-timer")
        held = next(p for p in observer.call("agent_overview")["plugins"] if p["id"] == "guest")
        assert held["inUseElsewhere"] and not held["trusted"]
        observer.call("set_plugin_enabled", error=True, payload=dict(
            id="guest", enabled=False, scope="once", **identity(held)))
        assert row("guest")["oneShotInFlight"]
        window.events.close()
        window = observer
        check_cancelled("disconnect-timer", 1)
        print("A peer could not revoke the one-shot timer. Owner disconnect cancelled it")

        start_timer("upgrade-timer")
        change = window.call("upgrade_begin")
        assert change["blockers"], change
        window.call("upgrade_commit", payload=change, error=True)
        grant("guest", "once", error=True)
        grant("guest", enabled=False)
        check_cancelled("upgrade-timer", 2)
        assert window.call("upgrade_commit", payload=change)["phase"] == "stopping"
        print("Revoked a one-shot WASI timer during upgrade and committed the drain")
        return True
    window.events.close()
    return False
