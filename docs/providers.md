# 模型与扩展配置

## 选择模型

配置文件是可信应用代码的一部分。它决定凭据发往哪里、运行哪些子进程、哪些文本会进入系统指令。不要直接使用工作目录中来源不明的配置。

根模型由 `model` 指定，读取 `X_KERNEL_API_KEY`。可选的 `worker` 是相同结构的另一份模型配置，独立读取 `X_KERNEL_WORKER_KEY`。缺省时子任务共享根客户端。不同端点不会自动共享密钥。下例供已有本地兼容服务的开发者验证配置结构。

```json
{
  "model": {
    "protocol": "chat",
    "endpoint": "http://127.0.0.1:8080/v1/chat/completions",
    "model": "local",
    "tools": true,
    "streaming": true,
    "reasoning": ["none", "high"]
  },
  "options": {"stream": true, "max_tokens": 2048},
  "limits": {"parallel": 2, "depth": 1, "agents": 4, "steps": 12},
  "delegate": true,
  "max_calls": 4,
  "allow": []
}
```

Profile 声明端点具备的能力，options 描述本次请求。权限和声明分开处理。旧式兼容配置默认关闭可选能力。使用[供应商预设](model.md)时会继承预设值。请求不满足声明时返回错误，不自动降级。模型注册表 Models::select 可以按调用方给定的顺序选择兼容客户端。CLI 按主任务与子任务明确分配客户端。已经开始的工具调用序列不会切换模型。

## 协议矩阵

| protocol | 请求形态 | 工具回传 | 配置提示 |
| --- | --- | --- | --- |
| chat | messages | tool_call_id | developer 默认关闭。DeepSeek 兼容模式使用 system 并保留 reasoning_content |
| responses | input | function_call_output | continuation 默认关闭。开启后使用 previous_response_id，仅提交新增结果 |
| messages | system 与 content blocks | tool_result | 保留返回的签名块，使用 x-api-key |
| gemini | contents 与 parts | functionResponse | 保留 thoughtSignature，使用 x-goog-api-key |

- endpoint 填完整 URL。Gemini 可使用 `https://generativelanguage.googleapis.com/v1beta/models/{model}:{method}`。流式会选择 streamGenerateContent 和 alt=sse。
- `deepseek: true` 只适用于 chat 或 responses，禁止服务端续接。Chat 的 effort 为 none 时关闭 thinking，其他已允许档位启用 thinking。
- `reasoning` 是此模型已核实可用的 effort 值列表。Messages 适配 adaptive thinking，Gemini 适配 thinkingLevel。具体档位需要由部署者按模型选择。
- `web_search: true` 和 `options.search: true` 同时开启时才会在 Responses 请求声明托管搜索。它由供应商执行，不经过本地工具授权接口，可能另行计费。
- HTTP 客户端禁止重定向，只允许 HTTPS 和回环 HTTP。单响应上限 16 MiB。HTTP 超时 120 秒，仍受更短的步骤超时约束。
- 成功解析完整响应后才可以执行本地工具。标准流只公开文本和完成状态。Reply 还包含 usage 和用于续接的原生数据，不要直接记录或转交给其他模型。
- 已用本地协议样本覆盖文本和函数调用。尚未用线上凭据认证，不承诺所有版本、推理模式、多模态内容、结构化输出或托管工具均可用。

## MCP 与 Skills

```json
{
  "servers": [
    {"name":"fixture","executable":"/usr/bin/python3","args":["fixtures/echo.py"]}
  ],
  "allow":["fixture__echo"],
  "skill_root":"fixtures/skills",
  "skills":["summary"]
}
```

将这些字段合并到已有配置，并将 executable 换成本机可信的绝对路径。示例从仓库根目录启动。工具按服务名加双下划线命名。未列入 allow 的工具不可见且调用被拒绝。delegate 由单独的开关与深度限制控制。Skills 只读取配置指定的直接子目录中的 SKILL.md，每份至多 64 KiB。

支持 [MCP stdio 版本协商](mcp.md)，覆盖初始化和分页的工具、资源、提示目录。每个连接串行处理请求。取消或传输错误时放弃连接以隔离迟到的响应，重建插件才能重新连接。子进程清空环境变量，但仍有操作系统授予的文件和网络权限。请在独立受限环境内运行第三方服务。

工具输入支持 object、array、string、integer、number、boolean、null，以及 properties、required、items、enum 和布尔 additionalProperties。引用和组合等不支持的关键字会导致注册失败。Tool 实现仍需自行验证业务语义和访问范围。权限撤销只影响后续调用。

## 角色覆盖和离线检查

`x-app check profiles/team.json` 输出每个角色的协议、模型、工具与团队开关、流式选项和输出上限。它不会请求模型、启动 MCP 或读取技能与工作区内容。目录存在性、真实工具清单和文件权限在挂载时验证。角色内的 `options` 整体替代全局选项，省略该对象则沿用全局值。显式配置 `roles.worker` 可限制默认工作角色的权限。

## 按需技能

顶层 `skills` 仍可预加载正文。顶层 `available_skills` 只把元数据放入提示，再通过 `load_skill` 请求正文或引用。具名角色只使用角色 `skills` 中列出的按需技能，必须是顶层 `available_skills` 的子集。未配置的默认工作角色继承全局设置。

每个子目录中放置 SKILL.md，可以直接使用纯文本，或添加如下元数据。目录名必须与 name 相同。发现阶段读取文件并解析元数据，按需使用时重新读取正文。每个引用文件也受 64 KiB 限制。

```markdown
---
name: report
description: Format a release summary
requires: [summary]
references: [references/example.md]
---
Keep the release summary short.
```

将 summary 和 report 同时加入授权列表。依赖会先排序，缺少授权或遇到依赖环时安装失败。加载正文使用 `{"name":"report"}`，加载声明过的引用使用 `{"name":"report","reference":"references/example.md"}`。技能不会执行脚本。目录内容和引用均应由可信维护者管理。
