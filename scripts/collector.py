"""Optional integration with the official otelcol debug exporter (tested with 0.167.0)."""
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time

from budgets import Priced
from studio import Client
from studio_demo import ROOT, fixture


def exercise(env):
    binary = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug"
    with subprocess.Popen([binary / "x-studio", "--demo"], env=env,
                          stdout=subprocess.PIPE, text=True) as proc:
        try:
            api = Client(proc.stdout.readline().strip())
            session = "/" + api.call(body={"text": "private-task-marker"})["id"]
            api.wait(session, "done")
            models = api.call(session + "/mtrace")
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
                proc.wait(timeout=30)
        assert proc.returncode == 0

    # Demo deliberately reports no billing data. Use a separate local HTTP
    # fixture for non-streaming usage with overlapping token breakdowns.
    with fixture(Priced) as profile:
        endpoint = json.loads(profile.read_text())["model"]["endpoint"]
        profile.write_text(json.dumps({"model": {
            "provider": "deepseek", "model": "fixture", "endpoint": endpoint,
        }}))
        db = profile.parent / "example"
        subprocess.run([binary / "x-app", "run", profile, db, "private-task-marker"],
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, env=env,
                       check=True, timeout=30)
    return api.token, models


def main():
    env = {k: v for k, v in os.environ.items() if not k.startswith(("OTEL_", "X_KERNEL_"))}
    env.update(OTEL_TRACES_SAMPLER="always_on", NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
    with tempfile.TemporaryDirectory() as tmp:
        config = Path(tmp) / "collector.yaml"
        output = Path(tmp) / "signals"
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            address = "127.0.0.1:" + str(sock.getsockname()[1])
        source = (ROOT / "examples/otelcol.yaml").read_text()
        config.write_text(source.replace("127.0.0.1:4318", address))
        env["X_KERNEL_OTLP_ENDPOINT"] = "http://" + address
        cmd = [env.get("OTELCOL", "otelcol"), "--config=" + str(config)]
        with output.open("w") as log, subprocess.Popen(
            cmd, env=env, stdout=log, stderr=log
        ) as collector:
            try:
                for _ in range(100):
                    if collector.poll() is not None:
                        raise RuntimeError("Collector failed to start: " + output.read_text()[-800:])
                    if "Everything is ready" in output.read_text():
                        break
                    time.sleep(0.1)
                else:
                    raise TimeoutError("Collector did not become ready")
                token, models = exercise(env)
            finally:
                collector.terminate()
                collector.wait(timeout=15)
        data = output.read_text()
    for group in ("Spans", "Metrics", "Logs"):
        assert f"Scope{group} SchemaURL: https://opentelemetry.io/schemas/semconv-genai-dev/0.1.0-dev" in data
    for field in ("invoke_workflow", "invoke_agent", "execute_tool workspace_read", "chat fixture",
                  "gen_ai.client.inference.operation.details", "gen_ai.client.inference.duration",
                  "gen_ai.client.inference.time_to_first_chunk", "gen_ai.invoke_agent.duration",
                  "gen_ai.client.inference.usage.input_tokens", "gen_ai.client.inference.usage.output_tokens",
                  "gen_ai.client.inference.usage.cache_read.input_tokens",
                  "gen_ai.client.inference.usage.reasoning.output_tokens"):
        assert field in data, field
    assert models and all(m["trace_id"] in data and m["span_id"] in data for m in models)
    assert all(s not in data for s in (token, "private-task-marker", "项目规划", "hidden reasoning"))
    print("PASS: official Collector received Studio and CLI traces, logs, timing and token metrics")


if __name__ == "__main__":
    main()
