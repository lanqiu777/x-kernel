# 会话持久化与故障恢复

[首页](Home.md) · [会话 API](Sessions.md) · [团队调度](Runtime.md) · [会话台](Studio.md)

假设工具已经完成一次写入，进程恰好在保存回复前退出。调度器仍然认为这一步待执行，外部世界却可能已经发生变化。只保存聊天记录或一份运行快照，都无法判断能否安全重试。这里把**调度进度**和**外部调用结算**分开记录。

## 先分清三份文件

以 CLI 的 `.runs/demo.json` 为例。Studio 也使用相同的后缀规则。

| 文件 | 负责的内容 | 排障时的用法 |
| --- | --- | --- |
| `demo.json.sqlite` | 权威状态、原生模型交换、调用记录与事件 | 先停止写入，连同相关文件一起备份。包含私有内容 |
| `demo.json` | 最近一次成功导出的调度快照 | 方便检查队列和成员。恢复时从数据库重建，手改这里不能修复数据库 |
| `demo.json.lock` | [Lease::acquire](../../crates/app/src/execution.rs) 打开的写锁文件 | 文件存在不代表仍被占用。不要在运行时删除锁文件 |

[Durable::persist](../../crates/app/src/journal.rs) 先在 SQLite 事务里写入快照和检查点事件，再导出 JSON。导出失败时数据库可能已经前进。恢复先读数据库，如果只有旧版 JSON，加载器会检查格式。现代快照缺失配套数据库时会拒绝推测外部调用结果。

## 两个提交边界

1. [Team::drive](../../crates/agent/src/scheduler.rs) 保存派发预留。记录已计费的步骤和本轮可见的邮箱长度 `in_flight[id]`。恢复同一派发时仅取原先的前缀，不重复扣步数，也不会把后来追加的消息提前塞给旧请求。
2. [Journal::model_once 和 tool_once](../../crates/app/src/journal/replay.rs) 以 Agent、回合和调用位置定位一次工作，再校验请求身份。先用 `claim_with` 留下记录，释放数据库锁后等待外部调用，最后用 `finish` 写入结果。检查已有记录时走下图的分支。

```mermaid
flowchart TD
    A["恢复已预留的步骤"] --> B{"调用记录存在吗"}
    B -->|不存在| C["登记后发起调用"]
    C --> D["保存返回值"]
    B -->|存在| E{"请求身份一致吗"}
    E -->|否| F["停止并报告冲突"]
    E -->|是| G{"结果已保存吗"}
    G -->|否| H["停止并提示核对外部结果"]
    G -->|是| I["复用返回值"]
    D --> J["提交调度动作"]
    I --> J
```

如果进程刚登记就崩溃，请求甚至可能还没发出。系统仍按结果未知处理。这是为避免重复执行付出的可用性代价。第三方系统的幂等键、账单和实际执行记录仍很重要。当前没有自动对账写回接口。

## 一条回答为何有三种读法

| 读取方法 | 消费方 | 保留范围 |
| --- | --- | --- |
| `Journal::render_context` | 模型驱动 | 按实例取同源的原生交换，受历史字节预算约束。可选择添加旧交换的文本摘录 |
| `Journal::conversation` | 用户界面 | 主任务、发给根的用户消息与确认完成的根回答。忽略工具记录、内部消息和供应商私有字段 |
| `Journal::trace` | 运行诊断 | 序号、实例、回合、事件名、时间。无需把原始请求交给日志系统 |

举例来说，根 Agent 刚生成回答 A，调度器却发现还有新消息，于是继续执行，最终确认回答 B。把全部模型响应拼在一起会错误展示 A。应用只读取根的完成状态。当用户追问 C，`save_follow_up` 在一个事务中保存 B 和当时的消息边界，同时把 C 写进邮箱。这样即使在下一次派发前退出，界面仍能恢复正确的对话顺序。

