"""Cross-session integration, including the original out-of-tree launch."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading

from studio import Client

ROOT = Path(__file__).resolve().parents[1]


def tool(name, **args):
    return {"tool_calls": [{"type": "function", "id": name,
                            "function": {"name": name, "arguments": json.dumps(args)}}]}


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, request):
        messages = request["messages"]
        current = [json.loads(m["content"]) for m in messages if m["role"] == "user"][-1]
        names = {t["function"]["name"] for t in request.get("tools", [])}
        assert "session_contacts" in names and "session_send" in names
        latest = messages[-1]
        if latest["role"] == "tool":
            payload = json.loads(latest["content"])
            if latest["tool_call_id"] == "session_contacts":
                if not payload["contacts"]:
                    return {"content": "independent"}
                lead, = payload["contacts"]
                assert set(lead) == {"id", "relation"} and lead["relation"] == "lead"
                return tool("session_send", to=lead["id"], text="proposal from QA")
            if latest["tool_call_id"] == "session_send":
                return {"content": payload["status"]}
            return {"content": payload["lines"][0]}
        text = "\n".join(m["User"] for m in current["inbox"] if "User" in m)
        if text == "relay":
            return tool("session_contacts")
        if text:
            return {"content": text}
        if current["task"] == "pause here":
            self.server.entered.set()
            assert self.server.release.wait(12)
            return {"content": "stale"}
        return tool("workspace_read", file="guide", start=1, end=1)

    def do_POST(self):
        assert not self.headers.get("authorization")
        result = self.answer(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        data = {"choices": [{"message": {"role": "assistant", **result},
                             "finish_reason": "tool_calls" if "tool_calls" in result else "stop"}]}
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())


@contextmanager
def launch(exe, profile, cwd, root):
    env = {k: v for k, v in os.environ.items() if not k.startswith("X_KERNEL_")}
    env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1"
    # The profile is absolute and the launch directory has no skills or docs.
    with subprocess.Popen([exe, profile, "--workspace", f"qa={root}", "--session-tools"],
                          cwd=cwd, env=env, stdout=subprocess.PIPE, text=True) as proc:
        try:
            yield Client(proc.stdout.readline().strip())
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
                proc.wait(timeout=18)
        assert proc.returncode == 0


def create(api, text, workspace="default"):
    return "/" + api.call(body={"text": text, "workspace": workspace, "provider": api.provider})["id"]


def last(api, path):
    return api.wait(path, "done")["messages"][-1]["text"]


def exercise(api, model, base):
    assert set(api.call()["workspaces"]) == {"default", "qa"}
    assert api.call()["session_tools"]
    api.call(body={"workspace": "../qa", "text": "no"}, status=400)
    api.call(body={"provider": "wrong", "text": "no"}, status=404)
    assert not api.call()["sessions"]
    lead = create(api, "development")
    qa = create(api, "testing", "qa")
    idea = create(api, "private idea")
    assert last(api, lead) == last(api, idea) == (base / "README.md").read_text().splitlines()[0]
    assert last(api, qa) == "QA workspace"
    api.call(qa + "/lead", {"lead": lead[1:]})
    api.call(idea + "/lead", {"lead": qa[1:]})
    api.call(lead + "/lead", {"lead": idea[1:]}, status=409)
    api.call(lead + "/lead", {"lead": lead[1:]}, status=409)
    api.call(idea + "/lead", {}, status=400)
    api.call(idea + "/lead", {"lead": None})
    api.call(idea, {"action": "send", "text": "relay"})
    assert last(api, idea) == "independent"
    api.call(qa, {"action": "send", "text": "relay"})
    assert last(api, qa) == "pending_user_approval"
    mail, = api.call(lead + "/mail")
    assert mail["origin"] == "agent" and mail["from"] == qa[1:]
    original = api.call(lead)
    assert original["pending"] == 1 and len(original["messages"]) == 2
    assert "testing" not in json.dumps(original)
    api.call(idea + "/mail/" + mail["id"], {"action": "accept"}, status=409)
    api.call(lead + "/mail/" + mail["id"], {"action": "dismiss"})
    assert api.call(lead)["messages"] == original["messages"]
    api.call(idea + "/mail", {"to": idea[1:], "text": "self"}, status=400)
    api.call(idea + "/mail", {"to": lead[1:], "text": "x" * 16385}, status=400)
    api.call(lead + "/mail", status=401, Authorization="")
    slow = create(api, "pause here")
    assert model.entered.wait(5)
    mid = api.call(idea + "/mail", {"to": slow[1:], "text": "steer"})["id"]
    api.call(slow + "/mail/" + mid, {"action": "accept"})
    model.release.set()
    assert "steer" in last(api, slow)
    # The sender can be independent, and a pending envelope survives restart.
    mid = api.call(idea + "/mail", {"to": qa[1:], "text": "only this"})["id"]
    return lead, qa, mid


def restart(api, lead, qa, mid):
    assert api.call(qa)["lead"] == lead[1:]
    assert api.call(qa)["pending"] == 1
    assert api.call(qa)["workspace"] == "qa"
    accept = qa + "/mail/" + mid
    with ThreadPoolExecutor(2) as pool:
        futures = [pool.submit(api.call, accept, {"action": "accept"}) for _ in range(2)]
        results = [f.exception() for f in futures]
        assert results.count(None) == 1 and "409" in str(results), results
    assert "only this" in last(api, qa)
    assert "private idea" not in json.dumps(api.call(qa))
    assert api.call(qa)["pending"] == 0
    assert api.call(qa + "/mail")[0]["status"] == "delivered"
    fork = "/" + api.call(qa + "/fork", {"name": "follow-on"})["id"]
    assert api.call(fork)["lead"] is None and api.call(fork)["workspace"] == "qa"
    assert api.call(fork + "/mail") == []


def main():
    exe = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / "target/debug/x-studio"
    base = exe.parent if len(sys.argv) > 1 else ROOT
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Model) as model:
        model.entered, model.release = threading.Event(), threading.Event()
        threading.Thread(target=model.serve_forever, daemon=True).start()
        cwd = Path(tmp)
        qa = cwd / "qa"
        (qa / "docs").mkdir(parents=True)
        (qa / "README.md").write_text("QA workspace\n")
        (qa / "docs/runtime.md").write_text("second alias\n")
        # Keep the distributed profile unchanged. Select a random loopback
        # provider from the public API so the test never depends on port 8080.
        config = json.loads((base / "profiles/team.json").read_text())
        config["model"]["endpoint"] = f"http://127.0.0.1:{model.server_port}/chat"
        profile = base / "profiles/team.json"
        try:
            with launch(exe, profile, cwd, qa) as api:
                preset = api.call("@providers", {"name": "test", "model": config["model"]})["id"]
                api.provider = preset
                lead, child, mid = exercise(api, model, base)
            with launch(exe, profile, cwd, qa) as api:
                restart(api, lead, child, mid)
            # Rebinding the same name to another directory cannot reroute a follow-up.
            with launch(exe, profile, cwd, base) as api:
                api.call(child, {"action": "send", "text": "blocked"}, status=409)
        finally:
            model.release.set()
            model.shutdown()
    print("PASS: team profile outside project, isolated workspaces, nested leads, agent and user mail, restart and race")


if __name__ == "__main__":
    main()
