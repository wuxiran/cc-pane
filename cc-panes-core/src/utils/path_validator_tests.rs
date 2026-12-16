use super::*;

#[test]
fn test_valid_absolute_path() {
    #[cfg(windows)]
    assert!(validate_path(r"C:\Users\test\project").is_ok());

    #[cfg(not(windows))]
    assert!(validate_path("/home/user/project").is_ok());
}

#[test]
fn test_path_traversal_rejected() {
    #[cfg(windows)]
    assert!(validate_path(r"C:\Users\test\..\secret").is_err());

    #[cfg(not(windows))]
    assert!(validate_path("/home/user/../secret").is_err());
}

#[test]
fn test_relative_path_rejected() {
    assert!(validate_path("relative/path").is_err());
}

#[test]
fn test_empty_path_rejected() {
    assert!(validate_path("").is_err());
}

#[test]
fn test_valid_relative_file_path() {
    #[cfg(windows)]
    assert!(validate_relative_path(r"C:\project", "src/main.rs").is_ok());

    #[cfg(not(windows))]
    assert!(validate_relative_path("/project", "src/main.rs").is_ok());
}

#[test]
fn test_relative_file_path_traversal_rejected() {
    #[cfg(windows)]
    assert!(validate_relative_path(r"C:\project", "../secret.txt").is_err());

    #[cfg(not(windows))]
    assert!(validate_relative_path("/project", "../secret.txt").is_err());
}

#[test]
fn test_valid_git_url() {
    assert!(validate_git_url("https://github.com/user/repo.git").is_ok());
    assert!(validate_git_url("http://gitlab.com/user/repo").is_ok());
}

#[test]
fn test_git_url_rejects_file_protocol() {
    assert!(validate_git_url("file:///etc/passwd").is_err());
}

#[test]
fn test_git_url_rejects_ssh_protocol() {
    assert!(validate_git_url("ssh://git@github.com/user/repo.git").is_err());
}

#[test]
fn test_git_url_rejects_injection_chars() {
    assert!(validate_git_url("https://example.com/repo;rm -rf /").is_err());
    assert!(validate_git_url("https://example.com/repo|cat /etc/passwd").is_err());
    assert!(validate_git_url("https://example.com/repo`whoami`").is_err());
    assert!(validate_git_url("https://example.com/$(id)").is_err());
}

#[test]
fn test_git_url_rejects_empty() {
    assert!(validate_git_url("").is_err());
}

#[test]
fn test_valid_worktree_name() {
    assert!(validate_worktree_name("feature-auth").is_ok());
    assert!(validate_worktree_name("hotfix-123").is_ok());
    assert!(validate_worktree_name("my_branch").is_ok());
}

#[test]
fn test_worktree_name_rejects_traversal() {
    assert!(validate_worktree_name("..").is_err());
    assert!(validate_worktree_name("../secret").is_err());
    assert!(validate_worktree_name("foo/../bar").is_err());
}

#[test]
fn test_worktree_name_rejects_path_separators() {
    assert!(validate_worktree_name("foo/bar").is_err());
    assert!(validate_worktree_name("foo\\bar").is_err());
}

#[test]
fn test_worktree_name_rejects_empty() {
    assert!(validate_worktree_name("").is_err());
    assert!(validate_worktree_name("  ").is_err());
}

#[test]
fn test_sanitize_path_display_full_path() {
    let path = Path::new("/home/user/.cc-panes/config.toml");
    assert_eq!(sanitize_path_display(path), "config.toml");
}

#[test]
fn test_sanitize_path_display_windows_path() {
    let path = Path::new(r"C:\Users\test\.cc-panes\providers.json");
    assert_eq!(sanitize_path_display(path), "providers.json");
}

#[test]
fn test_sanitize_path_display_filename_only() {
    let path = Path::new("data.db");
    assert_eq!(sanitize_path_display(path), "data.db");
}

#[test]
fn test_valid_ssh_info() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "my-server".to_string(),
        port: 22,
        user: Some("deploy".to_string()),
        remote_path: "/home/deploy/project".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_ok());
}

#[test]
fn test_ssh_rejects_empty_host() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "".to_string(),
        port: 22,
        user: None,
        remote_path: "/tmp".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_err());
}

#[test]
fn test_ssh_rejects_relative_path() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "server".to_string(),
        port: 22,
        user: None,
        remote_path: "relative/path".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_err());
}

#[test]
fn test_ssh_rejects_injection_chars() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "server;rm -rf /".to_string(),
        port: 22,
        user: None,
        remote_path: "/tmp".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_err());
}

#[test]
fn test_ssh_rejects_identity_file_with_dangerous_chars() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "server".to_string(),
        port: 22,
        user: None,
        remote_path: "/tmp".to_string(),
        identity_file: Some("/home/user/.ssh/id;rm -rf /".to_string()),
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_err());
}

#[test]
fn test_ssh_rejects_identity_file_traversal() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "server".to_string(),
        port: 22,
        user: None,
        remote_path: "/tmp".to_string(),
        identity_file: Some("/home/user/../../../etc/shadow".to_string()),
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_err());
}

#[test]
fn test_ssh_accepts_valid_identity_file() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "server".to_string(),
        port: 22,
        user: None,
        remote_path: "/tmp".to_string(),
        identity_file: Some("~/.ssh/id_rsa".to_string()),
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_ok());
}

#[test]
fn test_ssh_rejects_remote_path_with_parentheses() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "server".to_string(),
        port: 22,
        user: None,
        remote_path: "/tmp/$(whoami)".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_err());
}

#[test]
fn test_ssh_rejects_zero_port() {
    use crate::models::SshConnectionInfo;
    let info = SshConnectionInfo {
        host: "server".to_string(),
        port: 0,
        user: None,
        remote_path: "/tmp".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    assert!(validate_ssh_info(&info).is_err());
}
