//! 管道事件（pipe event）的标识辅助。

pub fn pipe_workspace_id(workspace_name: Option<&str>, project_path: Option<&str>) -> String {
    workspace_name
        .filter(|value| !value.trim().is_empty())
        .or(project_path)
        .unwrap_or("unknown")
        .to_string()
}
