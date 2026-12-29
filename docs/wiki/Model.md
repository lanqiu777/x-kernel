# 模型适配、协商与回放

[首页](Home.md) · [团队调度](Runtime.md) · [配置字段参考](../model.md)

同一部署可能支持 Chat 协议，却拒绝开发者角色、特定推理档位或推理与工具的组合。x-model 把**部署声明、调用意图、报文编译**分开处理。上层驱动只构造一个 `Request`，供应商差异集中在适配层。

## 在 Studio 中管理多个模型

用 `./x-studio --setup` 启动，打开终端里的完整链接。这个模式从空白会话配置开始，无需设置环境变量。已有团队配置时，改用 `./x-studio /绝对路径/profiles/team.json`，就可以给新会话选用不同模型，同时保留团队的角色与文件授权。

1. 打开「模型设置」，选择「新增配置」。选择提供商、协议并填写唯一名称、模型 ID 和完整请求地址。兼容服务需要填写包括接口路径的 URL，例如本机的 `http://127.0.0.1:8080/v1/chat/completions`。该地址需要实际运行中的模型服务。
2. 按部署能力设置流式输出、工具调用和推理强度。团队启用了 `spawn` 或文件工具时，需要支持工具调用。仅选择支持工具的模型不会额外授予应用权限。推理强度留空会采用服务默认值，填写 `none` 则显式请求关闭，具体支持情况取决于模型和协议。
3. 核对端点，按需填写 API Key。点击「测试连接」将向这个地址发起一次真实的短文本请求，可能产生费用。保存只做本地预检和写入，不会发起推理。
4. 新建会话时选择配置。要更换协议、端点或模型，使用「复制为新配置」并赋予新名称。已有会话仍绑定原配置。未单独配置 `worker` 的团队成员沿用根模型。显式配置的 `worker` 继续使用原端点和独立凭据。角色选项仍由启动配置决定。

### 连接测试能证明什么

[测试入口](../../crates/studio/src/providers.rs) 先调用 `Application::with_model` 对启动配置中的每个角色做能力预检，再通过 `Client::generate` 发送固定文本，保留流式和推理设置。响应需要通过所选协议的解析并得到非空文本。测试最多等待 30 秒，最多请求 512 个输出 token，若配置上限更小则使用较小值。服务端仅向页面返回耗时与结果或归类后的错误。

测试不发送会话历史、团队指令、工作区内容和工具定义，不启用内置搜索、重试、结构化输出或服务端续接。连接成功后仍需用实际任务验证这些能力。较高的推理强度可能在测试预算内无法产出正文。

### 让 Studio 探测兼容性

在模型设置中打开草稿或已解锁的配置，展开「模型兼容性矩阵」，核对地址后点击「探测能力」。这会发送可能计费的真实模型请求。仅打开设置、保存配置或启动 Studio 都不会自动触发探测。探测第二个已保存的配置后，可以在「对照配置」里选第一个，比较同一项能力在两次探测中的表现。关闭设置后矩阵清空。

[探测器](../../crates/model/src/discovery.rs) 先验证普通文本，再按协议分别请求流式输出、虚拟工具、结构化输出、开发者角色和指定推理档位。要检查推理摘要或推理与工具组合，先选一个开启推理的档位。工具测试只声明一个空操作函数，核对名称与参数，不会执行模型要求的任何操作。探测只使用固定测试消息，不传入会话、文件、角色指令或真实工具。不请求付费联网搜索和服务端续接，不重试。推理探测可能请求供应商公开的摘要，矩阵不会返回正文、摘要、调用参数或错误原文。

| 显示 | 如何解读 |
| --- | --- |
| 已观测 | 本次响应符合判定条件，例如完整的 SSE 正文，或一次名称和参数均正确的测试调用 |
| 已接受 | 服务接受请求并返回文本，但也可能忽略开发者角色或推理参数 |
| 请求被拒 | HTTP 400 或 422 拒绝了本次参数组合，检查地址、模型名、限额与协议 |
| 未确认 | 证据不足，例如只返回文本、请求超时或命中限流 |
| 未测试 | 当前协议或配置不适用，或前序失败让探测提前停止 |

单轮串行探测最多 8 次，每次最多请求 256 个输出 token，若配置的上限更小则依配置。单次请求最长 15 秒，整轮最长 60 秒。普通文本探测未通过、认证失败、额度不足、限流或传输故障都会停止后续请求。点击「停止探测」可取消本地等待，已发出的远端请求仍可能计费。

仅当观察到流式回复或有效工具调用且草稿未声明相应能力时，才建议开启。点击「应用到草稿」或「复制并应用」后再核对并保存。已保存的模型、会话权限和推理开关都不会被探测结果自动改写。缺少工具时还要检查[会话授权](Studio.md)。

