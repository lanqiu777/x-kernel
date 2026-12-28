"""Exercise the loopback server, including restart and in-flight control."""
import json
import threading
import time
from urllib.error import HTTPError
from urllib.request import build_opener, ProxyHandler, Request

from studio_demo import Echo, fixture, studio


class Client:
    def __init__(self, url):
        self.base, self.token = url.split("#token=")
        self.http = build_opener(ProxyHandler({}))

    def call(self, path="", body=None, status=200, **headers):
        headers.setdefault("Authorization", "Bearer " + self.token)
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        endpoint = "api/" + path[1:] if path.startswith("@") else "api/sessions" + path
        request = Request(self.base + endpoint, data, headers)
        try:
            response = self.http.open(request, timeout=5)
        except HTTPError as e:
            response = e
        with response:
            assert response.code == status, (path, response.code, status)
            assert response.headers["Cache-Control"] == "no-store"
            raw = response.read().decode()
            secrets = ("private-fixture-marker", self.token)
            if path != "@manual":
                secrets += ("reasoning_content", ".sqlite")
            for secret in secrets:
                assert secret not in raw, secret
            return json.loads(raw) if raw else None

    def wait(self, path, state):
        for _ in range(100):
            result = self.call(path)
            if result["status"] == state:
                return result
            time.sleep(0.06)
        raise AssertionError((state, result))


class Gate(Echo):
    calls = 0
    entered = threading.Event()
    release = threading.Event()

    def do_POST(self):
        Gate.calls += 1
        self.entered.set()
        self.release.wait(timeout=8)
        super().do_POST()


def main():
    with fixture() as profile:
        with studio(profile) as (_, url):
            api = Client(url)
            api.call(status=401, Authorization="")
            api.call("@manual", status=401, Authorization="")
            manual = api.call("@manual")
            assert manual[0]["name"] == "Home"
            assert len(manual) == 10 and all(page["body"].startswith("# ") for page in manual)
            api.call(body={"text": "blocked"}, status=403, Origin="https://example.org")
            api.call(status=403, Host="example.org")
            api.call(body={"text": " "}, status=400)
            api.call("/unknown", status=404)
            assert api.call()["sessions"] == []
            path = "/" + api.call(body={"text": "第一条"})["id"]
            first = api.wait(path, "done")
            assert "第一条" in first["messages"][-1]["text"]
            assert first["agents"][0]["status"] == "done"
            api.call(path, {"action": "restore"}, status=409)
        with studio(profile) as (_, url):
            api = Client(url)
            assert api.call()["sessions"][0]["id"] == path[1:]
            assert api.call(path)["messages"] == first["messages"]
            api.call(path, {"action": "send", "text": "下一条"})
            messages = api.wait(path, "done")["messages"]
            assert [m["role"] for m in messages] == ["user", "assistant"] * 2
            assert "第 2 轮" in messages[-1]["text"] and "下一条" in messages[-1]["text"]
            events = api.call(path + "/trace")
            assert events and all(set(e) == {"seq", "agent", "turn", "event", "time"} for e in events)

    with fixture(Gate) as profile, studio(profile) as (_, url):
        api = Client(url)
        path = "/" + api.call(body={"text": "controlled"})["id"]
        assert Gate.entered.wait(5)
        assert api.call(path + "/mtrace")[0]["status"] == "running"
        api.call(path, {"action": "pause"})
        api.wait(path, "paused")
        api.call(path, {"action": "resume"})
        api.wait(path, "running")
        api.call(path, {"action": "cancel"})
        Gate.release.set()
        api.wait(path, "cancelled")
        api.call(path, {"action": "send", "text": "again"}, status=409)
    # Simulate losing the process after the provider accepted a request.
    # Restoration reports the unresolved call without reissuing it.
    Gate.entered.clear()
    Gate.release.clear()
    Gate.calls = 0
    with fixture(Gate) as profile:
        with studio(profile) as (proc, url):
            api = Client(url)
            path = "/" + api.call(body={"text": "interrupted"})["id"]
            assert Gate.entered.wait(5)
            proc.kill()
            proc.wait(timeout=5)
            Gate.release.set()
        with studio(profile) as (_, url):
            api = Client(url)
            api.wait(path, "offline")
            api.call(path, {"action": "restore"})
            assert "未知" in api.wait(path, "failed")["error"]
            assert Gate.calls == 1
            interrupted, = api.call(path + "/mtrace")
            assert interrupted["status"] == "interrupted" and interrupted["finished_ms"] is None
    print("Studio access, controls, conversation, trace and restart OK")


if __name__ == "__main__":
    main()
