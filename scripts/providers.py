"""Verify --setup with private, streaming loopback deployments across restarts."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import signal
import subprocess

from studio import Client
from studio_demo import Echo, ROOT, fixture


KEY = "private-fixture-marker"
ROTATED = "rotated-fixture-marker"
STARTUP = "startup-fixture-marker"


def check_public(data):
    for marker in (KEY, ROTATED, STARTUP):
        assert marker.encode() not in data, "credential escaped"


class Provider(Echo):
    calls = []

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        check_public(json.dumps(request).encode())
        assert request["stream"] is True
        assert request["thinking"]["type"] == "disabled"
        if self.path == "/locked":
            assert self.headers["Authorization"] in ("Bearer " + KEY, "Bearer " + ROTATED)
        else:
            assert self.path == "/public" and "Authorization" not in self.headers
        Provider.calls.append((self.path, self.headers.get("Authorization")))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        text = "private response from " + self.path
        for data in ({"delta": {"content": text}}, {"delta": {}, "finish_reason": "stop"}):
            self.wfile.write(("data: " + json.dumps({"choices": [data]}) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


@contextmanager
def setup(directory):
    env = dict(os.environ, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1",
               X_KERNEL_API_KEY=STARTUP, DEEPSEEK_API_KEY=STARTUP)
    exe = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/x-studio"
    with subprocess.Popen([exe, "--setup", directory], env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        try:
            url = proc.stdout.readline().decode().strip()
            assert "#token=" in url
            yield Client(url)
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
            try:
                stdout, stderr = proc.communicate(timeout=20)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            check_public(stdout + stderr)
            assert proc.returncode == 0


def preset(url, name, key=""):
    return {"name": name, "key": key,
            "model": {"model": name, "endpoint": url + "/" + name, "provider": "deepseek",
                      "reasoning": ["none"]},
            "options": {"stream": True, "effort": "none"}}


def main():
    with fixture(Provider) as profile:
        directory = profile.parent / "sessions"
        url = json.loads(profile.read_text())["model"]["endpoint"].removesuffix("/chat")
        locked = preset(url, "locked", KEY)
        public = preset(url, "public")
        with setup(directory) as api:
            api.call("@providers", status=401, Authorization="")
            api.call("@providers/test", locked, 403, Origin="https://example.org")
            assert api.call("@providers")["providers"] == []
            assert api.call()["setup"]
            api.call(body={"text": "missing model"}, status=400)
            assert not Provider.calls
            test = api.call("@providers/test", locked)
            assert test["ok"] and set(test) == {"ok", "latency_ms"}
            assert api.call("@providers")["providers"] == []
            private_id = api.call("@providers", locked)["id"]
            public_id = api.call("@providers", public)["id"]
            api.call("@providers", public, 409)
            catalog = api.call("@providers")["providers"]
            assert len(catalog) == 2 and all(p["ready"] for p in catalog)
            check_public(json.dumps(catalog).encode())
            session = "/" + api.call(body={"provider": private_id, "text": "hello"})["id"]
            assert "/locked" in api.wait(session, "done")["messages"][-1]["text"]
            fork = "/" + api.call(session + "/fork", {"name": "branch"})["id"]
            assert api.call(fork)["provider"] == private_id
            public_session = "/" + api.call(body={"provider": public_id, "text": "hi"})["id"]
            assert "/public" in api.wait(public_session, "done")["messages"][-1]["text"]

        with setup(directory) as api:
            catalog = {p["id"]: p for p in api.call("@providers")["providers"]}
            assert not catalog[private_id]["ready"] and catalog[public_id]["ready"]
            path = "@providers/" + private_id
            api.call(path + "/test", {}, 409)
            assert api.call(fork)["provider"] == private_id
            api.call(session, {"action": "send", "text": "blocked"}, 409)
            api.call(path + "/key", {"key": ROTATED})
            assert api.call(path + "/test", {})["ok"]
            api.call(session, {"action": "send", "text": "second turn"})
            messages = api.wait(session, "done")["messages"]
            assert len(messages) == 4 and "/locked" in messages[-1]["text"]
            check_public(json.dumps(messages).encode())
            api.call(path + "/key", {"key": ""})
            api.call(path + "/test", {}, 409)
        for file in directory.rglob("*"):
            if file.is_file():
                check_public(file.read_bytes())
        assert Provider.calls == ([("/locked", "Bearer " + KEY)] * 2 + [("/public", None)]
                                  + [("/locked", "Bearer " + ROTATED)] * 2)
    print("Studio provider probes, session binding, restart and credential isolation OK")


if __name__ == "__main__":
    main()
