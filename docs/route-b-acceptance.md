# Route B 隔离验收

本清单对应 [docs/123 §7、§8](123-daemon-orchestration-route-b.md) 和 [docs/61 灰度前置清单](61-orphan-session-adoption.md)。自动检查通过仅表示当前平台、当前构建下列出的场景通过。跨平台与历史版本实机检查仍须独立签收。默认值保持 `desktop`。

## 运行

在源码根目录使用项目的 Rust 工具链、Tauri 构建依赖和 Node 22 以上版本。脚本用 `--locked --offline`，本地需已有 Cargo 依赖缓存。机器负载高时可设置 `CARGO_BUILD_JOBS=2`。独立工作树请指定独立 `CARGO_TARGET_DIR`。

```sh
node scripts/accept-route-b.mjs
```

- macOS 和原生 Windows 默认执行全部检查。Linux 原生环境同样默认执行全部检查，须具备 Tauri 的构建依赖。仅运行后端可用 `--daemon-only`，仅运行桌面 Rust 调用路径可用 `--desktop-only`。两者都不启动 Tauri 图形界面。
- WSL 默认只执行非宿主分支和兼容性检查。测试临时目录应在 WSL 自己的文件系统内。切勿把 Windows 的数据目录传给 WSL daemon。
- 脚本从 Cargo 本次输出中选取可执行文件。Rust 集成测试使用 `CARGO_BIN_EXE_cc-panes-daemon`，核对实际子进程、启动时间、地址和 SHA-256。脚本枚举测试并按全限定名运行，测试缺失、同名、被忽略、通过数不符或为零都失败。需要真实 web 二进制的用例单独以 `--ignored` 精确运行。
- 测试使用临时 HOME、配置、数据库、运行目录与回环端口。每次启动由子进程自己生成凭证。退出时只关闭本次启动的进程。无需操作已安装应用、生产 daemon、真实账号或远程机器。
- 记录源码提交、平台、二进制哈希、测试通过数及所有剩余待验项。该脚本不切换默认值，也不发布或升级。

## 矩阵

下表中“旧”指不支持 Route B 的版本。“新”指当前源码构建。模拟未发 hello 的连接只能证明本版本的让出行为。

| §7 | 场景 | 自动证据和边界 |
|---|---|---|
| 1 | 旧桌面 + 旧 daemon | 旧状态响应可解码。两份历史二进制共同运行未覆盖。 |
| 2 | 新桌面 + 旧 daemon | 桌面用缺能力字段的状态夹具判为旧版本，验证回退和租约交接。可指定旧 daemon 的绝对路径运行独立子进程测试。该用例不覆盖旧桌面安装包。 |
| 3 | 新桌面 + 新 daemon | 同协议优先级、真实文件库抢租、唯一写者、工具转发、事件与启动回执。客户端用测试替身。 |
| 4 | 桌面协议更新或数据库超窗 | 在任期中迁出窗口、较新桌面接管、旧任期被拒写。 |
| 5 | 旧桌面连入 | 新 daemon 子进程接收不发 hello 的真实 control WS，等待真实超时，检查释放租约、退役 manifest、断开后新 epoch。 |
| 6 | 无桌面 + 新 daemon | 子进程身份与 token 轮换、离线门禁和桥、工作流准入。Unix 用隔离的假 CLI 走 PTY 建会话与工作流，Windows 原生 ConPTY 另验。 |
| 7 | 无桌面 + 旧 daemon | 旧协议缺字段与降级夹具。旧版进程下 ctl 回退需另验。 |
| 8 | 旧桌面关闭 daemon 后仍直写 | 仅验证新写者的隔离。该组合对旧写者无保证，禁止在真实共享数据上试跑。 |
| 9 | 混用 V50 / V51 写者 | 用真实 V50 结构的临时库验证旧库拒绝且不迁移，不启动两份旧写者。降级前先安排停机切换。 |
| 10 | 关闭开关 | 配置缺省、硬关闭、真实进程运行时切回 `desktop`，核对租约、manifest 和端口。 |

