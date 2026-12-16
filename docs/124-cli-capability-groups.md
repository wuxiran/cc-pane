# 124 · CLI 知识收口：六组能力

**判断标准**：一段代码只要需要知道「这是哪个 CLI」才能写对，这份知识就由该 CLI 的适配器声明；
功能本身的流程留在外面，只查能力、不认 CLI。

现状（2026-12-16，`dev/v0.13.10`）：适配器之外按 CLI 写死的分支有 339 处、57 个文件
（`node scripts/check-cli-leaks.mjs`）。`CliToolAdapter` 已统一本机启动、MCP / Skills 注入与 hook 映射，
其余知识各处各写一份，并已出现不一致。

## 六组能力

| 组 | 内容 | 位置 |
| --- | --- | --- |
| descriptor | 可执行名、主目录与环境变量、共享 / 隔离条目、安装与升级、供应商冲突变量、接口类型、ACP 命令 | `cc-cli-adapters/src/descriptor.rs` |
| launch | 三种运行时共用的启动参数、会话 id 获取策略、信任目录 | `cc-cli-adapters/src/launch_args.rs`、`resume_id.rs`、`lifecycle.rs`（信任与卸载残留） |
| injection | MCP / Skills / 提示词注入 | 已有 `InjectionProfile`（docs/110） |
| discovery | 读取用户已有的 Skills、MCP | `cc-cli-adapters/src/discovery.rs` |
| events | hook 映射、hook 内容解析、终端状态、权限审批 | `cc-cli-adapters/src/hook_turn.rs` 等 |
| sessions | 会话目录、列表、记录、用量、额度、登录状态 | `cc-panes-core/src/services/cli_sessions/` |

`sessions` 与登录状态依赖账号、WSL 发现，实现放 core；其余放适配器 crate。
适配器 crate 不得依赖 `cc-panes-core`。

## 约定

1. **每组一个模块**，`CliToolAdapter` 上每组只加少量方法，默认值一律保守（空 / 不支持）。
   不把六组揉成一个大结构。
2. **不支持要说出来**。运行时做不到的选项返回「已丢弃」清单并记日志，不许静默忽略；
   不许用 `_ => {}` 吞掉未处理的 CLI。
3. **不猜**。没核实过的字段名、包名、路径按「未知」返回，并在注释里写依据。
4. **行为不变优先**。迁移 PR 只改结构；顺带修的 bug 单列在 PR 说明里并配测试。
5. **各 CLI 的配置格式留在各自适配器里**，`CliTool` 枚举与穷举 match 的保护作用保留。

### descriptor

每个适配器文件里一份 `DESCRIPTOR` 常量，登记进 `descriptor::ALL`；结构体没有 `Default`，加字段时每个 CLI 都要表态。
后端按 id 查 `descriptor_for`；前端读 `web/lib/cliDescriptors.json`，改完用
`UPDATE_CLI_DESCRIPTORS=1 cargo test -p cc-cli-adapters --test cli_descriptors` 重新生成，不手改。
没有适配器的 ACP 引擎（qwen、copilot、dsh、openclaw）和 Codex 原生 App Server 留在 `acp_engine.rs`。

### launch

本机 `build_command` 把「传什么参数」和「在本机找到程序、写配置文件」混在一起，WSL 因此在
`wsl_codex.rs` 重写了一遍参数，SSH 又有一张表。拆成：

```rust
/// 纯函数：不解析可执行文件、不读写文件、不含本机绝对路径，所有平台都能编译和测试。
fn launch_args(&self, input: &LaunchArgsInput) -> Result<LaunchArgs>;

pub enum LaunchRuntime { Local, Wsl, Ssh }
pub struct LaunchArgs {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub dropped: Vec<&'static str>, // 这个运行时做不到的选项
}
```

- `input` 里的路径由调用方先换成**目标运行时**可见的形式；MCP 配置路径等也作为输入传进来。
- 本机 `build_command` = `launch_args` + 写配置 + `resolve_launch`；WSL = `launch_args` + 登录 shell 前置脚本；
  SSH = `launch_args` + 远端 `exec`。
- SSH 表此前刻意不下沉，理由是怕把本机解析出的绝对路径带到远端。`launch_args` 不含解析结果，
  可执行名取 descriptor 里的裸名，这个前提不再成立。

### discovery

只读用户已有的东西，绝不写。每个适配器声明三件事，`CliToolRegistry` 汇总，core 不认 CLI：

