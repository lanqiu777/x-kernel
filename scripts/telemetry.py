"""Check the actual Studio daemon's GenAI spans against a local OTLP/HTTP receiver."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import subprocess
import threading

from studio import Client
from studio_demo import ROOT


class Collector(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        assert self.headers.get_content_type() == "application/json"
        assert "Authorization" not in self.headers
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.packets.append((self.path, data))
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b"{}")


def records(packets, signal, field):
    for path, payload in packets:
        if path != "/v1/" + signal:
            continue
        group = "Spans" if signal == "traces" else signal.capitalize()
        for resource in payload["resource" + group]:
            assert "x-studio" in json.dumps(resource["resource"])
            for scope in resource["scope" + group]:
                assert scope["schemaUrl"] == "https://opentelemetry.io/schemas/semconv-genai-dev/0.1.0-dev"
                assert scope["scope"]["name"] == "x-kernel"
                yield from scope[field]


def verify(packets, stderr, token, models, schedule):
    # Metadata must suffice to join exports without copying untrusted content.
    public = json.dumps(packets, ensure_ascii=False) + stderr
    for secret in (token, "private-task-marker", "private-key-marker", "预发布环境", "reasoning_content"):
        assert secret not in public, "sensitive content in telemetry"
    spans = list(records(packets, "traces", "spans"))
    logs = list(records(packets, "logs", "logRecords"))
    metrics = {m["name"]: m for m in records(packets, "metrics", "metrics")}
    for name in ("client.inference.duration", "execute_tool.duration", "invoke_agent.duration",
                 "client.inference.time_to_first_chunk", "client.inference.time_per_output_chunk"):
        metric = metrics["gen_ai." + name]
        assert metric["unit"] == "s" and metric["histogram"]["dataPoints"]
    for metric in metrics.values():
        for point in metric.get("histogram", metric.get("sum", {}))["dataPoints"]:
            assert all(a["key"] not in ("gen_ai.tool.call.id", "gen_ai.response.id",
                                        "x_kernel.agent.id", "x_kernel.turn") for a in point["attributes"])
    local = [json.loads(line) for line in stderr.splitlines() if line.startswith("{")]
    assert "session.started" in {event["event"] for event in local}
    def attrs(item):
        return {a["key"]: next(iter(a["value"].values())) for a in item["attributes"]}

    root, = [s for s in spans if s["name"] == "invoke_workflow"]
    assert not root["parentSpanId"]
    for span in spans:
        operation = span["name"].split()[0]
        fields = attrs(span)
        assert fields["gen_ai.operation.name"] == operation
        assert span["kind"] == (3 if operation == "chat" else 1)
        if operation == "chat":
            assert span["name"] == "chat " + fields["gen_ai.request.model"]
            assert fields["gen_ai.provider.name"] and fields["gen_ai.request.stream"] is True
            assert fields["gen_ai.response.time_to_first_chunk"] >= 0
        elif operation == "execute_tool":
            assert span["name"] == "execute_tool " + fields["gen_ai.tool.name"]
            assert fields["gen_ai.tool.call.id"] and fields["gen_ai.tool.type"] == "function"
    details = [l for l in logs if l.get("eventName") == "gen_ai.client.inference.operation.details"]
    assert all(l["severityNumber"] == 5 and attrs(l)["gen_ai.operation.name"] == "chat" for l in details)
    assert sorted(l["spanId"] for l in details) == sorted(m["span_id"] for m in models)
    calls = [s for s in spans if s["name"].startswith(("chat ", "execute_tool "))]
    assert any(s["name"].startswith("chat ") for s in calls)
    assert len([s for s in calls if s["name"] == "execute_tool workspace_read"]) == 2
    assert {(m["trace_id"], m["span_id"]) for m in models} == {
        (s["traceId"], s["spanId"]) for s in calls if s["name"].startswith("chat ")
    }
    assert {"x_kernel.scheduler.decisions", "x_kernel.scheduler.inbox"} <= metrics.keys()
    steps = {s["spanId"]: s for s in spans if s["name"] == "invoke_agent"}
    launches = [row for row in schedule if row["kind"] == "dispatch"]
    assert len(steps) == len(launches) == 4
    assert all(s["parentSpanId"] == root["spanId"] for s in steps.values())
    for row in launches:
        step = steps[row["span_id"]]
        assert {link["spanId"] for link in step.get("links", [])} == {c["span_id"] for c in row["causes"]}
    assert {c["agent"] for c in launches[-1]["causes"]} == {1,2,3}
    assert all(s["targets"] == [2,3] for s in schedule if s["kind"] == "delegate")
    remote_ids = {(l.get("traceId"), l.get("spanId")) for l in logs}
    local_ids = {(l.get("trace_id"), l.get("span_id")) for l in local}
    for call in calls:
        assert call["traceId"] == root["traceId"] and call["parentSpanId"] in steps
        assert (call["traceId"], call["spanId"]) in remote_ids & local_ids


def main():
    env = {k: v for k, v in os.environ.items() if not k.startswith(("OTEL_", "X_KERNEL_"))}
    exe = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/x-studio"
    with ThreadingHTTPServer(("127.0.0.1", 0), Collector) as server:
        server.packets = []
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        env.update(X_KERNEL_LOG="info", X_KERNEL_API_KEY="private-key-marker",
                   X_KERNEL_OTLP_ENDPOINT=f"http://127.0.0.1:{server.server_port}",
                   NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        try:
            with subprocess.Popen([exe, "--demo"], env=env, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, text=True) as proc:
                try:
                    api = Client(proc.stdout.readline().strip())
                    session = api.call(body={"text": "private-task-marker"})["id"]
                    api.wait("/" + session, "done")
                    schedule = api.call("/" + session + "/schedule")
                    models = api.call("/" + session + "/mtrace")
                finally:
                    if proc.poll() is None:
                        proc.send_signal(signal.SIGINT)
                    try:
                        _, stderr = proc.communicate(timeout=30)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        raise
                assert proc.returncode == 0
            verify(server.packets, stderr, api.token, models, schedule)
        finally:
            server.shutdown()
            thread.join()
    print("PASS: linked Studio trace, OTLP logs, metrics, application log facade and redaction")


if __name__ == "__main__":
    main()
