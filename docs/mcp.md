# MCP stdio 插件

应用只启动 `servers` 中显式配置的进程。请先核对可执行文件、参数和服务来源，再加载配置。程序使用绝对路径直接启动子进程，清空继承的环境变量，子进程仍有当前用户的文件和网络权限。配置本身就是启动授权，即使 `allow` 为空也会协商和读取目录。

下面是应用配置片段。把路径换成自己信任的 MCP 服务。只放行需要的功能。

```json
{
  "servers": [
    {"name": "docs", "executable": "/opt/docs/bin/server", "args": ["--stdio"]}
  ],
  "allow": ["docs__search", "docs__mcp_read_resource", "docs__mcp_prompt_summary"]
}
```

| 服务器声明 | 目录与调用 | 本地名称示例 | 输入示例 |
| --- | --- | --- | --- |
| tools | `tools/list`、`tools/call` | `docs__search` | `{"query":"cache"}` |
| resources | `resources/list`、`resources/read` | `docs__mcp_read_resource` | `{"uri":"docs://guide"}` |
| prompts | `prompts/list`、`prompts/get` | `docs__mcp_prompt_summary` | `{"language":"zh"}` |

## 权限和目录

- `Registry::list` 和 `Registry::invoke` 都按当前允许名单过滤。宿主随时可通过 `Registry::permit` 替换该名单。撤销后续调用权限不会中断已开始的请求。
- 放行资源读取会向模型展示该服务器目录里的所有 URI，并允许读取其中任意一项。输入必须精确匹配启动时的 URI 枚举，响应中的每项也必须匹配请求 URI。更细的限制可以通过 `Registry::guards` 按输入拒绝。
- 每个提示模板独立授权。只接受声明的字符串参数，检查必填项。返回的消息属于工具数据，宿主不会把它提升为系统指令。远程描述和返回内容仍需按不可信输入处理。
- 服务器名称使用 ASCII 字母、数字、下划线和连字符。为避免混淆，不允许双下划线或末尾下划线。远程工具名保留 `mcp_read_resource` 和 `mcp_prompt_` 前缀对应的命名空间。拼接后的工具名需满足 Registry 的字符限制和 64 字节上限。
- 每类目录最多 32 页。重复游标、重复名称、非法参数结构或不受支持的工具输入 Schema 会使装配失败。目录是装配时的快照，变化后请重新装配。原地替换同名工具时，旧注册仍会占用名称，可使用全新 `Generation` 同时替换服务和注册表。

## 传输范围

[实现](../crates/tools/src/rpc.rs) 提议协议版本 `2025-11-25`，也接受服务端协商到 `2025-06-18`、`2025-03-26`、`2024-11-05`。仅使用上表列出的能力子集，支持只提供资源或提示的服务。可用 `Server::protocol_version` 和 `Server::supports` 查询会话。协议参考 [生命周期](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)。

单个进程串行处理请求，每帧最大 1 MiB。握手上限 10 秒，每次 RPC 上限 30 秒，宿主可为工具调用设更短的等待时间。等待响应时处理对端 ping，其他反向请求返回方法不存在。正常 RPC 错误保留连接，帧损坏、响应 ID 错误、传输超时或正在收发时取消会关闭连接，避免迟到的响应被下一次调用接收。关闭时先结束标准输入，等待两秒后终止仍未退出的子进程。

当前没有 HTTP 传输、批处理、目录变更订阅、资源模板展开或独立的空闲期监听循环。[离线测试](../crates/tools/tests/mcp.rs) 使用 PATH 中的 Python 3 启动本地 fixture，无需 API Key。

```sh
cargo test --locked -p x-tools --test mcp
```