[Studio 接口](../../crates/studio/src/providers/capabilities.rs) 用 `POST /api/providers/capabilities` 接收 `{"confirm":true,"draft":{...}}`，已保存配置使用 `POST /api/providers/{id}/capabilities` 和 `{"confirm":true}`。两者共享连接测试的两个并发名额。Rust 宿主可在取得用户同意后调用 `Client::discover(&options)`。构建 Studio 后运行 `python3 scripts/capabilities.py`，本地模拟服务可核对四类协议、报告脱敏、未授权拒绝与中止条件。

### 密钥和配置的生命周期

[模型目录](../../crates/studio/src/providers/store.rs) 将每份命名配置写入数据目录下的 `providers/<id>.json`。端点和选项保存在本地，可以被已授权的 Studio 页面读取。只将密钥填在 API Key 框中。浏览器配置不接受含用户信息、查询参数或片段的端点。仅回环地址可使用 HTTP，外部地址需要 HTTPS。请只使用自己信任的模型服务。

- 新配置永远不会借用启动模型的环境变量密钥。若留空保存，则此配置按无密钥方式运行。要为它增加密钥，需要复制成新配置。
- Studio 只在服务进程内保留已提交的密钥，读取配置列表不会返回密钥。重启后，原先需要密钥的配置处于锁定状态，输入密钥并解锁后可以继续追问。缺失或锁定的配置不会回退到其他端点。
- 更新或清除密钥对之后启动的运行生效。已经开始的运行和测试仍可持有原凭据。需要立即停止使用时，同时终止活动运行，并在提供商处撤销旧密钥。

可通过 `cargo test --locked -p x-studio providers` 在回环网络验证四种协议。构建 `x-studio` 后运行 `python3 scripts/providers.py`，验证命名模型选择、重启解锁、流式测试和密钥隔离。这些测试都不需要线上账户。

## 推理强度和可见内容

一次请求有两个独立的选择。`options.effort` 决定向模型请求哪一档推理。`options.reasoning_summary` 决定是否接收供应商公开的推理说明，默认关闭。无需把推理文本拼接到回答或重新生成一份解释。

例如，下面是使用 DeepSeek 的请求配置片段。模型配置的 `reasoning` 列表需要包含 `high`。若要明确关闭推理，把 `effort` 改为 `none` 并取消展示，同时确认当前部署允许 `none`。省略 `effort` 只会沿用服务默认值。

```json
{
  "options": {
    "stream": true,
    "effort": "high",
    "reasoning_summary": true
  }
}
```

