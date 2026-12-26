"""MCP tools subset. A server handles one client and processes one frame at a time."""

import inspect
import json
import re
import sys
from contextlib import ExitStack, redirect_stdout

from .schema import accepts, describe

VERSION = "2025-06-18"
MAX_FRAME = 1024 * 1024


class ToolError(Exception):
    """A deliberately public explanation of a tool failure."""


class _RpcError(Exception):
    def __init__(self, code, message):
        self.detail = {"code": code, "message": message}


def _encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":"))


def _finite_number(text):
    value = float(text)
    if not -float("inf") < value < float("inf"):
        raise ValueError("non-finite JSON number")
    return value


def _unique_keys(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON key")
    return obj


def _result(text, failure=False):
    return {"content": [{"type": "text", "text": text}], "isError": failure}


def _error(identifier, code, message):
    return {"jsonrpc": "2.0", "id": identifier, "error": {"code": code, "message": message}}


class Server:
    """Register tools and lifecycle callbacks before calling run() once."""

    def __init__(self, name: str, version: str = "1"):
        self.info = {"name": name, "version": version}
        self._tools = {}
        self._start = []
        self._stop = []
        self._state = "new"

    def _configurable(self):
        if self._state != "new":
            raise RuntimeError("server configuration is frozen")

    def tool(self, function=None, *, name=None, description=None):
        def register(fn):
            self._configurable()
            key = fn.__name__ if name is None else name
            if not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", key) or key in self._tools:
                raise ValueError("invalid or duplicate tool name")
            spec = {
                "name": key,
                "description": description or inspect.getdoc(fn) or "",
                "inputSchema": describe(fn),
            }
            self._tools[key] = (spec, fn)
            return fn

        return register if function is None else register(function)

    def on_start(self, callback):
        self._configurable()
        self._start.append(callback)
        return callback

    def on_stop(self, callback):
        self._configurable()
        self._stop.append(callback)
        return callback

    def _call(self, params):
        name = params.get("name")
        if not isinstance(name, str) or name not in self._tools:
            raise _RpcError(-32602, "unknown tool")
        spec, function = self._tools[name]
        args = params.get("arguments", {})
        if not accepts(spec["inputSchema"], args):
            raise _RpcError(-32602, "invalid tool arguments")
        try:
            output = function(**args)
            result = _result(output if isinstance(output, str) else _encode(output))
            if isinstance(output, dict):
                result["structuredContent"] = output
            return result
        except ToolError as error:
            return _result(str(error), True)
        except Exception:
            return _result("tool failed", True)

    def _request(self, method, params):
        if method == "ping":
            return {}
        if method == "initialize" and self._state == "waiting":
            if not isinstance(params.get("protocolVersion"), str):
                raise _RpcError(-32602, "missing protocolVersion")
            self._state = "initializing"
            return {
                "protocolVersion": VERSION,
                "serverInfo": self.info,
                "capabilities": {"tools": {"listChanged": False}},
            }
        if self._state != "ready":
            raise _RpcError(-32600, "server not initialized")
        if method == "tools/list":
            if "cursor" in params:
                raise _RpcError(-32602, "unknown cursor")
            return {"tools": [spec for spec, _ in self._tools.values()]}
        if method == "tools/call":
            return self._call(params)
        raise _RpcError(-32601, "method not found")

    def _handle(self, frame):
        try:
            data = json.loads(
                frame.decode("utf-8"),
                parse_constant=_finite_number,
                parse_float=_finite_number,
                object_pairs_hook=_unique_keys,
            )
        except (ValueError, RecursionError):
            return _error(None, -32700, "parse error")
        if (
            not isinstance(data, dict)
            or data.get("jsonrpc") != "2.0"
            or not isinstance(data.get("method"), str)
        ):
            return _error(None, -32600, "invalid request")
        method, params = data["method"], data.get("params", {})
        if "id" not in data:
            # Notifications never invoke tools and never produce a response.
            if (
                method == "notifications/initialized"
                and self._state == "initializing"
                and isinstance(params, dict)
            ):
                self._state = "ready"
            return None
        identifier = data["id"]
        if type(identifier) not in (int, str):
            return _error(None, -32600, "invalid request id")
        if isinstance(identifier, str):
            try:
                identifier.encode()
            except UnicodeError:
                return _error(None, -32600, "invalid request id")
        if not isinstance(params, dict):
            return _error(identifier, -32602, "invalid params")
        try:
            result = self._request(method, params)
            return {"jsonrpc": "2.0", "id": identifier, "result": result}
        except _RpcError as error:
            return {"jsonrpc": "2.0", "id": identifier, "error": error.detail}
        except Exception:
            return _error(identifier, -32603, "internal error")

    def run(self):
        self._configurable()
        self._state = "waiting"
        reader, writer = sys.stdin.buffer, sys.stdout.buffer
        with redirect_stdout(sys.stderr), ExitStack() as stack:
            for callback in self._stop:
                stack.callback(callback)
            for callback in self._start:
                callback()
            while frame := reader.readline(MAX_FRAME):
                if not frame.endswith(b"\n"):
                    break
                response = self._handle(frame)
                if response is None:
                    continue
                try:
                    payload = _encode(response).encode()
                    if len(payload) >= MAX_FRAME:
                        raise ValueError("response too large")
                except (ValueError, RecursionError):
                    payload = _encode(_error(response["id"], -32603, "invalid response")).encode()
                    if len(payload) >= MAX_FRAME:
                        break
                writer.write(payload + b"\n")
                writer.flush()