## 后台服务与设备接管

默认仍使用 `desktop`。在临时配置中启用终端 daemon、将 `orchestrator.host` 设为 `auto`、开启 Web 访问并允许已配对设备后，同一数据目录只有一个随附 Web 进程。新 daemon 持有它，正常退出桌面不会停止它。明确关闭 Web、停止 daemon 或注销系统用户会使远程入口不可用。旧 daemon 未声明能力时由桌面管理 Web，退出桌面后该入口也随之停止。更新时若有活动 PTY 或其他桌面，保留原 daemon，待空闲时再换代。不能靠重启桌面把现有会话迁移到另一个进程。

设备仍需有效配对。原写租约尚未到期时，普通接管会返回冲突。默认租约约 30 秒，等待到期后再试，未放宽强制接管权限。新宿主消费待发队列前核对任期、写权限、暂停状态和输入等待状态。遇到不确定的发送结果时不自动重发。其他桌面持有写权时保守暂停自动写入。

普通 Claude 终端通过原生 PTY 运行。Agent Chat 的 Claude 和 DSH 可选择使用已在本机准备好的适配器，仍需在桌面完成首次准备与交互式登录。工作流有待批阶段时继续等待，重连摘要不代表用户已看到或批准。最多保留 50 条摘要，待审优先。数据目录下的 `runtime/offline-notices-v1.json` 只保存类别、去重哈希、次数与时间，重启后重建通用摘要。对应 WebSocket 帧写入成功后清理。写入失败会重试，崩溃时最后一次异步写入可能尚未完成。审批按钮、表单和操作系统通知仍取决于各自的客户端。旧任期被强制让出时，未完成的 IM 回合在下次同渠道启动时提示结果未确认，不重放指令。

在桌面「设置 → 设备与访问 → Web 访问」中，可逐项选择后台能力。所有新增开关默认关闭。对应的 `orchestrator.background` 配置保存在当前配置目录。旧的进程环境变量优先，有明确覆盖时仅 `1` 开启。环境变量不控制登录启动或远程审批。Web 和无关的桌面设置保存均不改变这些授权。

新能力按新 daemon 启动时的配置开放。已有 daemon 会在重读设置后收回已关闭的聊天、Bot、自动化、IM、Mesh 广播及共享 MCP 能力。撤销后可能触发宿主交接，不强制关闭用户 PTY。重任务名额仍按当前进程维护，下一代 daemon 重新选择所有者。保留会话时不要为使开关生效而强制终止进程。

- **登录启动** 只注册当前用户的启动项。登录时重新核对默认配置目录、已初始化的数据库、终端共享和自动宿主，复用存活的进程。支持 Windows HKCU Run、macOS LaunchAgent 和 Linux XDG Autostart。自定义 `CCPANES_CONFIG_DIR` 不注册登录项。关闭开关不会终止当前会话。系统注销期间不保证可用。
- **远程审批** 在宿主桌面保存后生效。配对设备在「设备」页查看待审批的工作流阶段，逐项确认。审批票据限签发设备、任期、阶段和版本，120 秒到期。写入时核对当前权限、设备与租约。重复相同决定只返回原结果。断线后先刷新，禁止自动重发。该入口不代理 CLI 权限问题或账号登录。


