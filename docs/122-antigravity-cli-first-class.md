# 122 · Antigravity CLI（agy）接入补齐

agy 从「只有供应商 / MCP / YOLO」（3/14）补到 9/14 个能力位。**新增的 6 个（workspace、effort、
project_hooks、resume、system_prompt、verbose）只在本机运行时生效**，WSL / SSH 仍是裸启动 + 供应商 /
续接 / YOLO（见「审阅后修订」）。依据 agy 1.5.22（`agy --help`、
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
| supports_orchestrated_launch | ✅ | 见「编排启动」 | agy 派 agy：回报、唤醒都走通（macOS） |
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
| Gemini 4 Neon / Hydrogen、Gemini Helium | low .. xhigh |
| Gemini 4 Carbon、Claude Opus / Sonnet 5.5、没选过模型（默认 Carbon） | low .. high |
| Orchestrator、认不出的模型、设置文件读失败 / 解析失败 | 无（不传 `--effort`） |

extraArgs 里给了 `--model` / `--model=` / `-m` 时按该模型收敛。

### 派发指定模型（0.14.2）

派发 / 启动请求的 `modelId`（`__ccpanesModelId`）原样传 `--model <id>`，`effort` 传 `--effort`，
都只作用于本次会话（1.5.22 实测不改 `settings.json` 的 `model`）。显式指定了模型时按它校验，不读
`settings.json`。`agy models` 的 id 多数自带档位后缀（`gemini-4-carbon-medium`），去掉后缀的族名
（`gemini-4-carbon`）也认。1.5.22 `-p` 实测：

| 组合 | agy |
| --- | --- |
| `--model gemini-4-carbon --effort xhigh` | `has no "xhigh" effort` |
| `--model gemini-4-carbon-medium --effort high` | `conflicts with --effort=high`（同档位可以） |
| `--model gemini-pro-orchestrator --effort high` | `--effort is not supported` |
| `--model bogus-model` | `is not recognized as a known model` |

交互模式下这些只在 TUI 里警告并忽略，派发方看不到，所以适配器先按目录校验：超上限降档、后缀
冲突 / 模型没有档位时不传 `--effort`、认不出的显式模型原样传。每种没有原样生效的情况都推一条
`launchOptionAdjusted` 启动提示，随创建结果回到 `dispatch_task` / `launch_task` 回执的
`launchWarnings`（daemon 托管的终端经 `CreateSessionResponse.launchWarnings` 带回）。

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

- 开关物化在 `<目录>/.ccpanes/.cache/antigravity-hooks.json`（只存结构化开关，schema v2，全关也写
  显式记录；`.ccpanes/.gitignore` 挡住）。启动前的同步写在**启动目录**里；
- 构建会话时只读启动目录的那份，按本次安装的 cli-hook 路径现生成 `cc-panes-` 前缀的命名 hook，与会话级
  条目（系统提示词）合并，写进每会话 staging（`<data_dir>/skill-staging/<session>/`）的
  `.agents/hooks.json`，经 `--add-dir` 交给 agy。会话外的 agy 看不到这些 hook。启动前同步失败或被启动档
  跳过时不装项目 hooks。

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
stdout 一律输出 `{}`。hook 命令带存在性守卫，二进制不在时也输出 `{}`。Windows 的 `cmd /c` 形态只有
字符串级测试，**Windows 主机实机验证待补**。

## 系统提示词

agy 没有 `--append-system-prompt` 类参数。staging 里预先写好
`.ccpanes/system-prompt.json`（`{"injectSteps":[{"systemMessage":{"systemMessage":...}}]}`），
命名 hook `cc-panes-system-prompt` 的 SessionStart 只 `cat` 它，不依赖项目开关和 cli-hook。
systemMessage 留在会话轨迹里，续接时仍然生效。实测中模型照做了标记指令，但有一次在思考摘要里把它称作
「prompt injection attempt」，所以注入时前面加一段英文前言，说明这是用户在 CC-Panes 里为当前项目配置的
上下文与规范、在适用范围内遵循并保留原有的安全与审批要求（与 CC-Panes 给其他 CLI 的会话提示词同语言）。

