"""Generate and enforce the same JSON Schema subset as the Rust tool registry."""

import inspect
import math
from typing import Literal, get_args, get_origin, get_type_hints

_PRIMITIVES = {str: "string", int: "integer", float: "number", bool: "boolean"}


def _schema(annotation):
    if annotation in _PRIMITIVES:
        return {"type": _PRIMITIVES[annotation]}
    args = get_args(annotation)
    if get_origin(annotation) is list and len(args) == 1:
        return {"type": "array", "items": _schema(args[0])}
    if get_origin(annotation) is Literal and args:
        kind = type(args[0])
        if kind in (str, int, bool) and all(type(x) is kind for x in args):
            return {"type": _PRIMITIVES[kind], "enum": list(args)}
    raise TypeError(f"unsupported parameter type {annotation!r}")


def _valid(value, schema):
    kind = schema["type"]
    if kind == "array":
        return type(value) is list and all(_valid(x, schema["items"]) for x in value)
    if kind == "number":
        return type(value) in (int, float) and math.isfinite(value)
    return _PRIMITIVES.get(type(value)) == kind and (
        "enum" not in schema or value in schema["enum"]
    )


def describe(function):
    """Reject unsupported signatures before launching the stdio transport."""
    if (
        inspect.iscoroutinefunction(function)
        or inspect.isasyncgenfunction(function)
        or inspect.isgeneratorfunction(function)
    ):
        raise TypeError("expected a synchronous tool")
    hints = get_type_hints(function)
    fields, required = {}, []
    for name, param in inspect.signature(function).parameters.items():
        if param.kind not in (param.POSITIONAL_OR_KEYWORD, param.KEYWORD_ONLY):
            raise TypeError(f"expected a named argument for {name}")
        if name not in hints:
            raise TypeError(f"missing annotation for {name}")
        fields[name] = schema = _schema(hints[name])
        if param.default is param.empty:
            required.append(name)
        elif schema["type"] == "array" or not _valid(param.default, schema):
            raise TypeError(f"expected an immutable typed default for {name}")
        else:
            schema["default"] = param.default
    return {
        "type": "object",
        "properties": fields,
        "required": required,
        "additionalProperties": False,
    }


def accepts(schema, arguments):
    fields = schema["properties"]
    return (
        isinstance(arguments, dict)
        and all(name in arguments for name in schema["required"])
        and all(name in fields and _valid(v, fields[name]) for name, v in arguments.items())
    )