| 开关 | 生效范围 |
|---|---|
| `CC_PANES_DAEMON_ACP=1` | [ACP 会话和重连](route-b-acp.md)，不代替桌面登录 |
| `CC_PANES_DAEMON_PREPARED_ENGINES=1` | 配合 ACP 使用已准备的 Claude / DSH，引擎、权限和脱敏配置不满足时要求桌面处理 |
| `CC_PANES_DAEMON_MESH_DISCOVERY=1` | 仅在允许设备连接且 Web 已对局域网监听时广播本机，不会自动开启局域网或完成配对 |
| `CC_PANES_DAEMON_BOTS=1` | Bot 和 Mesh 请求，保留现有共享与审批策略，设备浏览仍由桌面负责 |
| `CC_PANES_DAEMON_AUTOMATIONS=1` | 由活动宿主独占自动化调度，旧桌面连接时避让 |
| `CC_PANES_DAEMON_IM=1` | 无桌面时转发订阅事件。Telegram 入站另需 Bot 开关、已启用的入站渠道和原发送者授权 |
| `CC_PANES_DAEMON_SHARED_MCP=1` | 跨任期持有共享 MCP 进程，锁交接限时 2 秒，超时保留桌面回退 |
| `CC_PANES_DAEMON_HEAVY_JOBS=1` | 由 daemon 维护同一份重任务名额，是否限流仍取原有设置 |

### 专项隔离测试

- `node scripts/accept-route-b-macos-privacy.mjs` 仅运行模拟的凭证、权限和临时凭证覆盖测试，不触发真实授权弹窗。
- `node scripts/accept-route-b-wsl.mjs` 仅在真实 WSL 内核和独立 Linux 临时文件系统执行。其他环境直接退出，不能代替真实 WSL。
- macOS 或 Linux 上验证无窗口登录入口可用下面的隔离脚本。它只操作测试目录和自己创建的进程，不写系统登录项。

```sh
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../cc-book-target}"
cargo build --offline --locked -p cc-panes -p cc-panes-daemon --bin cc-panes --bin cc-panes-daemon --example login_fixture
node scripts/accept-route-b-login.mjs "$CARGO_TARGET_DIR/debug/cc-panes" "$CARGO_TARGET_DIR/debug/cc-panes-daemon" "$CARGO_TARGET_DIR/debug/examples/login_fixture"
```

- `node scripts/accept-route-b.mjs --paired-only` 使用一次性配对、本机回环地址、当前测试程序充当的原生 PTY 子进程和临时 Webhook。通过设备端的路由核对断连前后空间、旧会话租约到期、新会话、实时输出和恢复快照。检查补报后工作流保持待审、未绑定任务，再显式启用、确认指定阶段并检查重复提交、改错阶段和撤销权限后的行为。Windows 请使用临时用户或隔离的 CI runner，避免继承日常账户的注册表环境。此场景使用真实 daemon 和 Web 进程，桌面控制连接由测试代替，不能证明两台机器间的网络或防火墙设置。
- `node scripts/accept-route-b-macos.mjs` 使用临时标识、非持久 WebKit 和两个先后退出的 Tauri 进程，验证菜单、状态面板及同一条 PTY 重连。需要图形会话。该测试不调用真实模型或钥匙串授权。
- 将 `CC_PANES_TEST_LEGACY_DAEMON` 指向可用的历史二进制，再执行 `cargo test --locked -p cc-panes-daemon --test route_b_acceptance current_client_falls_back_with_a_real_legacy_daemon -- --ignored --exact`。只在临时目录启动新的历史进程，不连接已运行的用户服务。

## 发布前尚需验证

1. 原生 Windows 上运行完整脚本，再以隔离 dev 桌面检查 ConPTY、桌面热重连、启动标签只建一次、旧版本交接与退回 `desktop`。区分普通 Windows、WSL NAT 与 mirrored 网络。
2. WSL 内运行非宿主检查，确认禁用原因为 `underWsl`、无编排端口和 manifest、未生成 data.db。通过 Windows 宿主 IP 访问的真实 CLI 链路另验。macOS 的 drvfs 路径夹具不能代替 WSL。
3. macOS 原生 dev 窗口验证实际菜单与面板、授权和通知、桌面关闭及恢复。脚本中的桌面端口和 HTTP / WS 夹具不覆盖原生窗口和系统权限交互。
4. 准备匹配版本的历史二进制时，使用独立数据副本。执行升级回滚前核对 docs/61 的备份、存活会话、维护窗口和退出条件。不能用清空真实会话来满足测试前置条件。
