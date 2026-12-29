# 工具、技能与扩展

[首页](Home.md) · [插件生命周期](Kernel.md) · [团队调度](Runtime.md)

如果只想让读者查看一份文档，在工作区显式列出该文件就够了。需要计算一组数的最大值，可以为现有 Python 函数注册工具。两者都无需修改模型协议或调度器。

## 选哪种扩展点

| 需求 | 入口 | 谁触发它 |
| --- | --- | --- |
| 随宿主安装服务并管理资源 | [Plugin](../../src/lib.rs) | 内核依据依赖顺序安装，作用域负责回收 |
| 在 Rust 中实现具名操作 | [Tool::call 与 Registry::register](../../crates/tools/src/lib.rs) | 通过权限与参数检查后由驱动调用 |
| 使用现有子进程或 Python 函数 | [ServerConfig](../../crates/tools/src/rpc.rs) 与 [Python SDK](../sdk.md) | 宿主启动服务并发现目录，模型只能调用被授权的条目 |
| 为特定角色提供任务说明和参考资料 | [Skills](../../crates/tools/src/skills.rs) 与 [Library](../../crates/app/src/library.rs) | 启动时加载指定正文，或由模型调用 `load_skill` 按需读取 |
| 在执行前拒绝操作或观测用量 | [DriverHooks](../../crates/app/src/hooks.rs) | 驱动在相应调用边界触发已注册的监听器 |

## 给每个会话安装一个 Rust 插件

[会话扩展 SDK](../../crates/app/src/sdk.rs) 导出 `Application`、`ToolPlugin`、`Spec`、`Registry`、`Plugin` 和作用域接口。下面的函数只给主成员注册一个计数工具。还需在配置的 `allow` 中加入 `characters`，并使用支持工具调用的模型。

```rust
use x_app::sdk::{Application, Result, ToolPlugin, Spec};
use serde::Deserialize;
use serde_json::json;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input { text: String }

fn install(app: Application) -> Application {
    app.with_plugin(|| {
        Ok(ToolPlugin::new("editor").root_handler(
            Spec {
                name: "characters".into(),
                description: "Count Unicode scalar values.".into(),
                schema: json!({"type":"object","required":["text"],
                    "properties":{"text":{"type":"string"}},"additionalProperties":false}),
            },
            |args: Input| async move { Ok(args.text.chars().count()) },
        ))
    })
}
```

`with_plugin` 保存工厂，每个活动会话单独构建实例。需要给获准的子成员使用时选 `handler`。实现自身策略和超时可用 `tool`，要提供服务或钩子则实现 `Plugin`。恢复时由宿主重新提供相同的可信工厂，配置文件不能自行加载本机动态库。

执行 `cargo test --locked -p x-app --test extensions` 检查作用域回收、守卫、重复注册和克隆隔离。运行 `cargo test --locked -p x-app --doc` 编译 SDK 示例。

## 示例 · 给两个角色不同的工具

以下字段合并到已有模型配置中。请将 Python 可执行文件换成本机可信的绝对路径，并在仓库根目录运行。

```json
{
  "team": true,
  "delegate": true,
  "workspace": {"files": {"notes": "README.md"}},
  "servers": [{
    "name": "stats",
    "executable": "/usr/bin/python3",
    "args": ["-B", "sdk/python/example.py"]
  }],
  "allow": ["workspace_read", "stats__summarize"],
  "roles": {
    "worker": {},
    "reader": {"allow": ["workspace_read"]},
    "stats": {"allow": ["stats__summarize"]}
  }
}
```

[统计插件](../../sdk/python/example.py) 中的 `@server.tool` 注册了 `summarize`。服务别名和远程工具名以双下划线连接。向 `stats__summarize` 传入 `{"values":[3,7]}` 会得到包含 `count=2` 和 `value=7` 的结果。

全局允许名单限定普通工具的范围，主角色也能使用其中的工具。显式角色还要通过自己的 `allow`。上例中的 `worker: {}` 关闭默认工作角色的工具和团队权限。若省略整个 worker 条目，它会继承全局设置。手动转发的消息仍可能携带文件内容，角色授权无法代替数据隔离。

## 让两个会话各读一份项目

假设主项目位于 `/src/x-kernel`，另一份检出位于 `/src/next`。两份目录都有 `README.md` 和 `docs/runtime.md`。启动后，为两个新会话分别选择默认工作区和 `next`。

```sh
./x-studio /src/x-kernel/profiles/team.json --workspace next=/src/next
```

