# 从内核到可运行团队

以下清单以首次交付的 `2fc3fe9` 为基线。验收按运行路径划分。库层测试说明对应 API 可以由宿主调用，CLI 联调覆盖从配置到进程退出的路径。所有供应商用例使用本地协议样本。

| 编号与负责模块 | 基线缺口 | 这次可验收的内容 | 证据与剩余范围 |
| --- | --- | --- | --- |
| M1 内核 · x-kernel | 已有作用域和清理，但缺少局部服务 | 父子作用域继承、局部覆盖、通知向上传播 | [作用域测试](../tests/live.rs)覆盖隔离和清理。进程内插件受信任 |
| M2 插件 · x-kernel | 只能整代更新 | 增量安装、启停、删除、替换，缺依赖挂起，失败回滚，复用未受影响实例 | [LiveHost](plugins.md) 供嵌入使用。CLI 仍按整代装配，不监听文件变化 |
| M3 模型 · x-model | 同协议部署差异靠手写布尔值 | 四种协议、预设和覆盖、能力冲突预检、结构化请求、流式与非流式、有限重试 | [协议样本](../crates/model/tests/replay.rs)和[HTTP](../scripts/transport.py)。缺真实供应商联调及完整输出 Schema 校验 |
| M4 上下文 · x-model 与 x-app | 跨调度步骤只传业务消息 | 按实例保存原生交换，绑定模型来源，按完整交换裁剪历史 | [恢复测试](../scripts/recovery.py)。无向量检索、自动摘要或跨供应商历史迁移 |
| M5 驱动 · x-app | 固定调用循环 | 动作返回调度器，按角色协商选项，按步骤限制调用，按实例累计用量 | [驱动测试](../crates/app/src/team/tests.rs)。单轮多个普通工具仍串行，费用没有全局硬上限 |
| M6 扩展 · x-tools 与 x-app | MCP 仅工具，技能统一注入 | 受作用域管理的守卫、MCP 工具与资源及提示、按需技能和引用、只读文本快照 | [MCP](mcp.md)、[工作区](workspace.md)。无 HTTP MCP、任意命令执行或操作系统级隔离 |
| M7 团队 · x-agent | 模型只能委派后等待 | 异步创建、定向消息、等待、汇合、取消、查询、角色授权、运行中人工引导 | [CLI 联调](../scripts/team.py) 和 [路由测试](../crates/agent/tests/routing.rs)。同进程并发，未实现分布式调度 |
| M8 恢复 · x-app | JSON 检查点无法辨别已完成的调用 | SQLite 调用记录、邮箱派发预留、已结算结果复用、未知结果停止、修复 JSON 导出 | [进程中断测试](../scripts/recovery.py)。缺人工对账写回接口和加密存储 |
| M9 外部扩展 · Python SDK | 仅有手写的示例服务 | 标注类型的工具注册、生命周期、错误处理、stdio 通信 | [SDK](sdk.md) 支持同步 Python 工具。没有远程模型插件 ABI 或插件市场 |
| M10 工程 · x-app 与 CI | 缺部署预检和可回看的调用事件 | 离线配置检查、运行中状态查询、脱敏事件、可复现的并发与中断用例 | [统一检查](../scripts/check.sh)。缺长时间压力测试和线上模型质量评测 |

## 上层应用

| 模块 | 可验收的内容 | 证据与边界 |
| --- | --- | --- |
| [调度与遥测](wiki/Persistence.md) | 步骤因果链接、GenAI OTLP 三信号、流式分块计时 | [接收测试](../scripts/telemetry.py)核对 ID、父级、链接、字段和隐私边界 |
| [会话预算](wiki/Persistence.md) | 并发预留、计费估算、整轮保留和摘录 | [预算测试](../scripts/budgets.py)。实际花费可能超过预留 |
| [审批](wiki/Studio.md) | 小文本和固定命令逐次授权 | [审批测试](../scripts/approvals.py)。可信本机进程，无系统沙箱 |
| [能力矩阵](wiki/Model.md) | 主动探测每个配置的兼容性 | [协议测试](../scripts/capabilities.py)。探测结果只对当次样本有效 |
| [Rust 扩展](wiki/Extensions.md) | 每会话工厂、类型化异步函数及根权限 | [扩展测试](../crates/app/tests/extensions.rs)和全工作区 Rustdoc 门禁 |
| [会话 SDK](wiki/Sessions.md) | 共享配置、会话隔离、控制句柄、断点恢复、成功后多轮追问 | [会话测试](../crates/app/tests/sessions.rs)。追问沿用预算，无跨模型迁移 |
| 会话协作 | 可选本机后台服务、独立工作区、多层会话管理、确认后投递 | [跨团队测试](../scripts/studio_teams.py)、[解包验收](../scripts/accept_studio.py)。无跨主机路由或系统自启 |
| 模型配置 | UI 新增、测试、复制、解锁和按会话绑定 | [重启测试](../scripts/providers.py)。密钥仅驻留进程内存 |
| [Studio](wiki/Studio.md) | 本地网页、历史切换、成员控制、事件查询、重启发现 | [HTTP 与进程测试](../scripts/studio.py)。本机单用户，支持根文本 SSE、团队拓扑、调用时间线和历史分支。状态、事件和工具面板仍定期刷新 |
| [中文 Wiki](wiki/Home.md) | 架构、关键 API、故障语义、源码导航与维护 | [链接和导出检查](../scripts/wiki.py)。GitHub 原生 Wiki 需要独立初始化 |

## 复核一次实际运行

在仓库根目录执行以下命令。前两条构建并检查配置，后三条使用本地替身，不需要模型密钥。

```sh
cargo build --locked --workspace
target/debug/x-app check profiles/team.json
python3 scripts/team.py
python3 scripts/recovery.py
python3 scripts/transport.py
```

[团队测试](../scripts/team.py) 同时启动受限读者和统计员。读者只看得到文本读取工具，统计员只看得到 Python SDK 注册的工具。测试在模型响应尚未返回时从标准输入定向投递消息，并等待快照确认入队。主 Agent 收到两个结果后输出 `7 approved`。

[恢复测试](../scripts/recovery.py) 分两段验证。第一段把调度快照恢复到结果落盘前的状态，检查调用次数保持不变。第二段在模型请求未返回时强制终止 CLI，检查恢复时不重发该请求。两种情况下都保留了已经完成的工具记录。

## 与业务层的分界

[x-review](../crates/review/src/lib.rs) 只对已有 SARIF 和约定 JSON 记录做离线分组、摘录与来源定位。工作区插件读取配置指定的文件，按行提取文本并支持字面匹配。它没有 Tree-sitter 语法树索引。项目中没有集成扫描引擎编排、自动漏洞发现、利用样例生成或执行。以上能力均未计入团队运行时验收。
