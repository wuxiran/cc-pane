# 122 · Antigravity CLI（agy）接入补齐

agy 从「只有供应商 / MCP / YOLO」（3/14）补到 9/14 个能力位。依据 agy 1.5.22（`agy --help`、
`agy changelog`、安装包内置的 `builtin/skills/agy-customizations/docs/hooks.md`）与
2026-12-13 的实机验证（临时目录 + 假 orchestrator，`-p` 与 PTY 交互会话都跑过）。

## 能力矩阵

| 能力位 | 状态 | 实现 | 实机验证 |
| --- | :-: | --- | --- |
| supports_provider | ✅ | 登录账号 `--gemini_dir`，密钥账号 `GEMINI_API_KEY` + `--settings {"modelProvider":"gemini"}` | 之前已验证 |
| supports_mcp | ✅ | 全局 `<gemini 目录>/config/mcp_config.json`，所有权收据合并 | 之前已验证 |
| supports_yolo | ✅ | `--dangerously-skip-permissions` | 之前已验证 |
| supports_workspace | ✅ | 工作空间启动时项目路径 `--add-dir`（启动目录本身不重复加） | `--add-dir` 可重复，hook 输入的 `workspacePaths` 列出全部目录 |
| supports_effort_option | ✅ | `--effort`，按 agy 里选中的模型向下收敛（见下） | 见下 |
| supports_project_hooks | ✅ | 每会话 staging 的 `.agents/hooks.json` | 见下 |
| supports_resume | ✅ | `--conversation <id>`，id 来自 SessionStart hook 的 `conversationId` | 续接后模型记得上一轮内容 |
| supports_system_prompt | ✅ | SessionStart hook 输出 `injectSteps[].systemMessage` | `-p`、交互、续接会话里模型都照做了注入的标记指令 |
| supports_verbose_option | ✅ | `--settings {"verbosity":"high"}`，与密钥账号的 settings 合成一个参数 | `/config` 里 Verbosity 随之变为 high，不传为 medium |
| supports_orchestrated_launch | ❌ | 见下 | 部分 |
| supports_issued_session_id | ❌ | agy 没有预先指定会话 id 的参数（未知 id 只警告） | — |
| supports_rpc / supports_structured_result | ❌ | `agy acp` 已作为「对 agent 说」引擎接入，终端启动面不走它 | — |
| supports_max_turns_option | ❌ | agy 没有最大轮数参数 | — |

## 推理强度

档位按模型而定。`-p` 模式下传了模型没有的档位直接退出（`gemini-4-carbon has no "xhigh" effort
(available: low, medium, high)`，exit 1）；交互模式只警告并忽略。`--effort` 不带 `--model` 时作用于
用户在 agy 里选中的模型，记在 `<gemini 目录>/antigravity-cli/settings.json` 的 `model`（显示名）。
按 `agy models`（2026-12）收敛：

| 模型 | 档位 |
| --- | --- |
| Gemini 4 Neon / Hydrogen | low .. xhigh |
| Gemini 4 Carbon、Claude Opus / Sonnet 5.5、认不出的模型 | low .. high |
| Orchestrator | 无（不传 `--effort`） |

请求档位高于模型上限时落到上限（`max` → `xhigh` 或 `high`）。

## 生命周期 hooks

agy 的 `hooks.json` 是「hook 名 → 事件 → 处理器」。事件只有 `SessionStart` / `PreInvocation` /
`PostInvocation` / `PreToolUse` / `PostToolUse` / `Stop`；没有 SessionEnd、Notification、PreCompact。
stdin 是 camelCase JSON，stdout 必须是 JSON。

实测结论：

- `--add-dir` 目录根的 `.agents/hooks.json` 会加载，**不要求信任**；启动目录未被信任时，它自己的
  `.agents/hooks.json` 在交互模式下不触发（`-p` 模式触发）。
- hook 子进程继承 agy 的环境变量（`CC_PANES_*` 都在）。
- `PreToolUse` 的输出缺 `decision` 会被当成拒绝（"tool call denied by pre-tool hook"）。
- 续接的会话不再触发 `SessionStart`；`-p` 续接仍触发 `PreInvocation` / `Stop`，交互续接一个 hook 都
  不触发。续接会话的状态只靠 OSC 7501。
- 启动目录未被信任时，hook 输入的 `cwd` / `workspacePaths` 只剩 staging。

因此 CC-Panes 不写项目的 `.agents/`，也不碰全局 `~/.gemini/config/hooks.json`：

