# 117 · 密钥脱敏网关（隐私开关 `redactGateway`）

> 相关：docs/113（MCP Hub 的托管与注入方式）、CLAUDE.md「daemon 边界」几条 Gotchas、`boundary_events.rs` 契约表。

## 1. 做什么，不做什么

开启「设置 → 隐私与安全 → 密钥脱敏网关」后，**本机终端**里用 **API key 账号**启动的 Claude Code / Codex 会话（以及 Codex 的 Agent Chat，§8.1），请求先到本机网关。网关把请求体里的密钥类内容换成占位符，再转发给原上游；响应原样流式回传。

| 硬约束 | 怎么保证 |
|---|---|
| 默认关闭，关着时没有任何入口 | `PrivacySettings.redact_gateway` 缺省 false（Dev 也一样）；状态栏标记、预览徽章都以开关为前提 |
| 绝不作用于订阅登录 | 判定只认 `AccountKind::ApiKey` **且这次确实带着 key**。「API key 账号但没填 key」会落回 CLI 自己的登录，同样不走 |
| 不改认证方式 | 鉴权头（`x-api-key` / `Authorization`）原样透传，网关不读、不存、不打日志 |
| 网关不可用不悄悄直连 | 失败关闭：拒绝启动，报带码的启动错误（§5） |

## 2. 架构

```
CLI ──http──▶ 127.0.0.1:<port>/<路由 token>/v1/messages?beta=true
                 │  RedactGateway（cc-panes-core/src/services/redact_gateway/）
                 │  token → 原上游（只在内存）；解压 → 改写文本字段 → 转发
                 ▼
             原上游 base URL + 原路径 + 原 query（经与 CLI 相同的代理）
```

### 2.1 宿主：跟着 PTY 走（daemon 模式下就在 daemon 里）

关掉窗口后会话在 daemon 里继续跑；网关若跟 app 退出，这些会话的请求会全挂。所以网关**不挂在 orchestrator 上**（与 MCP Hub 不同，Hub 后端的共享 MCP 进程归 app，而这里的流量归会话）。

实现上网关是**进程级单例**（`RedactGateway::global()`），由 `TerminalService::create_session` 在需要时懒启动。daemon 模式下 `create_session` 跑在 daemon 进程里，网关自然就在 daemon 里；in-process 模式与 cc-panes-web 同理跟着各自的会话。网关有自己的线程和 tokio runtime，同步 bind（端口立刻可知、失败立刻可报），不依赖调用方的运行时上下文。监听线程意外退出时置失效标记，下一次启动会换新端口重起；旧会话的地址随之失效（请求报错，不会绕过）。

### 2.2 路由

- Claude：改写 `ANTHROPIC_BASE_URL`（走 `--settings` env，压过用户 settings 里的同名键）。没填地址的官方 API 上游取 `https://api.anthropic.com`。
- Codex（OpenAI 类型）：适配器把 `CliProvider.base_url` 写进 `-c model_providers.<id>.base_url`，这才是生效地址，网关改写它；没填取 `https://api.openai.com/v1`。
- Codex（本机网关 / Magpie 类型）：适配器不声明 model_provider，沿用 `OPENAI_BASE_URL`，网关改写这个变量。网关链在 Magpie 前面：能到 Magpie 的请求一定先过网关。
- 统一在 `ProviderLaunchEnv` 上改（`apply_gateway_base_url`），下游的 `provider_vars` / 托管 env / `CliProvider` 都从它派生，不会出现一处改了一处漏了。
- 路由 token 24 字节随机。token → 上游的映射只在网关进程内存里，不落盘、不进日志（`RouteHandle` 的 `Debug` 也打码）。token 本身会出现在 CLI 的环境变量和 `claude-provider-<session>.json` 里——这是 CLI 必须知道的地址，脱离本机网关没有意义。
- 子进程 `NO_PROXY` 补 `127.0.0.1,localhost`，CLI 连网关不绕代理；网关出站用的代理与 CLI 原本会用的一致：按子进程最终环境的合并顺序解析——设置里的代理打底，runner 的 `extra_env` 其次，供应商 / 账号上填的变量最后（`gateway_proxy_env`，先合并再取）；都没有时看宿主进程环境。
- 出站**不跟随重定向**（`redirect::Policy::none()`）：3xx 原样交回 CLI。跟随跨域跳转会把 `x-api-key` 带过去，302 还会把 POST 改成 GET。
- 会话退出 / 被关闭时撤路由、丢统计；启动没走完时 `RedactRouteGuard` 撤掉刚登记的路由。

