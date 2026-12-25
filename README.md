# x-kernel

一个可以独立嵌入 Rust 应用的插件内核，附带多 Agent 调度器、模型协议适配器、工具宿主和一个可运行的 CLI。只依赖根包时，无须引入 HTTP 客户端、模型 SDK 或会话存储。

## 五分钟验证

使用 Rust stable、Clippy、rustfmt、Python 3.10+ 和 Bash。首次构建需要下载 Cargo 依赖。测试只连接本机回环地址，不需要模型密钥。

```sh
git clone https://github.com/lanqiu777/x-kernel.git
cd x-kernel
bash scripts/check.sh
```

只想了解内核时，运行 `cargo run --locked --example shared`。示例启动两个订阅者，关闭 A 后再次发消息。只有 B 和应用级监控仍会收到第二条通知。

想了解多 Agent 时，先运行 `cargo build --locked -p x-app`，再运行 `python3 scripts/smoke.py`。脚本启动一个本地模型替身和独立的 Python MCP 服务。主 Agent 分派两项工作，子 Agent 分别调用工具，再由主 Agent 汇总。脚本最后重新启动 CLI，验证完成的任务可以从检查点读取。

## 模块导航

| 包 | 主要入口 | 负责的状态 |
| --- | --- | --- |
| [x-kernel](src/lib.rs) | Kernel、Catalog、Context、Scope、Hook | 插件依赖、服务、任务、可撤销注册、配置换代 |
| [x-agent](crates/agent/src/lib.rs) | Runtime、Team、Handle、Driver | Agent 实例、邮箱、调度、预算和检查点 |
| [x-model](crates/model/src/lib.rs) | Profile、Models、Client、Decoder | 请求编译、HTTP、SSE、原生工具续接 |
| [x-tools](crates/tools/src/lib.rs) | Registry、ServerConfig、Skills | 工具权限、MCP stdio 子进程、技能文档 |
| [x-app](crates/app/src/lib.rs) | Config、ModelDriver、CLI | 主模型与工作模型、指令、委派和工具循环 |
| [x-review](crates/review/src/lib.rs) | summarize | 已有审查报告的分组、摘录和来源索引 |

```mermaid
flowchart TD
    CLI["x-app"] --> A["x-agent"]
    CLI --> M["x-model"]
    CLI --> T["x-tools"]
    A --> K["x-kernel"]
    M --> K
    T --> K
```

图中箭头表示依赖方向。x-review 是独立的离线工具，输入不会自动发给任何模型。

## 启动应用

[本地示例配置](profiles/chat.json) 指向本机 8080 端口，要求该地址已运行支持工具调用和 SSE 的兼容服务。下面的路径供演示使用，实际工作请为每个运行分配私有目录。

```sh
mkdir -p .runs
cargo run --locked -p x-app -- run profiles/chat.json .runs/demo.json "Summarize our release checklist"
cargo run --locked -p x-app -- resume profiles/chat.json .runs/demo.json
```

执行过程中从标准输入发送一行文本可以引导主 Agent。支持 `/pause`、`/resume`、`/cancel`。暂停在调度边界生效，取消会传递给后代。嵌入式使用可以通过 Handle 精确指定接收者。

## 整理已有审查结果

```sh
cargo run --locked -p x-review < fixtures/report.json
```

输入可为 SARIF 的 runs/results 子集，也可为由 engine、rule、file、line、message 组成的 JSON 对象数组。按首个物理位置的文件名和行号分组，保留每条原始记录的 JSON Pointer。没有定位信息的记录单列。报告中声明的执行失败会进入 diagnostics。相同位置只代表一起展示，不能据此断定根因相同。CLI 输入限 32 MiB，每条消息摘录限 512 个字符。

## 继续阅读

- [内核契约与验收标准](docs/kernel.md)
- [调度、恢复和故障语义](docs/runtime.md)
- [模型配置、协议边界和工具权限](docs/providers.md)
- [测试与工程约定](CONTRIBUTING.md)

当前版本适用于单进程运行与可信扩展。没有操作系统沙箱、分布式租约或跨进程恰好一次执行保证。外部工具必须自行处理重复请求，生产使用前请阅读上述恢复和权限说明。
