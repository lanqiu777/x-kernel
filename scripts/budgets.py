"""Offline loopback cost, recovery and context checks for x-app."""
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess

from studio_demo import ROOT, Echo, fixture


class Priced(Echo):
    requests = []

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.requests.append(request)
        message = {"role": "assistant", "content": "项目规划" * 256,
                   "reasoning_content": "hidden reasoning"}
        usage = {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10,
                 "prompt_cache_hit_tokens": 3, "completion_tokens_details": {"reasoning_tokens": 2}}
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"choices": [{"message": message, "finish_reason": "stop"}],
                                     "usage": usage}).encode())


def main():
    cli = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/x-app"
    env = {k: v for k, v in os.environ.items() if not k.startswith("X_KERNEL_")}
    env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1"

    def run(*args, ok=True):
        result = subprocess.run([cli, *args], timeout=20, env=env, text=True,
                                capture_output=True, stdin=subprocess.DEVNULL)
        assert (result.returncode == 0) == ok, result
        return result.stdout if ok else result.stderr

    with fixture(Priced) as path:
        checkpoint = path.parent / "example"
        endpoint = json.loads(path.read_text())["model"]["endpoint"]
        profile = {"model": {"provider": "deepseek", "model": "demo", "endpoint": endpoint},
                   "policy": {"history_bytes": 512, "summary_bytes": 320, "reserve_tokens": 10,
                              "session_token_limit": 50, "session_cost_limit_microusd": 45}}
        path.write_text(json.dumps(profile))
        assert "matching" in run("check", path, ok=False)
        profile["policy"]["rates"] = [{"provider": "deepseek", "model": "demo", "input": 1_000_000,
                                        "cached_input": 500_000, "output": 3_000_000}]
        path.write_text(json.dumps(profile))
        assert "项目规划" in run("run", path, checkpoint, "first")
        assert "项目规划" in run("follow-up", path, checkpoint, "second")
        assert len(Priced.requests) == 2
        messages = Priced.requests[-1]["messages"]
        assert len(messages) == 1 and messages[0]["role"] == "user"
        prompt = json.loads(messages[0]["content"])
        assert prompt["history_excerpts"][0]["answer"].startswith("项目规划")
        assert prompt["inbox"] == [{"User": "second"}]
        assert "hidden reasoning" not in json.dumps(prompt)
        trace = [json.loads(line) for line in run("mtrace", checkpoint).splitlines()]
        assert [r["cost_microusd"] for r in trace] == [15, 15]
        stats = trace[-1]["context"]
        assert stats["retained"] == 0 and stats["omitted"] == stats["compressed"] == 1
        assert 0 < stats["summary_bytes"] <= 320 and "项目规划" not in str(trace)
        # Third admission needs 30 µUSD, but only 15 remain. No new
        # provider call, no new user turn, no mutation of previous receipts.
        assert "session cost budget" in run("follow-up", path, checkpoint, "third", ok=False)
        assert "项目规划" in run("resume", path, checkpoint)
        assert len(Priced.requests) == 2
        with closing(sqlite3.connect(str(checkpoint) + ".sqlite")) as db:
            rows = db.execute("SELECT body FROM records WHERE slot GLOB 'meter.*'").fetchall()
            assert len(rows) == 2
            assert all(json.loads(row[0]) == {"tokens": 10, "cost_microusd": 15} for row in rows)
            exchanges = db.execute("SELECT body FROM records WHERE slot='exchange'").fetchall()
            assert all("history_excerpts" not in json.loads(row[0])["prompt"] for row in exchanges)
    print("PASS: price validation, cached pricing, bounded UTF-8 context extracts and durable admission")


if __name__ == "__main__":
    main()
