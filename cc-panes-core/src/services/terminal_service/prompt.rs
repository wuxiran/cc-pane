use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use tracing::info;

pub(super) fn codex_prompt_stem(session_id: &str) -> String {
    format!("codex-{}", session_id)
}

pub(super) fn codex_prompt_relative_path(stem: &str) -> String {
    format!(".ccpanes/.cache/prompts/{}.md", stem)
}

pub(super) fn codex_prompt_reference(stem: &str) -> String {
    format!(
        "Read task from '{}' and execute it.",
        codex_prompt_relative_path(stem)
    )
}

pub(super) fn write_codex_prompt_file(
    launch_root: &Path,
    stem: &str,
    prompt: &str,
) -> Result<PathBuf> {
    // 外置的长 prompt 是派工中间产物，落 .ccpanes/.cache/prompts（docs/98）
    let prompt_dir = crate::utils::project_dirs::ensure_cache_subdir(launch_root, "prompts")
        .with_context(|| {
            format!(
                "Failed to create Codex prompt directory under {}",
                launch_root.display()
            )
        })?;

    let prompt_path = prompt_dir.join(format!("{}.md", stem));
    std::fs::write(&prompt_path, prompt).with_context(|| {
        format!(
            "Failed to write Codex prompt markdown file: {}",
            prompt_path.display()
        )
    })?;

    Ok(prompt_path)
}

pub(super) fn prepare_local_codex_prompt(
    launch_root: &Path,
    session_id: &str,
    prompt: Option<&str>,
) -> Result<Option<String>> {
    let Some(prompt) = prompt else {
        return Ok(None);
    };

    let stem = codex_prompt_stem(session_id);
    let prompt_path = write_codex_prompt_file(launch_root, &stem, prompt)?;
    info!(
        session_id = %session_id,
        path = %prompt_path.display(),
        "Codex prompt written to markdown file"
    );
    Ok(Some(codex_prompt_reference(&stem)))
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
