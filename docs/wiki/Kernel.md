# 插件装配与生命周期

[首页](Home.md) · [架构地图](Architecture.md) · [扩展开发](Extensions.md)

从 [shared 示例](../../examples/shared.rs) 出发。消息总线上有全局监控、成员 A 和成员 B。关闭 A 后，系统应撤销 A 的订阅并停止它的任务，监控和 B 仍然能收到下一条消息。这个要求决定了**服务依赖与资源归属必须分别声明**。

## 读源码的顺序

1. 从[公共接口](../../src/lib.rs)的可运行示例开始。先声明插件提供的类型，再通过子作用域覆盖同一类型，最后检查宿主关闭是否传给子作用域。
2. [依赖解析](../../src/resolver.rs)负责检查清单和计算安装顺序。[整代装配](../../src/generation.rs)承担安装、回滚、发布与关闭。调试依赖错误时先看前者，排查升级后的资源泄漏时先看后者。
3. [增量宿主](../../src/live.rs)管理待激活和失活的实例。[作用域](../../src/scope.rs)管理资源寿命，[事件与守卫](../../src/event.rs)负责通知与拦截。

内核和观测 crate 均启用 `deny(missing_docs)`。增加公开接口时，说明调用前提、资源归属、失败后状态和调用者需要执行的清理。用 `cargo test --locked -p x-kernel --doc` 执行示例，运行 `RUSTDOCFLAGS="-D warnings" cargo doc --locked -p x-kernel -p x-telemetry --no-deps` 检查文档链接。

## 两种宿主如何选择

| 决策 | `Kernel` | `LiveHost` |
| --- | --- | --- |
| 更新单位 | 一组插件生成完整的 `Generation` | 单个定义及其受影响的消费者 |
| 缺少必需服务 | 拒绝装配 | 依赖方进入 `Pending` |
| 旧资源的回收时机 | 成功后把旧代交还调用者，可等待旧请求结束 | 发布新状态后立即逆序回收失活实例 |
| 适合场景 | 明确的启动配置、整组切换 | 长期运行的宿主，需要启停或替换单个插件 |

两种宿主都使用编译进程序的 `Plugin` 实现。若只希望配置选择实例，可以用 [`Catalog<C>`](../../src/catalog.rs) 注册工厂，再由 `mount` 调用 `Kernel::replace`。工厂保持无副作用，资源申请放在 `install` 中，才能参与回滚。

## 从声明到注册

摘自 shared 示例的监控插件。它声明需要消息总线，并把订阅登记在自己的作用域上。

```rust
use x_kernel::{Context, Event, Manifest, Plugin, Result, async_trait};

struct Monitor;

#[async_trait]
impl Plugin for Monitor {
    fn manifest(&self) -> Manifest {
        Manifest::new("monitor").requires::<Event<String>>()
    }

    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.require::<Event<String>>()?
            .on(ctx.scope(), |s| println!("monitor: {s}"))
    }
}
```

即使把 `Monitor` 放在消息插件前面，依赖解析仍会先安装提供 `Event<String>` 的插件。只在 `install` 中查询服务、却漏掉 `requires` 声明，会被 `Context` 拒绝。

| 调用位置 | 接口 | 约束 |
| --- | --- | --- |
| 生成清单 | `Manifest::requires`、`optional`、`provides` | 可选服务有提供者时也参与排序和环检测 |
| 安装期间 | `Context::require`、`optional`、`provide` | 声明的输出必须实际注册。同一服务类型只能有一个提供者 |
| 应用取用 | `Generation::service::<T>()` | 从已发布的服务表取出 `Arc<T>`，代已关闭或服务不可用会报错 |
| 局部覆盖 | `Scope::provide`、`service`、`fork` | 查找从本层向父级进行，子作用域可遮蔽继承值，同层禁止重复绑定 |

[服务表](../../src/lib.rs) 以 Rust 类型的 `TypeId` 为键。插件名用于标识定义，无法区分两份同类型的服务。若业务需要区分角色，可使用独立包装类型，或像 [Models](../../crates/model/src/registry.rs) 那样注册一个服务，再由它管理多个命名实例。

## 谁创建了 Runtime

[x-app 的 Loop 插件](../../crates/app/src/lib.rs) 读取 `Models` 和工具 `Registry`，将模型、工具、策略与日志组合为 `ModelDriver`，再以 `Arc<dyn Driver>` 构造 `Runtime`。它委托 [Runtime::install](../../crates/agent/src/lib.rs) 校验限制并调用 `ctx.provide`。

因此，`generation.service::<Runtime>()` 读取的是已装配的服务。创建具体团队的入口是 `runtime.team(state)`。同一代可以共享服务，每个团队独立拥有自己的调度状态。使用持久化驱动时还必须保证每个会话有独立日志。

## 替换失败时哪个版本还活着

1. [Kernel::replace](../../src/generation.rs) 在安装前检查清单，按依赖顺序将服务写入候选代。候选插件安装失败会触发回滚，旧代保持有效。
2. 发布成功后，`replace` 返回 `Ok(Some(old))` 或首次安装的 `Ok(None)`。需要保留旧请求时，宿主应持有 `old`，待请求结束后显式调用 `old.shutdown().await`。
3. [LiveHost::apply](../../src/live.rs) 对未关闭的实例比较插件对象及其全部输入的 `Arc` 身份，未变化则复用。改变服务内部字段不会自动触发消费者重装。
4. `LiveHost` 报出 `CommittedCleanupError` 时，新状态已经生效。此时应排查旧资源回收失败的原因，直接重试替换可能重复副作用。

候选实例与旧实例存在短暂重叠。监听端口等独占资源最好由稳定的独立服务持有。回滚只能执行已经登记的清理，不能自动撤销外部系统里的写操作。

## 作用域关闭的顺序

[Scope::close](../../src/scope.rs) 首先请求取消，然后逆序关闭子作用域，等待受管任务，最后逆序执行 `defer` 登记的清理。并发关闭者等待同一次回收。刚取得资源就应登记清理，避免在下一步安装失败时留下未托管资源。

作用域内的任务或清理函数不能等待自身作用域关闭。仍持有服务的 `Arc` 只能延长对象存活时间，无法维持已关闭的任务和订阅。同步事件按监听快照派发，撤销不会中断已开始的广播。

## 验证

```sh
cargo run --locked --example shared
cargo run --locked --example live
cargo test --locked -p x-kernel --test lifecycle --test live
```

第二个[示例](../../examples/live.rs) 可观察到消费者先挂起，随后显示并发上限 2，替换配置后显示 8。进一步阅读[增量更新契约](../plugins.md)、[生命周期测试](../../tests/lifecycle.rs)和[增量回滚测试](../../tests/live.rs)。

下一章 · [团队调度与执行驱动](Runtime.md)
