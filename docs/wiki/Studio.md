# 本地会话台

[首页](Home.md) · [会话 API](Sessions.md) · [持久化](Persistence.md)

Studio 是一个本机单用户网页。Rust 可执行文件内嵌 HTML、CSS 和 JavaScript。运行时无需 Node.js 或单独的前端开发服务器。

## 第一次在 Mac 上运行

从仓库根目录执行。需要 Rust stable、C 编译器和 Python 3.10+。首次编译需要下载依赖。

```sh
python3 scripts/studio_demo.py
```

打开终端打印的完整本机链接。第一次测试可以依次做三件事。

1. 选择「整理发布清单」，发送后等待状态变成「已完成」。页面会显示本地回显。
2. 输入第二句话。看到「第 2 轮」表示模拟服务收到之前的历史。打开右上角的 Agent 和事件面板，查看成员和检查点记录。
3. 新建另一条会话，再从侧栏切回。刷新页面后点选原会话可重新加载历史。按 Ctrl+C 退出时演示目录清除。

[演示脚本](../../scripts/studio_demo.py) 启动临时回环服务，使用真实的调度器、HTTP 客户端和 SQLite 存储。模型只做回显，不需要密钥或预先启动 8080 服务。演示配置未授权委派或外部工具。

## 使用真实模型并跨启动保留对话

```sh
zsh scripts/studio.zsh
```

[启动脚本](../../scripts/studio.zsh) 读取 `DEEPSEEK_API_KEY`，没有设置时在终端隐藏输入。密钥只传给本地服务。使用 [DeepSeek 配置](../../profiles/deepseek.json)，会产生真实请求和可能的费用。会话存放在 `.runs/studio-deepseek`。以后重启同一命令并打开新链接即可看见原会话。默认配置只聊天，不允许调用工具。

已有其他兼容配置时可以直接运行以下命令。这个例子要求本机 8080 已有模型服务。通用入口读取 `X_KERNEL_API_KEY` 和可选的 `X_KERNEL_WORKER_KEY`。

```sh
cargo run --locked -p x-studio -- profiles/chat.json .runs/studio-local
```

第三个位置参数可以指定本地端口，省略时动态分配。每种配置建议使用独立目录。侧栏只发现该目录下符合 Studio ID 规则的数据库。已有 CLI 命名的检查点继续使用 CLI 管理。

## 操作取决于会话状态

| 页面状态 | 可用操作 | 实际效果 |
| --- | --- | --- |
| 运行中、等待消息 | 选择成员，发送补充信息、暂停、取消 | 通过 Handle 定向入队。发给子成员的消息不会出现在根聊天记录中 |
| 已暂停 | 继续或补充消息 | 暂停阻止下一次派发，已发出的模型请求可能完成 |
| 已完成 | 继续追问 | 用同一目录下的历史和剩余预算启动下一轮 |
| 待恢复 | 恢复 | 显式重建运行时。如果外部调用结果未知，会停止并提示核对 |
| 失败、已取消 | 查看记录或新建 | 保留原会话，不在后台重试 |

按 Enter 发送，Shift+Enter 换行。界面轮询会话状态，显示已提交的回答。即使用流式模型配置，页面也不会逐字展示增量。新建会话只切换编辑区，旧任务仍可在后台执行。

## 从一次点击读到后台代码

| 接口 | 请求与响应 | 实现 |
| --- | --- | --- |
| `GET /api/sessions` | 模型名和按更新时间排列的会话摘要 | [Studio::open 与 list](../../crates/studio/src/sessions.rs) |
| `POST /api/sessions` | 发送 `{"text":"任务"}` 得到随机 ID | [create](../../crates/studio/src/api.rs) 调用 `Application::session` |
| `GET /api/sessions/{id}` | 消息、成员、累计用量和经过筛选的错误提示 | `detail` 读取 Journal，成员仅暴露 AgentInfo |
| `POST /api/sessions/{id}` | 例如 `{"action":"send","agent":1,"text":"补充说明"}` | `control` 按状态选择在线控制、追问或恢复。其他动作有 `pause`、`resume`、`cancel`、`restore` |
| `GET /api/sessions/{id}/trace` | 运行事件数组 | `trace` 读取事件，不返回模型请求正文 |

[浏览器代码](../../crates/studio/web/app.js) 用请求序号防止旧响应覆盖已切换的会话。服务启动时由 [Studio::open](../../crates/studio/src/sessions.rs) 独占目录，载入摘要，不自动发起模型请求。`Studio::start` 先取得运行名额，准备 Session 后保留控制句柄，后台执行，退出时回收句柄和名额。最多同时运行 8 个会话，单个会话内部的并发由配置决定。

## 使用边界与排障

- [HTTP 入口](../../crates/studio/src/main.rs) 仅绑定 IPv4 回环地址，校验 Host 与浏览器 Origin。启动链接包含临时令牌，页面读取后移除地址栏片段，API 使用 Bearer 认证。不要分享链接、转发端口或部署到公网。
- 只加载可信配置。配置可以启动本地 MCP 子进程。数据库、控制台输出和模型最终回答可能包含敏感内容。
- 页面提示无法授权时，重新打开本次启动的完整链接。看到连接被拒绝时，先区分浏览器连接 Studio 和 Studio 连接模型服务两段。前者检查本地进程，后者检查配置中的 endpoint。
- 运行正常但没有团队成员时，核对配置是否开放团队动作。要验证真实的多成员调度，可先运行 [团队联调](../../scripts/team.py)。

返回 [章节目录](Home.md) · 继续阅读 [工程验证与维护](Maintenance.md)
