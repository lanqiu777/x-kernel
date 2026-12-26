"""Run the built CLI against a loopback model and an actual MCP subprocess."""
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


ROOT = Path(__file__).resolve().parents[1]


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert "authorization" not in self.headers
        messages = req["messages"]
        assert "retain source references" in messages[0]["content"]
        task = json.loads(next(m["content"] for m in reversed(messages) if m["role"] == "user"))
        assert req["model"] == ("local" if task["task"] == "team" else "worker")
        if task["inbox"]:
            assert len(task["inbox"]) == 2
            assert all("Done" in m["Child"][1] for m in task["inbox"])
            delta = {"content": "team joined"}
        elif task["task"] == "team":
            delta = tool("delegate", {"tasks": ["blue", "green"]})
        elif messages[-1]["role"] == "tool":
            assert messages[-2]["reasoning_content"] == "native-test-marker"
            result = json.loads(messages[-1]["content"])
            assert result["content"][0]["text"] == task["task"]
            delta = {"content": "echoed " + task["task"]}
        else:
            delta = tool("fixture__echo", {"text": task["task"]})
        reason = "tool_calls" if "tool_calls" in delta else "stop"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for chunk in [{"delta": delta}, {"delta": {}, "finish_reason": reason}]:
            self.wfile.write(("data: " + json.dumps({"choices": [chunk]}) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def tool(name, args):
    return {"reasoning_content": "native-test-marker", "tool_calls": [{
        "index": 0, "id": "call-1", "type": "function",
        "function": {"name": name, "arguments": json.dumps(args)},
    }]}


def main():
    with tempfile.TemporaryDirectory() as directory, ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        profile = json.loads((ROOT / "profiles/chat.json").read_text())
        profile["model"].update(deepseek=True, endpoint=f"http://127.0.0.1:{server.server_port}/chat")
        profile["worker"] = dict(profile["model"], model="worker")
        profile.update(skill_root=str(ROOT / "fixtures/skills"), skills=["summary"],
                       allow=["fixture__echo"], servers=[{
                           "name": "fixture", "executable": sys.executable,
                           "args": [str(ROOT / "fixtures/echo.py")],
                       }])
        path = Path(directory) / "config.json"
        path.write_text(json.dumps(profile))
        checkpoint = Path(directory) / "checkpoint.json"
        cli = ROOT / "target/debug/x-app"
        env = dict(os.environ)
        env.pop("X_KERNEL_API_KEY", None)
        env.pop("X_KERNEL_WORKER_KEY", None)
        env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1"
        for subcommand in (["run", path, checkpoint, "team"], ["resume", path, checkpoint]):
            result = subprocess.run([cli, *subcommand], check=True, text=True, env=env,
                                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=20)
            assert result.stdout.strip() == "team joined"
        state = json.loads(checkpoint.read_text())
        assert len(state["agents"]) == 3 and state["steps"] == 4
        assert "native-test-marker" not in checkpoint.read_text()
        server.shutdown()
        print("PASS: SSE, delegation, two children, MCP, skill, native replay, join, resume")


if __name__ == "__main__":
    main()
