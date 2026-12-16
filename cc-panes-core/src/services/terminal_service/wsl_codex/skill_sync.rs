//! 内置与工作空间 skill 在 WSL 里的投递脚本。

#[cfg(windows)]
use super::super::TerminalService;
#[cfg(windows)]
use super::paths::windows_path_to_wsl;
#[cfg(windows)]
use crate::models::CliTool;
#[cfg(windows)]
use crate::services::default_skill_service::BUNDLED_NAMESPACE;
#[cfg(any(windows, test))]
use crate::services::default_skill_service::VERSION_FILE_NAME;
#[cfg(windows)]
use crate::services::DefaultSkillService;
#[cfg(windows)]
use anyhow::{anyhow, Result};
#[cfg(any(windows, test))]
use cc_panes_paths::posix_quote;
#[cfg(windows)]
use std::path::Path;

/// 在 `$CODEX_HOME/skills` 下把工作空间 skill 目录链接进来；先清掉本工作空间前缀下失效的旧链接。
/// 只碰符号链接，用户自建的真实目录一律不动。
#[cfg(windows)]
pub(super) fn build_wsl_codex_workspace_skill_link_prelude(
    prefix: &str,
    links: &[(String, String)],
) -> Vec<String> {
    let mut commands = vec![
        "CCPANES_WSL_CODEX_SKILLS=\"${CODEX_HOME:-$HOME/.codex}/skills\"".to_string(),
        "mkdir -p \"$CCPANES_WSL_CODEX_SKILLS\"".to_string(),
        format!(
            "for CCPANES_WS_LINK in \"$CCPANES_WSL_CODEX_SKILLS\"/{}*; do if [ -L \"$CCPANES_WS_LINK\" ] && [ ! -e \"$CCPANES_WS_LINK\" ]; then rm -f -- \"$CCPANES_WS_LINK\"; fi; done",
            posix_quote(prefix)
        ),
    ];
    for (name, target) in links {
        commands.push(format!(
            "if [ ! -e \"$CCPANES_WSL_CODEX_SKILLS\"/{name} ] || [ -L \"$CCPANES_WSL_CODEX_SKILLS\"/{name} ]; then ln -sfn {target} \"$CCPANES_WSL_CODEX_SKILLS\"/{name}; fi",
            name = posix_quote(name),
            target = posix_quote(target),
        ));
    }
    commands
}

#[cfg(windows)]
pub(super) fn collect_wsl_codex_source_dirs(source_root: &Path) -> Result<Vec<String>> {
    let version_path = source_root.join(VERSION_FILE_NAME);
    if !version_path.is_file() {
        return Err(anyhow!(
            "Bundled Codex skill source is missing version stamp: {}",
            version_path.display()
        ));
    }

    let prefix = format!("{}-", BUNDLED_NAMESPACE);
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(source_root)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let Some(dir_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !dir_name.starts_with(&prefix) || !path.join("SKILL.md").is_file() {
            continue;
        }
        dirs.push(dir_name.to_string());
    }

    dirs.sort();
    if dirs.is_empty() {
        return Err(anyhow!(
            "Bundled Codex skill source is empty: {}",
            source_root.display()
        ));
    }

    Ok(dirs)
}

#[cfg(windows)]
pub(super) fn collect_wsl_pi_source_dirs(source_root: &Path) -> Result<Vec<String>> {
    let version_path = source_root.join(VERSION_FILE_NAME);
    if !version_path.is_file() {
        return Err(anyhow!(
            "Bundled Pi skill source is missing version stamp: {}",
            version_path.display()
        ));
    }

    let prefix = format!("{}-", BUNDLED_NAMESPACE);
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(source_root)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let Some(dir_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !dir_name.starts_with(&prefix) || !path.join("SKILL.md").is_file() {
            continue;
        }
        dirs.push(dir_name.to_string());
    }

    dirs.sort();
    if dirs.is_empty() {
        return Err(anyhow!(
            "Bundled Pi skill source is empty: {}",
            source_root.display()
        ));
    }

    Ok(dirs)
}

/// WSL 内 `~/.codex/skills` 下记录「上次由 CC-Panes 放进来的内置 skill 目录名」的清单文件。
#[cfg(any(windows, test))]
const WSL_MANAGED_LIST_FILE_NAME: &str = ".ccpanes-managed-skills";

