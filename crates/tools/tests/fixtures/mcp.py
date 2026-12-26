"""Offline multi-capability MCP fixture. Exchanges JSON lines only."""
import json
import sys

mode = sys.argv[1]


def send(**obj):
    print(json.dumps({"jsonrpc": "2.0", **obj}), flush=True)


def receive():
    return json.loads(input())


def negotiate():
    request = receive()
    assert request["method"] == "initialize"
    assert request["params"]["protocolVersion"] == "2025-11-25"
    assert request["params"]["capabilities"] == {}
    caps = {"resources": {}, "prompts": {}, "tools": {}}
    version = "2025-11-25"
    if mode == "resources":
        caps, version = {"resources": {}}, "2024-11-05"
    if mode == "unknown":
        version = "unknown"
    if mode == "malformed":
        caps["tools"] = False
    send(id=request["id"], result={
        "serverInfo": {"name": "fixture", "version": "1"},
        "protocolVersion": version, "capabilities": caps
    })
    assert receive()["method"] == "notifications/initialized"


def page(method, params):
    if not params:
        send(method="notifications/message", params={"level": "info", "data": "fixture"})
        send(method="ping", id="ping")
        assert receive() == {"jsonrpc": "2.0", "id": "ping", "result": {}}
        send(method="roots/list", id=42)
        assert receive()["error"]["code"] == -32601
    else:
        assert params == {"cursor": "second"}
    feature = method.split("/")[0]
    if mode == "resources":
        assert feature == "resources"
    name = "second" if params else "first"
    if feature == "tools":
        item = {"name": name, "inputSchema": {"type": "object"}}
        if mode == "reserved":
            item["name"] = "mcp_read_resource"
    elif feature == "resources":
        item = {"name": name, "uri": "local://" + name}
    elif feature == "prompts":
        item = {"name": name, "arguments": [
            {"name": "who", "required": True}, {"name": "language"}
        ]}
    else:
        raise ValueError(method)
    result = {feature: [item]}
    if not params or mode == "repeated":
        result["nextCursor"] = "second"
    return result


def serve(request):
    method, params, key = request["method"], request["params"], request["id"]
    if method.endswith("/list"):
        result = page(method, params)
    elif method == "resources/read":
        uri = params["uri"]
        assert uri in ["local://first", "local://second"]
        if mode == "mismatch":
            uri = "local://outside"
        result = {"contents": [{"uri": uri, "text": "resource"}]}
    elif method == "prompts/get":
        text = params["name"] + " " + params["arguments"]["who"]
        result = {"messages": [{"role": "user", "content": {"type": "text", "text": text}}]}
    elif method == "tools/call":
        if params["name"] == "first":
            send(id=key, error={"code": -32602, "message": "confidential"})
            return
        if mode == "wrong_id":
            key += 1
        if mode == "stall":
            receive()
        result = {"content": [{"type": "text", "text": params["name"]}]}
    else:
        raise ValueError(method)
    send(id=key, result=result)


negotiate()
for line in sys.stdin:
    serve(json.loads(line))
