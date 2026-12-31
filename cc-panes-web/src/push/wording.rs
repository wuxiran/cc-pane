//! 推送里「在哪、哪件事」的措辞（纯逻辑）：标题 = 工作空间 · 项目，正文 = 「任务」做完了。
//! 手机本地提醒用同一套（`SessionAlerts.swift`），两边改要一起改。

use cc_panes_core::models::Workspace;
use cc_panes_core::services::workbench::title_from_prompt;

/// 通知标题。知道工作空间时是「工作空间 · 项目」（同名只写一个），否则「项目 · CLI」。
pub fn place(workspace: Option<&str>, project: Option<&str>, cli_tool: Option<&str>) -> String {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let (workspace, project, cli) = (clean(workspace), clean(project), clean(cli_tool));
    let parts = match workspace {
        Some(workspace) if project.as_ref() == Some(&workspace) => [Some(workspace), None],
        Some(workspace) => [Some(workspace), project],
        None => [project, cli],
    };
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    if parts.is_empty() {
        "CC-Panes 会话".to_string()
    } else {
        parts.join(" · ")
    }
}

/// 目录名。可能是另一种系统上的路径（SSH / WSL），两种分隔符都认。
pub fn folder(cwd: &str) -> Option<&str> {
    cwd.rsplit(['/', '\\']).find(|part| !part.is_empty())
}

/// 任务名：按顺序取第一个有内容的（去掉附件、会话 id、系统注入的文字，过长截断）。
pub fn task<'a>(candidates: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    candidates.into_iter().flatten().find_map(title_from_prompt)
}

/// 正文前面带上任务名。
pub fn about(task: Option<&str>, text: &str) -> String {
    match task {
        Some(task) => format!("「{task}」{text}"),
        None => text.to_string(),
    }
}

/// 工作空间的显示名（有别名用别名）。
pub fn workspace_label(workspaces: &[Workspace], name: &str) -> String {
    workspaces
        .iter()
        .find(|workspace| workspace.name == name)
        .map_or_else(|| name.to_string(), label)
}

/// 目录属于哪个工作空间：落在它的路径或某个项目之下，取最具体的那个。
pub fn workspace_of_cwd(workspaces: &[Workspace], cwd: &str) -> Option<String> {
    workspaces
        .iter()
        .flat_map(|workspace| {
            let projects = workspace.projects.iter().map(|p| p.path.as_str());
            workspace
                .path
                .as_deref()
                .into_iter()
                .chain(projects)
                .map(move |root| (root.trim_end_matches(['/', '\\']), workspace))
        })
        .filter(|(root, _)| {
            !root.is_empty()
                && cwd
                    .strip_prefix(root)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
        })
        .max_by_key(|(root, _)| root.len())
        .map(|(_, workspace)| label(workspace))
}

fn label(workspace: &Workspace) -> String {
    workspace
        .alias
        .as_deref()
        .map(str::trim)
        .filter(|alias| !alias.is_empty())
        .unwrap_or(&workspace.name)
        .to_string()
}

#[cfg(test)]
#[path = "wording_tests.rs"]
mod tests;