**续接的会话沿用当初注入的那份**：续接不触发 SessionStart，之后改的系统提示词对续接的会话不生效，要用新
提示词得开新会话。

## OSC 7501 终端状态

agy ≥1.4.0 会先探测终端是否支持 OSC 7501，CC-Panes 的 PTY 不应答探测，所以启动时注入
`AGY_CLI_OSC7501=on`（用户自己设过就不覆盖）。实录格式：
`ESC ] 7501 ; state=<s>[:kind=<k>][:app=antigravity][:msg=<base64>] BEL`。

| 实录 | 映射 |
| --- | --- |
| `state=working`（可带 msg，如 "Run Curl Shell Command"） | prompt-before |
| `state=blocked:kind=permission`（"Trust this folder?"、"Approve Bash: …"） | waiting-input |
| `state=blocked:kind=auth`（启动瞬间登录态加载前必闪一次） | 启动闪烁忽略；工作过之后再出现、或持续超过 5s → waiting-input |
| `state=done`（msg 是 base64 的最终回复） | turn-end |
| `state=idle` | 这一轮进过 working → turn-end（中途取消）；只是启动确认框结束 → 回到「启动中」；不洗掉已有 Error；其余忽略 |
| `state=failed` / `state=error` | error（CHANGELOG 提到 failed，值名未实录） |

同一状态连发只报第一次。与 hook 通道的同名事件由状态机跨通道去重。

长 `done`：OSC 缓冲只存前 2 KiB（状态字段在前），之后最多再跳过 256 KiB 找结束符（BEL 或 ST），照常上报；
超过 2 KiB + 256 KiB 的整条丢弃，解析回到 Ground，后续序列不受影响（约 190 KiB 原文以内的最终回复都能报）。

来源限定：agy 会话的 PTY 收带 `app=antigravity` 或不带 app 的；shell 标签页只收 `app=antigravity`；别的
CLI 的 PTY 一概不收。shell 里命令结束（`133;D`）清掉这次运行的 7501 状态。

## 编排启动

2026-12-30 用 agy 1.5.22 在 macOS 上实测（隔离的数据目录、端口与 HOME，daemon 当编排宿主）：agy leader
经 ccpanes MCP `register_plan_leader` + `dispatch_task` 派出 agy worker → worker 写文件并把绑定标成
completed → leader 收到 `[worker-report]` 被唤醒并继续执行。worker 那次选了用 `$CC_PANES_CTL` 而不是
MCP 工具来更新绑定，效果相同。

实测发现并处理的两点：

- **任务只走 `--prompt-interactive`**（`requires_launch_arg_prompt`）。daemon 当宿主时，多行任务原本等
  终端就绪后粘贴；agy 上会等满 10 秒再重启会话，worker 的任务有时直接丢失；停在「Trust this
  folder?」时，粘贴带的回车还会替用户点「信任」。走启动参数时，任务会等用户确认后才执行。
- **目录没被信任时不挂 staging**（`launch_dir_trusted`，读 `settings.json` 的 `trustedWorkspaces`，只认同一
  目录，信任不继承给子目录）。确认框期间 agy 只把 `--add-dir` 目录当工作区，确认后的第一轮会把项目文件
  写进 staging（会话结束后被清理）；staging 里的 hooks 也会在确认框期间触发，把「等待输入」盖成
  「空闲」。代价：这一次会话没有内置技能、系统提示词、hooks，也拿不到续接用的 `conversationId`，
  状态只靠 OSC 7501。
  - 不能改成显式 `--add-dir <启动目录>`：文件位置会对，但 agy 会**直接跳过信任确认**。
  - 只在会话提示词里说明项目目录也不够：5 次里仍有 1 次写进 staging。

未验证：Windows、WSL；桌面当宿主时的完整链路（任务投递与 daemon 相同，都走启动参数）。

## 风险

- agy 是闭源、高频发版的 CLI：hooks 协议（字段名、PreToolUse 的默认拒绝）、OSC 7501 状态名、
  `--add-dir` 目录 hooks 不要求信任、`settings.json` 的 `model` 显示名格式都可能变。
