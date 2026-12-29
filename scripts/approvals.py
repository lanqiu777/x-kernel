"""Real Studio, mock Chat provider, one-shot operator decisions and local effects."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import signal
import subprocess
import time

from studio import Client
from studio_demo import fixture, Echo, ROOT


class Model(Echo):
    replies = {}
    grants = {}

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = req["messages"]
        task = json.loads(next(m["content"] for m in messages if m["role"] == "user"))["task"]
        self.grants[task] = {tool["function"]["name"] for tool in req.get("tools", [])}
        answer = {"role": "assistant", "content": "ok"}
        if messages[-1]["role"] == "tool":
            self.replies[task] = json.loads(messages[-1]["content"])
        elif task not in ("auto", "off"):
            name = "text_write"
            args = {"path": "notes.txt"}
            if task == "read":
                name = "text_read"
            elif task in ("command", "custom"):
                name = "run_command"
                args["command"] = "sort" if task == "command" else "uppercase"
            else:
                if task == "escape":
                    args["path"] = "../outside"
                args["content"] = "new text\n"
            fn = {"name": name, "arguments": json.dumps(args)}
            answer.update(content=None, tool_calls=[{"id": "review", "type": "function", "function": fn}])
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"choices": [
            {"message": answer, "finish_reason": "tool_calls" if "tool_calls" in answer else "stop"}
        ]}).encode())


@contextmanager
def studio(data, root, recipes=None):
    exe = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/x-studio"
    env = {k: v for k, v in os.environ.items() if not k.startswith(("X_KERNEL_", "DEEPSEEK_"))}
    env["no_proxy"] = env["NO_PROXY"] = "127.0.0.1"
    args = [exe, "--setup", data, "--review-root", root]
    if recipes:
        args.extend(["--review-commands", recipes])
    with subprocess.Popen(args, env=env, stdout=subprocess.PIPE, text=True) as proc:
        try:
            yield Client(proc.stdout.readline().strip())
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
            proc.wait(timeout=20)
            assert proc.returncode == 0


def pending(api, path):
    for _ in range(100):
        queue = api.call(path + "/approvals")
        if queue["pending"]:
            item, = queue["pending"]
            assert 0 < item["remaining_ms"] <= 180000
            return item
        time.sleep(0.05)
    raise AssertionError(("no approval", api.call(path)["status"]))


def main():
    if os.name != "posix":
        return
    with fixture(Model) as profile:
        data = profile.parent / "sessions"
        root = profile.parent / "project"
        root.mkdir()
        file = root / "notes.txt"
        file.write_text("b\na\n")
        recipes = root.parent / "transforms.json"
        transform = ["/usr/bin/tr", "a-z", "A-Z"]
        recipes.write_text(json.dumps({"uppercase": transform}))
        with studio(data, root, recipes) as api:
            endpoint = json.loads(profile.read_text())["model"]["endpoint"]
            model = {"provider": "deepseek", "model": "mock", "endpoint": endpoint}
            provider = api.call("@providers", {"name": "operator", "model": model})["id"]

            def create(task, mode="review"):
                payload = {"text": task, "provider": provider, "tool_mode": mode}
                return "/" + api.call(body=payload)["id"]

            assert "review" in api.call()["tool_modes"]
            other = create("auto", "auto")
            api.wait(other, "done")
            api.wait(create("off", "off"), "done")
            assert Model.grants["auto"] == {"calculate", "current_time"} and not Model.grants["off"]

            def decide(task, allow, change=None):
                path = create(task)
                item = pending(api, path)
                assert "text_write" in Model.grants[task]
                preview = item["preview"]
                assert preview["before"] == file.read_text() and preview["path"] == "notes.txt"
                if task == "command":
                    assert preview["command"] == "sort"
                    assert not preview["custom"] and preview["argv"] == ["/usr/bin/sort"]
                if task == "custom":
                    assert preview["custom"] and preview["argv"] == transform
                if preview["tool"] == "text_write":
                    assert preview["after"] == "new text\n"
                suffix = "/approvals/" + item["id"]
                api.call(path + "/approvals", status=401, Authorization="")
                api.call(path + suffix, {"allow": True}, 403, Origin="https://invalid.test")
                api.call(path + suffix, {"allow": True, "content": "substitute"}, 400)
                api.call(other + suffix, {"allow": True}, 409)
                if change:
                    file.write_text(change)
                api.call(path + suffix, {"allow": allow})
                api.call(path + suffix, {"allow": True}, 409)
                api.wait(path, "done")
                queue = api.call(path + "/approvals")
                assert not queue["pending"] and "before" not in json.dumps(queue)
                assert queue["events"][0]["result"] == (
                    "failed" if task == "stale" else "completed" if allow else "denied")
                return path

            decide("denied", False)
            assert Model.replies["denied"]["status"] == "denied" and file.read_text() == "b\na\n"
            decide("read", True)
            assert Model.replies["read"]["content"] == file.read_text()
            decide("custom", True)
            assert Model.replies["custom"]["stdout"] == "B\nA\n"
            decide("command", True, "modified\n")
            assert Model.replies["command"]["stdout"] == "a\nb\n"
            decide("stale", True, "outside edit\n")
            assert Model.replies["stale"]["status"] == "failed" and file.read_text() == "outside edit\n"
            saved = decide("write", True)
            assert file.read_text() == "new text\n"
            api.wait(create("escape"), "done")
            assert Model.replies["escape"]["status"] == "unavailable"
            assert not (root.parent / "outside").exists()
            cancelled = create("cancelled")
            request = pending(api, cancelled)
            api.call(cancelled, {"action": "cancel"})
            api.wait(cancelled, "cancelled")
            api.call(cancelled + "/approvals/" + request["id"], {"allow": True}, 409)
            assert not api.call(cancelled + "/approvals")["pending"]
        other = root.parent / "unrelated"
        other.mkdir()
        with studio(data, other, recipes) as api:
            api.call(saved, {"action": "send", "text": "changed directory"}, 409)
        with studio(data, root) as api:
            api.call(saved, {"action": "send", "text": "changed commands"}, 409)
        with studio(data, root, recipes) as api:
            assert api.call(saved)["tool_mode"] == "review"
            assert api.call(saved + "/approvals") == {"pending": [], "events": []}
    print("PASS: scoped text operations, fixed command, denial, stale write, cancellation and rebind")


if __name__ == "__main__":
    main()
