# 模型适配、协商与回放

[应用配置](providers.md) 给出了最小配置和权限边界。这里说明 x-model 怎样处理同一协议下不同部署的差异。运行 `cargo test --locked -p x-model` 可以离线检查四套协议的请求和响应样本、回放及 HTTP 重试边界。

## 配置一个部署

```json
{
  "model": {
    "provider": "deepseek",
    "endpoint": "https://api.deepseek.com/chat/completions",
    "model": "deepseek-v4-flash",
    "reasoning": ["none", "high"],
    "compat": {"output_limit": 4096}
  },
  "options": {"stream": true, "effort": "high", "max_tokens": 2048}
}
```

`provider` 选择预设，`protocol` 选择报文格式。内置预设默认开放 tools 与 streaming，可以用显式 false 关闭。旧配置省略 provider 时仍按显式声明决定能力，支持原有 deepseek 布尔值。每次部署应按实际模型核实可用档位与限额。

| provider | 默认 protocol | 约束 |
| --- | --- | --- |
| openai | responses | 也可选 chat。托管搜索与服务端续接仅适用于 Responses |
| deepseek | chat | system 指令、max_tokens、原生推理块回传。兼容网关可选 responses，禁止服务端续接 |
| anthropic | messages | 可配置 adaptive thinking 和 effort |
| google | gemini | 可配置 thinkingLevel。请求 URL 支持 {model} 和 {method} |
| compatible | 需显式指定 | 默认关闭可选能力 |

`Profile::patched(ProfilePatch)` 从基础配置复制一个部署，按字段覆盖，未传字段保留，嵌套 compat 同理。切换供应商请另建 Profile。用 `Profile::negotiate` 在联网前检查协议、历史来源、工具组合、推理档位、单次输出预算与重试。显式要求但不兼容的能力返回错误。模型注册表按调用方指定的顺序选取兼容客户端。网络请求失败不会触发跨模型回退。

| compat 字段 | 用途 |
| --- | --- |
| legacy_tokens | Chat 使用 max_tokens |
| output_limit | 限制单次 max_tokens，未指定请求预算时使用 4096 |
| disable_reasoning_tools | 拒绝显式开启推理的同时携带工具或托管搜索 |
| json_schema | 允许 options.output。DeepSeek 模式暂不支持 |

## 结构化输出

为已支持的部署开启 `compat.json_schema`，将以下对象作为 `options.output`。

```json
{
  "name": "decision",
  "schema": {
    "type": "object",
    "properties": {"keep": {"type": "boolean"}},
    "required": ["keep"],
    "additionalProperties": false
  }
}
```

Chat 使用 response_format，Responses 使用 text.format，Messages 使用 output_config.format，Gemini 使用 generationConfig.responseJsonSchema。SDK 要求根类型为 object。各部署支持的 JSON Schema 子集不同。HTTP 客户端仅检查最终文本能否解析为 JSON 对象，调用方仍需校验具体字段和业务约束。流式文本属于预览，只有完整解析成功才发送 Complete。工具结果只从成功返回的 Reply 中取。

## 会话持久化

1. 将每个工具轮的 Reply 与按原顺序排列的结果交给 `Turn::new`，本轮请求通过 `Request.turns` 发送。
2. 收到最终文本后，用 `Exchange::new(prompt, turns, reply)` 封装本次交互。如果需在子任务返回前暂停，用 `Exchange::tools(prompt, turns)` 保存已有工具结果。别把同一轮同时放在 history 和 turns。
3. 下轮将已完成的交互按时间顺序放进 `Request.history`。裁剪时按整个 Exchange 删除，保留工具与结果的配对关系。使用 Responses continuation 时，服务端仍可能持有更早的上下文。
4. 客户端会绑定协议、端点和模型，恢复时逐条核对。自定义驱动须在首次接收可信响应时调用 `Profile::bind`。禁止为未验证的数据补签来源。来源检查防止误用，不能检测恶意篡改。

Exchange 的序列化值包含用户输入、工具结果、原生推理块和签名。请存入访问受控的持久层，禁止直接打印。Debug 隐藏了 Reply、Turn 与 Exchange 的内容。密钥由客户端独立传入，URL 禁止用户信息和任意查询参数，仅允许 api-version。避免在 URL 路径里嵌入密钥。

`Reply::tokens()` 统一读取 input、output、cached_input、reasoning、total。供应商没给出的字段保留 None。缓存与推理统计可能已经计入总量，不做二次求和。原始计数保留在 usage。

## 失败边界

默认不重试。options.retries 为 1 至 3 时，仅在收到 HTTP 429 或 503、尚未消费响应体时重发同一请求。接受 0 至 10 秒的整数 Retry-After，超界或其他格式直接失败。没有该头时按 250、500、1000 毫秒退避。托管搜索禁止重试。断连、超时、截断 SSE、解析错误、其他 HTTP 状态均直接失败。每次请求独立超时 120 秒，上层仍应设置整个步骤的截止时间。

本地样本没有覆盖所有在线模型版本、鉴权方式、结构化约束及供应商托管工具。新增模型应先以目标部署的真实报文核对预设和差异。