### 2.3 daemon 边界

- daemon 换代前新代码不生效（CLAUDE.md Gotchas）。旧 daemon 不认识开关，会**直连**。所以 app 在把创建请求发给 daemon 之前做预检：`launch_requires_redact_gateway`（同一套判定，用打码的启动环境，不读钥匙串）为真时，调 `POST /api/redact-gateway/prepare`：
  - 404/405（旧 daemon）→ `REDACT_GATEWAY_DAEMON_UNSUPPORTED`，拒绝启动；
  - 新 daemon 立刻重读设置（绕过 create 路径的 2 s 限频），回答 `enabled`；不是 true → `REDACT_GATEWAY_UNAVAILABLE`。
  - daemon 掉线重连后的重试同样过一遍预检，不过就不重试。
- daemon 自己也不留窗口：create 路径的设置重读原先限频 2 s，开关刚打开的 2 s 内经 daemon 建会话（不经 app 预检的调用方）会拿旧值直连。现在按 config.toml 的 (mtime, 长度) 判断——文件变了立刻重读，没变才受 2 s 限频（批量恢复仍不狂读文件）。
- 核实过的旁路：orchestrator `create_backend_session_with_deadline` 的 `app_handle = None` 分支不做预检，但生产调用点（`launch_task` 两处）都传 `Some(app_handle)`，None 只出现在单测；且上一条已让 daemon 自己看到最新开关。
- 统计走查询：`GET /api/sessions/{id}/redactions`（`TerminalBackend::get_redaction_stats`，形态同 `output-flow`）。两条都是**请求-应答**，不是事件，也不是需要排队投递的入站消息，所以不进 `BOUNDARY_EVENTS` / `INBOUND_CONTROL_MESSAGES`（先例：`output-flow`、`provider-secrets/temporary`）；没有新增跨界事件。

## 3. 脱敏规则（`rules.rs`）

只认「密钥形态」，不做 PII / 邮箱（会误伤代码）。按顺序：

| kind | 形态 |
|---|---|
| `private_key` | 整个 PEM `-----BEGIN … PRIVATE KEY-----…-----END …-----` 块 |
| `url_credentials` | `scheme://user:pass@` 里的 `user:pass`（用户名可空，如 `redis://:pass@host`；保留 scheme 与 host） |
| `anthropic_key` / `openai_key` | `sk-ant-…` / `sk-…`（≥20 位，需同时含字母和数字） |
| `aws_access_key` | `AKIA…` / `ASIA…` |
| `github_token` | `ghp_ gho_ ghu_ ghs_ ghr_` / `github_pat_` |
| `slack_token` | `xox[abposre]-…` |
| `google_api_key` | `AIza…` |
| `jwt` | `eyJ….eyJ….…` |
| `bearer` | `Bearer <token>` 里的 token（≥16 位，含字母和数字；保留 `Bearer `） |
| `env_secret` | 整行就是一条赋值：行首 `NAME=value` / `export NAME=value`，NAME 必须是全大写 env 惯例 `[A-Z][A-Z0-9_]*`（`key=lambda …`、`api_key=os.environ["X"],` 这类小写 Python 关键字参数不认）；按 `_` 切段后任一段是 KEY/TOKEN/SECRET/PASSWORD/PASSWD/PWD/PASS/CREDENTIALS（或以 APIKEY/SECRETKEY/ACCESSKEY/TOKEN/SECRET/PASSWORD 结尾）。值是引号串（引号后只能跟空白 / ` #` 注释到行尾），或延伸到行尾 / ` #` 注释的裸值；裸值含 `()[]{},;` 或引号即视为代码不动。值 ≥6 字符，且不是数字、布尔、`${VAR}` / `$VAR` / `<...>` 这类引用。只换值，引号保留。**不覆盖 JSON / YAML 键值形式**（`"apiKey": "…"`、`password: …`），那类只靠前面的厂商前缀 / 结构规则兜 |

