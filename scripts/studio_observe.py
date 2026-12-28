"""Exercise a real tool round trip, including the exact declarations on the wire."""
import json
import os
from pathlib import Path
import subprocess

from providers import setup
from studio_demo import Echo, ROOT, fixture


class Calculator(Echo):
    requests = []

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.requests.append(request)
        if request["model"] == "denied":
            self.send_error(401, "sensitive diagnostic")
            return
        messages = request["messages"]
        answer = {"role": "assistant", "reasoning_content": "provider-display", "content": "ok"}
        if messages[-1]["role"] == "tool":
            assert json.loads(messages[-1]["content"])["result"] == 42
            assert messages[-2]["reasoning_content"] == "provider-display"
            answer["content"] = "42"
        elif len(request.get("tools", [])) == 2:
            fn = {"name": "calculate", "arguments": json.dumps({"a": 6, "b": 7, "op": "multiply"})}
            answer.update(content=None, tool_calls=[{"id": "calc", "type": "function", "function": fn}])
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({
            "choices": [{"message": answer, "finish_reason": "tool_calls" if "tool_calls" in answer else "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14,
                      "completion_tokens_details": {"reasoning_tokens": 2}},
        }).encode())


def main():
    with fixture(Calculator) as profile:
        directory = profile.parent / "data"
        endpoint = json.loads(profile.read_text())["model"]["endpoint"]
        with setup(directory) as api:
            assert api.call()["tool_modes"] == ["auto", "basic", "team", "off"]

            def add(name, display=True, tools=True):
                model = {"provider": "deepseek", "model": name, "endpoint": endpoint,
                         "tools": tools, "reasoning": ["high", "none"]}
                options = {"effort": "high", "reasoning_summary": display}
                return api.call("@providers", {"name": name, "model": model, "options": options})["id"]

            provider = add("math")
            create = {"text": "sensitive prompt", "provider": provider}
            path = "/" + api.call(body=create)["id"]
            detail = api.wait(path, "done")
            assert detail["tool_mode"] == "basic" and detail["messages"][-1]["text"] == "42"
            calls = api.call(path + "/mtrace")
            assert len(calls) == len(Calculator.requests) == 2
            assert calls[0]["trace_id"] == calls[1]["trace_id"] and int(calls[0]["trace_id"], 16)
            assert calls[0]["span_id"] != calls[1]["span_id"]
            for i, call in enumerate(calls):
                names = [t["function"]["name"] for t in Calculator.requests[i]["tools"]]
                assert call["tools"] == names and set(names) == {"calculate", "current_time"}
                assert call["summary"] == "provider-display" and call["round"] == i
                assert call["status"] == "completed" and call["usage"]["reasoning"] == 2
                assert call["usage"]["cached_input"] is None and call["first_token_ms"] is None
                assert call["provider"] == "deepseek" and call["protocol"] == "chat"
            assert "sensitive" not in json.dumps(calls) and endpoint not in json.dumps(calls)
            tool, = api.call(path + "/tools")
            assert tool["name"] == "calculate" and tool["status"] == "completed"
            api.call(path, {"action": "send", "text": "again"})
            api.wait(path, "done")
            assert len(api.call(path + "/mtrace")) == 4
            branch = "/" + api.call(path + "/fork", {"name": "fork", "answer": 1})["id"]
            assert api.call(branch + "/mtrace") == calls
            team = "/" + api.call(body={**create, "tool_mode": "team"})["id"]
            api.wait(team, "done")
            assert {"spawn", "delegate", "calculate"} <= set(api.call(team + "/mtrace")[0]["tools"])
            assert "spawn" in {t["function"]["name"] for t in Calculator.requests[-1]["tools"]}
            off = "/" + api.call(body={**create, "tool_mode": "off"})["id"]
            api.wait(off, "done")
            assert not Calculator.requests[-1].get("tools")
            plain = {**create, "provider": add("plain", False, False)}
            api.call(body={**plain, "tool_mode": "basic"}, status=400)
            api.call(body={**plain, "tool_mode": "profile"}, status=400)
            hidden = "/" + api.call(body=plain)["id"]
            assert api.wait(hidden, "done")["tool_mode"] == "off"
            assert "provider-display" not in json.dumps(api.call(hidden + "/mtrace"))
            failed = "/" + api.call(body={**create, "provider": add("denied")})["id"]
            api.wait(failed, "failed")
            row, = api.call(failed + "/mtrace")
            assert row["status"] == "failed" and row["error"] == "authentication"
            assert "sensitive" not in json.dumps(row)
        with setup(directory) as api:
            assert api.call(branch)["tool_mode"] == "basic"
            assert api.call(off)["tool_mode"] == "off"
            api.call(off, {"action": "send", "text": "still disabled"})
            api.wait(off, "done")
            assert not Calculator.requests[-1].get("tools")
        exe = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/x-app"
        output = subprocess.check_output([exe, "mtrace", directory / (branch[1:] + ".json")])
        assert len(output.splitlines()) == 2 and b"provider-display" not in output
    print("PASS: tool round trip, team, disabled mode, branches, model traces and display privacy")


if __name__ == "__main__":
    main()