| 部署 | 推理控制 | 开启展示后接收的内容 |
| --- | --- | --- |
| [DeepSeek Chat](https://api-docs.deepseek.com/guides/thinking_mode/) | `thinking.type` 控制开关，开启后传 `reasoning_effort` | 供应商单独输出的推理文本，可能比摘要长 |
| [DeepSeek Responses](https://api-docs.deepseek.com/guides/responses_api/) | `reasoning.effort` | 供应商的推理文本事件或推理输出项中的文本 |
| [OpenAI Responses](https://developers.openai.com/api/docs/guides/reasoning) | `reasoning.effort` | 请求 `reasoning.summary=auto`，只显示 `summary_text` |
| [Claude Messages](https://platform.claude.com/docs/en/build-with-claude/adaptive-thinking) | 显式开启时使用 `adaptive` 和 `output_config.effort` | 设置 `display=summarized` 后返回的摘要。需要显式选择非关闭档位 |
| [Gemini generateContent](https://ai.google.dev/api/generate-content) | `thinkingLevel`，支持关闭的预算型模型使用 `thinkingBudget=0` | 设置 `includeThoughts=true` 后标有 `thought` 的文本 |
| 其他 Chat Completions | `reasoning_effort` | 不存在统一的摘要格式，开启展示会在请求前报错 |

实际可选档位由部署决定。部分模型不能关闭推理，即使打开了摘要，简单请求也可能没有可展示内容。模型没有公开的内部状态不会从 token 数量、签名或加密记录中推测。

[投影逻辑](../../crates/model/src/reasoning.rs) 按供应商和协议筛选字段。流式应用订阅 `Update::ReasoningSummary`，最终结果读取 `Reply::reasoning_summary()`。单次模型调用最多保留 16 KiB 的展示文本，按 UTF-8 边界截断。摘要和回答始终分开，普通 `Protocol::parse` 和 `Decoder::new` 不启用展示。[测试](../../crates/model/tests/reasoning.rs) 覆盖四种协议的流式与非流式响应。

关闭展示不会清除本地历史。为支持工具回放，私有 Journal 仍可能保留完整的供应商原始记录。不要把这些文件当作可分享的诊断日志。

## 从部署到请求

| 对象 | 负责的决定 | 源码 |
| --- | --- | --- |
| `Provider`、`Protocol` | 供应商预设决定默认能力，协议决定具体报文格式 | [profile.rs](../../crates/model/src/profile.rs) |
| `Profile`、`ProfilePatch` | 描述某端点和模型，按字段覆盖默认值，区分省略和显式关闭 | [profile.rs](../../crates/model/src/profile.rs) |
| `Request`、`Options` | 表达本次使用的指令、上下文、工具、流式、推理、搜索和输出约束 | [lib.rs](../../crates/model/src/lib.rs) |
| `Profile::negotiate` | 核对能力组合和历史来源，返回包含推理档位、输出上限和角色策略的 `Plan` | [profile.rs](../../crates/model/src/profile.rs) |
| `Profile::compile` | 将预检通过的请求编码为供应商 JSON | [compile.rs](../../crates/model/src/compile.rs) |
| `Client::generate` | 发起 HTTP 请求，处理响应或流，验证并绑定生成结果 | [http.rs](../../crates/model/src/http.rs) |

[Config::plan](../../crates/app/src/preflight.rs) 在应用启动前逐角色预检，用一个占位工具表达该角色是否需要工具调用。真正发送请求时，客户端会用实际工具和历史再次协商。角色的 `options` 对象整体替换全局选项。部署的 `Profile::patched` 才采用逐字段覆盖。

## 用一个拒绝案例验证配置

在仓库根目录运行以下示例。它只使用本地配置和离线预检，不会连接供应商。

```sh
cargo build --locked -p x-app
target/debug/x-app check profiles/deepseek.json
python3 - <<'PY'
import json, pathlib, subprocess, tempfile
profile = json.loads(pathlib.Path("profiles/deepseek.json").read_text())
profile["model"]["streaming"] = False
profile["options"]["stream"] = True
with tempfile.TemporaryDirectory() as directory:
    path = pathlib.Path(directory) / "conflict.json"
    path.write_text(json.dumps(profile))
    result = subprocess.run(["target/debug/x-app", "check", path],
                            text=True, capture_output=True)
    assert result.returncode != 0 and "streaming disabled" in result.stderr
    print(result.stderr)
PY
```

`streaming` 描述部署能力，`stream` 表达本次请求意图。出现冲突时预检会指出受影响的角色。预检成功也只代表声明自洽，不能证明端点在线或凭据有效。

## 工具结果如何回到模型

回看 [team.py](../../scripts/team.py) 的读者。驱动先拿到包含 `workspace_read` 的 `Reply`，执行工具，再用 `Turn::new(reply, results)` 将两者配对。多个结果要按调用顺序传入，长度一致无法证明顺序正确。

| 协议 | 调用结果的关联方式 | 需要保留的原生信息示例 |
| --- | --- | --- |
| Chat | `role=tool` 和 `tool_call_id` | DeepSeek 工具轮中的 `reasoning_content` |
| Responses | `function_call_output` 和 `call_id` | 输出项，以及服务端续接时的响应 ID |
| Messages | 用户消息中的 `tool_result` 和 `tool_use_id` | 助手的原始内容块与签名 |
| Gemini | `functionResponse` 的名称和可用 ID | 原生 parts 中的 `thoughtSignature` |

当前请求的工具轮放在 `Request.turns`。拿到最终回答后，用 `Exchange::new` 保存完整交互。需要先把控制权交还调度器时，用 `Exchange::tools` 保存已配对的工具轮。下一步从 `Request.history` 回放，不要再把相同内容追加到 `turns`。

[回放逻辑](../../crates/model/src/history.rs) 核对协议、端点和模型。自定义传输层应在首次收到可信响应时调用 `Profile::bind`。绑定只检查来源一致性，无法证明存储内容未经篡改。切换部署后，应开新会话或显式迁移允许共享的文本，避免把旧原生记录交给另一个模型。

## 三个容易误判的边界

- **流已显示文字，但调用失败。** [Decoder](../../crates/model/src/stream.rs) 产生的文本是预览，驱动只执行完整且成功返回的 `Reply` 中的工具。结构化输出只检查最终文本能否解析为 JSON 对象，字段约束仍需调用方验证。
- **已裁剪本地历史，但服务端仍有上下文。** 开启 Responses 的 `continuation` 后，客户端可用 `previous_response_id` 传递增量内容。服务端可能保留旧记录。DeepSeek 预设禁用服务端续接。
- **请求失败后没有自动切换模型。** [Models::select](../../crates/model/src/registry.rs) 可按指定顺序预选兼容客户端，应用默认明确选择根模型或工作模型。HTTP 重试默认关闭，开启时只处理有限的 429 和 503 情况，托管搜索、超时和截断流不自动重试。

验证命令为 `cargo test --locked -p x-model` 和 `python3 scripts/transport.py`。报文样本见[协议测试](../../crates/model/tests/protocols.rs)，跨部署拒绝见[回放测试](../../crates/model/tests/replay.rs)。

下一章 · [工具、技能与扩展](Extensions.md)
