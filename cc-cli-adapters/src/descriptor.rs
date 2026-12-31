//! 每个 CLI 的静态知识（docs/124 descriptor 组）：名字、可执行名、目录、安装与升级、供应商环境、ACP 命令。
//!
//! 各适配器在自己的文件里声明一份 `DESCRIPTOR` 常量，[`ALL`] 汇总。后端按 id 查
//! [`descriptor_for`]，前端读由它生成的 `web/lib/cliDescriptors.json`
//! （`tests/cli_descriptors.rs` 校验一致）。
//!
//! - 结构体**没有** `Default`：加字段时每个适配器都得表态，不会静默漏掉。
//! - 没核实过的项写 `None` / 空表，不猜。
//! - 兼容的供应商类型在 [`crate::CliToolCapabilities::compatible_provider_types`]，这里不重复。

use crate::CliToolInfo;
use serde::Serialize;

/// 变量名 → 值。
pub type EnvPair = (&'static str, &'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliDescriptor {
    /// 注册表 id（`CliTool::as_id`）。
    pub id: &'static str,
    /// CLI 检测结果里的名字（[`CliToolInfo::display_name`]）。
    pub display_name: &'static str,
    /// 产品名：首页安装清单、推送里的发送方。
    pub product_name: &'static str,
    /// 标签 / 筛选器里的短名。
    pub short_name: &'static str,
    /// 可执行文件裸名（不含路径与扩展名）。
    pub executable: &'static str,
    /// CLI 本身没有权限确认、始终全自动，因此也没有 YOLO 参数可传。
    pub always_auto_approves: bool,
    /// 登录目录规则。`None` = CC-Panes 不支持给它建独立登录目录（不代表它没有主目录）。
    pub home: Option<HomeDescriptor>,
    pub install: InstallDescriptor,
    pub provider_env: ProviderEnvDescriptor,
    /// `None` = 没有接入 ACP 对话。
    pub acp: Option<AcpDescriptor>,
}

/// 登录目录：默认在哪、账号目录里哪些条目链接回默认目录、哪些必须隔离。
///
/// 原则：**设置、技能、指令文件**共享（链接），**登录凭据和会话历史**隔离。
/// `shared` 是白名单；没列的一律留在账号目录里，各账号各一份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeDescriptor {
    /// 把 CLI 指到账号目录的环境变量。
    pub dir_env_var: &'static str,
    /// 默认目录相对用户主目录的位置（环境变量没设时）。空串 = 主目录本身。
    pub default_rel_home: &'static str,
    /// 凭据 / 账号信息所在的子目录。`None` = 就在目录变量指向的那一层。
    pub data_subdir: Option<&'static str>,
    /// 会话转录子目录（会话索引 / 用量扫描用）。`None` = 没有索引解析器。
    pub transcript_subdir: Option<&'static str>,
    /// 链接进账号目录的条目，相对「目录变量指向的那一层」。
    pub shared: &'static [&'static str],
    /// 登录凭据与会话历史：只为说明和测试列出，永不链接。
    pub isolated: &'static [&'static str],
    /// 带目录的登录账号在登录和启动时额外要带的变量：让凭据确实按目录分开存。
    pub isolation_env: Option<EnvPair>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallDescriptor {
    /// 官方主页 / 安装文档。
    pub homepage: Option<&'static str>,
    /// 官方安装方式，按推荐顺序。改动前先去官网核对，不要凭记忆改包名。
    pub methods: &'static [InstallMethod],
    /// npm 包名；原生安装的也拿它当「最新版本」的参照。
    pub npm_package: Option<&'static str>,
    /// Python 发行的 CLI（uv tool / pipx / pip 装的）：最新版本查 PyPI。
    pub pypi_package: Option<&'static str>,
    /// CLI 自带的升级命令（原生安装时用）。
    pub self_update: Option<&'static str>,
    /// WSL 发行版里缺原生 Linux 版时给的一行修复命令。`None` = 只给通用提示。
    pub wsl: Option<WslInstall>,
    /// 本机启动报「未安装」时附在错误后面的提示（英文整句）。
    pub missing_hint: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WslInstall {
    /// 用 [`InstallDescriptor::npm_package`] 全局安装。
    Npm,
    Command(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct InstallMethod {
    /// 方式名（Homebrew / npm…）；官方脚本用 [`SCRIPT`]，界面换成对应文案。
    pub label: &'static str,
    pub command: &'static str,
    pub platforms: &'static [InstallPlatform],
    /// 依赖的包管理器 / 工具 id（前端 `PackageManagerId`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallPlatform {
    Mac,
    Linux,
    Windows,
}

/// [`InstallMethod::label`]：官方安装脚本。
pub const SCRIPT: &str = "script";
pub(crate) const MAC: &[InstallPlatform] = &[InstallPlatform::Mac];
pub(crate) const UNIX: &[InstallPlatform] = &[InstallPlatform::Mac, InstallPlatform::Linux];
pub(crate) const WINDOWS: &[InstallPlatform] = &[InstallPlatform::Windows];
pub(crate) const ANY_OS: &[InstallPlatform] = &[
    InstallPlatform::Mac,
    InstallPlatform::Linux,
    InstallPlatform::Windows,
];

impl InstallMethod {
    pub(crate) const fn new(
        label: &'static str,
        command: &'static str,
        platforms: &'static [InstallPlatform],
        requires: Option<&'static str>,
    ) -> Self {
        Self {
            label,
            command,
            platforms,
            requires,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderEnvDescriptor {
    /// 托管供应商启动前要清掉的继承变量，防止用户 shell 里的凭证 / 地址盖掉本次供应商。
    pub conflict_vars: &'static [&'static str],
    /// 官方的关遥测变量；没有已确认的环境变量机制时为空。
    pub telemetry_opt_out: &'static [EnvPair],
    pub endpoint: EndpointPreference,
    /// Gemini 类型供应商的地址变量。
    pub gemini_base_url_var: &'static str,
}

/// 大多数 CLI 的 Gemini 地址变量。
pub(crate) const GEMINI_API_BASE: &str = "GEMINI_API_BASE";

/// 这个 CLI 取供应商的哪种接口地址。「Codex 口径」= Responses，供应商 wire API 为 chat 时先认 Chat。
/// Chat 与 Responses 互为回退由调用方处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointPreference {
    /// 不注入地址。
    None,
    Anthropic,
    Gemini,
    Chat,
    /// Codex 口径。
    CodexWire,
    /// 多协议客户端：跟随供应商类型的主接口（OpenAI 系先认 Chat）。
    ProviderPrimary,
    /// 跟随主接口，但 OpenAI 系按 Codex 口径。
    ProviderPrimaryCodexWire,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpDescriptor {
    /// 引擎列表里的名字。
    pub label: &'static str,
    pub program: AcpProgram,
    /// 程序（或 npx 包）之后的参数。
    pub args: &'static [&'static str],
    /// 用户要先装好什么。
    pub requirement: &'static str,
    pub env: &'static [EnvPair],
    /// ACP 官方注册表里的 id；`None` = 注册表没有它。
    pub registry_id: Option<&'static str>,
    /// 桥接包用哪个变量接收「改用这个 CLI 程序」；`None` = 没有或没核实过。
    pub executable_env: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpProgram {
    /// CLI 自己的可执行文件说 ACP。
    Native,
    /// 桥接包：`npx -y <包@版本>`。必须 pin 版本，防远端发布改协议。
    Npx(&'static str),
}

impl CliDescriptor {
    /// 未检测状态的 [`CliToolInfo`]。
    pub fn tool_info(&self) -> CliToolInfo {
        CliToolInfo {
            id: self.id.into(),
            display_name: self.display_name.into(),
            executable: self.executable.into(),
            version_args: vec!["--version".into()],
            installed: false,
            version: None,
            path: None,
            capabilities: None,
        }
    }

    /// WSL 发行版里安装原生 Linux 版的一行命令。
    pub fn wsl_install_command(&self) -> Option<String> {
        match self.install.wsl? {
            WslInstall::Npm => self
                .install
                .npm_package
                .map(|package| format!("npm i -g {package}")),
            WslInstall::Command(command) => Some(command.to_string()),
        }
    }

    /// ACP 启动命令：(可执行名, 参数)。
    pub fn acp_command(&self) -> Option<(&'static str, Vec<&'static str>)> {
        let acp = self.acp.as_ref()?;
        Some(match acp.program {
            AcpProgram::Native => (self.executable, acp.args.to_vec()),
            AcpProgram::Npx(package) => ("npx", [&["-y", package], acp.args].concat()),
        })
    }
}

/// 全部内置 CLI，顺序与 `CliToolRegistry::with_builtin_adapters` 一致。
pub static ALL: [&CliDescriptor; 15] = [
    &crate::claude::DESCRIPTOR,
    &crate::codex::DESCRIPTOR,
    &crate::gemini::DESCRIPTOR,
    &crate::kimi::DESCRIPTOR,
    &crate::opencode::DESCRIPTOR,
    &crate::cursor::DESCRIPTOR,
    &crate::grok::DESCRIPTOR,
    &crate::pi::DESCRIPTOR,
    &crate::omp::DESCRIPTOR,
    &crate::jcode::DESCRIPTOR,
    &crate::antigravity::DESCRIPTOR,
    &crate::kiro::DESCRIPTOR,
    &crate::fx::DESCRIPTOR,
    &crate::muse::DESCRIPTOR,
    &crate::freehand::DESCRIPTOR,
];

/// 按 CLI id 查；未知 id（含 `none`）返回 `None`。
pub fn descriptor_for(id: &str) -> Option<&'static CliDescriptor> {
    ALL.iter().copied().find(|descriptor| descriptor.id == id)
}

/// 按可执行文件裸名查（`agy`、`cursor-agent`、`kiro-cli` 这类名字与 id 不同）。
pub fn descriptor_for_executable(executable: &str) -> Option<&'static CliDescriptor> {
    ALL.iter()
        .copied()
        .find(|descriptor| descriptor.executable == executable)
}
