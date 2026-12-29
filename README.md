# x-kernel

一个可以独立嵌入 Rust 应用的插件内核，附带多 Agent 调度器、模型协议适配器、工具宿主、会话 SDK、CLI 和本地网页会话台。只依赖根包时，无须引入 HTTP 客户端、模型 SDK 或会话存储。

**[中文 Wiki](docs/wiki/Home.md)** · [架构地图](docs/wiki/Architecture.md) · [会话 SDK](docs/wiki/Sessions.md) · [本地会话台](docs/wiki/Studio.md) · [实现与验收清单](docs/status.md)

Studio 使用 React 19、TypeScript、TanStack Query 和 Vite。已编译的网页和九章 Wiki 随 Rust 一起发布。启动后可从侧栏进入「开发者 Wiki」。[修改前端时使用 pnpm](docs/wiki/Studio.md)。

## 从源码检查团队运行

在已有仓库运行 `git pull --ff-only origin main`，再运行 `cargo run --locked -p x-studio -- --demo`。发送一个任务，在「运行事件」的「调度链路」中回看委派与汇合。启动前设置 `X_KERNEL_OTLP_ENDPOINT=http://127.0.0.1:4318` 即可连接本机 [OpenTelemetry Collector](docs/wiki/Persistence.md)，导出 GenAI 跟踪、指标和日志。

- [逐次审批](docs/wiki/Studio.md)允许在指定目录读写小文本和执行固定命令。需显式指定 `--review-root`。
- [模型兼容性矩阵](docs/wiki/Model.md)按需发送探测请求，可能计费。
- [预算与上下文](docs/wiki/Persistence.md)支持并行预留、手动价格表和旧对话摘录。
- [Rust 插件 SDK](docs/wiki/Extensions.md)为每个活动会话构造独立的工具和作用域。

### 验证 OpenTelemetry 导出

已安装官方 Collector 时运行以下命令。验证脚本用临时回环端口启动 Collector、Studio 和 CLI，检查真实接收结果、敏感内容过滤、模型调用与 Token 指标。已用 `otelcol 0.167.0` 验证。无需连接在线模型。没有安装 Collector 时运行 `python3 scripts/telemetry.py`，使用内置测试接收端。

```sh
cargo build --locked -p x-app -p x-studio
python3 scripts/collector.py
```

手动观察时在另一个终端运行 `otelcol --config=examples/otelcol.yaml`，然后执行以下命令并发送一次任务。等待最后的回答后用 Ctrl+C 正常退出。若只有日志和指标，检查父环境的 Trace 采样率。示例只对这次本地联调设置全采样。演示团队不报告 Token，验证脚本另用带用量的本地模型样本。

```sh
OTEL_TRACES_SAMPLER=always_on \
X_KERNEL_OTLP_ENDPOINT=http://127.0.0.1:4318 \
cargo run --locked -p x-studio -- --demo
```

## 下载可执行文件

