//! 启动前写信任、卸载时清残留：两处都要知道「这个 CLI 的配置在哪、长什么样」，由适配器声明（docs/124）。

use std::path::{Path, PathBuf};

/// 启动前的信任请求。调用方只陈述事实，写不写、写到哪由适配器决定。
///
/// YOLO 不等于项目信任：没有实现 `prepare_trust` 的 CLI（如 Pi）收到任何请求都不写。
/// 本机 Codex 的 YOLO 信任仍在它自己的 `build_command` 里写（要用到会话的账号目录）。
pub enum TrustRequest<'a> {
    /// 本机启动，且用户打开了「自动信任已登记目录」。
    RegisteredLocal {
        home: &'a Path,
        /// 这次启动涉及的目录（cwd、工作空间、项目）。
        launch_dirs: &'a [PathBuf],
        /// 用户登记过的项目与工作空间目录；只有落在其中的启动目录才可信任。
        registered_dirs: &'a [PathBuf],
        /// 默认位置之外该 CLI 的其他配置目录（登录账号、用户配置的额外账号目录）。
        config_dirs: &'a [PathBuf],
    },
    /// 在 WSL 发行版内启动。
    Wsl {
        wsl_path: &'a Path,
        distro: &'a str,
        project_cwd: &'a str,
        yolo_mode: bool,
    },
}

/// 残留在宿主机还是 WSL 发行版里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidueScope {
    Host,
    Wsl,
}

/// 残留路径的起点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidueBase {
    Home,
    /// CLI 主目录：`$env`，没设置时为 `~/<default_dir>`。仅用于 WSL（由登录 shell 展开）。
    WslCliHome {
        env: &'static str,
        default_dir: &'static str,
    },
}

/// 残留怎么清。每一种都只动 CC-Panes 写的内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidueKind {
    /// CC-Panes 改写用户配置前留的备份，文件名本身就标明是我们的：删除该文件。
    BackupFile,
    /// 同上，但用的是用户也会用的常见名字（`config.toml.bak`）：只删
    /// [`config_backup`](crate::config_backup) 登记过且内容没变的，其余保留并写进报告。
    RecordedBackup,
    /// 用户与 CC-Panes 共用的配置：交给适配器的 `cleanup_user_config_at` 摘除我们的条目。
    ManagedConfig,
    /// 技能根目录：只删 CC-Panes 命名空间的子目录。
    SkillsRoot,
    /// 命令根目录：只删 CC-Panes 命名空间目录。
    CommandsRoot,
}

/// 一处卸载残留。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UninstallResidue {
    pub scope: ResidueScope,
    pub base: ResidueBase,
    /// 相对 `base`，以 `/` 分隔。
    pub path: &'static str,
    pub kind: ResidueKind,
}

impl UninstallResidue {
    /// 宿主机主目录下、文件名带 CC-Panes 标识的备份。
    pub const fn host_backup(path: &'static str) -> Self {
        Self {
            scope: ResidueScope::Host,
            base: ResidueBase::Home,
            path,
            kind: ResidueKind::BackupFile,
        }
    }

    /// 宿主机主目录下、用常见名字的备份：按登记而不是按名字认。
    pub const fn host_recorded_backup(path: &'static str) -> Self {
        Self {
            scope: ResidueScope::Host,
            base: ResidueBase::Home,
            path,
            kind: ResidueKind::RecordedBackup,
        }
    }

    pub const fn wsl(base: ResidueBase, path: &'static str, kind: ResidueKind) -> Self {
        Self {
            scope: ResidueScope::Wsl,
            base,
            path,
            kind,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_registry;
    use std::fs;

    /// 卸载范围快照：新增一项都要在这里写明，防止删除范围悄悄变大。
    #[test]
    fn declared_residues_are_exactly_the_known_set() {
        let codex_home = ResidueBase::WslCliHome {
            env: "CODEX_HOME",
            default_dir: ".codex",
        };
        let mut declared = Vec::new();
        for tool in builtin_registry().list_tools() {
            let adapter = builtin_registry().get(&tool.id).unwrap();
            for residue in adapter.uninstall_residues() {
                declared.push((tool.id.clone(), residue));
            }
        }
        declared.sort_by_key(|(id, residue)| (id.clone(), residue.path));
        let expected = [
            (
                "claude",
                UninstallResidue::host_backup(".claude.json.ccpanes.bak"),
            ),
            (
                "claude",
                UninstallResidue::wsl(
                    ResidueBase::Home,
                    ".claude/commands",
                    ResidueKind::CommandsRoot,
                ),
            ),
            (
                "codex",
                UninstallResidue::host_recorded_backup(".codex/config.toml.bak"),
            ),
            (
                "codex",
                UninstallResidue::wsl(codex_home, "config.toml", ResidueKind::ManagedConfig),
            ),
            (
                "codex",
                UninstallResidue::wsl(codex_home, "skills", ResidueKind::SkillsRoot),
            ),
            (
                "grok",
                UninstallResidue::host_recorded_backup(".grok/config.toml.bak"),
            ),
        ];
        assert_eq!(
            declared,
            expected.map(|(id, residue)| (id.to_string(), residue))
        );
    }

    /// 只有 Claude 按「已登记目录」写信任；其余 CLI 收到请求也不落任何文件。
    #[test]
    fn only_claude_acts_on_registered_directory_trust() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(home.path().join(".claude.json"), "{}").unwrap();
        let dirs = [project];
        for tool in builtin_registry().list_tools() {
            let adapter = builtin_registry().get(&tool.id).unwrap();
            assert_eq!(
                adapter.trusts_registered_directories(),
                tool.id == "claude",
                "{}",
                tool.id
            );
            if tool.id == "claude" {
                // 真实入口会读本进程的 CLAUDE_CONFIG_DIR，测试里不能调；见 claude_trust 的测试。
                continue;
            }
            adapter.prepare_trust(&TrustRequest::RegisteredLocal {
                home: home.path(),
                launch_dirs: &dirs,
                registered_dirs: &dirs,
                config_dirs: &[],
            });
        }
        assert_eq!(
            fs::read_to_string(home.path().join(".claude.json")).unwrap(),
            "{}"
        );
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);
    }
}
