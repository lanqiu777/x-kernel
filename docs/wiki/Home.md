# x-kernel 中文 Wiki

x-kernel 的根包负责装配服务并管理资源。团队调度、模型协议、工具和会话分别放在独立的 crate 中。这里从运行时行为解释这些边界，并把关键决策链接到实现和测试。

**想先用起来**，从 [会话台](Studio.md) 开始。运行 `python3 scripts/studio_demo.py` 即可在本机体验两轮对话，无需 API Key。

**想看原来 main.rs 的设计**，从 [应用装配与会话 API](Sessions.md) 开始，重点看 `Session::start` 如何取得 `Runtime`，以及 `Session::run` 为什么同时负责退出清理。

**想写自己的宿主**，先看 [插件内核](Kernel.md)，再按需引入 [团队调度](Runtime.md)。只使用根包时可以从 [可运行的 LiveHost 示例](../../examples/live.rs) 入手。

## 章节目录

| 章节 | 读完可以解决的问题 |
| --- | --- |
| [01 架构与源码地图](Architecture.md) | 追踪一次运行中途收到消息的完整时序 |
| [02 插件装配与生命周期](Kernel.md) | 理解服务依赖、作用域、Hook、回滚与更新 |
| [03 团队调度与执行驱动](Runtime.md) | 判断何时派发、等待、取消或再次执行 |
| [04 模型适配与能力协商](Model.md) | 追踪多协议请求、能力冲突与原生历史回放 |
| [05 工具、技能与扩展](Extensions.md) | 为角色接入工具、MCP、技能或受限文件 |
| [06 应用装配与会话 API](Sessions.md) | 从 CLI 迁到 Rust 宿主，分清对象寿命与追问 |
| [07 持久化与故障恢复](Persistence.md) | 定位重复执行风险、未结调用与历史边界 |
| [08 本地会话台](Studio.md) | 启动网页，追踪从点击到调度器的控制路径 |
| [09 工程验证与维护](Maintenance.md) | 按改动选择回归测试，校验和发布文档 |

## 按代码问题查入口

| 代码问题 | 从哪里开始读 | 建议验证 |
| --- | --- | --- |
| 同一服务的多个实例怎样隔离 | [Scope](../../src/scope.rs)、[LiveHost](../../src/live.rs) | [局部覆盖与撤销](../../tests/live.rs) |
| 为什么生成完一条回答还要继续运行 | [Team::drive](../../crates/agent/src/scheduler.rs)、[Snapshot](../../crates/agent/src/state.rs) | [运行中定向引导](../../scripts/team.py) |
| 兼容同一协议的模型为什么行为不同 | [Profile::negotiate](../../crates/model/src/profile.rs)、[ModelDriver::execute](../../crates/app/src/driver.rs) | [协议回放](../../crates/model/tests/replay.rs) |
| 谁能向会话投递新消息 | [Session::handle](../../crates/app/src/execution.rs)、[Studio 的控制接口](../../crates/studio/src/api.rs) | [启动、控制与中断](../../scripts/studio.py) |
| 怎样避免错误回放工具结果 | [Journal::once](../../crates/app/src/journal.rs) | [进程恢复](../../scripts/recovery.py) |

## 文档范围

本目录和源码一同版本化。章节说明设计取舍和调用路径，[工程验收清单](../status.md) 列出已验证的能力及限制，[仓库首页](../../README.md) 保留构建和配置入口。需要逐个查公开签名时，在仓库根目录运行 `cargo doc --locked --workspace --no-deps --open`。