打开 [Studio packages](https://github.com/lanqiu777/x-kernel/actions/workflows/studio.yml)，选择成功的构建，在 Artifacts 区域下载对应平台的压缩包。Mac 终端运行 `uname -m`，`arm64` 选择 Apple Silicon，`x86_64` 选择 Intel。解开外层 ZIP 后，核对 SHA-256 再解开 tar.gz。

```sh
shasum -a 256 -c *.sha256
tar -xzf x-kernel-*.tar.gz
cd x-kernel-*/
./x-studio --demo
```

打开终端打印的完整链接，发送一条任务。内置演示使用模拟模型、真实团队和两次只读文件调用，可以直接试用流式预览、Agent 拓扑、工具时间线和从历史回答分支。演示在正常退出时清理本次临时目录。无需安装 Node、Python、Rust 或另起模型服务。macOS 包未做 Apple 公证。在线模式见 [Studio 使用指南](docs/wiki/Studio.md)，原生文档见 [GitHub Wiki](https://github.com/lanqiu777/x-kernel/wiki)。

## 查看工具权限和模型调用

运行 `./x-studio --setup`，保存模型后新建会话。选择「基础工具」可使用时间和计算器，选择「团队工具」还能委派任务。已存在的会话保留原模式。点击「模型请求」检查每轮提供的工具、耗时、token 和 Trace ID，点击「工具调用」查看执行结果状态。详见[工具排查](docs/wiki/Studio.md)、[推理开关](docs/wiki/Model.md)和[OTLP 配置](docs/wiki/Persistence.md)。

## 用自己的模型和团队

- 直接运行 `./x-studio`，在「模型设置」里添加、测试和选择模型。网页输入的 API Key 仅留在进程内存，重启后需重新解锁。
- 在解压目录运行 `./x-studio start profiles/team.json "$HOME/.x-kernel/team" --session-tools`。团队示例默认连本机 8080，可从页面改选支持工具的模型。用 `./x-studio open "$HOME/.x-kernel/team"` 重新获取链接，用 `./x-studio stop "$HOME/.x-kernel/team"` 退出。
- 新想法可先独立讨论，再从「会话协作」加入上级会话，选择性地转交结论。详见[工作区授权、后台进程和收件箱](docs/wiki/Studio.md)。

## 从源码体验一次对话

已安装 Rust stable、C 编译器和 Python 3.10+ 时，在仓库根目录运行以下命令，打开终端打印的完整本机链接。

```sh
python3 scripts/studio_demo.py
```

演示会自动构建 Studio 并启动本机回显服务，不需要密钥或预先运行的模型。试着发送两句话、查看 Agent 与事件、在侧栏切换会话。演示数据随进程退出清除。

在 Mac 上连接 DeepSeek 并保留会话，运行 `zsh scripts/studio.zsh`，按提示隐藏输入 API Key。会话保存在 `.runs/studio-deepseek`，会产生真实的模型调用。不要分享启动链接。其他配置和使用边界见[会话台指南](docs/wiki/Studio.md)。

只嵌入内核时可从 [LiveHost 示例](examples/live.rs) 开始。希望复用模型和工具时看 [Rust 会话示例](crates/app/examples/session.rs)。团队开发参考[角色与消息](docs/team.md)。

## 五分钟验证

使用 Rust stable、Clippy、rustfmt、C 编译器、Python 3.10+ 和 Bash。SQLite 随 x-app 构建。首次构建需要下载 Cargo 依赖。测试只连接本机回环地址，不需要模型密钥。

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
| [x-kernel](src/lib.rs) | Kernel、LiveHost、Catalog、Context、Scope、Hook | 插件依赖、服务、任务、可撤销注册、配置换代 |
| [x-agent](crates/agent/src/lib.rs) | Runtime、Team、Handle、Driver | Agent 实例、邮箱、调度、预算和检查点 |
| [x-model](crates/model/src/lib.rs) | Profile、Models、Client、Decoder | 请求编译、HTTP、SSE、原生工具续接 |
| [x-tools](crates/tools/src/lib.rs) | Registry、ServerConfig、Skills、Workspace | 工具权限、MCP stdio 子进程、技能文档 |
| [x-telemetry](crates/telemetry/src/lib.rs) | Run、Call、Guard | 关联日志、GenAI 跟踪和指标，可选 OTLP 导出 |
| [x-app](crates/app/src/lib.rs) | Application、Session、ModelDriver、Journal、CLI | 主模型与工作模型、指令、委派和工具循环 |
| [x-studio](crates/studio/src/main.rs) | Studio、会话 HTTP 接口与内嵌页面 | 本机访问控制、会话索引、运行句柄和并发名额 |
| [x-review](crates/review/src/lib.rs) | summarize | 已有审查报告的分组、摘录和来源索引 |

```mermaid
flowchart TD
    UI["x-studio"] --> CLI["x-app"]
    CLI --> A["x-agent"]
    CLI --> M["x-model"]
    CLI --> T["x-tools"]
    A --> K["x-kernel"]
    M --> K
    T --> K
```

图中箭头表示依赖方向。x-review 是独立的离线工具，输入不会自动发给任何模型。

## 在 Mac 上直接使用 DeepSeek

到 [DeepSeek 开放平台](https://platform.deepseek.com/api_keys) 创建 API Key，在仓库根目录运行以下命令。第一次构建完成后，在终端提示处粘贴密钥并按回车。输入时不会显示字符。请勿把密钥写入仓库或发到聊天中。

```sh
zsh scripts/deepseek.zsh
```

默认任务是让模型回复“连接成功”。也可以传入你自己的任务。

```sh
zsh scripts/deepseek.zsh "用三句话介绍 Rust 的所有权机制"
```

[脚本](scripts/deepseek.zsh) 为每次运行创建独立的私有目录，打印检查点路径。如果设置了 `DEEPSEEK_API_KEY`，脚本会直接使用它。否则交互式读取一次。脚本用 `X_KERNEL_API_KEY` 将密钥传给 x-app。它不会修改 shell 配置或写入密钥文件。

[官方 API 配置](profiles/deepseek.json) 选用 `deepseek-flash` 的 Chat Completions 接口，默认关闭思考、流式、工具和团队委派。任务和指令会发往 DeepSeek，调用会产生 [API 费用](https://api-docs.deepseek.com/zh-cn/quick_start/pricing/)。默认不读取本地项目文件。如需调整模型或思考档位，参见[模型配置](docs/model.md)和[官方接入说明](https://api-docs.deepseek.com/zh-cn/)。

直接用 Cargo 启动时，x-app 读取 `X_KERNEL_API_KEY`。先在同一个终端设置该变量，再运行以下命令。若只想离线检查配置，第一条命令不需要密钥。

```sh
cargo run --locked -p x-app -- check profiles/deepseek.json
mkdir -p .runs
run_dir=$(mktemp -d .runs/deepseek.XXXXXXXX) &&
  cargo run --locked -p x-app -- run profiles/deepseek.json "$run_dir/state.json" "请只回复「连接成功」。"
```

## 使用本地模型服务

[本地示例配置](profiles/chat.json) 指向本机 8080 端口，要求该地址已运行支持工具调用和 SSE 的兼容服务。下面的路径供演示使用，实际工作请为每个运行分配私有目录。

```sh
umask 077
mkdir -p .runs
cargo run --locked -p x-app -- check profiles/chat.json
cargo run --locked -p x-app -- run profiles/chat.json .runs/demo.json "Summarize our release checklist"
cargo run --locked -p x-app -- resume profiles/chat.json .runs/demo.json
cargo run --locked -p x-app -- trace .runs/demo.json
cargo run --locked -p x-app -- mtrace .runs/demo.json
```

### 重复运行时如何选择

- **查看或继续原任务**。使用上面的 `resume` 子命令。也可以在原来的 `run` 命令末尾加 `--resume`，此时任务文本必须与保存的原任务完全一致。省略任务文本的 `run PROFILE CHECKPOINT --resume` 也可以恢复。找不到会话时不会自动新建。
- **成功后继续追问**。使用 `cargo run --locked -p x-app -- follow-up profiles/chat.json .runs/demo.json "只保留回滚步骤"`。沿用原模型历史、子任务记录与剩余预算。
- **重新执行任务**。用新的检查点路径。原路径下的 JSON 或 SQLite 文件只要有一个存在，`run` 就会拒绝覆盖。仅有 `.lock` 文件不会阻止新建。
- **原会话已结束**。恢复会显示保存的结果或错误。首次连接模型失败也可能留下已失败的会话。确认示例配置中的 `127.0.0.1:8080` 模型服务可用后，再另选路径启动。`check` 只检查配置，不探测服务。

下面的命令在 macOS 和 Linux 上创建独立的运行目录，保留原有会话。

```sh
mkdir -p .runs
run_dir=$(mktemp -d .runs/demo.XXXXXXXX) &&
  cargo run --locked -p x-app -- run profiles/chat.json "$run_dir/state.json" "Summarize our release checklist"
```

[团队配置](profiles/team.json) 提供主角色、受限读者和空权限工作角色。用 `check` 查看每个角色的模型能力与调用选项。用 `run` 启动时从标准输入发送普通文本可以引导主 Agent，也可输入 `/agents`、`/inspect 2`、`/send 2 补充材料`、`/pause 2`、`/resume 2` 或 `/cancel 2`。

运行会生成 JSON 视图、同路径加 `.sqlite` 的会话数据库和 `.lock` 锁文件。数据库保存私有模型历史、工具参数和结果。请放在私有目录内，停止运行后将 JSON 与数据库一起备份。恢复以数据库为准。

## 整理已有审查结果

```sh
cargo run --locked -p x-review < fixtures/report.json
```

输入可为 SARIF 的 runs/results 子集，也可为由 engine、rule、file、line、message 组成的 JSON 对象数组。按首个物理位置的文件名和行号分组，保留每条原始记录的 JSON Pointer。没有定位信息的记录单列。报告中声明的执行失败会进入 diagnostics。相同位置只代表一起展示，不能据此断定根因相同。CLI 输入限 32 MiB，每条消息摘录限 512 个字符。

## 继续阅读

- [内核契约与验收标准](docs/kernel.md)
- [运行中的插件更新和局部服务](docs/plugins.md)
- [调度、恢复和故障语义](docs/runtime.md)
- [模型配置、协议边界和工具权限](docs/providers.md)
- [供应商预设、能力协商与回放](docs/model.md)
- [MCP stdio 服务](docs/mcp.md)、[只读工作区](docs/workspace.md)和 [Python 工具 SDK](docs/sdk.md)
- [测试与工程约定](CONTRIBUTING.md)

当前版本适用于单进程运行与可信扩展。没有操作系统沙箱、分布式租约或跨进程恰好一次执行保证。外部工具必须自行处理重复请求，生产使用前请阅读上述恢复和权限说明。