- **确定性**：占位符 `[REDACTED:<kind>:<8 位 hex>]`，hex 是「指纹密钥 + kind + 原文」的 SHA-256 前 4 字节。指纹密钥持久化在数据目录 `redact-gateway.key`（32 字节，0600，「临时文件 + 硬链接」不覆盖地创建，app 与各代 daemon 共用），进程重启、daemon 换代后占位符不变，prompt cache 前缀不被破坏；上游拿不到密钥，没法用短指纹撞库低熵口令。文件读写失败（或内容损坏，不会被覆盖）时退回进程内随机密钥并记 warn——只是跨进程不再稳定。
- **幂等**：任何规则都不会再命中占位符。
- 现有 `heavy_command_normalize::redact` / `redact_cli_text_for_log` 没有直接复用：前者按命令行 token 切分、后者只掩 `token=` 一类赋值，两者都输出固定 `***`（不确定性映射会让模型分不清两个不同密钥），也不处理自由文本里的厂商前缀。敏感名词表与它们同源思路，但按 `_` 分段判定，避免 `MAX_TOKENS` 误伤。
- 「用户自定义额外屏蔽字面量」本期**没做**（见 §8）。

## 4. 改写范围（`body.rs`）：只换文本，结构不变

- 用自带的保序 JSON 树解析：对象键顺序、重复键原样保留，只换字符串值。解析前把孤立的 UTF-16 代理转义（截断的 emoji，如 `\ud83d` 后面没跟低位代理）等长换成 `\ufffd`——serde_json 拒收它们，不处理就会整包解析失败；只在需要重新序列化时生效，没命中照旧转发原字节。**没有命中时转发原始字节，一个字节都不动**；命中时重新序列化（紧凑 JSON，与 CLI 自己发的形态一致）。
- Anthropic Messages：`system`（字符串或 text 块）、`messages[].content`（字符串、`text`、`tool_result` 的字符串或 text 块、`tool_use.input` 的字符串叶子、纯文本 `document.source.data`）。
- OpenAI Responses：`instructions`、`input`（字符串；`message` 的 `input_text/output_text`；`function_call.arguments`；`function_call_output.output`；`custom_tool_call(_output)`；`local_shell_call.action.command[]`）。OpenAI Chat：`messages[].content`、`tool_calls[].function.arguments`。
- 工具调用参数（`function_call.arguments`、`tool_calls[].function.arguments`、旧版 `function_call.arguments`）是 JSON 字符串：先解析成树逐叶子扫（`.env` 内容在 JSON 里是 `\n` 转义，整串扫时行首锚点失效），命中才序列化回去，没命中一个字节都不动；不是 JSON 才整串扫。
- 内容块按**黑名单**处理：除下面这些，其余块（含未知 / 新出的块类型、服务器工具结果）的字符串叶子都扫；Responses `input[]` 里认不得的项同理。
- **一律不动**：`thinking`、`redacted_thinking`、`reasoning`、`compaction` 整块，图片 / 音频块（`image` / `input_image` / `input_audio`），所有 `signature` / `encrypted_*` 字段，`type` / `id` / `tool_use_id` / `call_id` / `media_type` 这类结构字段，base64 `source.data`、`file_data`、`data:…;base64,…` URL；以及 `tools` 定义、`metadata`（不在扫描路径上）。改了 thinking 或签名 API 会直接 400。
- 已知副作用：模型看到的是占位符，可能把占位符原样写回文件或命令（例如「把 .env 里的 key 填进配置」会写进占位符）。这是功能本身的语义，描述里写了「模型看到的是占位符」。

## 5. 失败策略

