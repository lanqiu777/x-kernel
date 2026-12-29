"""Exercise an unpacked release in a fresh directory with no profiles or assets."""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
from urllib.request import Request

from studio import Client


def previews(api, path):
    req = Request(api.base + "api/sessions" + path + "/stream",
                  headers={"Authorization": "Bearer " + api.token})
    with api.http.open(req, timeout=12) as response:
        assert response.headers.get_content_type() == "text/event-stream"
        for raw in response:
            if raw.startswith(b"data:"):
                yield json.loads(raw[5:])


def review(api):
    for resource in ["", "app.js", "app.css", "licenses.txt"]:
        with api.http.open(api.base + resource, timeout=4) as response:
            assert len(response.read()) > 128, resource
    assert len(api.call("@manual")) == 10
    source = "/" + api.call(body={"text": "发布演练"})["id"]
    api.call(source + "/schedule", status=401, Authorization="")
    api.call(source + "/mtrace", status=401, Authorization="")
    api.call(source + "/stream", status=401, Authorization="")
    api.call(source + "/tools", status=401, Authorization="")
    api.call(source + "/fork", {"name": "blocked"}, status=401, Authorization="")
    api.call(source + "/fork", {"name": "too early"}, status=409)
    early = previews(api, source)
    try:
        first = next(frame for frame in early if frame["text"])
        assert first["type"] == "reset" and first["text"].startswith("**本")
    finally:
        early.close()
    # Reattach mid-generation. The initial frame must include the missed prefix.
    frames = list(previews(api, source))
    assert frames[0]["text"].startswith(first["text"]) and frames[-1]["type"] == "end"
    preview = ""
    longest = ""
    for f in frames[:-1]:
        preview = ("" if f["type"] == "reset" else preview) + f["text"]
        if len(preview) > len(longest):
            longest = preview
    state = api.wait(source, "done")
    assert state["messages"][-1]["text"].startswith(longest) and len(longest) > 15
    assert sorted(a["parent"] for a in state["agents"] if a["parent"]) == [1, 1]
    schedule = api.call(source + "/schedule")
    assert schedule[0]["kind"] == "dispatch" and schedule[-1]["status"] == "done"
    calls = api.call(source + "/tools")
    assert [c["name"] for c in calls] == ["delegate", "workspace_read", "workspace_read"]
    assert all(c["status"] in ("submitted", "completed") and c["finished_ms"] >= c["started_ms"]
               and set(c) == {"id","agent","turn","round","kind","name","status","started_ms","finished_ms"}
               for c in calls)
    api.call(source, {"action": "send", "text": "future-only"})
    second = api.wait(source, "done")
    assert second["fork_points"] == [1, 2]
    api.call(source + "/fork", {"name": "invalid", "answer": 3}, status=409)
    branch = "/" + api.call(source + "/fork", {"name": "Plan B", "answer": 1})["id"]
    child = api.wait(branch, "done")
    assert child["messages"] == state["messages"] and child["branch"]["parent"] == source[1:]
    assert api.call(branch + "/tools") == calls
    assert api.call(branch + "/schedule") == schedule
    api.call(branch, {"action":"send", "text":"branch-only"})
    assert "branch-only" in api.wait(branch, "done")["messages"][-1]["text"]
    assert api.call(source)["messages"] == second["messages"]
    next_step = api.call(branch + "/schedule")[len(schedule)]
    assert next_step["causes"][0]["span_id"] == schedule[-1]["span_id"]
    assert next_step["trace_id"] != schedule[-1]["trace_id"]
    print("PASS: embedded UI, manual, reconnect, topology, tools and isolated historical fork")


def background(exe, cwd, env):
    def cli(*args, ok=True):
        result = subprocess.run([exe, *args], cwd=cwd, env=env, capture_output=True,
                                text=True, timeout=35)
        assert (result.returncode == 0) == ok, result.stderr
        return result.stdout.strip()

    directory = "service"
    url = cli("start", "--setup", directory)
    try:
        assert cli("status", directory) == "running"
        assert cli("open", directory) == url
        assert Client(url).call()["setup"]
        cli("start", "--setup", directory, ok=False)
        assert not any(url.encode() in f.read_bytes() for f in
                       (Path(cwd) / directory).rglob("*") if f.is_file())
    finally:
        cli("stop", directory)
    cli("status", directory, ok=False)
    print("PASS: detached launch, private reconnect, directory lock, graceful stop")


def main():
    binary = Path(sys.argv[1]).resolve()
    env = {k:v for k,v in os.environ.items() if not k.startswith(("X_KERNEL_", "DEEPSEEK_"))}
    env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1"
    with tempfile.TemporaryDirectory() as tmp:
        exe = shutil.copy2(binary, tmp)
        background(exe, tmp, env)
        with subprocess.Popen([exe, "--demo"], cwd=tmp, env=env, stdout=subprocess.PIPE, text=True) as proc:
            try:
                url = proc.stdout.readline().strip()
                assert "#token=" in url
                review(Client(url))
            finally:
                if proc.poll() is None:
                    proc.send_signal(signal.SIGINT)
                    try:
                        proc.wait(timeout=18)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        raise
            assert proc.returncode == 0


if __name__ == "__main__":
    main()