- 推理强度的模型表是写死的；新模型族不在表里时按 low..high 收敛（交互模式即使传错也只是警告）。
- 交互续接的会话没有任何 hook，状态只靠 OSC 7501。

## 审阅后修订（2026-12-13，Codex 审阅）

| # | 问题 | 修订 |
| --- | --- | --- |
| 1 | hooks 缓存「全关」删文件，会话构建先读启动目录、为空再读项目目录 → 工作空间显式全关时退回项目旧缓存；同步失败 / 跳过也读旧缓存 | 缓存只存结构化开关（schema v2，全关写显式记录）；只读启动目录，不再回落；同步结果经 `__ccpanesProjectHooksSync` 传给 adapter，`failed` / `skipped` 不装；hook 命令按本次安装的 cli-hook 路径（`__ccpanesHookBinary`）现生成 |
| 2 | OSC 7501 不看 `app`、所有 PTY 都解析并自武装 | 按 PTY 的 CLI 限定（见上「来源限定」）；`133;D` 重置去重状态 |
| 3 | `update_session_started` 无条件覆盖 resume id / 来源 | 按 `should_replace_source` 裁决：hook(35) 不覆盖 manual(40)，覆盖扫描 / 补救类，同来源幂等；`history-updated` 广播落库后的值。Claude / Codex 的 SessionStart 走同一路径：只有手动指定过 resume id 时行为变化（不再被覆盖）；`/clear` 墓碑（优先级 0）照旧被新 SessionStart 覆盖 |
| 4 | 推理强度对认不出的模型按 low..high 猜 | 认不出 / 读失败 / 解析失败都不传，区分并记日志；extraArgs 的 `--model` / `-m` 优先 |
| 5 | 信任框 → idle 被当成一轮结束；持续的登录等待被忽略；HTTP error 后 OSC idle 洗掉 Error | 记录这一轮是否进过 working；auth 挂起后按持续时间 / 是否工作过判定（只在有新输出时判定，读线程没有定时器）；idle 经 `OscSignal::AgyIdle` 进状态机时带 `preserveError` |
| 6 | 长 `done` 上限未写明 | 写进模块文档与本文；补跨上限、多 chunk、BEL / ST、超限恢复测试 |
| 7 | resume 目录按「任意叫 skill-staging 的路径段」排除 | 只认 `<数据目录>/skill-staging/<PTY 会话 id>`；只剩 staging 时退回显式启动目录（adapter 经 `CC_PANES_LAUNCH_CWD` 下发）→ 工作空间 → 项目 |
| 8 | 卸载只按已登记项目清缓存；崩溃遗留 staging 不回收 | 构建会话时把启动目录登记进 `<data_dir>/antigravity-hook-caches/`，卸载按登记清；卸载时回收无退休标记、超过保留期、能证明是我们建的 staging |
| 9 | Windows hook 命令引号 | 路径全程双引号，`%` 拆成 `"..."^%"..."`；字符串级测试；POSIX 形态实跑（空格 / 括号 / 单引号 / `$` / Unicode）。**Windows 主机实机验证待补** |
| 10 | 注入提示词可能被当成 prompt injection | 加来源前言；写明续接沿用旧提示词 |
| 11 | WSL 路径不消费新能力，`promptFallback=true` 让 WSL 走到不了的提示词回退 | 新能力限定本机：`promptFallback=false`（本机由 staging 挂载送达技能）；WSL 不给 agy 同步项目 hooks；WSL 分支丢弃本机专属参数并记日志；启动器在 WSL / SSH 下置灰 agy 的推理强度 / 详细输出。系统提示词输入框不按运行时置灰（各 CLI 共用，WSL 下由后端丢弃并记日志） |
| 12 | 测试 | `bare_launch` 不再依赖开发者的 `AGY_CLI_OSC7501`；新增进程级 hook runner 测试（真子进程 + 假 orchestrator，校验 JSON stdout 与上报）与非 antigravity 分发回归 |

未验证：Windows 主机上的 hook 命令；auth 持续判定在「登录页完全不再输出」时不会触发（没有定时器）；
agy 出错时是报 `failed` / `idle` 还是 `done` 仍未实录（只有 idle 带 `preserveError`）。本轮修订没有再跑
真实 agy。