| 情况 | 行为 | 理由 |
|---|---|---|
| 开关开、这次该走网关，但网关起不来 / 上游地址非 http(s) / 代理地址无效 | 拒绝启动，`REDACT_GATEWAY_UNAVAILABLE` | 失败关闭，不悄悄直连 |
| daemon 太旧 / 没看到开关 | 拒绝启动，`REDACT_GATEWAY_DAEMON_UNSUPPORTED` / `REDACT_GATEWAY_UNAVAILABLE` | 同上 |
| 请求体编码认不得或解压失败 | 该请求回 415，不转发 | 看不见内容就不能放行。支持 gzip / deflate / br / zstd（ruzstd，纯 Rust）。本机 Codex 0.169 二进制里有 `enable_request_compression` 特性开关；它是否会在 API key + 自定义 provider 时压缩，本机没法从二进制确证（印象是只在 ChatGPT 登录 + 官方 provider 下压），所以直接支持 zstd，不赌 |
| 请求体超过 64MB（解压前或解压后） | 413 / 415，不转发 | Anthropic Messages 上限 32MB，留一倍余量；未压缩的请求体不复制 |
| 请求体解析不了（容忍孤立代理后仍失败，如 `1e400` 溢出数字），且是模型端点（`…/messages`、`/messages/count_tokens`、`/responses`、`/chat/completions`）或 JSON Content-Type | 422，不转发，记 warn | 失败关闭：解析不了就不知道里面有没有密钥 |
| 同上但既非模型端点也非 JSON | 原样转发，记 info，计入 `passthrough` | 不是发给模型的内容 |
| JSON 解析成功但形状认不得 | **原样转发**，记一条 info 日志（路径、content-type、字节数、原因；不含内容和 token），计入 `passthrough` | 能解析、只是没有已知的文本字段 |
| 命中但重新序列化失败 | 500，不转发 | 不能放行已识别出密钥的原文 |
| 代理是 socks5 / socks5h | 照常走（core 的 reqwest 开了 `socks` feature） | 缺 feature 时 socks 代理会被当 HTTP CONNECT，每个请求 502 |
| 上游连不上 | 502（Anthropic 错误形状，OpenAI 客户端也读得出 `error.message`），错误信息去掉 URL | CLI 按 API 错误处理 |
| WebSocket 升级 | 501 | 只支持 HTTP；Codex 自定义 model_provider 默认不走 WS |

不加顶部横幅：启动错误走现有启动失败提示（`errors.json` 两个新码，中英各一份）；其余只写日志。

## 6. 判定口径（`plan.rs`，单源）

`plan_gateway_route(provider_type, cli_tool, local_runtime, launch_env)` 同时被三处用：启动（真密钥）、注入预览（打码值）、app 侧 daemon 预检（打码值）。

- 必须：本机运行时、`account_kind == ApiKey`、托管供应商（`ProviderMode::Managed`）。
- Claude：类型是 Anthropic / Proxy / 本机网关，且 `ANTHROPIC_API_KEY` 或 `ANTHROPIC_AUTH_TOKEN` 有值。
- Codex：类型是 OpenAI / 本机网关，且账号有 key（或 `CODEX_API_KEY` / `OPENAI_API_KEY` 有值）。
- 其余（Bedrock / Vertex 的签名请求、配置目录、Gemini / Kimi / Grok / OpenCode…）一律不走。

## 7. 可观测与界面

- 每个会话按 kind 累计「不同密钥个数」（按指纹去重；每次请求都带完整历史，替换次数会远大于它，另给 `replacements`）、请求数、原样转发数。不记原文。
- 状态栏：开关开着、会话是本机 Claude / Codex 时每 15 s 查一次；确实走网关才出现一个 `--app-text-tertiary` 色的小盾牌 + 不同密钥数，悬浮看按 kind 明细。不弹窗、不横幅。
- 供应商「启动时实际注入（预览）」：开关开着且会走网关时，地址那一行显示 `http://127.0.0.1:<port>/<route>`，旁边徽章写「本机会话经脱敏网关 → 原上游」。
- 隐私页描述写明覆盖范围：本机终端 + API key 账号 + Claude Code / Codex（含本机网关类）+ Codex Agent Chat；订阅登录、WSL / SSH、其他 CLI 不走；Claude Agent Chat 开着网关时拒绝启动。
- 预览徽章里的原上游走「截图隐藏账号」的 URL 打码（只遮域名）。

## 8. 覆盖范围与已知局限

