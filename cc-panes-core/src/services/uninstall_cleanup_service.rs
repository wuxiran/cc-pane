use super::default_skill_service::BUNDLED_NAMESPACE;
use super::DefaultSkillService;
use cc_cli_adapters::{
    CliToolAdapter, CliToolRegistry, ResidueBase, ResidueKind, ResidueScope, UninstallResidue,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallCleanupReport {
    pub cleaned: Vec<String>,
    pub skipped: Vec<String>,
    pub failed: Vec<String>,
}

pub struct UninstallCleanupService {
    cli_registry: Arc<CliToolRegistry>,
    /// 本实例的数据目录：数据目录里登记的、项目之外写过的东西（agy hooks 缓存目录、
    /// 崩溃遗留的每会话 staging、我们写的配置备份）从这里找。
    data_dir: Option<PathBuf>,
}

impl UninstallCleanupService {
    pub fn new(cli_registry: Arc<CliToolRegistry>) -> Self {
        Self {
            cli_registry,
            data_dir: None,
        }
    }

    pub fn with_data_dir(mut self, data_dir: PathBuf) -> Self {
        self.data_dir = Some(data_dir);
        self
    }

    pub fn cleanup(&self, project_paths: &[String]) -> UninstallCleanupReport {
        let mut report = UninstallCleanupReport::default();

        let skills = DefaultSkillService::cleanup_injected(&self.cli_registry);
        for path in skills.removed {
            Self::push_cleaned(&mut report, &path);
        }
        for (path, error) in skills.failed {
            report
                .failed
                .push(format!("{}: {error}", path.to_string_lossy()));
        }

        for (tool_id, _) in self.cli_registry.list_capabilities() {
            let Some(adapter) = self.cli_registry.get(&tool_id) else {
                continue;
            };
            match adapter.cleanup_user_injections() {
                Ok(paths) => {
                    for path in paths {
                        Self::push_cleaned(&mut report, &path);
                    }
                }
                Err(error) => report
                    .failed
                    .push(format!("{tool_id} user configuration: {error}")),
            }
        }

        #[cfg(target_os = "windows")]
        self.cleanup_wsl_injections(&mut report);

        self.cleanup_host_residues(dirs::home_dir().as_deref(), &mut report);
        self.cleanup_projects(project_paths, &mut report);
        self.cleanup_data_dir_records(&mut report);
        report
    }

    /// 项目清单之外写过的东西：agy hooks 缓存（工作空间根 / 显式 cwd，启动时登记）与崩溃遗留、
    /// 能证明是我们建的每会话 staging。
    fn cleanup_data_dir_records(&self, report: &mut UninstallCleanupReport) {
        let Some(data_dir) = self.data_dir.as_deref() else {
            return;
        };
        let (caches, failed) =
            cc_cli_adapters::antigravity_hooks::cleanup_recorded_hook_caches(data_dir);
        for path in caches {
            Self::push_cleaned(report, &path);
        }
        report.failed.extend(failed);
        let (stagings, failed) =
            cc_cli_adapters::skill_mounts::collect_stagings_for_uninstall(data_dir);
        for path in stagings {
            Self::push_cleaned(report, &path);
        }
        report.failed.extend(failed);
    }

    /// 适配器声明的、某一侧（宿主 / WSL）的全部残留。
    fn residues(&self, scope: ResidueScope) -> Vec<(Arc<dyn CliToolAdapter>, UninstallResidue)> {
        self.cli_registry
            .list_tools()
            .into_iter()
            .filter_map(|tool| self.cli_registry.get(&tool.id))
            .flat_map(|adapter| {
                adapter
                    .uninstall_residues()
                    .into_iter()
                    .filter(|residue| residue.scope == scope)
                    .map(|residue| (adapter.clone(), residue))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// WSL 侧注入回收：trust（codex config.toml）与 skill（codex skills /
    /// claude commands）当初经 wslpath/UNC **精准写进发行版内**，上面按宿主
    /// home 走的清理够不到——注入面与清理面必须对称，位置由适配器声明。
    ///
    /// 卸载清理是用户显式发起的一次性操作，允许唤醒 WSL VM（平时「碰 wsl.exe
    /// 会保活 Vmmem」的零副作用纪律不适用于这里）。三态处置：
    /// - wsl 不可用 / 无发行版 → skipped（不算失败）
    /// - 发行版不可达（未运行且起不来 / 无 bash）→ failed（可见，不静默吞掉）
    /// - 可达 → 逐项回收，只认 CC-Panes 标记 / 命名空间，与宿主同口径
    #[cfg(target_os = "windows")]
    fn cleanup_wsl_injections(&self, report: &mut UninstallCleanupReport) {
        let residues = self.residues(ResidueScope::Wsl);
        if residues.is_empty() {
            return;
        }
        let bases = wsl_bases(residues.iter().map(|(_, residue)| residue.base));

        let Some(distros) = wsl_cleanup::list_distros() else {
            report.skipped.push("wsl: unavailable".to_string());
            return;
        };
        if distros.is_empty() {
            report
                .skipped
                .push("wsl: no distributions installed".to_string());
            return;
        }
        for distro in distros {
            // 基础设施发行版 CC-Panes 从不注入；跑 bash -lc 只会把「无 bash」
            // 误报成失败（wsl --shutdown 杀伤面那条 gotcha 的同款盲区）
            if is_infra_distro(&distro) {
                report
                    .skipped
                    .push(format!("wsl [{distro}]: infrastructure distribution"));
                continue;
            }
            let Some(roots) = wsl_cleanup::resolve_bases(&distro, &bases) else {
                report.failed.push(format!(
                    "wsl [{distro}]: unable to resolve injection paths (distribution unreachable?)"
                ));
                continue;
            };
            for (adapter, residue) in &residues {
                let Some((_, root)) = roots.iter().find(|(base, _)| *base == residue.base) else {
                    continue;
                };
                self.cleanup_residue(
                    adapter.as_ref(),
                    residue.kind,
                    &join_residue(root, residue.path),
                    report,
                );
            }
        }
    }

    /// 宿主主目录下的残留（CC-Panes 在各 CLI 用户配置旁留的 .bak）。
    fn cleanup_host_residues(&self, home: Option<&Path>, report: &mut UninstallCleanupReport) {
        let residues = self.residues(ResidueScope::Host);
        if residues.is_empty() {
            return;
        }
        let Some(home) = home else {
            report
                .failed
                .push("CLI configuration backups: home directory unavailable".to_string());
            return;
        };
        for (adapter, residue) in residues {
            match residue.base {
                ResidueBase::Home => self.cleanup_residue(
                    adapter.as_ref(),
                    residue.kind,
                    &join_residue(home, residue.path),
                    report,
                ),
                // 这个起点要靠发行版的登录 shell 展开，宿主侧没有对应目录，不能猜。
                ResidueBase::WslCliHome { .. } => report.failed.push(format!(
                    "{} [{}]: unsupported host location",
                    residue.path,
                    adapter.info().id
                )),
            }
        }
    }

    /// 回收一处残留。技能 / 命令根目录本身属于用户，只删 CC-Panes 命名空间内的部分。
    fn cleanup_residue(
        &self,
        adapter: &dyn CliToolAdapter,
        kind: ResidueKind,
        path: &Path,
        report: &mut UninstallCleanupReport,
    ) {
        let (target, result) = match kind {
            ResidueKind::BackupFile => {
                if !path.exists() {
                    return;
                }
                (
                    path.to_path_buf(),
                    std::fs::remove_file(path)
                        .map(|()| vec![path.to_path_buf()])
                        .map_err(|error| error.to_string()),
                )
            }
            ResidueKind::RecordedBackup => {
                if !path.exists() {
                    return;
                }
                let removed = match self.data_dir.as_deref() {
                    Some(data_dir) => {
                        cc_cli_adapters::config_backup::remove_own_backup(data_dir, path)
                    }
                    None => Ok(false),
                };
                if matches!(removed, Ok(false)) {
                    report.skipped.push(format!(
                        "{}: kept, not confirmed as an unmodified CC-Panes backup",
                        path.to_string_lossy()
                    ));
                    return;
                }
                (
                    path.to_path_buf(),
                    removed
                        .map(|_| vec![path.to_path_buf()])
                        .map_err(|error| error.to_string()),
                )
            }
            ResidueKind::ManagedConfig => (
                path.to_path_buf(),
                adapter
                    .cleanup_user_config_at(path)
                    .map(|changed| changed.then(|| path.to_path_buf()).into_iter().collect())
                    .map_err(|error| error.to_string()),
            ),
            ResidueKind::SkillsRoot => (
                path.to_path_buf(),
                DefaultSkillService::cleanup_injected_skill_dirs(path)
                    .map_err(|error| error.to_string()),
            ),
            ResidueKind::CommandsRoot => {
                let namespace = path.join(BUNDLED_NAMESPACE);
                if !namespace.is_dir() {
                    return;
                }
                let result = std::fs::remove_dir_all(&namespace)
                    .map(|()| vec![namespace.clone()])
                    .map_err(|error| error.to_string());
                (namespace, result)
            }
        };
        match result {
            Ok(paths) => {
                for path in paths {
                    Self::push_cleaned(report, &path);
                }
            }
            Err(error) => report
                .failed
                .push(format!("{}: {error}", target.to_string_lossy())),
        }
    }

    fn cleanup_projects(&self, project_paths: &[String], report: &mut UninstallCleanupReport) {
        for project_path in project_paths {
            let path = Path::new(project_path);
            if !path.is_dir() {
                report
                    .skipped
                    .push(format!("{project_path}: project unavailable"));
                continue;
            }

            for (tool_id, capabilities) in self.cli_registry.list_capabilities() {
                if !capabilities.supports_project_hooks {
                    continue;
                }
                let Some(adapter) = self.cli_registry.get(&tool_id) else {
                    continue;
                };
                match adapter.cleanup_project_hooks(path) {
                    Ok(paths) => {
                        for changed_path in paths {
                            Self::push_cleaned(report, &changed_path);
                        }
                    }
                    Err(error) => report
                        .failed
                        .push(format!("{project_path} [{tool_id}]: {error}")),
                }
            }
        }
    }

    fn push_cleaned(report: &mut UninstallCleanupReport, path: &Path) {
        let display = path.to_string_lossy().to_string();
        if !report.cleaned.contains(&display) {
            report.cleaned.push(display);
        }
    }
}

// 基础设施发行版判定统一在 wsl_discovery_service::is_infra_distro（discover() 也用它
// 跳过用户探测），这里只复用，不再各留一份。
#[cfg(target_os = "windows")]
use crate::services::wsl_discovery_service::is_infra_distro;

/// 把 `/` 分隔的残留相对路径接到根目录后。
fn join_residue(root: &Path, relative: &str) -> PathBuf {
    root.join(relative.split('/').collect::<PathBuf>())
}

/// 需要在发行版内解析的起点：去重，主目录恒在首位。
#[cfg(any(target_os = "windows", test))]
fn wsl_bases(declared: impl Iterator<Item = ResidueBase>) -> Vec<ResidueBase> {
    let mut bases = vec![ResidueBase::Home];
    for base in declared {
        if !bases.contains(&base) {
            bases.push(base);
        }
    }
    bases
}

/// 打印 UNC 根与每个起点的 POSIX 路径，各占一行。路径口径与注入侧同源：CLI 主目录用
/// `${ENV:-$HOME/默认目录}`，由 `bash -lc` 让登录 profile 里的环境变量生效
/// （同 codex.rs `resolve_wsl_trust_paths`）。
///
/// 脚本里**一个双引号都不能有**：wsl.exe 的 Windows argv → Linux argv 转换
/// 会搅坏内嵌双引号（实测 CreateProcess 正确转义后 bash 仍报 unexpected EOF，
/// codex.rs 的 resolve_wsl_trust_paths 带引号脚本偶发 warn 疑为同源）。
/// echo 不带 -e 不处理反斜杠，UNC 根的 `\\` 原样存活（实测验证）。
#[cfg(any(target_os = "windows", test))]
fn wsl_bases_script(bases: &[ResidueBase]) -> String {
    let mut script = "wslpath -w /".to_string();
    for base in bases {
        match base {
            ResidueBase::Home => script.push_str("; echo $HOME"),
            ResidueBase::WslCliHome { env, default_dir } => {
                script.push_str(&format!("; echo ${{{env}:-$HOME/{default_dir}}}"));
            }
        }
    }
    script
}

/// 解析 [`wsl_bases_script`] 的输出。任何一行不像绝对路径就整体放弃：宁可不清，不能清错地方。
#[cfg(any(target_os = "windows", test))]
fn parse_wsl_bases(stdout: &str, bases: &[ResidueBase]) -> Option<Vec<(ResidueBase, PathBuf)>> {
    let mut lines = stdout.lines().map(str::trim);
    let unc_root = lines.next()?;
    if !unc_root.starts_with("\\\\") {
        return None;
    }
    bases
        .iter()
        .map(|base| {
            let posix = lines.next()?;
            posix
                .starts_with('/')
                .then(|| (*base, wsl_windows_path(unc_root, posix)))
        })
        .collect()
}

/// 把发行版内 POSIX 绝对路径拼成宿主可达的 UNC 路径。
/// `unc_root` 来自发行版内 `wslpath -w /`（如 `\\wsl.localhost\Ubuntu\`）——
/// `wslpath -w` 对不存在的路径直接失败，所以只解析恒存在的根，其余宿主侧拼接。
/// 仅 Windows 的 WSL 清理路径调用；测试跨平台跑，故 cfg 带 test。
#[cfg(any(target_os = "windows", test))]
fn wsl_windows_path(unc_root: &str, posix_path: &str) -> std::path::PathBuf {
    let mut joined = unc_root.trim_end_matches('\\').to_string();
    for segment in posix_path.split('/').filter(|segment| !segment.is_empty()) {
        joined.push('\\');
        joined.push_str(segment);
    }
    std::path::PathBuf::from(joined)
}

#[cfg(target_os = "windows")]
mod wsl_cleanup {
    use super::{parse_wsl_bases, wsl_bases_script, ResidueBase};
    use crate::services::wsl_discovery_service::decode_utf16le;
    use std::path::PathBuf;
    use std::time::Duration;
    use tracing::warn;

    /// 停止状态的发行版会被 wsl.exe 顺带拉起，冷启动数秒；30s 之外视为不可达。
    const WSL_TIMEOUT: Duration = Duration::from_secs(30);

    /// 带超时的 wsl.exe 调用：WSL 服务 wedged 时 `output()` 永不返回，
    /// 卸载清理不能被单个发行版拖死。
    fn run_wsl(args: Vec<String>) -> Option<std::process::Output> {
        let wsl_path = which::which("wsl.exe").ok()?;
        let (sender, receiver) = std::sync::mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("ccpanes-wsl-cleanup".to_string())
            .spawn(move || {
                let _ = sender.send(
                    crate::utils::no_window_command(&wsl_path)
                        .args(&args)
                        .output(),
                );
            })
        {
            warn!(%error, "uninstall cleanup could not start the WSL worker");
            return None;
        }
        receiver
            .recv_timeout(WSL_TIMEOUT)
            .ok()?
            .ok()
            .filter(|output| output.status.success())
    }

    /// 已安装发行版清单。wsl 不可用（未安装 / 命令失败）返回 None，
    /// 与「装了但列表为空」区分开。
    pub(super) fn list_distros() -> Option<Vec<String>> {
        let output = run_wsl(vec!["--list".into(), "--quiet".into()])?;
        let text = decode_utf16le(&output.stdout);
        Some(
            text.lines()
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect(),
        )
    }

    /// 解析各残留起点在宿主侧可达的 UNC 路径；发行版不可达返回 None。
    pub(super) fn resolve_bases(
        distro: &str,
        bases: &[ResidueBase],
    ) -> Option<Vec<(ResidueBase, PathBuf)>> {
        let output = run_wsl(vec![
            "-d".into(),
            distro.into(),
            "bash".into(),
            "-lc".into(),
            wsl_bases_script(bases),
        ])?;
        parse_wsl_bases(&String::from_utf8_lossy(&output.stdout), bases)
    }
}

#[cfg(test)]
#[path = "uninstall_cleanup_service_tests.rs"]
mod tests;
