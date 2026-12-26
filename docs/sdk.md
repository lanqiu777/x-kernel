# 用 Python 扩展工具

仓库内的 `sdk/python/xkernel_sdk` 支持 MCP stdio 2025-06-18 的工具子集。需要 Python 3.10 或更高版本，仅使用标准库。先从仓库根目录运行进程级测试。

```sh
python3 sdk/python/check.py
```

测试通过独立进程的 stdin/stdout 验证初始化、工具清单、真实调用、输入检查、错误恢复、截断帧和退出回调。测试不需要模型密钥。

## 编写插件

将插件入口放在 xkernel_sdk 的同级目录。仓库已提供 [example.py](../sdk/python/example.py)。下面的示例展示注册、默认值与资源生命周期。

```python
from xkernel_sdk import Server, ToolError

server = Server("labels")
labels = {}


@server.on_start
def prepare():
    labels["ok"] = "已处理"


@server.tool(name="lookup")
def lookup_label(key: str, *, detailed: bool = False):
    """Read a predefined label."""
    if key not in labels:
        raise ToolError("unknown label")
    return {"label": labels[key]} if detailed else labels[key]


@server.on_stop
def cleanup():
    labels.clear()


if __name__ == "__main__":
    server.run()
```

- `@server.tool` 默认使用函数名和 docstring。也可以通过 `server.tool(fn, name="lookup")` 显式注册。重复名称或不支持的签名在注册时失败。
- 参数应为带注解的具名参数，支持 str、int、float、bool、同一基本类型的 Literal 字符串、整数或布尔值，以及嵌套 list[T]。可选参数使用匹配类型的不可变默认值。生成的 inputSchema 与运行时校验共享规则，额外参数、缺失必填字段和类型错误会被拒绝。
- 返回字符串时生成文本内容，返回可序列化字典时同时生成 structuredContent 和 JSON 文本。工具主动抛出的 ToolError 会公开消息，请只传入可展示的内容。其他执行异常只返回通用失败提示。
- run 只调用一次，工具和回调均为同步函数。启动回调按注册顺序运行，退出回调逆序运行。标准输出专用于协议帧，run 期间的普通 print 转发到 stderr。输入关闭或帧不完整时退出。每个帧含换行最多 1 MiB。
- 服务只处理 initialize、notifications/initialized、ping、tools/list、tools/call。每个连接串行执行，单页返回工具清单。没有运行中修改工具清单、资源、提示模板或异步取消接口。宿主强制终止插件时，退出回调可能来不及执行。

## 加载仓库示例

以下字段合并到现有应用配置，使用本机 Python 的绝对路径。相对脚本路径从应用工作目录解析。启动环境会清空环境变量，插件应随脚本一起部署。

```json
{
  "servers": [
    {
      "name": "stats",
      "executable": "/usr/bin/python3",
      "args": ["-B", "sdk/python/example.py"]
    }
  ],
  "allow": ["stats__summarize"]
}
```

工具以服务别名加双下划线作为前缀，完整名称限 64 个 ASCII 字母、数字、下划线或短横线。示例 `stats__summarize` 收到 `{"values":[3,7]}` 时返回 `{"value":7,"count":2}`。只为可信角色开放必要的工具。

SDK 不提供 shell 工具。Python 子进程继承操作系统授予的权限，宿主工具白名单仅限制模型可调用的工具。第三方插件应在独立受限环境内运行。
