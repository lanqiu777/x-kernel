# 模型适配、协商与回放

[首页](Home.md) · [团队调度](Runtime.md) · [配置字段参考](../model.md)

同一部署可能支持 Chat 协议，却拒绝开发者角色、特定推理档位或推理与工具的组合。x-model 把**部署声明、调用意图、报文编译**分开处理。上层驱动只构造一个 `Request`，供应商差异集中在适配层。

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
