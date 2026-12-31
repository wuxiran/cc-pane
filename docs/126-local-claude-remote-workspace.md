# 126 用本机 Claude 打开远程工作空间

## 问题

Claude 的登录、账号、供应商、启动档、MCP 都绑在本机环境上，搬不到另一台电脑。需求是 Claude 留在本机，项目文件和命令在另一台电脑（首个场景：Mac → Windows 5090，对方不装 Claude 也能用）。

## 方案：本机占位目录

每个「SSH 主机 + 远端目录」对应一个本机目录：

```
<data_dir>/remote-workspaces/<hash>/<项目>@<机器>/
  .ccpanes-remote.json     { machineId, machineName, path }
  .claude/settings.json    permissions.deny：碰本机文件 / 命令的内置工具
  CLAUDE.md                工具说明 + 远端 CLAUDE.md（每次打开时刷新）
```

会话就是这个目录里的普通**本机**会话，因此启动档、供应商 / 账号、自定义启动器、恢复、「重启并续接」全部沿用原逻辑，凭证切换不需要另做一套。

Claude 适配器在 `project_path` 里识别到标记后：

1. 加 `--disallowedTools=`，关掉 Bash、Read、Edit 等本机工具；
2. 注入 stdio MCP `remote` = `cc-panes-ctl --data-dir <dir> remote-mcp --workspace <占位目录>`；
3. 只读工具进 `--allowedTools=`；`write`、`edit`、`run`、`stop_job` 仍按 Claude 的权限模式确认。

标记损坏或找不到 `cc-panes-ctl` 时启动报错，绝不退回本机工具。`.claude/settings.json` 是第二道保险：升级后仍在运行的旧 daemon 不认识标记，靠它保证 Claude 拿不到本机工具（此时会话什么也做不了，重启 daemon 后正常）。

## 远端工具（`cc-panes-core::services::remote_workspace`）

| 工具 | 说明 |
|---|---|
| `read` `list` `find` `search` | 只读，路径限定在项目根目录内 |
| `write` `edit` | SFTP 写到同目录临时文件再替换，不原地截断；`edit` 要求唯一匹配，沿用被改处的换行；不是 UTF-8 的已有文件拒绝覆盖 |
| `run` | Windows 用 PowerShell，Unix 用登录 shell；最长 600 秒 |
| `run` + `background` / `job` / `stop_job` | 后台任务，SSH 断开或 Claude 退出后继续运行 |

- 根目录限定只按路径文本判断，不解析远端的符号链接 / 目录联接；它防误操作，不是沙箱。
- Windows 后台任务经 WMI 启动：sshd 断开时会结束自己名下的进程。Unix 用 `setsid`（没有则用 perl）；不用 `nohup`，macOS 上没有终端时它会直接失败。
- 脚本走 stdin（Windows 为 base64），不经远端 shell 的引号解析。用哪种脚本只看根路径的形态（盘符路径 = PowerShell）。
- 只有用户的命令交给登录 shell；内部脚本（`find`、`search`、后台任务的启动与查询）固定用 `/bin/sh`，不加载登录配置。
- 前台命令超时、被取消（Esc）或 Claude 退出时，结束远端的整个进程组（Windows 为进程树），返回内容里说明是否确认已结束。被信号杀死的命令按失败报告。

## 入口

- 侧栏切到某台设备 → 项目的 `+` 或右键 →「用本机 Claude 打开」→ 默认配置 / 某个启动档 /「选择供应商与账号…」（打开启动器）。
- 对方的 CC-Panes 没运行时，侧栏给出目录输入框，SSH 通即可打开。
- 直连设备按地址里的主机名匹配已保存的 SSH 主机；匹配到多条时先选主机，没有匹配时菜单项禁用并说明原因。
- 密码登录的主机要勾「记住密码」：远端工具在独立进程里连接，读不到只在内存里的临时密码，打开时会直接提示。
- 占位目录只能由本机直接运行的 Claude 打开；WSL 或别的 CLI 启动时报错。

## 限制

- 只支持 Claude + SSH。
- 依赖本机 Bash / 文件工具的 skill、hook 不适用；其他 MCP 操作的仍是本机。
- `@文件` 补全、Git 面板、文件树看到的是占位目录，不是远端项目。
- 会话运行中不能直接换凭证：换启动档 / 账号后「重启并续接」。

## 验证

`cargo run -p cc-panes-core --example remote_workspace_prepare -- <data_dir> <machine_id> <path>` 可对真实主机生成占位目录。
