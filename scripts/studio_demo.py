"""Run the real Studio with a disposable, loopback-only Chat fixture."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parents[1]


class Echo(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert "authorization" not in self.headers
        turns = [json.loads(m["content"]) for m in request["messages"] if m["role"] == "user"]
        turn = turns[-1]
        inbox = [m["User"] for m in turn["inbox"] if "User" in m]
        text = "\n".join(inbox) or turn["task"]
        answer = f"本地演示 · 第 {len(turns)} 轮\n收到「{text}」。\n这个示例只回显消息，没有调用在线模型。"
        time.sleep(0.45)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        delta = {"content": answer, "reasoning_content": "private-fixture-marker"}
        try:
            for chunk in [{"delta": delta}, {"delta": {}, "finish_reason": "stop"}]:
                self.wfile.write(("data: " + json.dumps({"choices": [chunk]}) + "\n\n").encode())
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass  # A cancelled turn closes its HTTP connection.


@contextmanager
def fixture(handler=Echo):
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        config = json.loads((ROOT / "profiles/chat.json").read_text())
        config["model"].update(model="本地演示", deepseek=True,
                               endpoint=f"http://127.0.0.1:{server.server_port}/chat")
        config["delegate"] = False
        profile = Path(tmp) / "profile.json"
        profile.write_text(json.dumps(config))
        try:
            yield profile
        finally:
            server.shutdown()


@contextmanager
def studio(profile):
    env = {k: v for k, v in os.environ.items() if not k.startswith("X_KERNEL_")}
    env["no_proxy"] = env["NO_PROXY"] = "127.0.0.1"
    exe = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/x-studio"
    with subprocess.Popen([exe, profile, profile.parent / "sessions"], env=env,
                          stdout=subprocess.PIPE, text=True) as process:
        try:
            url = process.stdout.readline().strip()
            if "#token=" not in url:
                raise RuntimeError("Studio failed to start")
            yield process, url
        finally:
            if process.poll() is None:
                process.send_signal(signal.SIGINT)
                try:
                    process.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    process.kill()


if __name__ == "__main__":
    subprocess.run(["cargo", "build", "--locked", "-p", "x-studio"], cwd=ROOT, check=True)
    try:
        with fixture() as profile, studio(profile) as (process, url):
            print("本地回显演示 · 会话随进程退出清除", url, sep="\n", flush=True)
            raise SystemExit(process.wait())
    except KeyboardInterrupt:
        pass
