"""A live operator steers two restricted roles through the actual CLI."""
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "target/debug/x-app"


def call(name, **args):
    return {"tool_calls": [{"id": name, "type": "function", "function": {
        "name": name, "arguments": json.dumps(args),
    }}]}


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def answer(self, req):
        tools = {entry["function"]["name"] for entry in req.get("tools", [])}
        messages = req["messages"]
        users = [json.loads(m["content"]) for m in messages if m["role"] == "user"]
        agent = users[-1]
        if agent["role"] == "root":
            if len(users) == 1:
                return call("spawn", tasks=[{"role": role, "task": role}
                                            for role in ["reader", "stats"]])
            assert any("Spawned" in str(item) for item in users[1]["inbox"])
            done = [m["Child"][1]["Done"] for u in users for m in u["inbox"] if "Child" in m]
            if len(done) == 2:
                return {"content": " ".join(sorted(done))}
            return call("join")
        assert req["model"] == "worker"
        if agent["role"] == "reader":
            assert tools == {"workspace_read"}
            if len(users) == 1:
                if messages[-1]["role"] != "tool":
                    return call("workspace_read", file="notes", start=2, end=2)
                assert json.loads(messages[-1]["content"])["lines"] == ["revision"]
                self.server.pause.set()
                assert self.server.release.wait(15)
                return {"content": "superseded"}
            assert agent["inbox"] == [{"User": "approved"}]
            assert any(m.get("content") == "superseded" for m in messages)
            return {"content": "approved"}
        assert tools == {"stats__summarize"}
        if messages[-1]["role"] != "tool":
            return call("stats__summarize", values=[3, 7])
        result = json.loads(messages[-1]["content"])
        assert result["structuredContent"] == {"count": 2, "value": 7}
        return {"content": "7"}

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        answer = self.answer(req)
        answer["role"] = "assistant"
        data = {"choices": [{"message": answer, "finish_reason":
                             "tool_calls" if "tool_calls" in answer else "stop"}]}
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())


def main():
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        server.pause, server.release = threading.Event(), threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        root = Path(tmp)
        notes = root / "notes"
        notes.write_text("notes\nrevision")
        profile = root / "config"
        state = root / "state"
        model = {"model": "root", "protocol": "chat", "tools": True,
                 "endpoint": f"http://127.0.0.1:{server.server_port}/chat"}
        profile.write_text(json.dumps({
            "model": model, "worker": dict(model, model="worker"), "team": True, "delegate": True,
            "roles": {"reader": {"allow": ["workspace_read"]},
                      "stats": {"allow": ["stats__summarize"]}, "worker": {}},
            "servers": [{"name": "stats", "executable": sys.executable,
                         "args": ["-B", str(ROOT / "sdk/python/example.py")]}],
            "workspace": {"files": {"notes": str(notes)}},
            "allow": ["workspace_read", "stats__summarize"],
        }))
        env = {**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}
        for key in ["X_KERNEL_API_KEY", "X_KERNEL_WORKER_KEY"]:
            env.pop(key, None)
        plans = json.loads(subprocess.check_output([CLI, "check", profile], env=env, timeout=5))
        assert [p["role"] for p in plans] == ["root", "worker", "reader", "stats"]
        with subprocess.Popen([CLI, "run", profile, state, "team"], text=True, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
            try:
                assert server.pause.wait(15)
                proc.stdin.write("/send 2 approved\n")
                proc.stdin.flush()
                deadline = time.monotonic() + 10
                while not json.loads(state.read_text())["agents"]["2"]["inbox"]:
                    assert time.monotonic() < deadline
                    time.sleep(0.02)
                server.release.set()
                stdout, _ = proc.communicate(timeout=15)
                assert proc.returncode == 0 and stdout.strip() == "7 approved", stdout
            finally:
                server.release.set()
                if proc.poll() is None:
                    proc.kill()
        server.shutdown()
    print("PASS: live steering, role filtering, spawn, workspace, Python SDK, replay and join")


if __name__ == "__main__":
    main()
