# 本地会话台

[首页](Home.md) · [会话 API](Sessions.md) · [持久化](Persistence.md)

Studio 是一个本机单用户网页。前端采用 React 19、TypeScript、TanStack Query 和 Vite，依赖由 pnpm 管理。Rust 可执行文件内嵌编译好的页面和开发文档。运行时无需 Node.js 或单独的前端开发服务器。

## 直接测试构建产物

在 [Studio packages](https://github.com/lanqiu777/x-kernel/actions/workflows/studio.yml) 的成功运行中，按平台下载 macOS Apple Silicon、macOS Intel 或 Linux x64 包。解开外层 ZIP，在解压目录执行 `shasum -a 256 -c *.sha256`，校验通过后解开 tar.gz。Mac 上可以用 `uname -m` 确认 CPU。产物没有 Apple 开发者签名或公证。进入内层目录，运行 `./x-studio --demo`，再用浏览器打开终端中的完整链接。

1. **实时预览**。发送一条任务。模拟模型按固定流程演练发布，根 Agent 生成文字时，临时预览会持续增长。最后只展示调度器确认的回答。任意问题都会运行同一演练。
2. **Agent 拓扑**。点右上角的 Agent，展开根节点的两名工作成员。支持按角色和编号搜索。成员仍在活动时可以选作消息接收者。
3. **工具时间线**。点击某个成员的「查看调用」或独立的工具入口。演示会记录一次 delegate 提交和两次真实 workspace_read 调用。筛选成员、名称和状态，查看开始时间、耗时和并发关系。团队动作的「已提交」表示驱动交给了调度器，实际完成状态以成员为准。
4. **会话分支**。再发一句话，完成后在第一条回答下点击「从这里分支」，给新分支命名。它只包含第一轮。独立追问后，点「返回原会话」对比两边记录。分支不会撤销已经发生的外部操作。

`--demo` 不读取模型密钥，正常退出会删除临时会话。要持久使用真实模型，可设置 `DEEPSEEK_API_KEY` 后执行 `./x-studio --deepseek`。这个内置快捷方式请求流式回复，调用可能计费。新建会话时可选择团队工具。通用入口仍接受可信的配置文件。

## 模型说自己没有工具，怎么查

在 `./x-studio --setup` 或 `./x-studio --deepseek` 新建会话。先看输入框下方的「会话工具」，展开预览可见授权列表。模型设置里的「支持工具调用」声明部署能力。模型会收到哪些工具，还取决于会话授权、角色和当前调度步骤。

| 选择 | 新会话的行为 |
| --- | --- |
| 自动工具 | 模型支持工具且与当前推理档位兼容时启用基础工具，否则关闭 |
| 基础工具 | 查询 UTC 时间的 `current_time` 和四则运算 `calculate` |
| 团队工具 | 在基础工具上增加委派、创建成员、消息、查看、等待和取消等操作。成员可能产生额外模型费用 |
| 逐次审批 | 需显式指定 `--review-root`。主 Agent 读写文件、执行固定命令前由你决定是否允许 |
| 关闭工具 | 不下发本地工具，关闭会话间工具和服务端搜索 |
| 启动配置 | 直接传入配置文件或使用演示时，按宿主清单决定权限 |

新建时确定工具模式。追问与分支保留该模式。升级前的会话保留原来的启动配置，需新建会话才能尝试新模式。基础和团队模式均不授权读写项目文件、Shell 或任意 MCP 服务。显式启动的 `--session-tools` 仍可增加两项跨会话工具，见下节。

1. 选择「基础工具」，发送「请调用 calculate 计算 6 乘 7，并告诉我工具返回了什么」。
2. 点击「模型请求」，展开第一轮核对「本轮提供的工具」。列表为空时检查会话模式、配置文件的 `allow`、角色和推理兼容性。模型测试连接只检查连通性。
3. 如果列表里有 `calculate`，再看「工具调用」。空时间线说明没有执行工具。即使授权成功，模型也可能直接回答。若发生调用，通常能看到第一轮请求、工具执行、第二轮请求和最终回答。
4. 在「模型设置」分别选择推理模式、强度和「显示推理摘要」。仅展示部署返回的公开内容，默认关闭。开启后根成员的摘要可在会话与请求详情中查看，最多每次 16 KiB，可能包含用户数据。详见[供应商差异](Model.md)与[模型调用记录](Persistence.md)。

## 在本机逐次批准读写和命令

macOS 和 Linux 支持这组可选工具。请把项目与 Studio 数据放在互不包含的两个目录中。以下命令创建一个独立练习目录，使用现有数据目录时请先停止占用它的 Studio 实例。

```sh
project="$(mktemp -d)"
printf 'beta\nalpha\n' > "$project/notes.txt"
cargo run --locked -p x-studio -- --setup "$HOME/.x-kernel/review" --review-root "$project"
```

1. 保存支持工具的模型。新建会话，选择「逐次审批」。只有这个模式下的主 Agent 获得读写和命令工具。基础工具直接可用，跨会话发信仍遵守独立的收件确认流程。
2. 发送「请用 run_command 的 sort 处理 notes.txt，再用 text_write 把结果保存为 sorted.txt」。收到提示后点「查看请求」。先核对程序、参数和输入快照，再决定是否允许。每次调用分开审批。模型可能选择其他做法。
3. 写入前查看路径、原文和完整新文本。必要时展开「核对转义字符」查看换行和空白。批准后可在项目目录核对结果。拒绝、等待 180 秒过期或取消运行都会使待处理请求失效。已经批准的操作可能已经发生，取消或从回答分支不会撤销修改。

| 工具 | 审批后行为 |
| --- | --- |
| `text_read` | 把所见 UTF-8 快照发给模型。请先核对敏感信息 |
| `text_write` | 在已存在的父目录中创建文件或替换整个文件。既有文件在审批时发生变化会拒绝覆盖 |
| `run_command` | 将所见快照送入程序标准输入，标准输出发给模型。内置 `wc`、`sort`、`uniq`、`cksum` |

[文件实现](../../crates/studio/src/approvals/files.rs)只接收相对路径，逐层打开目录，拒绝隐藏路径、路径上跳、符号链接、硬链接和部分敏感文件名。文件和命令输出各限 24 KiB。审批前 Studio 会在本地读取原文用于预览。请使用可信目录，避免与其他程序并发写同一文件。替换会创建新 inode，原有扩展属性、所有者与 ACL 不保证保留。

[审批队列](../../crates/studio/src/approvals/queue.rs)使用绑定到会话的一次性票据。可从 `GET /api/sessions/{id}/approvals` 读取待处理请求。向 `POST /api/sessions/{id}/approvals/{ticket}` 提交 `{"allow":true}` 或 `{"allow":false}`。多个标签页同时处理时只有第一份有效决定生效。所有接口均需要本机访问令牌。**持有访问链接的人也能审批**。进程仅保留最近 128 条结果记录，界面显示当前会话最近 12 条。重启不会重用审批许可。模型调用和工具参数、返回值仍会保存在私有会话数据库中。

### 可选的固定命令

仅使用本机可信程序。可将下面的 JSON 保存为项目及 Studio 数据目录之外的私有文件，例如 `$HOME/review-commands.json`，然后在启动命令末尾追加 `--review-commands "$HOME/review-commands.json"`。

```json
{
  "uppercase": ["/usr/bin/tr", "a-z", "A-Z"]
}
```

[命令实现](../../crates/studio/src/approvals/commands.rs)在启动时加载最多 16 项额外配置。每项包含程序绝对路径和固定参数，合计最多 32 个可打印 ASCII 字符串。模型只能选择名称和输入文件，不能插入参数。审批时显示实际参数数组。变更目录、配置或自定义程序身份后请新建会话。命令在 `/` 下直接启动，清除继承的环境变量并设定 `LC_ALL=C`，超时为 3 秒，标准错误丢弃。

**程序拥有当前用户的操作系统权限**，可访问项目外文件或网络。请勿配置 shell、解释器、会把输入当作指令的程序或会派生后台进程的任务。只使用独立的可信文本转换程序。配置和参数不应包含凭据。超时只会终止直接子进程，无法撤回已产生的副作用。

## 从独立想法到跨团队协作

如果只想聊天，执行 `./x-studio --setup` 或双击 Mac 包里的 `Setup.command`。打开启动链接，点击「模型设置」，添加一个模型，测试连接并保存。配置步骤、四种协议、密钥解锁和测试范围见[模型适配](Model.md)。网页录入的密钥只存在当前进程内。使用真实服务可能计费。

需要文件工具和可委派的团队时，进入解压目录后运行以下命令。它也适用于源码构建的二进制。示例默认连接本机 8080。如果没有这个服务，请在页面上保存并选用一个支持工具调用的模型。

```sh
./x-studio "$PWD/profiles/team.json" "$HOME/.x-kernel/team" --session-tools
```

1. 在「研发 LD」会话安排发布检查。点击「新建会话」，独立讨论一个需求，不会打断原任务。此时两个会话各有根 Agent、调度器、预算、模型和工作区。
2. 在独立会话点「会话协作」，选「研发 LD」为上级，保存关系。左侧「协作树」会显示层级。再次选择「独立会话」即可解除。可以把测试 LD 挂到项目 LD 下，再把自动化测试挂到测试 LD 下。系统拒绝循环关系。
3. 选择「写消息」，指定目标会话，手写结论或引用最近回答后编辑。目标会话出现待确认角标。只有点击「接收并执行」才会将带来源和编号的正文加入目标根 Agent 的输入。接收前检查内容，执行可能调用工具或产生费用。
4. 运行中收到的消息在下一步处理，暂停中先排队，已完成的会话会追问一轮。待恢复会话要先手动恢复。失败或已取消的会话可以查看或忽略来信。挂接和解除不会复制历史、改变权限或级联取消任务。要复制历史前缀，使用「从这里分支」。

用户可向任意其他本机会话发信。启动参数 `--session-tools` 另外授权模型使用两个[会话工具](../../crates/studio/src/office/tools.rs)。只有根 Agent 可以通过 `session_contacts` 获取直属上下级的 ID 和关系，或用 `session_send` 给其中一个联系人发待确认消息。发送时重新核对当前关系。模型不能替你挂接会话、确认收件或读取其他会话的历史。默认关闭这两个工具。

### 让不同会话读取不同目录

```sh
./x-studio profiles/team.json "$HOME/.x-kernel/team" \
  --workspace qa=/absolute/path/to/qa-checkout \
  --workspace backend=/absolute/path/to/backend-checkout --session-tools
```

新建时在输入框下选择工作区。这里只能选择宿主预先授权的名字。示例中的两个目录都需要有 `README.md` 和 `docs/runtime.md`，对应 `guide` 和 `runtime`。可以换成自己的项目配置，显式列出允许读取的文件。启动时检查文件与技能，发起会话前重新读取只读快照。命名目录在 Unix 上使用目录描述符逐层打开，拒绝绝对别名路径、上跳和符号链接。技能仍取自原配置。包含外部 MCP 进程的配置不能切换命名目录。完整边界见[工作区](../workspace.md)。

`profiles/team.json` 里的相对文件路径以 `profiles` 的上级目录为基准，其他目录中的配置以配置文件所在目录为基准。可以从 `/tmp` 直接传入配置的绝对路径。前台模式若省略数据目录，常规配置会把会话存到启动目录下的 `.runs/studio`，请在临时目录外指定固定的私有目录以便长期使用。

### 后台进程与重连

在 macOS 或 Linux 运行以下命令。使用 `start` 只启动一个本机用户进程，不会安装自启服务。关掉网页或原终端后仍能运行。默认数据目录是 `~/.x-kernel/studio`。如果启动时指定目录，后续命令也要带上同一目录。

```sh
./x-studio start profiles/team.json "$HOME/.x-kernel/team" --session-tools
./x-studio status "$HOME/.x-kernel/team"
./x-studio open "$HOME/.x-kernel/team"
./x-studio stop "$HOME/.x-kernel/team"
```

`open` 在终端重新打印私有链接。不要分享。后台模式要求数据目录属于当前用户且权限为 0700。[控制端](../../crates/studio/src/background.rs) 通过本机 Unix socket 核对双方的用户身份，启动令牌不写入文件。路径过长或系统不允许 Unix socket 时，改用较短的数据目录或去掉 `start` 在前台运行。后台运行没有持久化日志，排障可用前台模式。关机、退出登录或服务崩溃后需重新启动，未完成的会话需显式恢复。重启后为已锁定的模型重新输入密钥。

### 数据和故障边界

[协作存储](../../crates/studio/src/office/store.rs) 在数据目录的 `studio.sqlite3` 中保存绑定、上下级关系和收件箱。单个会话的历史仍由自己的 Journal 持有。备份时请停止进程并保存整个数据目录，包括 `providers`。旧版会话首次载入时使用当次启动的默认配置，请沿用原配置升级。新会话在追问和恢复时核对端点、模型、选项、工作区和技能路径。分支继承绑定，单独建立收件箱和管理关系。

每封信最多 16 KiB，每个收件箱最多 64 条待处理消息，界面优先列出待收消息，最多显示 128 条。两个页面同时接收时只有一个能取得投递权。投递成功表示消息已入队，不代表模型完成了操作。两个数据库之间没有跨库事务，提交后如果丢失回执，会显示「投递结果未知」。先按消息编号检查目标会话，服务不会自动补发。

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
| `GET/POST /api/providers` | 列出部署或保存命名模型，密钥只写 | [模型设置](../../crates/studio/src/providers.rs) |
| `POST /api/providers/test` | 测试草稿，已保存的配置用 `/api/providers/{id}/test` | 只返回结果和耗时 |
| `POST /api/providers/{id}/key` | 更新密钥或传空字符串锁定 | 不修改已启动的模型客户端 |
| `POST /api/sessions/{id}/lead` | `{"lead":"上级ID"}`，传 null 解除 | [协作接口](../../crates/studio/src/office.rs) |
| `GET/POST /api/sessions/{id}/mail` | 获取往来记录或提交 `{"to":"目标ID","text":"结论"}` | 接收前不进入会话历史 |
| `POST /api/sessions/{id}/mail/{mail}` | action 为 accept 或 dismiss | 接收或忽略 |
| `GET /api/manual` | 首页和章节的 Markdown 正文 | `manual` 只返回编译时指定的文档 |
| `GET /api/sessions` | 模型名和按更新时间排列的会话摘要 | [Studio::open 与 list](../../crates/studio/src/sessions.rs) |
| `POST /api/sessions` | 发送 `{"text":"任务"}` 得到随机 ID，可选 provider 和 workspace | [create](../../crates/studio/src/api.rs) 调用 `Application::session` |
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