显示层过滤的是数据来源。模型主动写进最终回答的内容仍对用户可见，私有数据库也未加密。

## 追踪一轮模型请求

`x-app mtrace CHECKPOINT` 逐行输出 JSON。相比 `trace` 中的调度和结算事件，`mtrace` 每行对应驱动的一次模型生成。传输层的内部重试合并在本次耗时中。开销、协议、实际工具名称与请求选项都按调用保存，未报告的 token 保留为 null。首 token 延迟只统计流式正文首次出现的时间。没有正文的工具轮可能没有这个值。

Studio 的 `GET /api/sessions/{id}/mtrace` 需要本机访问令牌。接口同时返回显式开启的根成员推理摘要。CLI 和遥测导出不带摘要。搜索 Trace ID 可将同一次执行的并行请求归组，Span ID 对应单次调用。按成员、回合和轮次可对照工具时间线。

[模型调用](../../crates/app/src/driver/dispatch.rs)在[外部操作去重](../../crates/app/src/journal/replay.rs)的保护范围内执行，读取已完成的收据不会增加调用数。[明细表](../../crates/app/src/journal/models.rs)独立于私有回放内容。旧会话没有记录时返回空数组，分支只复制所选回答之前及该回答对应的记录。中断不推测结束时间。记录仅用于诊断，恢复以私有收据为准。

## 会话预算和模型费用

团队并行时，根成员和每个子任务都会独立请求模型。要给整个会话设置预算，在可信配置文件的顶层增加 `policy`。下面使用虚构单价，假设模型配置为 `provider=compatible`、`model=local`。运行 `x-app check PROFILE` 检查价格和限制能否匹配，然后用 `x-studio PROFILE` 启动。

```json
{
  "policy": {
    "session_token_limit": 50000,
    "session_cost_limit_microusd": 100000,
    "reserve_tokens": 4000,
    "history_bytes": 65536,
    "summary_bytes": 2048,
    "rates": [
      {
        "provider": "compatible",
        "model": "local",
        "input": 1000000,
        "cached_input": 500000,
        "output": 3000000
      }
    ]
  }
}
```

单价单位为每百万 token 的微美元，1 美元等于 1,000,000 微美元。示例费用上限是 0.10 美元，未命中缓存的输入每百万 token 为 1 美元。单次请求若包含 7 个输入 token，其中 3 个命中缓存，另有 3 个输出 token，则估算费用为 4 × 1 + 3 × 0.5 + 3 × 3 = 14.5 微美元。每次调用只向上取整一次，入账 15 微美元。

- **只做估算**时，仅设置 `rates`。按供应商和模型名精确匹配，未指定缓存价时按普通输入计价。推理计数与输出重叠时不重复加价。估算依赖服务报告的输入、输出及缓存口径，不覆盖工具收费、额外计费项目或阶梯价。请用服务账单核对。
- **约束会话**时，配置 token 上限、费用上限或两者，同时指定正数 `reserve_tokens` 并关闭模型重试。费用上限要求所有部署都能匹配单价。每次新请求按预留 token 数和当前模型的最高单价检查余额。示例会为每个并发请求预留 4,000 token 和 12,000 微美元。
- **并发与恢复**由[私有计量记录](../../crates/app/src/budget.rs)处理。预留和调用登记使用同一 SQLite 事务。回复落盘时按报告值结算，重放同一收据不会重新计费。追问沿用累计值，分支只继承所选回答的历史前缀。未结算的请求保留预留值。遇到旧会话缺少计量记录或服务未提供所需用量时，受相应限额约束的后续请求会被拒绝。
- **控制超支风险**时，请同时配置模型的输出上限，按实际上下文长度设置足够的预留值。预留是本地准入检查，已经发出的请求仍可能超出预留，无法强制供应商停止计费。原有 `token_limit` 单独限制每个成员。

