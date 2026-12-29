# 团队调度与执行驱动

[首页](Home.md) · [架构地图](Architecture.md) · [会话 API](Sessions.md)

为什么操作员可以在模型生成回答时补充要求？[Team](../../crates/agent/src/scheduler.rs) 把单步工作交给后台任务，自己继续接收控制消息。驱动只拿到该 Agent 派发时的副本，只有调度器能提交新的团队状态。

## 关键对象与入口

| 对象 | 方法或字段 | 谁负责什么 |
| --- | --- | --- |
| [Runtime](../../crates/agent/src/lib.rs) | `driver`、`limits`、`team(state)` | 组合执行策略和预算，校验快照，返回 `(Team, Handle)` |
| [Team](../../crates/agent/src/scheduler.rs) | `run(self, store)`、内部 `drive` | 持有可变快照，调度就绪成员、处理控制命令、提交动作并保存检查点 |
| [Handle](../../crates/agent/src/scheduler.rs) | `send`、`subscribe` | 宿主可克隆控制句柄，定向干预或观察最新快照 |
| [Driver](../../crates/agent/src/lib.rs) | `step`、`step_scoped` | 从单个实例的输入计算一个 `Action`。需要跨步骤持有任务或订阅时使用该实例的作用域 |
| [Snapshot](../../crates/agent/src/state.rs) | `agents`、`in_flight`、`steps` | 保存可恢复的团队状态。每个成员的 `memory` 由驱动定义 |

`Team::run` 消费本次调度实例。嵌入时让运行任务和控制端并发推进，避免在启动调度器之前就等待 `handle.send(...).await`。后者需要调度器处理命令才能返回。

## 一步到底有多长

[ModelDriver::execute](../../crates/app/src/driver.rs) 在同一步内可以多次请求模型。以读者为例，第一次请求得到 `workspace_read`，驱动调用普通工具，追加配对结果，然后再次请求模型。第二次得到文字，驱动才向调度器交回 `Finish`。这次执行占用一个调度步骤、两次模型调用。

涉及团队状态的操作必须单独出现在一次模型回复里。驱动将它解析为 `Action` 交给调度器，释放这次执行占用的并行名额。即使 `limits.parallel = 1`，正在等孩子的父任务也不会独占唯一的执行名额。

| 动作 | 调度器提交后的典型结果 |
| --- | --- |
| `Spawn` | 校验整批角色和容量，分配 ID，父级收到 `Spawned` 回执后可继续执行 |
| `Fork` | 传统 `delegate` 路径，默认创建子任务并进入 `Joining` |
| `Wait`、`Join` | 前者等待消息，后者等待活跃子任务结束。新的业务消息可使成员提前就绪 |
| `Send`、`Inspect`、`Cancel` | 按路由权限操作，回执包含结果或拒绝原因。`Sent` 只确认消息已入队 |
| `Finish` | 没有后到消息和活跃子任务才进入 `Done`。否则重新就绪或等待子任务 |
| `Record(memory, action)` | 让一次驱动私有状态变更与动作一同提交，不能嵌套 |

模型能否提出操作由 [team::tools 与 parse](../../crates/app/src/team.rs) 负责。目标是否可见、能否撤销、是否还有可用成员名额由 [Snapshot 的路由实现](../../crates/agent/src/routing.rs) 再次检查。宿主持有的 `Handle` 权限更大，不应把它作为普通工具交给模型。

## 读者为什么没有吞掉新消息

以 [team.py](../../scripts/team.py) 中的 `/send 2 approved` 为例。

1. 派发读者时，调度器记录 `in_flight[2] = 0`，表示读者看到的邮箱为空。保存快照后才启动驱动。
2. 运行中收到用户输入，调度器追加 `User("approved")`，落盘后确认。此时 Agent 2 仍在执行，不会立即再启动第二个副本。
3. 原来的 `Finish("superseded")` 返回。内部 `Snapshot::commit` 只移除派发时看见的前缀，长度为零，所以新消息还在。
4. 读者重新进入 `Ready`。下一步既能看到上一轮模型交互，也能看到该用户消息，最终提交 `approved`。

### 从一次汇合倒查触发源

打开 Studio 的「运行事件」并进入「调度链路」。选择汇合后的主成员派发，点击来源可定位到前一次委派及各成员的完成记录。内存队列当前长度、在途数量和就绪数量分别见 `inbox`、`active` 和 `ready`。步骤的 `elapsed_ms` 包括模型、工具和审批等待，不能直接当作推理耗时。

在终端执行 `cargo run --locked -p x-app -- schedule .runs/demo.json` 或通过带本机授权的 `GET /api/sessions/{id}/schedule` 读取同一组记录。[调度器](../../crates/agent/src/observe.rs)只提供动作和结果摘要，[Journal](../../crates/app/src/journal/schedule.rs)将摘要与快照在同一事务中提交。每个派发的 `causes` 保留直接来源的事件及 Trace、Span ID。运行中到达的消息在下一次派发消费。分支只继承选定回答时已有的记录。旧数据库缺少调度记录时可切换到「原始事件」。跨会话的人工转交没有自动建立分布式父子关系。

恢复时调度器优先处理已有的派发预留，再按完成轮次和 ID 排序。预留的步骤不重复扣减预算。[恢复章节](Persistence.md) 说明模型或工具请求能否复用。

## 排障时区分三种状态

- **暂停与等待**。暂停是独立标志，阻止后续派发。恢复调度不会单独唤醒一个等待消息的成员，必要时发送消息。所有控制句柄都释放且没有工作可做时，团队可能返回未完成快照。
- **成员失败与调度失败**。驱动返回错误通常结算为 `Status::Failed`，同时取消该分支的未完成后代。此时 `Team::run` 仍可能返回 `Ok(snapshot)`。存储失败或任务 panic 则可能使整次运行返回 `Err`。
- **控制确认与状态订阅**。控制消息通过有界 MPSC 队列提交，单独确认处理结果。订阅使用 watch，慢消费者可能跳过中间状态。查看调用次序应使用 [trace](Persistence.md)。

运行 `cargo test --locked -p x-agent`，重点看[路由和恢复](../../crates/agent/tests/routing.rs)与[并发控制](../../crates/agent/tests/team.rs)。操作员命令见[团队控制手册](../team.md)。

下一章 · [模型适配、协商与回放](Model.md)