/// Codex 内置 skill 在 WSL 里的投递：**符号链接**到宿主 managed 目录的 `/mnt/...` 路径，
/// 不再拷贝（docs/110 批 4）。
///
/// 为什么不用本机那条 `-c skills.config=[{path=...}]`：codex 0.169.0 实测它不会把
/// `~/.codex/skills` / `.agents/skills` 之外的目录加进技能清单（`codex debug prompt-input`
/// 里看不到，docs/110 §7 #1），在 WSL 里换成它等于把技能全丢了。符号链接 Codex 会跟随
/// （同一实测），内容始终是宿主那份，不再有过期拷贝；链接本身是 guest 里唯一的残留。
///
/// - 只碰我们的东西：清单里有、本次期望集里没有的 `ccpanes-*` 删掉（门控 skill 关掉后要消失）；
///   期望项是符号链接、不存在、或是清单里记着的旧拷贝时才（重）建链接；用户自建的同名真实
///   目录（不在清单里）原样保留。`rm -rf` 作用在符号链接上只删链接本身。
/// - 旧版拷贝留下的版本戳文件一并删掉。
#[cfg(any(windows, test))]
pub(super) fn build_wsl_codex_skill_link_prelude(
    source_wsl_path: &str,
    dir_names: &[String],
) -> Vec<String> {
    let expected_list = dir_names.join(" ");
    let mut commands = vec![
        format!(
            "CCPANES_WSL_CODEX_SRC={}",
            posix_quote(source_wsl_path)
        ),
        "CCPANES_WSL_CODEX_DST=\"${CODEX_HOME:-$HOME/.codex}/skills\"".to_string(),
        format!(
            "CCPANES_WSL_CODEX_MANAGED_LIST=\"$CCPANES_WSL_CODEX_DST/{WSL_MANAGED_LIST_FILE_NAME}\""
        ),
        format!(
            "CCPANES_WSL_CODEX_EXPECTED={}",
            posix_quote(&expected_list)
        ),
        "CCPANES_WSL_CODEX_PREVIOUS=\"$(cat \"$CCPANES_WSL_CODEX_MANAGED_LIST\" 2>/dev/null || true)\""
            .to_string(),
        "mkdir -p \"$CCPANES_WSL_CODEX_DST\"".to_string(),
        "for ccpanes_dir in $CCPANES_WSL_CODEX_PREVIOUS; do case \" $CCPANES_WSL_CODEX_EXPECTED \" in *\" $ccpanes_dir \"*) ;; *) case \"$ccpanes_dir\" in ccpanes-*) rm -rf -- \"$CCPANES_WSL_CODEX_DST/$ccpanes_dir\" ;; esac ;; esac; done"
            .to_string(),
    ];
    for dir_name in dir_names {
        let name = posix_quote(dir_name);
        commands.push(format!(
            "CCPANES_WSL_CODEX_LINK=\"$CCPANES_WSL_CODEX_DST\"/{name}; case \" $CCPANES_WSL_CODEX_PREVIOUS \" in *\" \"{name}\" \"*) CCPANES_WSL_CODEX_OURS=1 ;; *) CCPANES_WSL_CODEX_OURS=0 ;; esac; if [ -L \"$CCPANES_WSL_CODEX_LINK\" ] || [ ! -e \"$CCPANES_WSL_CODEX_LINK\" ] || [ \"$CCPANES_WSL_CODEX_OURS\" = 1 ]; then rm -rf -- \"$CCPANES_WSL_CODEX_LINK\"; ln -s \"$CCPANES_WSL_CODEX_SRC\"/{name} \"$CCPANES_WSL_CODEX_LINK\"; fi"
        ));
    }
    commands.push(format!(
        "rm -f -- \"$CCPANES_WSL_CODEX_DST\"/{}",
        posix_quote(VERSION_FILE_NAME)
    ));
    commands.push(
        "printf '%s' \"$CCPANES_WSL_CODEX_EXPECTED\" > \"$CCPANES_WSL_CODEX_MANAGED_LIST\""
            .to_string(),
    );
    commands
}