打开 Studio 的「模型请求」查看全会话的已报告用量、估算费用和上限。筛选成员只影响下方统计。面板不含在途预留，不能用显示的估算值推算可用余额。CLI 可从 `x-app mtrace CHECKPOINT` 读取单次请求的 `cost_microusd`，计费依据不足时为空。

## 历史压缩

默认 `summary_bytes=0`，超出预算的旧交换不随请求发送。开启时，设置为 128 至 65,536 字节且不超过 `history_bytes`，并关闭服务端续接。当前请求内容优先。驱动保留最近的完整交换，工具调用和结果始终成对出现。剩余空间内最多为 16 条较早的交换加入 UTF-8 文本摘录，内容包括用户输入、回答片段与工具轮数。摘录通过用户消息字段 `history_excerpts` 发送，不复制原生推理、工具参数或工具输出，不额外请求模型，也不会递归写回以后的提示词。

[历史选择](../../crates/app/src/journal/replay/context.rs)使用本地 JSON 字节预算。摘录可能省去条件和细节，关键约束应保留在当前任务与角色指令中。原始数据库仍有完整交换。每轮请求的 `context.retained` 表示完整保留数，`omitted` 包含未完整回放的所有交换，`compressed` 是其中有摘录的数量，`summary_bytes` 为摘录实际占用的字节。可执行 `python3 scripts/budgets.py` 离线核对计费、追问拦截和中文摘录。

## 从本机日志到 OpenTelemetry

追查一次模型请求时，先核对本地 Journal 的调用是否已经结算，再看导出的耗时和错误。导出的跟踪会受采样、批队列和网络影响，不能单独据此判断某个工具是否执行过。

默认不联网导出。只需要本地应用事件时，在前台运行 `X_KERNEL_LOG=info ./x-studio --demo`。结构化事件以 JSON 行写入标准错误流，终端还会显示普通启动提示。后台模式没有持久化的标准错误日志。

