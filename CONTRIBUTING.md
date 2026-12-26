# 工程约定

## 改动边界

1. 根包保持通用。模型、任务、文件访问和进程管理属于扩展包。
2. 共享状态按 Generation 划分。不要在插件工厂内获取资源，资源在 install 中获取并立即登记回收。
3. 服务通过类型识别。重复角色使用独立包装类型或显式注册表。插件不得持有可变注册表跨越 await。
4. 观察使用 Event。需要控制返回值时使用 Hook 的 first、serial、parallel、check 或 transform。事件分发只复制监听器快照，执行回调时不持锁。parallel 面向短同步工作，会占用 Tokio 阻塞线程池。
5. 给新的协议行为提供最小化、去敏后的固定样本。至少检查完整、分片、中断和能力不足的情况。
6. 不将工作目录中的配置当作默认授权。禁止提交密钥、真实会话和原始供应商日志。

## 验证

```sh
bash scripts/check.sh
```

脚本依次执行 rustfmt、Clippy、全工作区测试、构建、内核样例、离线报告样例、HTTP 合约和多 Agent 集成测试。需要标准 target/debug 输出路径。Python 只使用标准库。

针对单一模块可执行 `cargo test --locked -p x-agent`。测试并发行为时使用 Barrier、Notify 和明确的超时，避免依据固定睡眠判断顺序。新增依赖时同时提交 Cargo.lock 并说明跨包影响。

## 可参考的测试

- [生命周期和装配失败](tests/lifecycle.rs)
- [并发、暂停、引导与恢复](crates/agent/tests/team.rs)
- [原生消息回传与流式分片](crates/model/tests/protocols.rs)
- [工具授权与撤销](crates/tools/tests/permissions.rs)
- [本地 HTTP 四协议测试](scripts/transport.py)
- [从 CLI 到 MCP 进程的完整流程](scripts/smoke.py)
- [增量插件更新与回滚](tests/live.rs)
- [角色路由与派发预留](crates/agent/tests/routing.rs)
- [MCP 版本、授权、取消与错误处理](crates/tools/tests/mcp.rs)
- [实时引导与角色隔离](scripts/team.py)
- [调用日志和进程中断](scripts/recovery.py)
- [Python SDK 子进程测试](sdk/python/check.py)

## 会话与文档

保持 CLI 和 Studio 共用 [Application 与 Session](docs/wiki/Sessions.md) 的执行语义。运行中的控制必须经由 Handle 进入调度器。页面只应消费明确选择的字段，不应直接序列化整个 Snapshot、模型历史或原始错误。

公开入口、配置和故障语义有变化时，同步维护 [中文 Wiki](docs/wiki/Home.md)。执行 `python3 scripts/wiki.py --check` 核对目录和链接。按模块选择测试或导出到原生 Wiki 时参考[维护指南](docs/wiki/Maintenance.md)。
