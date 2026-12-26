"""Small, synchronous MCP stdio SDK for trusted x-kernel tool plugins."""

from .server import Server, ToolError

__all__ = ["Server", "ToolError"]