| 资源 | 默认会话 | 选择 next 的会话 |
| --- | --- | --- |
| `workspace_read` 的 `guide` | `/src/x-kernel/README.md` | `/src/next/README.md` |
| `workspace_read` 的 `runtime` | `/src/x-kernel/docs/runtime.md` | `/src/next/docs/runtime.md` |
| 技能目录 | `/src/x-kernel/fixtures/skills` | `/src/x-kernel/fixtures/skills` |

1. [Application::from_file](../../crates/app/src/profile.rs) 解析配置文件的真实位置。配置位于 `profiles/` 时，工作区文件和技能目录基于其上一级。其他配置使用所在目录。启动位置只影响命令行中给出的相对路径，例如会话数据目录。MCP 子进程的参数按原样传递。
2. `Application::with_workspace` 创建独立配置。在 Unix 上，[WorkspaceRoot](../../crates/tools/src/workspace/root.rs) 为目标目录保持打开的文件描述符，逐层拒绝符号链接，不改变进程工作目录。新目录只能复用原有别名，无法扩展权限。绝对路径、`..` 和含有外部 MCP 服务的配置不能切换目录。
3. 每次执行前，宿主重新核验文件，生成[只读快照](../../crates/tools/src/workspace.rs)。同一次执行内的角色共享快照，执行中的文件改动会在下次挂载时体现。目录限制仅作用于工作区工具。用户手动转发的文字仍可能包含另一份项目的内容。

从 `/tmp` 运行团队示例时，若启动报告找不到文件，检查终端中显示的别名和完整路径。若会话开始后报告连接失败，请检查模型服务。示例配置默认访问本机 8080 端口，也可以在 Studio 选择支持工具调用的模型。

## 一次普通工具调用经过哪些检查

1. [ModelDriver::prepare](../../crates/app/src/driver.rs) 将 `Registry::list` 与角色授权取交集，检查保留名称，再加入团队动作和技能入口。
2. 模型返回调用后，驱动校验工具名确实在本次请求公开的清单中。团队动作交给调度器处理，技能由应用层读取，这两类操作均绕开普通工具注册表。
3. 普通工具先经过 `DriverHooks.before`，再查询会话日志。命中已保存结果时直接复用。需要实际执行时，`Registry::invoke` 再查全局授权，按[支持的 Schema 子集](../../crates/tools/src/schema.rs) 校验输入，调用 `Registry.guards`，然后在超时限制内执行。
4. 工具完成或超时后，`Registry.completed` 发布工具名与成功标志。权限或输入校验失败等提前返回的路径不会产生这条完成通知。

`Registry::permit` 会替换整份允许名单，不会中止已经开始的操作。工具注册绑定到传入的 `Scope`，关闭该作用域会移除对应注册。

## 在运行前添加一个守卫

下面的嵌入示例禁止本会话中的 `spawn`。将它放到依赖 x-app、x-kernel 和 anyhow 的 Rust 宿主中，在 `session.run()` 之前调用。若还要禁止传统委派，需同时限制 `delegate`，或直接关闭配置中的委派能力。

```rust
use anyhow::{Context, Result, ensure};
use x_app::{DriverHooks, Operation, Session};
use x_kernel::Scope;

fn deny_spawn(session: &Session) -> Result<Scope> {
    let generation = session.generation().context("inactive session")?;
    let hooks = generation.service::<DriverHooks>()?;
    let owner = generation.fork()?;
    hooks.before.on(&owner, |call| {
        ensure!(
            !matches!(&call.operation, Operation::Team(name) if name == "spawn"),
            "spawn disabled for this session"
        );
        Ok(())
    })?;
    Ok(owner)
}
```

保留返回的作用域，若要提前撤销监听就调用 `owner.close().await`。守卫拒绝会使当前驱动步骤失败。希望模型提前知道某项能力不可用时，应优先修改角色配置。驱动守卫只接收元数据，检查工具参数要使用注册表守卫。

## 信任与故障边界

- [工作区](../workspace.md) 按配置加载只读快照。角色共享同一份文件集合，授权 `workspace_find` 也会泄露匹配位置。
- [MCP stdio](../mcp.md) 的 `servers` 配置即启动授权，即使普通工具允许名单为空，服务也可能被启动。子进程清空环境变量，仍保留操作系统授予的文件和网络权限。目录在装配时确定，传输损坏或收发中取消后需重新装配。
- [技能配置](../providers.md) 的依赖需要明确授权。发现阶段解析元数据，按需读取时再次校验权限，引用必须预先声明。技能内容本身不执行脚本。

用 `python3 sdk/python/check.py` 验证子进程协议，用 `cargo test --locked -p x-tools` 检查撤权、参数、资源和取消，再运行 [team.py](../../scripts/team.py) 验证跨层协作。

下一章 · [应用装配与会话 API](Sessions.md)
