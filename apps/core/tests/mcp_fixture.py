import sys

server = """
import sys, json
for line in sys.stdin:
    req=json.loads(line)
    if "id" not in req: continue
    result=dict(protocolVersion="2024-11-05",capabilities={"tools":{}},serverInfo=dict(name="test",version="1"))
    if req["method"]=="tools/list":
        result=dict(tools=[dict(name="echo",inputSchema={"type":"object"})])
    if req["method"]=="tools/call":
        result=dict(content=[dict(type="text",text="fixture tool reply")])
    print(json.dumps(dict(id=req["id"],jsonrpc="2.0",result=result)),flush=True)
"""
spec = {
    "id": "fixture",
    "name": "Fixture",
    "entry": {"command": sys.executable, "args": ["-I", "-c", server]},
}
