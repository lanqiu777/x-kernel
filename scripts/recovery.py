"""Process-level recovery tests using only loopback HTTP and temporary files."""
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "target/debug/x-app"


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server = self.server
        server.requests += 1
        server.initial = server.checkpoint.read_text()
        last = req["messages"][-1]
        assert "private document" not in req["messages"][0]["content"]
        if last["role"] == "user":
            assert [item["function"]["name"] for item in req["tools"]] == ["load_skill"]
            answer = {"tool_calls": [{
                "id": "read", "type": "function",
                "function": {"name": "load_skill", "arguments": '{"name":"summary"}'},
            }]}
        else:
            assert last["role"] == "tool"
            assert "private document" in last["content"]
            if server.interrupt:
                server.pending.set()
                server.release.wait(15)
                return
            answer = {"content": "done"}
        answer["role"] = "assistant"
        data = {"usage": {"total_tokens": 7}, "choices": [{
            "finish_reason": "stop" if "content" in answer else "tool_calls", "message": answer,
        }]}
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())


def main():
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        env = {**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}
        env.pop("X_KERNEL_API_KEY", None)
        root = Path(tmp)
        path = root / "profile"
        doc = root / "summary" / "SKILL.md"
        doc.parent.mkdir()
        doc.write_text("---\nname: summary\ndescription: Notes\n---\nprivate document")
        path.write_text(json.dumps({
            "model": {"endpoint": f"http://127.0.0.1:{server.server_port}/chat", "model": "stub",
                      "protocol": "chat", "tools": True},
            "available_skills": ["summary"], "skill_root": tmp, "policy": {"token_limit": 20},
        }))
        server.requests = 0
        server.interrupt = False
        server.checkpoint = root / "run"
        threading.Thread(target=server.serve_forever, daemon=True).start()

        def command(*args, ok=True):
            result = subprocess.run([CLI, *args], timeout=20, text=True, capture_output=True,
                                    stdin=subprocess.DEVNULL, env=env)
            assert (result.returncode == 0) == ok, result
            return result.stdout if ok else result.stderr

        assert "--resume" in command("--help")
        missing = root / "missing"
        assert "cannot resume checkpoint" in command("run", path, missing, "--resume", ok=False)
        assert not missing.exists() and not (root / "missing.sqlite").exists()
        invalid = root / "invalid"
        invalid.write_text(json.dumps(dict(json.loads(path.read_text()), max_calls=0)))
        assert "max_calls" in command("run", invalid, server.checkpoint, "private task", ok=False)
        assert not server.checkpoint.exists() and not (root / "run.sqlite").exists()
        assert command("run", path, server.checkpoint, "private task").strip() == "done"
        assert server.requests == 2
        state = json.loads(server.checkpoint.read_text())
        assert state["agents"]["1"]["memory"]["tokens"] == 14
        # Even a missing JSON export cannot authorize replacing an existing database.
        server.checkpoint.unlink()
        duplicate = command("run", path, server.checkpoint, "private task", ok=False)
        assert "--resume" in duplicate and "run.sqlite" in duplicate
        mismatch = command("run", path, server.checkpoint, "another task", "--resume", ok=False)
        assert "task differs" in mismatch and "private task" not in mismatch
        assert not server.checkpoint.exists()
        assert command("run", path, server.checkpoint, "private task", "--resume").strip() == "done"
        assert json.loads(server.checkpoint.read_text()) == state
        assert command("run", path, server.checkpoint, "--resume").strip() == "done"
        assert server.requests == 2
        # Recreate the exact crash boundary after settlement but before
        # the scheduler checkpoint. The cached calls must suffice on their own.
        db = root / "run.sqlite"
        with closing(sqlite3.connect(db)) as connection:
            connection.execute("update state set body=? where id=1", (server.initial,))
            connection.commit()
        server.checkpoint.write_text("torn export")
        assert command("resume", path, server.checkpoint).strip() == "done"
        assert json.loads(server.checkpoint.read_text()) == state
        assert server.requests == 2
        trace = command("trace", server.checkpoint)
        assert "private" not in trace
        assert [json.loads(s)["event"] for s in trace.splitlines()].count("tool.0.0.started") == 1
        db.rename(root / "moved")
        assert "missing session database" in command("resume", path, server.checkpoint, ok=False)

        # SIGKILL while the second request is outstanding. The first tool
        # result is settled but the provider outcome is unknown.
        server.interrupt = True
        server.pending, server.release = threading.Event(), threading.Event()
        server.checkpoint = root / "crash"
        with subprocess.Popen([CLI, "run", path, server.checkpoint, "task"],
                              stdin=subprocess.DEVNULL, env=env) as process:
            try:
                assert server.pending.wait(15)
                assert "already in use" in command("resume", path, server.checkpoint, ok=False)
            finally:
                process.kill()
                process.wait(timeout=5)
                server.release.set()
        assert "unresolved external call" in command("resume", path, server.checkpoint, ok=False)
        failed = command("run", path, server.checkpoint, "task", "--resume", ok=False)
        assert "Resume cannot retry" in failed
        assert server.requests == 4
        server.shutdown()
    print("PASS: skill loading, token accounting, replay, trace privacy, lock and SIGKILL recovery")


if __name__ == "__main__":
    main()