- 项目开关物化在 `<项目>/.ccpanes/.cache/antigravity-hooks.json`（`cc-panes-` 前缀的命名 hook，
  `.ccpanes/.gitignore` 挡住）；
- 启动时与会话级条目（系统提示词）合并，写进每会话 staging（`<data_dir>/skill-staging/<session>/`）
  的 `.agents/hooks.json`，经 `--add-dir` 交给 agy。会话外的 agy 看不到这些 hook。

| cc-pane 事件 | agy 事件 | 说明 |
| --- | --- | --- |
| session-init | SessionStart | `conversationId` 经 `/api/terminal/session-started` 回报（来源 hook，`cliTool=antigravity`）；启动目录跳过 staging |
| prompt-before | PreInvocation | 每次调模型前都触发 |
| tool-after | PostToolUse | matcher `*` |
| turn-end / error | Stop | `terminationReason == "ERROR"` 改报 error |
| tool-before | — | 不装：PreToolUse 必须给权限决定，任何取值都会改变审批语义 |
| waiting-input | — | 由 OSC 7501 提供 |
| session-resume / session-end / before-compact | — | agy 无对应 hook |

`cc-panes-cli-hook` 在 `CC_PANES_CLI_TOOL=antigravity` 时整体分到 `antigravity.rs`：读 camelCase stdin，
stdout 一律输出 `{}`。hook 命令带存在性守卫，二进制不在时也输出 `{}`。Windows 的 `cmd /c` 形态未实机验证。

## 系统提示词

agy 没有 `--append-system-prompt` 类参数。staging 里预先写好
`.ccpanes/system-prompt.json`（`{"injectSteps":[{"systemMessage":{"systemMessage":...}}]}`），
命名 hook `cc-panes-system-prompt` 的 SessionStart 只 `cat` 它，不依赖项目开关和 cli-hook。
systemMessage 留在会话轨迹里，续接时仍然生效。实测中模型照做了标记指令，但有一次在思考摘要里把它称作
「prompt injection attempt」，内容古怪的提示词可能被模型怀疑。

## OSC 7501 终端状态

agy ≥1.4.0 会先探测终端是否支持 OSC 7501，CC-Panes 的 PTY 不应答探测，所以启动时注入
`AGY_CLI_OSC7501=on`（用户自己设过就不覆盖）。实录格式：
`ESC ] 7501 ; state=<s>[:kind=<k>][:app=antigravity][:msg=<base64>] BEL`。

| 实录 | 映射 |
| --- | --- |
| `state=working`（可带 msg，如 "Run Curl Shell Command"） | prompt-before |
| `state=blocked:kind=permission`（"Trust this folder?"、"Approve Bash: …"） | waiting-input |
| `state=blocked:kind=auth`（启动瞬间登录态加载前必闪一次） | 忽略 |
| `state=done`（msg 是 base64 的最终回复） | turn-end |
| `state=idle` | 上一个状态是 working / blocked 时补 turn-end（中途取消），否则忽略 |
| `state=failed` / `state=error` | error（CHANGELOG 提到 failed，值名未实录） |

同一状态连发只报第一次；`done` 的 msg 超过 OSC 缓冲上限时截断缓冲、照常上报。与 hook 通道的同名事件由
状态机跨通道去重。

## 编排启动（未开启）

已验证的 CLI 侧前提：`-i` 初始 prompt 进交互会话并照常执行；一轮结束 / 等待输入经 hooks 与 OSC 7501
上报到假 orchestrator；`conversationId` 回报；`--conversation` 续接；YOLO 参数。

未验证：在真实 CC-Panes 实例里走一遍 `launch_task` → worker 经 ccpanes MCP（ctl stdio 代理）
`report_to_leader` → leader 被唤醒。agy 的全局 MCP 文件里 ccpanes 条目在 CC-Panes 外运行会连到正在用的
CC-Panes，本次没有跑。补上这一步再把 `supports_orchestrated_launch` 置 true。

## 风险

- agy 是闭源、高频发版的 CLI：hooks 协议（字段名、PreToolUse 的默认拒绝）、OSC 7501 状态名、
  `--add-dir` 目录 hooks 不要求信任、`settings.json` 的 `model` 显示名格式都可能变。
- 推理强度的模型表是写死的；新模型族不在表里时按 low..high 收敛（交互模式即使传错也只是警告）。
- 交互续接的会话没有任何 hook，状态只靠 OSC 7501。