| 不覆盖 | 原因 |
|---|---|
| 订阅登录账号 | 硬约束 |
| WSL / SSH | 网关在宿主的回环地址上，WSL 有自己的主机改写，SSH 远端看不到本机回环 |
| Claude 的 Agent Chat（claude-agent-acp） | 开关开着且本该走网关时**拒绝启动**（`REDACT_GATEWAY_AGENT_CHAT_UNSUPPORTED`），见 §8.1 |
| Pi RPC、自动化 headless | 独立启动路径，本期没接 |
| 原生模式（不托管供应商、用户自己的环境变量 / cc-switch 写的 settings） | CC-Panes 不知道 key 和上游，无从判定 |
| 其他 CLI | 协议各异，先把 Claude / Codex 做可靠 |
| 用户自定义「额外屏蔽字面量」 | 本期未做；需要 PrivacySettings 附带字段 + 设置页编辑器，留待后续 |
| 响应侧脱敏 | 只脱敏发出去的请求 |

### 8.1 Agent Chat

`agent_chat_launch.rs::route_agent_chat_through_redact_gateway`，判定与终端同源（`redact_gateway_route_plan`）：

- **Codex（App Server / codex-acp）接网关**：上游地址经 `-c model_providers.<id>.base_url`（本机网关类型是 `OPENAI_BASE_URL`）注入，与终端同一机制，用户 config.toml 盖不掉，可靠。子进程环境补回环 `NO_PROXY`。Agent Chat 子进程归 app，网关在 app 进程里起；路由不随聊天会话撤销（聊天会话不回调到这一层），按「上游 + 代理 + NO_PROXY」去重复用（`register_shared_route`），反复开聊天不会让路由只增不减，随 app 退出失效。
- **Claude 拒绝启动**：claude-agent-acp 不收 `--settings`，地址只能经进程环境给；用户 / 项目 `settings.json` 的 `env.ANTHROPIC_BASE_URL`（cc-switch 就会写）会盖掉进程环境，网关可能被静默绕过。不能保证就失败关闭。
- 开关关着、或这次本就不该走网关（订阅登录、系统默认等）时行为不变。

其他：

- 走官方 Anthropic API 时 base URL 变成了本机地址，Claude Code 可能把它当第三方端点，个别依赖「官方域名」判断的默认行为（如部分 beta 特性的默认值）会变。需要真机观察。
- Codex + 本机网关类型依赖 `OPENAI_BASE_URL`；若用户 `config.toml` 自己指定了别的 `model_provider`，请求既不过 Magpie 也不过网关（现状如此，与本功能无关，但用户可能以为受保护）。
- 开关只影响之后新启动的会话；已在跑的会话不会被中途改道。

## 9. 验证

```bash
T=../cc-pane-target-privacy
CARGO_TARGET_DIR=$T cargo test -p cc-panes-core --lib -- redact_gateway privacy_switches provider_service
CARGO_TARGET_DIR=$T cargo test -p cc-panes-daemon -- redact_gateway
CARGO_TARGET_DIR=$T cargo clippy -p cc-panes-core -p cc-panes-daemon -p cc-panes-web -p cc-panes -- -D warnings
npx vitest run web/components/panes/RedactionIndicator.test.tsx web/components/settings/PrivacySection.test.tsx web/i18n/providerAccountErrors.test.ts web/components/providers/accounts/EnvPreviewSection.test.tsx
```

集成测试（`redact_gateway/tests.rs`）在本地起假上游：鉴权头 / 状态码 / 自定义响应头 / 路径与 query 原样，thinking 不动，gzip / zstd 请求体解压后脱敏，不认识的编码拒收，3xx 原样交回不跟随，解析不了的模型请求 422 且上游收不到，孤立代理照常脱敏，持久化密钥让两个网关实例给出同一占位符，SSE 第一块在上游结束前就到（不缓冲），撤掉的路由 404。

需要真机验证：daemon 换代后，Claude（官方 API 与中转）、Codex（OpenAI 类型与 Magpie）各起一个会话，确认对话正常、prompt cache 命中率不掉、状态栏计数出现；把 key 贴进对话后计数 +1；关掉窗口后 daemon 里的会话继续可用。
