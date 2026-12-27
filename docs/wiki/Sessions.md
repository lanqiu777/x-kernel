# 应用装配与会话 API

[首页](Home.md) · [架构地图](Architecture.md) · [恢复语义](Persistence.md) · [会话台](Studio.md)

假设同一个桌面应用打开两个聊天窗口。两边可以共用模型配置，却不能共用邮箱、调用计数或插件子进程。再考虑同一窗口追问第二句，旧的执行任务已经退出，但上一轮对话需要保留。这两个场景决定了三个对象的寿命。

| 对象 | 建议寿命 | 拥有什么 |
| --- | --- | --- |
| [Application](../../crates/app/src/application.rs) | 每份可信配置一个，可克隆 | 通过预检的配置和创建时读取的凭据 |
| [Session](../../crates/app/src/execution.rs) | 从准备一次执行到执行结束 | 活跃时独占一套 Kernel、Team、Handle、检查点实现和可选写锁。已完成的恢复只携带快照 |
| [Journal](../../crates/app/src/journal.rs) | 逻辑会话持久保存，按需打开 | 快照、外部调用结果、模型历史、公开回答边界、运行事件 |

**同一条持久对话可以先后创建多个 Session。** 每个 Session 只执行一次。Studio 把一个稳定 ID 映射到一个检查点路径，交给 SDK 判断能否新建、恢复或追问。

## 从原来的 main.rs 追到实际执行

现在可以从 [main.rs 的 run](../../crates/app/src/main.rs) 逆向阅读。CLI 只判断命令、连接控制台并展示根 Agent 结果。原先挤在入口函数里的决策有以下归属。

| 要回答的问题 | 方法 | 设计约束 |
| --- | --- | --- |
| 配置能否使用 | `Application::from_file` → `new` → [Config::plan](../../crates/app/src/preflight.rs) | 在启动插件前检查配置。可用 `with_keys` 显式设置凭据。预检不探测网络 |
| 是新任务还是已保存任务 | `session`、`resume`、`follow_up` | 在持有写锁时决定是否允许改变快照。CLI 用 `resume_from_file` 读取终态时可跳过配置加载 |
| 谁创建模型与工具 | [Config::assemble](../../crates/app/src/lib.rs) | 在会话私有内核中安装服务。共享配置不导致两个会话共享工具进程 |
| 谁建立运行中的控制通道 | `Session::start` → `Generation::service::<Runtime>()` → `Runtime::team` | 按服务类型取出运行时，校验初始快照，得到调度器和可克隆控制端 |
| 谁处理退出 | `Session::run`、`Session::close` | 前者等待团队运行并关闭内核，后者关闭已准备的会话。两者都消费 Session |

这里值得借鉴的是 **将服务发现限制在装配阶段**。调度器接收驱动，驱动接收模型和工具，业务代码无需到全局容器里查找当前会话。修改 CLI 参数不会影响网页入口的任务执行语义。

## 选择入口

| 目的 | 调用 | 行为 |
| --- | --- | --- |
| 单次问答 | `app.run(text).await?` | 内存执行，根 Agent 成功时直接返回字符串 |
| 在内存中定制执行 | `app.ephemeral(text)` | 可注册观察器或取得控制句柄，无跨进程恢复 |
| 新开持久任务 | `app.session(path, text)` | 创建初始检查点，拒绝覆盖同路径的 JSON 或数据库 |
| 继续上次工作 | `app.resume(path)` | 未完成时继续。终态直接返回原快照，不发模型请求 |
| 给运行中的任务发消息 | `handle.send(Control::User(id, text))` | 交由调度器入队。调用方需要同时驱动 `session.run()` |
| 在成功的回答后追问 | `app.follow_up(path, text)` | 校验历史与预算，写入新消息，然后交给新的 Session 执行 |

下面的代码可以放进使用 Tokio 的 Rust 宿主。依赖 `x-app`、`x-agent` 与 `anyhow`。调用者负责提供可写的私有目录和全新的文件路径。

