# 系统架构与源码地图

[首页](Home.md) · [会话 API](Sessions.md) · [本地界面](Studio.md)

**运行一次任务要回答三个问题。** 谁组装服务，谁有权改变团队状态，进程退出后哪些信息还能恢复？在 x-kernel 里，这三件事分别由插件宿主、团队调度器和会话存储负责。

## 从一条真实请求开始

以下命令在仓库根目录运行。测试用本地 HTTP 替身控制响应时机，经由真正的 CLI、工作区和 Python MCP 子进程完成一次任务，无须模型密钥。

```sh
cargo build --locked -p x-app
python3 scripts/team.py
```

[测试脚本](../../scripts/team.py) 让主 Agent 派出两名成员。读者只获准读取文件，统计员只获准调用统计工具。当读者还在等待模型回复时，操作员输入 `/send 2 approved`。脚本先等检查点记录这条消息，再放行旧回复。验收条件是主 Agent 最终输出 `7 approved`。

```mermaid
sequenceDiagram
    participant UI as 宿主
    participant T as Team
    participant D as ModelDriver
    participant S as 会话存储
    T->>S: 保存读者的派发预留
    T->>D: 交付读者的状态副本
    UI->>T: 通过 Handle 发送 approved
    T->>S: 将新消息连同派发预留落盘
    T-->>UI: 确认入队
    D-->>T: 提交旧回答
    T->>D: 再次派发，携带 approved
    D-->>T: 提交新回答
    T->>S: 保存结果和父级通知
```

这里有个关键区别。**一次模型回答结束，不代表 Agent 可以结束。** 只有调度器能同时看见这次派发的输入、后来到达的消息和仍在运行的子任务。[调度章节](Runtime.md) 解释何时重新派发。

## 按职责定位源码

| 问题 | 入口 | 关键决定 |
| --- | --- | --- |
| 如何启动或恢复一次会话 | [x-app](../../crates/app/src/lib.rs) 与 [会话 API](Sessions.md) | 宿主选择配置和会话路径，底层按作用域管理资源 |
| 如何决定插件安装次序 | [x-kernel](../../src/lib.rs) | `Manifest` 声明服务依赖，`Kernel::replace` 先校验后安装 |
| 谁选择下一步工作 | [x-agent](../../crates/agent/src/scheduler.rs) | `Team` 选择就绪实例，`Driver` 为单个实例提出动作 |
| 如何从动作进入模型和工具 | [ModelDriver](../../crates/app/src/driver.rs) | 选择角色能力，执行普通工具循环，向调度器交还团队动作 |
| 不同模型怎样回放同一类交互 | [x-model](../../crates/model/src/history.rs) | `Exchange` 保持调用与结果配对，协议层保留供应商原生字段 |
| 怎样控制文件和外部工具访问 | [x-tools](../../crates/tools/src/lib.rs) | `Registry` 管理工具名、参数校验、授权和执行 |
| 如何避免重启后重复调用 | [Journal 与 Durable](../../crates/app/src/journal.rs) | 用调用记录判断结果能否复用，用调度快照判断从哪里继续 |

根包可以独立使用。模型、工具、调度器均依赖内核，应用层负责把它们组装在一起。[x-review](../../crates/review/src/lib.rs) 是独立的离线报告整理工具，报告不会自动进入上述调用链。

## 装配和执行为何分开

有 Java 经验时，可以将 `Manifest` 看作显式依赖声明，将 `Context` 看作插件安装期间可用的受限服务容器。有 Go 经验时，可以将 `Handle` 和 `Team` 看作通过 channel 协作的发送端和单一状态所有者。

维护时需要分别检查三种关系。

| 关系 | 决定什么 | 本例 |
| --- | --- | --- |
| 服务依赖 | 谁先安装，谁能获取哪种类型的服务 | 模型循环依赖 `Models` 与工具 `Registry` |
| 资源所有权 | 关闭时撤销哪些任务、监听器和注册 | 读者退出只回收读者的运行资源 |
| 业务路由 | 谁可以向谁发消息、等待谁、取消谁 | 主 Agent 可以取消直接子任务。同级成员之间可发消息，但不能相互取消 |

例如，向读者发消息无需拿到它的模型客户端。给读者注册额外监听器也不会自动授予工具权限。将这些决定拆开，才能独立替换模型、增加控制端和回收单个成员。

## 修改前先选扩展点

- 想让 UI 能操控多个会话，先看 [Session](Sessions.md) 和 [Studio](Studio.md)，保留 `Team` 的单写者约束。
- 想替换推理策略，先阅读 [Driver 的动作契约](Runtime.md)。只有协议格式发生变化时才需要进入 [模型适配层](Model.md)。
- 想提供新能力，先从 [工具与扩展](Extensions.md) 选择接入方式。需要管理共享服务或长期资源时，再进入 [插件内核](Kernel.md)。
- 想修改重试或恢复行为，先确认 [持久化边界](Persistence.md)，尤其留意外部调用已发生但回复未保存的场景。

下一章 · [插件装配与生命周期](Kernel.md)
