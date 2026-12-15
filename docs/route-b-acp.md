# Route B S14 · ACP 会话

## 启用与回退

默认仍由桌面持有会话。要使用 daemon ACP，先配置 `orchestrator.host = "auto"`，再开启「后台能力 → Agent Chat（ACP）」或给新 daemon 设置 `CC_PANES_DAEMON_ACP=1`。只在 daemon 拿到编排租约并发布包含 `daemonAcp: true` 的有效 manifest 后，桌面才把新普通会话交给它。已运行的 daemon 不会因为桌面重启自动读到新的环境变量。

关闭独立开关后，下一代 daemon 通过桌面的私有桥提供 ACP。不要为了切换开关直接终止仍有活动终端或对话的 daemon。桌面单独运行时不依赖 daemon HTTP 路由。

- **引擎。** 客户端只指定注册表里的引擎 ID。SSH 和桌面启动配置仍由桌面处理。Claude、DSH 默认由桌面准备。没有桌面时，要求桌面准备凭证的请求明确失败。daemon 不会在收到认证请求后自动发起登录。Bot 和自动化可用各自的开关复用内部 ACP 实例，不会因此对外打开聊天 API。
- **所有权。** 每个 daemon 进程惰性创建一份聊天服务。适配器与事件环使用进程级运行时。任期切换更新访问凭证，不会重启聊天进程。桌面与 daemon 使用同一历史目录，分别锁定聊天 ID 与持久会话 ID。识别出已占用的对话后，新的启动请求返回 `ACP_CHAT_OWNED`。换任期时，桌面重新读取 manifest，按已处理序号恢复 WS。
- **权限。** 网页仍走 `/api/acp` 与 `/ws/acp`。会话请求不能声明已配对设备身份，来源头仅对桥令牌有效。桌面命令使用独立的桥令牌，保留原 chat ID。公共对话请求不能代替 Bot 和自动化修改托管会话。用户响应权限和表单请求时，仍由原服务检查当前等待的请求。
- **运行记录。** 桌面与 daemon 分别独占 `agent-chats/runtime-records` 和 `agent-chats/runtime-records-daemon`，避免另一个进程启动时把进行中的任务标为中断。桌面只读合并两个数据库的列表和事件，统一排序和分页。恢复检查点前同时检查 daemon 中仍在运行的任务。

## 使用已准备的 Claude 和 DSH

同时启用 ACP 和「使用本机已准备的 Claude 和 DSH」后，没有桌面时才尝试本地启动。Claude 要求可用的 Node、版本与 `CLAUDE_ACP_PACKAGE` 完全一致的本地适配器及其入口，开启网关脱敏时仍走桌面。DSH 要求本地 Node 启动入口和已安装完整依赖的托管 profile。后台不执行 npx 下载、账号选择、认证或 profile 同步。

启动及后续新回合复核配置与权限。配置不可读、授权撤销或适配器切换到不允许的模式后，不再提交新回合。取消和停止仍可用。该开关不改变普通 Claude 终端的 PTY 路径，不会自动替机器人或定时任务开启审批。

## 隔离验证

从仓库根运行以下测试。测试使用系统 Python 启动临时的 JSON-RPC 适配器，所有数据库、引擎注册表和项目都位于临时目录。无需登录模型账户。测试不启用标记为忽略的真实引擎用例。

```sh
cargo test --locked -p cc-panes-daemon daemon_acp_
cargo test --locked -p cc-panes-core --lib acp_
cargo test --locked -p cc-panes-api acp_bridge
cargo test --locked -p cc-panes --lib acp_
```

daemon 集成测试覆盖无桌面启动、桌面和移动端共用快照、运行者互斥、断线补播、审批、取消、重复消息、停止和换任期。桌面事件投影、WS 路由和运行日志合并均有独立测试。图形窗口和真实账号登录不在这些自动化用例内。
