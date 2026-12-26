"""End-to-end stdio tests. No network, packages or running host required."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

sys.dont_write_bytecode = True
from example import server
from xkernel_sdk import Server


def child():
    @server.on_start
    def setup():
        print("started")

    @server.on_stop
    def close():
        print("closed")

    @server.on_stop
    def drain():
        print("drained")

    @server.tool(name="greet")
    def hello(name: str, *, loud: bool = False):
        print("called")
        return name.upper() if loud else name

    @server.tool
    def failure():
        raise RuntimeError("confidential detail")

    server.run()


def request(identifier, method, **params):
    message = {"jsonrpc": "2.0", "method": method, "params": params}
    if identifier is not None:
        message["id"] = identifier
    return json.dumps(message, ensure_ascii=False).encode() + b"\n"


def exchange(*frames):
    completed = subprocess.run(
        [sys.executable, "-B", str(Path(__file__).resolve()), "--child"],
        env={},
        input=b"".join(frames),
        timeout=15,
        check=True,
        capture_output=True,
    )
    replies = [json.loads(line) for line in completed.stdout.splitlines()]
    return replies, completed.stderr.decode().splitlines()


HELLO = request(
    1,
    "initialize",
    protocolVersion="2025-06-18",
    capabilities={},
    clientInfo={"name": "x-kernel", "version": "1"},
)
READY = request(None, "notifications/initialized")


class StdioTest(unittest.TestCase):
    def test_lifecycle_and_tools(self):
        replies, diagnostics = exchange(
            HELLO,
            READY,
            request(2, "tools/list"),
            request(None, "tools/call", name="greet", arguments={"name": "ignored"}),
            request(3, "tools/call", name="summarize", arguments={"values": [3, 7]}),
            request("four", "tools/call", name="greet", arguments={"name": "你好"}),
            request(5, "tools/call", name="summarize", arguments={"values": []}),
            request(6, "tools/call", name="failure"),
            request(7, "ping"),
        )
        self.assertEqual([r["id"] for r in replies], [1, 2, 3, "four", 5, 6, 7])
        self.assertEqual(diagnostics, ["started", "called", "drained", "closed"])
        hello, listing, stats, greet, empty, failure, ping = [r["result"] for r in replies]
        self.assertEqual(hello["protocolVersion"], "2025-06-18")
        self.assertIn("tools", hello["capabilities"])
        schema = listing["tools"][0]["inputSchema"]
        self.assertEqual(schema["required"], ["values"])
        self.assertEqual(schema["properties"]["values"]["items"]["type"], "integer")
        self.assertEqual(schema["properties"]["operation"]["enum"], ["min", "max"])
        self.assertFalse(schema["additionalProperties"])
        self.assertEqual(stats["structuredContent"], {"count": 2, "value": 7})
        self.assertEqual(json.loads(stats["content"][0]["text"]), stats["structuredContent"])
        self.assertEqual(greet["content"][0]["text"], "你好")
        self.assertTrue(empty["isError"])
        self.assertIn("empty", empty["content"][0]["text"])
        self.assertTrue(failure["isError"])
        self.assertNotIn("confidential", str(failure))
        self.assertEqual(ping, {})

    def test_reject_invalid_input_and_recover(self):
        invalid = [
            {},
            {"values": [True]},
            {"values": [1], "operation": "unknown"},
            {"values": [1], "extra": 2},
            {"values": "1"},
        ]
        replies, _ = exchange(
            b"{bad json}\n",
            b'{"a":1,"a":2}\n',
            request(0, "tools/list"),
            HELLO,
            request(2, "tools/list"),
            READY,
            request(3, "unknown"),
            request(4, "tools/call", name="unregistered"),
            *(request(i, "tools/call", name="summarize", arguments=args)
              for i, args in enumerate(invalid, 5)),
            request(10, "ping"),
        )
        codes = [r["error"]["code"] for r in replies if "error" in r]
        self.assertEqual(codes, [-32700, -32700, -32600, -32600, -32601] + [-32602] * 6)
        self.assertEqual(replies[-1]["result"], {})

    def test_truncated_input_shuts_down(self):
        replies, diagnostics = exchange(HELLO, READY, b"x" * (1024 * 1024))
        self.assertEqual(len(replies), 1)
        self.assertEqual(diagnostics, ["started", "drained", "closed"])

    def test_registration(self):
        local = Server("sample")

        @local.tool
        def add(n: int, factor: float = 1.0):
            return n * factor

        self.assertEqual(add(2), 2)
        with self.assertRaises(ValueError):
            local.tool(add)
        with self.assertRaises(TypeError):
            local.tool(lambda untyped: untyped, name="untyped")

        with self.assertRaises(TypeError):
            @local.tool
            def invalid(flag: bool = 1):
                return flag


if __name__ == "__main__":
    if sys.argv[1:] == ["--child"]:
        child()
    else:
        unittest.main()
