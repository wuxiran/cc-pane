//! 登录账号的目录结构：默认目录在哪、账号目录里哪些条目链接回默认目录、哪些必须隔离。
//!
//! 各 CLI 的规则声明在适配器里（[`cc_cli_adapters::descriptor::HomeDescriptor`]，docs/124），
//! 这里只把它和 CLI id、可执行名拼成登录服务用的形状。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use cc_cli_adapters::descriptor::{self, HomeDescriptor};

/// 一个 CLI 的登录目录规则。
#[derive(Debug, Clone, Copy)]
pub struct LoginCliLayout {
    pub cli_tool: &'static str,
    /// 把 CLI 指到账号目录的环境变量。
    pub dir_env_var: &'static str,
    /// 默认目录相对用户主目录的位置（环境变量没设时）。空串 = 主目录本身。
    pub default_rel_home: &'static str,
    /// 链接进账号目录的条目，相对「目录变量指向的那一层」。
    pub shared: &'static [&'static str],
    /// 登录凭据与会话历史：只为说明和测试列出，永不链接。
    pub isolated: &'static [&'static str],
    /// 登录命令的可执行文件名。
    pub executable: &'static str,
    data_subdir: Option<&'static str>,
    transcript_subdir: Option<&'static str>,
}

static ALL: LazyLock<Vec<LoginCliLayout>> = LazyLock::new(|| {
    descriptor::ALL
        .iter()
        .filter_map(|cli| {
            let HomeDescriptor {
                dir_env_var,
                default_rel_home,
                data_subdir,
                transcript_subdir,
                shared,
                isolated,
                isolation_env: _,
            } = cli.home?;
            Some(LoginCliLayout {
                cli_tool: cli.id,
                dir_env_var,
                default_rel_home,
                shared,
                isolated,
                executable: cli.executable,
                data_subdir,
                transcript_subdir,
            })
        })
        .collect()
});

/// 支持登录账号的全部 CLI。
pub fn all_layouts() -> &'static [LoginCliLayout] {
    &ALL
}

pub fn layout_for(cli_tool: &str) -> Option<&'static LoginCliLayout> {
    ALL.iter().find(|layout| layout.cli_tool == cli_tool)
}

impl LoginCliLayout {
    /// 这个 CLI 的默认目录：进程环境里设了目录变量就用它，否则在用户主目录下。
    pub fn default_dir(&self, home: &Path, env_dir: Option<&Path>) -> PathBuf {
        match env_dir {
            Some(dir) => dir.to_path_buf(),
            None if self.default_rel_home.is_empty() => home.to_path_buf(),
            None => home.join(self.default_rel_home),
        }
    }

    /// 账号信息 / 凭据文件所在的那一层（Gemini 是目录下的 `.gemini`，其余就是目录本身）。
    pub fn data_dir(&self, dir: &Path) -> PathBuf {
        match self.data_subdir {
            Some(subdir) => dir.join(subdir),
            None => dir.to_path_buf(),
        }
    }

    /// 会话转录所在目录（会话索引 / 用量统计扫描用）。只有 Claude 和 Codex 有索引解析器。
    pub fn transcript_dir(&self, dir: &Path) -> Option<PathBuf> {
        self.transcript_subdir.map(|subdir| dir.join(subdir))
    }
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
