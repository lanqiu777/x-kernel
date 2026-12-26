"""An offline plugin. Run with python3 -B sdk/python/example.py."""

from typing import Literal

from xkernel_sdk import Server, ToolError

server = Server("statistics")


@server.tool
def summarize(values: list[int], operation: Literal["min", "max"] = "max") -> dict:
    """Compute the minimum or maximum of a non-empty integer list."""
    if not values:
        raise ToolError("values cannot be empty")
    select = min if operation == "min" else max
    return {"value": select(values), "count": len(values)}


if __name__ == "__main__":
    server.run()
