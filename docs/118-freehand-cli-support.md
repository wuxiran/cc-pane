# 118 - Freehand CLI 接入

> 新增第 15 种 CLI 工具：[Freehand](https://github.com/microsoft/FreeHand)（Microsoft Research，
> PyPI `freehand-ai`，命令 `freehand`，"An agent harness that leaves the decisions to the model"）。
> 本期为 **v1**：检测、启动（本机 macOS/Linux + WSL）、托管 Provider（anthropic / proxy / open_ai）、
> 模型、effort、首条消息、resume（本机会话扫描）、技能链接、升级检测；MCP 注入、SSH 启动、
> transcript / 用量、hooks、ACP 不做。模板是 jcode 的接入（docs/102）。

## Freehand 关键事实（freehand-ai 0.1.3，`freehand --help` + 源码核实，macOS）

| 项目 | 结论 |
|------|------|
| 安装 | `uv tool install freehand-ai` / `pip install freehand-ai` / `curl -LsSf https://raw.githubusercontent.com/microsoft/FreeHand/main/install.sh \| sh`；uv 装的落 `~/.local/bin/freehand`（`resolve_executable` 已兜底 `~/.local/bin`） |
| 平台 | macOS / Linux。原生 Windows 上 `freehand` 直接打印「does not run natively on Windows … Run Freehand inside WSL2」并退出 2 |
| 版本检测 | `freehand --version` → `freehand 0.1.3` |
| 升级 | `freehand update`（按安装它的工具 uv / pipx / pip 升级） |
| 交互 TUI | `freehand`，在 cwd 运行；需要 TTY |
| 初始 prompt | **支持**：`cli.first_message` 把第一个「不以 `-` 开头、不是子命令名」的位置参数当首条消息（`freehand "fix the failing test"`），`--resume <ID>` 后面的 ID 会被正确跳过。以 `-` 开头或恰好等于子命令名（`login`、`update`…）的 prompt 会被当成 option / 子命令。没登录时 Freehand 先走设置向导，首条消息被丢弃 |
| headless | `freehand -p "TASK"`（活动到 stderr、摘要到 stdout，`--json` 逐行事件）——不用于面板 |
| resume | `-c/--continue`（本目录最近会话）、`--resume [ID 前缀]`（不带 ID = 交互选择器）、`--fork`（配合 resume 复制一份） |
| model | `--model <name>` |
| effort | `--effort {none,low,medium,high,xhigh,max}`。**新会话**会校验当前模型支持的档位，不支持直接报错退出（exit 2，提示里列出可用档位）；resume 时不校验 |
| provider | `--provider {openai-responses,openai-chat,anthropic,copilot}`、`--api-base URL`、`--api-key-env VAR`。密钥读 `--api-key-env` 指的变量（缺省 anthropic → `ANTHROPIC_API_KEY`，openai-* → `OPENAI_API_KEY`），读不到再找 `freehand login <provider>` 存的；**没有 BASE_URL 环境变量**，地址只能走 `--api-base`。openai-chat 必须同时给 `--api-base` 和 `--model`。恢复会话时 `--provider/--api-base/--api-key-env` 被忽略（"Ignored for a resumed session"，provider 绑定在会话里），`--model/--effort` 照样生效 |
| Anthropic SDK | Freehand 的 anthropic provider 用官方 SDK：`base_url` 显式传入（不读 `ANTHROPIC_BASE_URL`），但 SDK 会自己读 `ANTHROPIC_AUTH_TOKEN` 并同时发 Bearer 头 |
| 不配 provider | 什么都不传：OpenAI Responses + 用户自己 `freehand login` 的 ChatGPT 账号（或已存的 key） |
| YOLO / 审批 | **没有审批层**："commands run with your permissions: Freehand has no sandbox"——本身就是全自动 |
| 系统提示词 | 无 flag；项目说明从 git 根到 cwd 每层读 `AGENTS.md`（没有则 `CLAUDE.md`），用户级 `$FREEHAND_HOME/AGENTS.md` |
| 信任 | 首次在某目录运行弹「是否信任此目录」（交互选择）；不信任的目录不读项目 `AGENTS.md` 和项目技能。这是正常现象 |
| 状态目录 | `$FREEHAND_HOME`（默认 `~/.freehand`）：`auth.json`、`config.json`（全局设置 + `mcp_servers` + 目录信任表 `projects`）、`AGENTS.md`、`skills/`、`sessions/<id>/` |
| 会话落盘 | `sessions/<id>/session.json` = `{id, cwd, project, created("%Y-%m-%dT%H:%M:%S%z"), interactive, title?}`；id 形如 `20261206-045608-5ebb70`（本地时间 + 6 位 hex）。交互会话**在 TUI 启动时就建目录**（回答完信任提示后，还没发消息）；`cwd` 是 `Path.cwd()`（已解开符号链接，macOS 上 `/tmp` → `/private/tmp`） |
| MCP | 只认全局 `~/.freehand/config.json` 的 `"mcp_servers": {name: {command,args,env} \| {url,headers}}`；没有项目级文件，也没有按会话注入的 flag |
| Skills | `$FREEHAND_HOME/skills/`，以及**已信任**目录下 `<git 根 \| cwd>/.agents/skills`、`<git 根 \| cwd>/.freehand/skills`（`SKILL.md` 带 name/description，项目级同名覆盖用户级） |
| ACP / RPC | 无 |

## 映射与设计决策

### A. 启动参数（适配器的 `launch_args`，本机 / WSL / SSH 共用，见 docs/124）

顺序：`--resume <id>` **或** provider 三项 → `--model` → `--effort` → extraArgs → 位置参数首条消息。

```text
freehand [--resume <id> | --provider … [--api-base …] [--api-key-env CODEX_API_KEY]]
         [--model <m>] [--effort low|medium|high|xhigh|max] [extraArgs…] ["<首条消息>"]
```

- 首条消息以 `-` 开头或等于子命令名时前面补一个空格（`" --help me"`、`" update"`），
  `first_message` 照样把它当消息、argparse 看不到它（实测见下）。
- resume 时不传 provider 三项（Freehand 本来就忽略，只会多打一行提示）。
- `append_system_prompt` / `yolo_mode` / MCP 选项有意不消费（无对应启动面）。

### B. 托管 Provider

| cc-pane Provider 类型 | Freehand 参数 | 密钥 |
|---|---|---|
| `anthropic` / `proxy` | `--provider anthropic`，有地址时 `--api-base <Anthropic 接口>` | 通用 Provider env 注入的 `ANTHROPIC_API_KEY`（Freehand 缺省就读它） |
| `open_ai`（wire 缺省 / responses） | `--provider openai-responses`，有地址时 `--api-base`，有密钥时 `--api-key-env CODEX_API_KEY` | 通用 Provider env 对 OpenAI 类型注入的是 `CODEX_API_KEY`（不是 `OPENAI_API_KEY`），所以用 `--api-key-env` 指过去。附带好处：`agent.plan_signs` 规定「`--api-key-env` 指向非缺省变量且有值」时不用 ChatGPT 登录签名，所以即便地址是官方 `api.openai.com/v1`、用户本机也登录过 ChatGPT，用的仍是托管密钥 |
| `open_ai`（`codex_wire_api = chat`） | `--provider openai-chat --api-base … --api-key-env CODEX_API_KEY`，**必须有模型**，没有就在启动前报错 | 同上 |
| `open_ai` 登录账号（无密钥无地址） | 什么都不传，用 Freehand 自己的 ChatGPT 登录 | — |
| 其余类型 | 不在 `compatible_provider_types`；万一走到适配器直接报错 | — |

- 接口地址：`Provider::endpoint_kinds_for_cli("freehand")`——Anthropic 类只认 Anthropic 接口；
  OpenAI 类与 Codex 同口径（Responses 优先，wire = chat 时 Chat 优先，两者互为回退），
  适配器按 `effective_codex_wire_api` 选 openai-responses / openai-chat，两边一致。
- `managed_provider_conflict_env_keys(Freehand)` 托管启动前清 6 个继承键：`ANTHROPIC_API_KEY`、
  `ANTHROPIC_AUTH_TOKEN`（SDK 会自己读）、`ANTHROPIC_BASE_URL`、`OPENAI_API_KEY`、`OPENAI_BASE_URL`、
  `CODEX_API_KEY`；随后再注入本次托管 Provider 的值。密钥永不进命令行（有单测断言）。
- 不做 `FREEHAND_HOME` 隔离 / 登录账号目录：会连带切断用户的信任表、技能和会话；登录账号
  （login_account 服务）v1 不接。

### C. effort

原生 `--effort`，cc-pane 五档（low / medium / high / xhigh / max）与 Freehand 同名直接透传。
**风险**：新会话时 Freehand 校验模型支持的档位，例如某模型不支持 `max` 就报错退出、面板里
能看到 Freehand 列出的可用档位；这是 Freehand 的行为，不在 cc-pane 侧猜模型档位表。

### D. resume

- id 来源：本机启动后由 `terminal_service/freehand_session_capture.rs` 后台轮询
  `$FREEHAND_HOME/sessions/*/session.json`（`cc-panes-core/src/services/freehand_session_service.rs`），
  匹配 `cwd`/`project`（含 canonicalize 后的形态）+ `created ≥ 启动时刻 − 2s` 的最新交互会话，
  emit `terminal-resume-id-detected`（source = `freehand-session-scan`，优先级同 `rollout-scan`），
  由现有 resume 绑定链路落库，恢复时 `freehand --resume <id>`。
- 轮询约 110 秒（8×0.5s + 52×2s）：首次在某目录运行若信任提示超过这个时间才回答，这次拿不到 id。
- 同一目录几乎同时开两个 Freehand 面板时可能互相绑错（与 Cursor 的扫描同一局限）。
- 在 TUI 里 `/new` 另开的会话不会回填。
- MCP `list_resume_sessions(cliTool="freehand")` 列本机会话（headless `-p` 会话不列）；WSL 未采集。
- `supports_resume = true`。

### E. 技能

- CC-Panes 的内置 / 工作空间技能经 `project_skills::sync_for_launch("freehand", …)` 链接进启动目录的
  `.freehand/skills/<name>`（收据 + 精确 exclude + 会话租约，与 Grok 的 `.grok/skills` 同一套；
  不写 `.agents/skills`，免得和 Codex 的链接互相当成用户内容），会话结束按租约收掉。
  injection profile：`skills.mount = projectFile`。
- **前提**：Freehand 只在用户信任过的目录里读项目技能；没信任时链接在、但 Freehand 不看。
- 项目技能根表（`project_skill_service`）：`.agents/skills` 的消费方加 `freehand`，新增
  `.freehand/skills`（消费方 freehand）。
- `global_skills_dir` = `$FREEHAND_HOME/skills`（外部技能发现用；不往里写）。

### F. 平台 / 运行时

- 本机：macOS / Linux。原生 Windows 本机启动在适配器里直接报错（提示改用 WSL），
  WSL 运行时不经 `build_command`，由 `wsl_codex.rs` 调同一个 `launch_args`（
  provider env 由通用 WSL 导出链路下发）。WSL 里技能 / resume 采集不做（`runtimes.wsl = launch_only`）。
- SSH：未验证，不开放（`runtimes.ssh.launch = false`，前端菜单 / 启动器 / 启动档同步拦截）；
  命令构造仍能给出裸 `freehand`，供应商参数记为已丢弃。

### G. 实测（不登录、不调模型；`FREEHAND_HOME` 指到临时目录，在空目录里跑）

```text
$ freehand --version                                                          → freehand 0.1.3, rc=0
$ freehand --resume --help                                                    → usage…, rc=0
$ freehand --resume 20261206-101500-abc123 --model claude-opus-5-5 --effort xhigh --help   → rc=0
$ freehand --provider anthropic --api-base https://gateway.example.com/anthropic --model claude-sonnet-4-6 --help → rc=0
$ freehand --provider openai-responses --api-base https://relay.example.com/v1 --api-key-env CODEX_API_KEY --help → rc=0
$ freehand --provider openai-chat --api-base https://openrouter.ai/api/v1 --api-key-env CODEX_API_KEY --model anthropic/claude-opus-5.5 --help → rc=0
$ freehand --model gpt-5.5 --fork "fix the failing test" --help              → rc=0
$ freehand --effort low --effort medium --effort high --effort max --help    → rc=0
$ freehand --effort turbo --help                                              → invalid choice, rc=2（对照组）
```

`cli.first_message` 直接调用：`[…, "fix the failing test"]` → 首条消息；`["--resume", id, "--model", m, "continue please"]`
→ ID 保留、`continue please` 是首条消息；`" --help me"`、`" update"` → 首条消息；不补空格的 `"update"` /
`"--help me"` → 不是消息（所以要补）。`session.create()` 实机写出的 `session.json` 与上表一致
（`created` 形如 `2026-12-06T04:56:08-0800`，`cwd` 为 `/private/tmp/…`）。

## v1 不做（backlog）

| 项 | 原因 / 阻塞点 |
|----|------|
| MCP 注入 | 只有全局 `~/.freehand/config.json`，没有项目级 / 按会话入口；写用户主目录违反 docs/97「零写入」。injection profile 如实标 `mcp = none`，启动器隐藏「禁 MCP」 |
| SSH 启动 | 未验证远端链路 |
| WSL resume / 技能 | 发行版内 `~/.freehand` 的采集与技能链接未做 |
| transcript / 用量 / 上下文统计 | 需解析 `transcript.json` / `.state/meta.json`；`freehand stats` 可作为参考 |
| hooks / 状态通知 | `hooks.py` 是 Freehand 自己的扩展点，未做事件映射 |
| ACP / RPC / 编排 worker | Freehand 无 ACP；`-p --json` 是单任务 headless，未接编排（`supports_orchestrated_launch = false`） |
| 登录账号（多账号目录） | `FREEHAND_HOME` 切换会连带切走信任表 / 会话，需单独设计 |
| `--fork` | 可用 extraArgs 手动传；未接 cc-pane 的会话分叉 |
| 移动端（iOS / Android）图标 / 颜色 | 走默认样式（jcode 等同样未登记） |

## 接入点清单

### cc-cli-adapters

| 文件 | 改动 |
|------|------|
| `src/freehand.rs` | **新建**：info / capabilities / injection_profile / `global_skills_dir` / build_command；`launch_args`、`freehand_prompt_arg`、`freehand_home` 供 WSL 复用；单测 |
| `src/lib.rs` | `mod freehand` + re-export；registry 注册（muse 之后）；守卫测试 id 清单 |
| `src/project_skills.rs` | `skills_base("freehand") = ".freehand"` |
| `tests/injection_profile_honesty.rs` | CLI 数 14 → 15 |
| `web/lib/cliInjectionProfiles.json` | 加 `freehand` 条目（与注册表输出逐字段一致） |

### cc-panes-core

| 文件 | 改动 |
|------|------|
| `src/models/terminal.rs` | `Freehand => "freehand"` |
| `src/models/provider.rs` | `endpoint_kinds_for_cli("freehand")` |
| `src/services/provider_resolver.rs` | 冲突 env 表 Freehand arm |
| `src/services/terminal_service.rs` | WSL 分发组、SSH 兜底行、启动后会话扫描、技能回退守卫测试 |
| `src/services/terminal_service/wsl_codex.rs` | 调用 `launch_args`（docs/124 起不再有单独的可执行名与参数分支） |
| `src/services/terminal_service/freehand_session_capture.rs` | **新建**：启动后扫描线程 |
| `src/services/freehand_session_service.rs` | **新建**：会话列表 / 启动后检测 |
| `src/services/resume_identity.rs` | `freehand-session-scan` 优先级 |
| `src/services/project_skill_service.rs` | `.agents/skills` 消费方 + `.freehand/skills` 根 |
| `src/services/cli_update_service.rs` | `freehand` 已知 Agent：PyPI 查最新版、`freehand update` |
| `src/services/provider_service/account_tests.rs` | 接口选择单测 |

### src-tauri

| 文件 | 改动 |
|------|------|
| `src/services/orchestrator_service.rs` | `list_resume_sessions` 加 `freehand`（本机） |

### web

`types/terminal.ts`（KNOWN_CLI_TOOLS）、`types/provider.ts`（Provider tab）、`CliToolSelect.tsx` +
`assets/index.css`（身份色）、`CliBrandIcon.tsx`、`sidebar/launchMenu.ts`、`utils/cliTool.ts`（SSH 拦截）、
`utils/providerCompatibility.ts`、`launcher/launcherModel.ts`（YOLO 自带 / 禁 MCP 清零 / SSH issue）、
`LauncherDialog.tsx`、`launcherArgsPreview.ts`、`panes/terminalCliInstallHint.ts`、`home/agentCatalog.ts`
（Windows 给 WSL2 安装命令）、`providers/launchProfileHelpers.ts`、`settings/CliLaunchersSection.tsx`、
`stores/useResumeBindingStore.ts`、i18n（en / zh-CN 的 launcher / providers / settings / sidebar）及对应测试。
