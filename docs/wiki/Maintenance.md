# 工程验证与维护

[首页](Home.md) · [工程约定](../../CONTRIBUTING.md) · [验收清单](../status.md)

## 如何验证改动

在仓库根目录执行 `bash scripts/check.sh`。完整检查需要 Rust stable、rustfmt、Clippy、C 编译器、Python 3.10+ 与 Bash。构建后集成脚本使用默认的 `target/debug`，模型均由本机服务模拟。运行单个 Python 集成测试前，先用 `cargo build --locked --workspace` 刷新二进制。

| 改动 | 最小检查 | 需要保护的行为 |
| --- | --- | --- |
| 插件和作用域 | `cargo test --locked -p x-kernel` | 失败回滚、依赖排序、已关闭订阅不再收到事件 |
| 邮箱和状态转换 | `cargo test --locked -p x-agent`、`python3 scripts/team.py` | 派发后到达的新消息不能丢失，子任务结果只汇合一次 |
| 模型协议 | `cargo test --locked -p x-model`、`python3 scripts/transport.py` | 能力冲突在联网前失败，工具调用和结果保持配对 |
| 工具和技能 | `cargo test --locked -p x-tools`、`python3 scripts/smoke.py` | 授权、进程生命周期和真实 stdio 交互 |
| 会话 SDK | `cargo test --locked -p x-app --test sessions`、`python3 scripts/recovery.py` | 写锁、退出清理、重启后保留预算、未知结果不重发 |
| Studio | `python3 scripts/studio.py` | 授权失败、追问、暂停、恢复、取消、重新发现会话 |
| 本 Wiki | `python3 scripts/wiki.py --check` | 章节能从首页和侧栏访问，站内文件与源码链接可解析 |

前端 CI 会执行 [Studio 构建检查](Studio.md) 和 [Chromium 交互测试](../../scripts/studio_browser.py)。需要本地复现浏览器检查时，在构建后安装 Python Playwright 和 Chromium，执行 `python3 scripts/studio_browser.py`。也可通过 `CHROMIUM_BIN` 指定可执行文件。重点检查中文输入法、窄屏导航、两个会话快速切换、刷新后重选、已失败会话的新建入口。HTTP 用例不覆盖布局或键盘操作。

## 维护文档

每次改变公共方法、配置或状态语义时，同一变更应包含对应章节和回归测试。示例使用模拟数据，引用源码时链接文件并标明符号名，避免行号随重构失效。新增一章时同时更新首页和侧栏。

以 `docs/wiki` 为源。导出到临时目录即可检查 GitHub Wiki 版本。导出时页间链接指向原生 Wiki，源码链接指向主仓库。

```sh
out=$(mktemp -d)
python3 scripts/wiki.py --export "$out"
ls "$out"
```

原生 Wiki 需要独立的 Git 仓库。首次使用时若仓库还不存在，在 GitHub 的 Wiki 标签页创建正文只有 `# x-kernel` 的 Home 页。已有手写主页时先保留其内容并人工合并。发布工具会拒绝覆盖手写页面、被手动修改的导出页或符号链接。它也不会删除其他页面。

[publish wiki 工作流](../../.github/workflows/wiki.yml) 在主分支的文档或发布脚本变动、GitHub Wiki 页面创建或编辑时尝试同步。创建 Home 会触发首次同步。也可从 Actions 手动运行该工作流。查看任务摘要区分发布成功、内容一致和 Wiki 仓库不可访问。工作流不会强制推送。

配置好 Wiki 仓库的写权限后，也可在本地执行以下同步步骤。主仓库的文档提交仍是内容来源。

```sh
dest=$(mktemp -d)
git clone https://github.com/lanqiu777/x-kernel.wiki.git "$dest"
python3 scripts/wiki.py --export "$dest"
git -C "$dest" status --short
git -C "$dest" add -- '*.md'
git -C "$dest" diff --cached --stat
```

确认变化仅涉及导出页面后，在该目录提交并正常推送。若出现并发修改，重新拉取并检查差异。不要强制覆盖。

返回 [章节目录](Home.md)
