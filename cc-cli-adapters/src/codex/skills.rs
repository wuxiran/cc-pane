//! 技能链接进启动目录的 `.agents/skills/`

use super::CodexAdapter;
use crate::CliAdapterContext;
use std::path::Path;
use tracing::warn;

impl CodexAdapter {
    /// 技能挂载（docs/110 §7 #1）：codex 0.169.0 只从 `~/.codex/skills` 与项目
    /// `.agents/skills`（git 仓库内从 cwd 向上到仓库根；非仓库只看 cwd）发现技能，
    /// `-c skills.config=[{path=...}]` 指向别处的目录实测不进技能清单。所以把每个技能
    /// 链接进 Codex 启动目录的 `.agents/skills/<name>`（收据 + 精确 exclude + 会话租约，
    /// 见 [`crate::project_skills`]），会话结束由终端服务调 `project_skills::release_session`。
    pub(super) fn link_project_skills(ctx: &CliAdapterContext) {
        if ctx
            .skill_mount_paths
            .iter()
            .all(|path| path.trim().is_empty())
        {
            return;
        }
        let root = Self::skill_link_root(ctx);
        let outcome = crate::project_skills::sync_for_launch(
            "codex",
            &ctx.data_dir,
            &ctx.session_id,
            Path::new(&root),
            &ctx.skill_mount_paths,
        );
        if !outcome.skipped.is_empty() {
            warn!(
                session_id = %ctx.session_id,
                skipped = ?outcome.skipped,
                "codex: some CC-Panes skills were not linked into the project (user content / tracked / unsafe name)"
            );
        }
    }

    /// Codex 的启动目录：fork 时是 `-C` 的目录，否则与终端服务的 cwd 兜底一致
    /// （工作空间路径优先，其次项目路径）。
    fn skill_link_root(ctx: &CliAdapterContext) -> String {
        let fork_cwd = ctx
            .adapter_options
            .get("forkCwd")
            .and_then(serde_json::Value::as_str)
            .filter(|_| {
                crate::fork_source(&ctx.adapter_options, ctx.resume_id.as_deref())
                    .is_ok_and(|source| source.is_some())
            });
        fork_cwd
            .or(ctx.workspace_path.as_deref())
            .unwrap_or(&ctx.project_path)
            .trim()
            .to_string()
    }
}