采用 [OpenTelemetry GenAI v0.1.0](https://github.com/open-telemetry/semantic-conventions-genai/tree/v0.1.0) 开发版语义约定。三种信号的 instrumentation scope 均为 `x-kernel`，schema URL 为 `https://opentelemetry.io/schemas/semconv-genai-dev/0.1.0-dev`。升级时请按版本核对仪表盘，语义约定仍可能变化。

已有 OTLP/HTTP JSON 接收端时，直接运行下面的 Studio 命令。想在本机查看数据，可以先在另一个终端启动已安装的 Collector，运行 `otelcol --config=examples/otelcol.yaml`。[演示配置](../../examples/otelcol.yaml)仅监听回环地址，详细打印收到的三种信号。请勿让其他应用把敏感数据也发到这个演示端口。

```sh
X_KERNEL_LOG=info \
X_KERNEL_OTLP_ENDPOINT=http://127.0.0.1:4318 \
cargo run --locked -p x-studio -- --demo
```

发送一条演示任务，待主 Agent 和两个成员完成后正常退出。在 Collector 中按 `service.name=x-studio` 筛选，使用本地模型事件中的 `trace_id` 和 `span_id` 对照跟踪记录。命令行应用使用 `x-app`。同一长期会话的不同执行可以拥有不同的跟踪 ID。

| 信号 | 在接收端检查什么 |
| --- | --- |
| Trace | 一次执行对应一个 INTERNAL `invoke_workflow`。每次派发是一个 INTERNAL `invoke_agent`。它的子级包括 CLIENT `chat 模型名` 或 `generate_content 模型名`，以及 INTERNAL `execute_tool 工具名`。跨成员和跨执行的直接前因使用 Span Links |
| Logs | 在模型 Span 上查找 DEBUG `gen_ai.client.inference.operation.details`。失败时查看同一 Span 的 WARN 异常事件和 `exception.type`。应用事件另有 `model.completed`、`tool.failed` 和 `operation.cancelled` 等 |
| Metrics | `gen_ai.invoke_agent.duration` 按 `gen_ai.operation.name` 区分工作流和单步，不能把两层耗时相加。每步直接调用次数见 `gen_ai.invoke_agent.inference_calls` 和 `gen_ai.invoke_agent.tool_calls`。队列和决策另见 `x_kernel.scheduler.inbox` 与 `x_kernel.scheduler.decisions` |

### 迁移已有仪表盘

| 旧查询 | 新查询 |
| --- | --- |
| `gen_ai.client.operation.duration` | 模型推理使用 `gen_ai.client.inference.duration`，单位秒 |
| `x_kernel.tool.duration` | `gen_ai.execute_tool.duration`，单位秒 |
| `gen_ai.client.token.usage` | 累计量使用 `gen_ai.client.inference.usage.input_tokens` 和 `gen_ai.client.inference.usage.output_tokens` 两个计数器。单次分布使用 `gen_ai.client.inference.operation.input_tokens` 和 `gen_ai.client.inference.operation.output_tokens` 两个直方图 |
| `gen_ai.agent.id` | 会话内的成员序号使用 `x_kernel.agent.id`。结合 `x_kernel.turn`、`x_kernel.round` 和跟踪 ID 定位调用。成员没有稳定的全局名称时省略标准名称 |

流式的 `gen_ai.client.inference.time_to_first_chunk` 记录首次有效输出，可能来自正文、推理或工具调用。`gen_ai.client.inference.time_per_output_chunk` 逐次记录之后的块间隔。两者均为秒。Studio 的 `first_token_ms` 只计正文，可能为空。缺少供应商用量时不会补零。模态无法可靠判断时标记为 `unknown`。缓存读写、推理用量属于输入或输出的子集，算总量时不重复累加。费用估算写在 Span 的 `x_kernel.cost_microusd` 属性中。

上述观测面向会话执行。驱动内一次模型生成含其传输重试，复用已结算结果不会再次记录推理或工具调用。模型设置页的连接测试和能力探测独立于会话，不计入此处的用量和费用。

[执行上下文](../../crates/telemetry/src/spans.rs) 显式传递父级上下文，避免不同异步任务共享线程时串线。调用位置和跟踪 ID 不用作指标标签。[日志门面](../../crates/telemetry/src/logs.rs) 仅接收 `x_kernel` 目标的固定事件名。模型名、工具名、供应商、通过格式检查的响应及工具调用 ID、用量和时序可被导出，请勿在名称中填写私密数据。该通道不收集提示词、模型正文、推理文本、工具参数、工具结果或原始异常。

[导出器](../../crates/telemetry/src/export.rs) 在基础 URL 后追加 `/v1/traces`、`/v1/logs` 和 `/v1/metrics`。回环地址可用 HTTP，其他地址要求 HTTPS。地址不能带账号、查询参数或片段。不跟随重定向，不继承模型凭据或其他 OTLP 目的地的认证头。需要鉴权、转发或重试时，建议由本机 Collector 负责。SDK 使用后台批处理和周期指标读取，退出时尝试刷新，进程被强制终止时可能丢失末批记录。

运行 `cargo test --locked -p x-telemetry` 可在回环网络验证三个信号的关联、密钥隔离和中断记录。测试不需要安装 Collector 或使用模型密钥。

## 可重复的故障实验

```sh
cargo build --locked --workspace
python3 scripts/recovery.py
python3 scripts/studio.py
python3 scripts/studio_observe.py
python3 scripts/telemetry.py
cargo test --locked -p x-app --test sessions
```

[CLI 中断测试](../../scripts/recovery.py) 覆盖已结算重放和未结算停止。[Studio 测试](../../scripts/studio.py) 在模拟服务收到请求后终止进程，重开目录，显式恢复，检查请求总数仍为一次。[会话测试](../../crates/app/tests/sessions.rs) 覆盖追问已保存但尚未开始运行的窗口。

下一章 · [本地会话台](Studio.md)