```rust
use anyhow::{Result, ensure};
use std::path::Path;
use x_agent::Status;
use x_app::{Application, ChatMessage, Journal};

async fn chat(app: &Application, path: &Path) -> Result<Vec<ChatMessage>> {
    let first = app.session(path, "给我一份发布检查清单").await?;
    let state = first.run().await?;
    ensure!(matches!(state.agents[&1].status, Status::Done(_)), "first turn failed");

    let next = app.follow_up(path, "只保留回滚步骤").await?;
    let state = next.run().await?;
    ensure!(matches!(state.agents[&1].status, Status::Done(_)), "follow-up failed");
    Journal::reader(path)?.conversation().await
}
```

[完整示例](../../crates/app/examples/session.rs) 含参数解析。已设置 `X_KERNEL_API_KEY` 时可运行下列示例，会产生真实模型调用。

```sh
mkdir -p .runs
dir=$(mktemp -d .runs/sdk.XXXXXXXX) &&
  cargo run --locked -p x-app --example session -- profiles/deepseek.json "$dir/chat.json" "给我一份发布检查清单" "只保留回滚步骤"
```

## 控制和观察

在调用 `run` 之前取出 `session.handle()`。活跃会话返回 `Some(handle)`，直接读取终态返回 `None`。把执行放进独立任务，再从界面回调调用 `handle.send(...).await`。若先等待发送确认，之后才运行调度器，双方会互相等待。可以参考 [Studio::start](../../crates/studio/src/sessions.rs) 和 [control](../../crates/studio/src/api.rs)。

- `session.snapshot()` 只提供执行前的状态。用 `handle.subscribe()` 获取最新快照，连续变化可能合并。需要回看时读 `Journal::trace()`。
- `session.generation()` 在执行前可取得 [DriverHooks](../../crates/app/src/hooks.rs)。挂载的订阅应由宿主或对应作用域持有，恢复后需要重新安装。
- 丢弃所有控制句柄后，没有可派发任务的团队可以返回。保留一个句柄就能让等待人工输入的团队保持在线。暂停只影响后续派发，取消也无法撤销已经提交的外部操作。
- `Session::run` 成功返回表示拿到了调度结果。应用需要另外检查根状态，区分完成、失败、取消和等待输入。

## 从一条已完成的回答创建分支

[Application::fork](../../crates/app/src/journal/branching.rs) 使用独立的源和目标写锁。调用方传入两个检查点路径、源的公开 ID、分支名和可选的回答序号。创建分支本身不启动插件、不发请求。之后在目标路径上调用 follow_up 即可沿分支继续。

```rust,ignore
let points = Journal::reader(source)?.fork_points().await?;
let answer = *points.first().expect("completed session");
let copy = app.fork(source, destination, "parent-id", "备选方案", Some(answer)).await?;
let state = app.follow_up(destination, "换个方向").await?.run().await?;
```

回答序号从 1 开始，与内部调度回合号分开。追问事务先保存前一条回答对应的完整快照和事件、工具记录上界。分支只向新库复制指定边界内的数据，保留当时的用量和预算。旧版本没有历史快照的回答不提供分支按钮。发布新文件需要目录所在文件系统支持硬链接。这个过程不复制外部服务状态，也不回滚工具副作用。

## 追问时哪些状态会留下

只有全部成员已结束、根成功、没有未结派发且保留可用历史时，追问才会重新激活根。原任务仍保留，新问题进入根邮箱。成员记录、累计步骤、每个实例的用量与回合号继续保留。切换模型来源、没有足够历史预算或步骤用尽时，应另开会话。

`follow_up` 返回时新消息已经保存。此后即使调用方尚未运行就退出，下次也应使用 `resume`。重发同一条消息可能造成重复提交。参见 [SDK 回归测试](../../crates/app/tests/sessions.rs)。

下一章 · [持久化与中断恢复](Persistence.md)
