# 只读文本工作区

当 Agent 只需核对几份文件时，可以让宿主在安装插件时一次性加载它们。将下列字段合并到受信任的应用配置中，模型只会看到文件别名。

```json
{
  "workspace": {
    "files": {
      "overview": "README.md",
      "runtime": "docs/runtime.md"
    }
  },
  "allow": ["workspace_list", "workspace_find", "workspace_read"]
}
```

工具默认禁用。启用插件后还需要通过 `allow` 授权。使用具名角色时也要在该角色的 `allow` 中列出允许它调用的工具。所有启用该工具的角色共享同一份文件集合。搜索结果可泄露文本是否存在，工作区应仅包含允许相关模型访问的材料。

## 文件路径与会话目录

`x-app`、`x-studio` 和 [Application::from_file](../crates/app/src/profile.rs) 从配置文件的实际位置解析 `workspace.files` 和 `skill_root`。若配置文件直接放在 `profiles/`，则以它的上一级为基准。其他配置以文件所在目录为基准。绝对路径原样保留。直接用 Rust 的 `Application::new(config)` 构造配置时，没有配置文件可供定位，相对路径仍从进程工作目录解析。

```sh
./x-studio /src/x-kernel/profiles/team.json --workspace next=/src/next
```

从任意位置启动都可读取默认目录的 `/src/x-kernel/README.md` 与 `/src/x-kernel/docs/runtime.md`。另选 `next` 的会话读取 `/src/next/README.md` 和 `/src/next/docs/runtime.md`。两个目录都必须具备配置声明的文件。技能始终来自 `/src/x-kernel/fixtures/skills`。没有启用本地模型时，需要在 Studio 选择支持工具调用的模型，或调整配置里的本地地址。

在 Rust 中用 `app.with_workspace(path).await?` 派生独立配置。原配置保持不变。当前支持 macOS 和 Linux 等 Unix 系统。切换目录要求所有别名都使用相对路径，禁止 `..`、链接和外部 MCP 服务。宿主为每个目录持有独立文件描述符，打开每个路径分量时都拒绝跟随符号链接。别名和技能目录路径用于会话绑定，文件内容不计入路径指纹。

## 调用示例

1. `workspace_list` 接收 `{}`，返回 `files` 数组，每项包含别名 `file`、行数 `lines` 和原始字节数 `bytes`。
2. `workspace_find` 接收 `{"query":"Handle"}`。区分大小写，按字面量搜索全部文件。返回 `matches` 数组，每项包含 `file`、`line` 和 `column`。同一行只返回第一次出现的位置。查询必须是单行文本，长度为 1 至 256 字节。最多返回 64 行，若还有匹配则 `truncated` 为真。
3. `workspace_read` 接收 `{"file":"overview","start":1,"end":5}`，返回文件别名、起止行号和 `lines` 字符串数组。起止行均包含，越界会报错。一次最多 200 行，整个 JSON 响应最多 32 KiB。过长的单行也会被拒绝。

行列从 1 开始。列按 Unicode 标量值计数，制表符只占一列。LF 和 CRLF 均视为换行符，末尾的换行符不会额外产生一行。搜索按别名字典序和行号排序。

## 加载与信任边界

- 可配置 1 至 32 个文件。单个文件最多 1 MiB，合计最多 4 MiB。别名由 1 至 64 个 ASCII 字母、数字、点、下划线或连字符构成，禁止单独的 `.` 或 `..`。
- 文件必须是无 NUL 字节的 UTF-8 普通文件。最终路径分量为符号链接、文件缺失、编码不符或超过限额都会使安装失败。
- 宿主应控制配置和文件所在目录。默认配置允许显式指定绝对路径，宿主需要信任上级目录。具名目录只限定工作区工具的读取范围，不能隔离操作系统进程、硬链接或挂载点。模型不能传递文件路径、枚举目录、写文件或执行命令。
- 工具调用只读取内存快照。运行中修改或删除源文件不会改变已安装的快照。重新安装或重启 CLI 会再次读取这些路径。若要在检查点恢复时保持材料一致，应使用固定版本的文件。

可用 `cargo test --locked -p x-tools workspace` 验证快照、权限、Unicode 列号、输入限制与插件卸载。
