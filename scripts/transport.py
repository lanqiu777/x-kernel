"""HTTP contract smoke checks for all four wire formats, without credentials."""
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import socket
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
TEXT = "transport ✓"


def frames(protocol, stream):
    if protocol == "chat":
        final = {"choices": [{"message": {"role": "assistant", "content": TEXT},
                              "finish_reason": "stop"}]}
        streamed = [{"choices": [{"delta": {"content": TEXT}, "finish_reason": "stop"}]}]
    elif protocol == "responses":
        final = {"status": "completed", "output": [
            {"type": "message", "content": [{"type": "output_text", "text": TEXT}]}]}
        streamed = [{"type": "response.output_text.delta", "delta": TEXT},
                    {"type": "response.completed", "response": final}]
    elif protocol == "messages":
        final = {"content": [{"type": "text", "text": TEXT}], "stop_reason": "end_turn"}
        streamed = [
            {"type": "message_start", "message": {"usage": {"input_tokens": 1}}},
            {"type": "content_block_start", "index": 0, "content_block": {"type": "text"}},
            {"type": "content_block_delta", "index": 0, "delta": {"text": TEXT}},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "delta": {"stop_reason": "end_turn"}},
            {"type": "message_stop"},
        ]
    else:
        final = {"candidates": [{"content": {"parts": [{"text": TEXT}]}, "finishReason": "STOP"}]}
        streamed = [final]
    if not stream:
        return json.dumps(final).encode()
    return "".join(f"data: {json.dumps(frame, ensure_ascii=False)}\r\n\r\n" for frame in streamed).encode()


class Transport(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        protocol = self.path.split("/")[1]
        stream = body.get("stream", "alt=sse" in self.path)
        if self.path == "/chat/completions":
            assert self.headers["authorization"] == "Bearer test"
            assert body["model"] == "deepseek-flash"
            assert body["thinking"] == {"type": "disabled"}
            assert not stream and "tools" not in body
            assert "max_tokens" in body and "max_completion_tokens" not in body
        elif protocol == "gemini":
            method = "streamGenerateContent?alt=sse" if stream else "generateContent"
            assert self.path == f"/gemini/mock:{method}"
            assert self.headers["x-goog-api-key"] == "test"
            assert body["contents"][0]["role"] == "user"
        elif protocol == "messages":
            assert self.headers["x-api-key"] == "test"
            assert self.headers["anthropic-version"] == "2023-06-01"
            assert body["system"] == "test"
        else:
            assert self.headers["authorization"] == "Bearer test"
            if protocol == "responses":
                assert body["store"] is False and body["input"][0]["role"] == "user"
            else:
                assert body["messages"][0]["role"] == "system"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream" if stream else "application/json")
        self.end_headers()
        self.wfile.write(frames(protocol, stream))


def main():
    with tempfile.TemporaryDirectory() as directory, ThreadingHTTPServer(("127.0.0.1", 0), Transport) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = dict(os.environ, X_KERNEL_API_KEY="test", NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        config = Path(directory) / "config.json"
        for protocol in ("chat", "responses", "messages", "gemini"):
            endpoint = f"http://127.0.0.1:{server.server_port}/{protocol}/{{model}}:{{method}}"
            for stream in (True, False):
                profile = {"model": {"model": "mock", "endpoint": endpoint, "protocol": protocol,
                                     "streaming": stream}, "instructions": "test", "options": {"stream": stream}}
                config.write_text(json.dumps(profile))
                path = Path(directory) / f"{protocol}-{stream}.json"
                result = subprocess.run([ROOT / "target/debug/x-app", "run", config, path, "sample"],
                                        check=True, env=env, stdin=subprocess.DEVNULL,
                                        stdout=subprocess.PIPE, text=True, timeout=10)
                assert result.stdout.strip() == TEXT
        # Redirect only the test copy. Never send credentials to an external service.
        deepseek = json.loads((ROOT / "profiles/deepseek.json").read_text())
        assert deepseek["model"]["endpoint"] == "https://api.deepseek.com/chat/completions"
        deepseek["model"]["endpoint"] = f"http://127.0.0.1:{server.server_port}/chat/completions"
        config.write_text(json.dumps(deepseek))
        cli = ROOT / "target/debug/x-app"
        result = subprocess.run([cli, "run", config, Path(directory) / "deepseek.json", "hello"],
                                env=env, check=True, capture_output=True, text=True,
                                stdin=subprocess.DEVNULL, timeout=10)
        assert result.stdout.strip() == TEXT
        # A reserved port without a listener reproduces the connection refusal.
        with socket.socket() as reserved:
            reserved.bind(("127.0.0.1", 0))
            origin = f"http://127.0.0.1:{reserved.getsockname()[1]}"
            deepseek["model"]["endpoint"] = origin + "/private-deployment"
            config.write_text(json.dumps(deepseek))
            result = subprocess.run([cli, "run", config, Path(directory) / "failed.json", "test"],
                                    env=env, capture_output=True, text=True,
                                    stdin=subprocess.DEVNULL, timeout=10)
            assert result.returncode and origin in result.stderr
            assert "private-deployment" not in result.stderr
        server.shutdown()
        print("PASS: 4 HTTP protocol families × streaming and non-streaming, DeepSeek profile, connection errors")


if __name__ == "__main__":
    main()
