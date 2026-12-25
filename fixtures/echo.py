"""Offline MCP fixture. No filesystem or network operations."""
import json
import sys


def main():
    for line in sys.stdin:
        request = json.loads(line)
        if "id" not in request:
            continue
        method = request["method"]
        if method == "initialize":
            result = {
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fixture", "version": "1"},
            }
        elif method == "tools/list":
            result = {"tools": [{
                "name": "echo",
                "inputSchema": {"type": "object", "required": ["text"],
                                "properties": {"text": {"type": "string"}}},
            }]}
        elif method == "tools/call":
            assert request["params"]["name"] == "echo"
            text = request["params"]["arguments"]["text"]
            result = {"content": [{"type": "text", "text": text}]}
        else:
            raise ValueError(method)
        print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)


if __name__ == "__main__":
    main()
