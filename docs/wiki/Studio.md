# 本地会话台

[首页](Home.md) · [会话 API](Sessions.md) · [持久化](Persistence.md)

Studio 是一个本机单用户网页。前端采用 React 19、TypeScript、TanStack Query 和 Vite，依赖由 pnpm 管理。Rust 可执行文件内嵌编译好的页面和开发文档。运行时无需 Node.js 或单独的前端开发服务器。

## 直接测试构建产物

在 [Studio packages](https://github.com/lanqiu777/x-kernel/actions/workflows/studio.yml) 的成功运行中，按平台下载 macOS Apple Silicon、macOS Intel 或 Linux x64 包。解开外层 ZIP，在解压目录执行 `shasum -a 256 -c *.sha256`，校验通过后解开 tar.gz。Mac 上可以用 `uname -m` 确认 CPU。产物没有 Apple 开发者签名或公证。进入内层目录，运行 `./x-studio --demo`，再用浏览器打开终端中的完整链接。

1. **实时预览**。发送一条任务。模拟模型按固定流程演练发布，根 Agent 生成文字时，临时预览会持续增长。最后只展示调度器确认的回答。任意问题都会运行同一演练。
2. **Agent 拓扑**。点右上角的 Agent，展开根节点的两名工作成员。支持按角色和编号搜索。成员仍在活动时可以选作消息接收者。
3. **工具时间线**。点击某个成员的「查看调用」或独立的工具入口。演示会记录一次 delegate 提交和两次真实 workspace_read 调用。筛选成员、名称和状态，查看开始时间、耗时和并发关系。团队动作的「已提交」表示驱动交给了调度器，实际完成状态以成员为准。
4. **会话分支**。再发一句话，完成后在第一条回答下点击「从这里分支」，给新分支命名。它只包含第一轮。独立追问后，点「返回原会话」对比两边记录。分支不会撤销已经发生的外部操作。

`--demo` 不读取模型密钥，正常退出会删除临时会话。要持久使用真实模型，可设置 `DEEPSEEK_API_KEY` 后执行 `./x-studio --deepseek`。这个内置快捷方式请求流式回复，调用可能计费。团队能力需另行配置。通用入口仍接受可信的配置文件。

## 从源码启动单成员回显演示

从仓库根目录执行。需要 Rust stable、C 编译器和 Python 3.10+。首次编译需要下载依赖。

```sh
python3 scripts/studio_demo.py
```

打开终端打印的完整本机链接。第一次测试可以依次做三件事。

1. 选择「整理发布清单」，发送后等待状态变成「已完成」。页面会显示本地回显。
2. 输入第二句话。看到「第 2 轮」表示模拟服务收到之前的历史。打开右上角的 Agent 和事件面板，查看成员和检查点记录。
3. 新建另一条会话，再从侧栏切回。在同一标签页刷新时会尝试恢复当前会话。按 Ctrl+C 退出时演示目录清除。

[演示脚本](../../scripts/studio_demo.py) 启动临时回环服务，使用真实的调度器、HTTP 客户端和 SQLite 存储。模型只做回显，不需要密钥或预先启动 8080 服务。演示配置未授权委派或外部工具。

## 会话与文档导航

- 输入区按 Enter 发送，Shift+Enter 换行。切换会话或目标成员时，未发送的草稿暂存在当前页面内存，刷新后清除。
- Mac 上用 ⌘K 搜索会话标题，用 ⇧⌘O 打开新会话。其他键盘用 Ctrl 替换 ⌘。右上角可切换深浅主题。
- 左下角的「开发者 Wiki」打开随当前二进制打包的首页与九章文档。章节之间的跳转在本地完成，源码链接会打开 GitHub。Mermaid 代码块保留为文本，查看渲染图可点「在 GitHub 查看」。
- 助手回答支持 Markdown、表格、代码块和复制。外部图片不自动加载，模型输出中的 HTML 不会作为网页执行。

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

页面通过带 Bearer 请求头的 fetch 订阅 SSE 流，预览根成员的公开文本增量。非流式模型只能在响应结束时提供正文。状态与调用记录另行刷新，预览断线时自动重连，不重发任务。新建会话只切换编辑区，旧任务仍可在后台执行。

## 从一次点击读到后台代码

| 接口 | 请求与响应 | 实现 |
| --- | --- | --- |
| `GET /api/manual` | 首页和章节的 Markdown 正文 | `manual` 只返回编译时指定的文档 |
| `GET /api/sessions` | 模型名和按更新时间排列的会话摘要 | [Studio::open 与 list](../../crates/studio/src/sessions.rs) |
| `POST /api/sessions` | 发送 `{"text":"任务"}` 得到随机 ID | [create](../../crates/studio/src/api.rs) 调用 `Application::session` |
| `GET /api/sessions/{id}` | 消息、成员、累计用量和经过筛选的错误提示 | `detail` 读取 Journal，成员仅暴露 AgentInfo |
| `POST /api/sessions/{id}` | 例如 `{"action":"send","agent":1,"text":"补充说明"}` | `control` 按状态选择在线控制、追问或恢复。其他动作有 `pause`、`resume`、`cancel`、`restore` |
| `GET /api/sessions/{id}/stream` | reset、append、end 帧 | [预览服务](../../crates/studio/src/stream.rs) 只保留当前根模型轮次的前 128 KiB，长回答最终以数据库为准 |
| `GET /api/sessions/{id}/tools` | 按调用顺序展示名称、成员、状态和毫秒时间 | [Journal::timeline](../../crates/app/src/journal/timeline.rs) 不返回输入、输出、原始异常 |
| `POST /api/sessions/{id}/fork` | `{"name":"备选方案","answer":1}` 返回新 ID | 只接受完成会话中 fork_points 提供的回答序号，省略序号取最新 |
| `GET /api/sessions/{id}/trace` | 运行事件数组 | `trace` 读取事件，不返回模型请求正文 |

[请求层](../../crates/studio/frontend/src/api.ts) 用查询类型和会话 ID 区分缓存，切换会话时取消旧的读取请求。修改状态的请求关闭自动重试，以免重复投递。服务启动时由 [Studio::open](../../crates/studio/src/sessions.rs) 独占目录，载入摘要，不自动发起模型请求。`Studio::start` 先取得运行名额，准备 Session 后保留控制句柄，后台执行，退出时回收句柄和名额。最多同时运行 8 个会话，单个会话内部的并发由配置决定。

## Rust 如何嵌入前端

[Vite 配置](../../crates/studio/frontend/vite.config.ts) 输出到 web 目录。[build.rs](../../crates/studio/build.rs) 在 Cargo 编译时递归收集允许的文件类型，生成静态路径表和 `include_bytes!` 表达式。请求经 [assets::serve](../../crates/studio/src/assets.rs) 精确匹配，不会从运行目录寻找页面或打开任意文件。Wiki 仍使用 `include_str!` 编入同一程序。

在仓库根目录执行 `python3 scripts/package_studio.py` 可复现 [Actions 构建](../../.github/workflows/studio.yml)。需要 Node 24、pnpm、Python 和 Rust 工具链。脚本检查前端构建一致性、编译 release、解压后在空目录执行 [独立验收](../../scripts/accept_studio.py)，通过后生成 dist 下的平台包和校验文件。已有 Rust 依赖缓存时，`--offline` 可直接使用仓库中已编译的页面。

## 修改前端

仓库保留 [React 入口](../../crates/studio/frontend/src/main.tsx) 和 Vite 编译结果。只运行 Studio 不需要前端工具链。开发时使用 Node.js 24 和 pnpm 10.34.10，在仓库根目录执行以下命令。

```sh
cd crates/studio/frontend
pnpm install --frozen-lockfile
pnpm test
pnpm build
cd ../../..
cargo build --locked -p x-studio
```

[App](../../crates/studio/frontend/src/App.tsx) 管理选中的会话、目标成员、草稿、主题和弹窗。[Composer](../../crates/studio/frontend/src/Composer.tsx) 根据状态选择可用动作。[文章组件](../../crates/studio/frontend/src/Article.tsx) 复用 Markdown 渲染，只有可信文档可以解析仓库内的相对路径。

需要热更新时，先运行 Studio，记下它打印的端口。在前端目录另开终端，用实际端口替换示例中的 41234，执行 `STUDIO_PORT=41234 pnpm dev`。在浏览器将原链接端口改为 Vite 输出的端口，保留地址末尾的令牌。代理只转发本机 API。只在可信的开发环境使用临时令牌。关闭开发服务后重新构建前端并重启 Rust 程序。

`pnpm format` 统一源码格式，`pnpm check` 校验格式、单元测试、类型和构建产物。提交时把源码、锁文件和生成的 `crates/studio/web` 一同暂存，再运行检查。修改 Wiki 正文只需要重新构建 Rust。新增章节时同步更新 [manual](../../crates/studio/src/api.rs) 的列表以及测试。

## 使用边界与排障

- [HTTP 入口](../../crates/studio/src/main.rs) 仅绑定 IPv4 回环地址，校验 Host 与浏览器 Origin。启动链接包含临时令牌，页面读取后移除地址栏片段，API 使用 Bearer 认证。不要分享链接、转发端口或部署到公网。
- 只加载可信配置。配置可以启动本地 MCP 子进程。数据库、控制台输出和模型最终回答可能包含敏感内容。
- 页面提示无法授权时，重新打开本次启动的完整链接。看到连接被拒绝时，先区分浏览器连接 Studio 和 Studio 连接模型服务两段。前者检查本地进程，后者检查配置中的 endpoint。
- 运行正常但没有团队成员时，核对配置是否开放团队动作。要验证真实的多成员调度，可先运行 [团队联调](../../scripts/team.py)。

返回 [章节目录](Home.md) · 继续阅读 [工程验证与维护](Maintenance.md)