#[cfg(windows)]
pub(super) fn build_wsl_pi_skill_sync_prelude(
    source_wsl_path: &str,
    dir_names: &[String],
    agent_home_dir: &'static str,
) -> Vec<String> {
    let mut commands = vec![
        format!(
            "CCPANES_WSL_PI_SRC={}",
            posix_quote(source_wsl_path)
        ),
        format!(
            "CCPANES_WSL_PI_ROOT=\"${{PI_CODING_AGENT_DIR:-$HOME/{agent_home_dir}/agent}}\""
        ),
        "case \"$CCPANES_WSL_PI_ROOT\" in '~') CCPANES_WSL_PI_ROOT=\"$HOME\" ;; '~/'*) CCPANES_WSL_PI_ROOT=\"$HOME/${CCPANES_WSL_PI_ROOT#~/}\" ;; esac".to_string(),
        "CCPANES_WSL_PI_DST=\"$CCPANES_WSL_PI_ROOT/skills\"".to_string(),
        format!(
            "CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE={}",
            posix_quote(VERSION_FILE_NAME)
        ),
        "CCPANES_WSL_NEEDS_SYNC=0".to_string(),
        "if [ ! -f \"$CCPANES_WSL_PI_DST/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\" ]; then CCPANES_WSL_NEEDS_SYNC=1; fi".to_string(),
        "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 0 ] && [ \"$(cat \"$CCPANES_WSL_PI_SRC/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\")\" != \"$(cat \"$CCPANES_WSL_PI_DST/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\")\" ]; then CCPANES_WSL_NEEDS_SYNC=1; fi".to_string(),
    ];

    for dir_name in dir_names {
        commands.push(format!(
            "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 0 ] && [ ! -f \"$CCPANES_WSL_PI_DST/{}/SKILL.md\" ]; then CCPANES_WSL_NEEDS_SYNC=1; fi",
            dir_name
        ));
    }

    commands.push(
        "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then mkdir -p \"$CCPANES_WSL_PI_DST\"; fi"
            .to_string(),
    );
    // Pi 的真实用户目录不能按前缀递归清空：用户可能有自建 ccpanes-* Skills。
    // 只覆盖本次发布清单里的 SKILL.md，剩余目录保留给用户和旧版本回滚。
    for dir_name in dir_names {
        commands.push(format!(
            "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then mkdir -p \"$CCPANES_WSL_PI_DST/{}\"; fi",
            dir_name
        ));
        commands.push(format!(
            "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then cp \"$CCPANES_WSL_PI_SRC/{}/SKILL.md\" \"$CCPANES_WSL_PI_DST/{}/SKILL.md\"; fi",
            dir_name, dir_name
        ));
    }
    commands.push("if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then cp \"$CCPANES_WSL_PI_SRC/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\" \"$CCPANES_WSL_PI_DST/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\"; fi".to_string());

    commands
}

#[cfg(windows)]
impl TerminalService {
    #[cfg(windows)]
    pub(super) fn build_wsl_codex_skill_sync_commands(&self) -> Result<Vec<String>> {
        // 源已从「宿主 ~/.codex/skills」改为 CC-Panes 自己的 managed 目录——
        // 宿主侧不再写用户的 CLI Home，旧源在迁移清理后就不存在了。
        // 两者布局相同（`<root>/ccpanes-*/SKILL.md` + 版本戳），故同步逻辑无需改动。
        //
        // docs/110 批 4：改为符号链接到这份目录的 `/mnt/...` 路径，不再拷贝（理由见
        // build_wsl_codex_skill_link_prelude）。
        let source_root = self
            .app_paths
            .builtin_skills_dir()
            .join(crate::services::MANAGED_SKILLS_SUBDIR);
        let source_wsl_path = windows_path_to_wsl(&source_root).ok_or_else(|| {
            anyhow!(
                "Failed to translate Codex bundled skill path to WSL path: {}",
                source_root.display()
            )
        })?;
        let dir_names = collect_wsl_codex_source_dirs(&source_root)?;
        Ok(build_wsl_codex_skill_link_prelude(
            &source_wsl_path,
            &dir_names,
        ))
    }

    #[cfg(windows)]
    pub(super) fn build_wsl_pi_skill_sync_commands(
        &self,
        cli_tool: CliTool,
    ) -> Result<Vec<String>> {
        let (managed_base, agent_home_dir) = match cli_tool {
            CliTool::Pi => (
                cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
                cc_cli_adapters::PI_AGENT_HOME_DIR,
            ),
            CliTool::Omp => (
                cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
                cc_cli_adapters::OMP_AGENT_HOME_DIR,
            ),
            // Callers gate on the Pi family before invoking this builder.
            other => {
                return Err(anyhow!(
                    "bundled skill sync does not support CLI tool {:?}",
                    other
                ));
            }
        };
        // Publish from CC-Panes' bundled templates into an app-owned staging
        // root. Managed launches must never copy a user's native Skills into
        // their isolated configuration directory.
        let templates_dir = self.effective_sidecar_resource_dir().map(|resource_dir| {
            resource_dir
                .join("resources")
                .join("claude-bundle")
                .join("default-skills")
        });
        let Some(templates_dir) = templates_dir else {
            return Ok(Vec::new());
        };
        let staging_root = self
            .app_paths
            .data_dir()
            .join(managed_base)
            .join("bundled-skills");
        DefaultSkillService::new(templates_dir)
            .inject_pi_skills_to_agent_root(&staging_root, env!("CARGO_PKG_VERSION"));
        let source_root = staging_root.join("skills");
        // The Pi family gets only explicitly compatible bundled Skills. Until
        // at least one exists, avoid a warning on every WSL launch.
        if !source_root.join(VERSION_FILE_NAME).is_file() {
            return Ok(Vec::new());
        }
        let source_wsl_path = windows_path_to_wsl(&source_root).ok_or_else(|| {
            anyhow!(
                "Failed to translate Pi bundled skill path to WSL path: {}",
                source_root.display()
            )
        })?;
        let dir_names = collect_wsl_pi_source_dirs(&source_root)?;
        Ok(build_wsl_pi_skill_sync_prelude(
            &source_wsl_path,
            &dir_names,
            agent_home_dir,
        ))
    }
}