| 方法 | 用处 |
| --- | --- |
| `user_skills_dir()` | 资源库「自带技能」的来源；`list_external_skills` 的 `source` 取值 = 声明了它的 CLI id + `plugin` |
| `project_skill_roots()` | 反向生成「项目目录 → 哪些 CLI 读」；显示顺序在 `discovery.rs`，没列进去的排最后 |
| `user_mcp_config(data_dir)` | 用户级 MCP 的文件（优先级从低到高）+ 解析器；`None` = 不支持 |

- 目录尊重该 CLI 自己的主目录变量。依据写在各适配器的实现旁边。
- 不复用 `global_skills_dir()`：它还决定技能投递方式与卸载清理范围。
- 工作空间技能的消费方不另外声明，取 `injection_profile` 的 `skills.mount`。
- 启动档的「Claude / Codex / Plugin 技能」开关只管 `NativeSkillSource` 那三种来源，其余来源只列出。
- 解析错误不带原文（可能含密钥）；一家读不了不影响其他家。

### events

由 `fix/notify-result-daemon` 起的 `decode_hook` 扩展而来：把一条 hook 内容解析为标准字段
（prompt、回复、记录路径、工具名 / id / 摘要、错误类型），状态机不认识任何一家的字段名。

### sessions

每个 CLI 一个 `CliSessionStore`，按 id 用 `store(cli)` 取；列表、索引、记录、上下文、费用、用量各是一个
可选的小能力，没有就返回 `None`。会话在哪些目录按用途取，同一真实目录只算一次：

| 用途 | Claude | Codex |
| --- | --- | --- |
| 查找（按 id） | 供应商目录、`CLAUDE_CONFIG_DIR`、`~/.claude`、额外账号目录、登录账号 | `CODEX_HOME` 或 `~/.codex`、登录账号、旧隔离目录 |
| 索引 | 同上（无供应商目录） | `CODEX_HOME` 或 `~/.codex`、登录账号 |
| 列表 / 迁移 | `CLAUDE_CONFIG_DIR` 或 `~/.claude`、登录账号 | 同索引 |
| 用量 | `~/.claude`、额外账号目录、登录账号 | `~/.codex`、`CODEX_HOME`、登录账号、旧隔离目录 |

索引另加 hook 学到的目录和运行中 WSL 的默认目录。用量的 `CODEX_HOME` 是在 `~/.codex` 之外加扫，
两边相对路径相同的文件只算一次。Claude 用量不看 `CLAUDE_CONFIG_DIR`（它随启动环境变）。

Claude 换账号会复制会话，之后每份都可能续写，所以各根里相对路径相同的文件合成一条记录：按 `message.id` + `requestId`
去重（没有 id 的旧行按整行内容与出现次序），同一条消息数字不一致时取大的。记录一律落在默认目录的路径下，复制、搬走、
搬回都还是同一条。任一份变了只重读这一组；没变的跳过。副本缺席（目录移出设置、盘没挂上）时保留已记下的用量，
直到其余副本有变化才按现存的重算；它回来后会重新并入。

**额外账号目录**由用户在「设置 → CLI」里配（`accountDirs.clis.<CLI id>`，默认空，目前只有 Claude 使用），
规则在 `services/account_dirs.rs`，store 与适配器只接收解析好的目录：

- `dirs`：配置目录，绝对路径或以 `~/` 开头，最多一个只匹配单层名字的 `*`（例 `~/accounts/*/config`）。
  不存在的跳过；拒绝 `**`、`..`、根目录、主目录及其上级。
- `currentAccountFile`（可选）：内容是当前账号名的文件。账号名替换 `*` 得到当前账号目录，「重启并续接」据此复制会话；
  内容含路径分隔符或 `..` 时当作没有当前账号。

## 防回退

`scripts/check-cli-leaks.mjs` 在 CI 里逐文件比较 `scripts/cli-leaks-baseline.json`：增加即失败，减少放行。
迁移完成后用 `--update` 收紧。`CliTool::None` / `ALL` 与测试代码不计入。

「不支持」的默认值不会引起编译错误，所以每组另有一张逐 CLI 的表，新增 CLI 或能力变化时不更新就会失败：

| 组 | 守护 |
| --- | --- |
| descriptor | `cc-cli-adapters/tests/cli_descriptors.rs` |
| launch | `launch_args_tests.rs`、`resume_id.rs` |
| injection | `cc-cli-adapters/tests/injection_profile_honesty.rs` |
| discovery、events | `cc-cli-adapters/tests/capability_coverage.rs` |
| sessions | `cc-panes-core/src/services/cli_sessions/coverage_tests.rs` |
