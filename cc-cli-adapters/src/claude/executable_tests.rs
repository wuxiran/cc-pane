use super::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn find_executable_in_dirs_uses_extension_candidates() {
    let dir = tempdir().unwrap();
    let executable = dir.path().join("claude.cmd");
    fs::write(&executable, "echo hi").unwrap();

    let resolved = ClaudeAdapter::find_executable_in_dirs(
        "claude",
        &[dir.path().to_path_buf()],
        &[String::from(".cmd"), String::from(".exe")],
    );

    assert_eq!(resolved.as_deref(), Some(executable.as_path()));
}

#[test]
fn find_executable_in_dirs_skips_duplicate_directories() {
    let dir = tempdir().unwrap();
    let executable = dir.path().join("claude.exe");
    fs::write(&executable, "binary").unwrap();

    let dirs = vec![dir.path().to_path_buf(), PathBuf::from(dir.path())];
    let resolved = ClaudeAdapter::find_executable_in_dirs("claude", &dirs, &[String::from(".exe")]);

    assert_eq!(resolved.as_deref(), Some(executable.as_path()));
}

#[test]
fn find_executable_in_dirs_respects_existing_extension() {
    let dir = tempdir().unwrap();
    let executable = dir.path().join("claude.exe");
    fs::write(&executable, "binary").unwrap();

    let resolved = ClaudeAdapter::find_executable_in_dirs(
        "claude.exe",
        &[dir.path().to_path_buf()],
        &[String::from(".cmd")],
    );

    assert_eq!(resolved.as_deref(), Some(executable.as_path()));
}

#[test]
fn windows_npm_shim_invocation_runs_node_directly() {
    let dir = tempdir().unwrap();
    let node_dir = dir.path().join("Program Files").join("nodejs");
    let package_dir = node_dir
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code");
    fs::create_dir_all(&package_dir).unwrap();

    let shim = node_dir.join("claude.cmd");
    let node = node_dir.join("node.exe");
    let cli_js = package_dir.join("cli.js");
    fs::write(&shim, "@echo off").unwrap();
    fs::write(&node, "node").unwrap();
    fs::write(&cli_js, "console.log('claude')").unwrap();

    let (command, args) = ClaudeAdapter::windows_npm_shim_invocation(
        &shim,
        vec!["--resume".into(), "session id with spaces".into()],
    );

    assert_eq!(command, node.to_string_lossy());
    assert_eq!(
        args,
        vec![
            cli_js.to_string_lossy().into_owned(),
            "--resume".to_string(),
            "session id with spaces".to_string()
        ]
    );
}

#[test]
fn windows_npm_shim_invocation_prefers_packaged_native_binary() {
    let dir = tempdir().unwrap();
    let node_dir = dir.path().join("Program Files").join("nodejs");
    let package_dir = node_dir
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code");
    let bin_dir = package_dir.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();

    let shim = node_dir.join("claude.cmd");
    let exe = bin_dir.join("claude.exe");
    fs::write(&shim, "@echo off").unwrap();
    fs::write(&exe, "binary").unwrap();

    let (command, args) = ClaudeAdapter::windows_npm_shim_invocation(
        &shim,
        vec!["--resume".into(), "session-id".into()],
    );

    assert_eq!(command, exe.to_string_lossy());
    assert_eq!(args, vec!["--resume".to_string(), "session-id".to_string()]);
}

#[test]
fn windows_npm_shim_invocation_leaves_non_batch_command_unchanged() {
    let command = PathBuf::from(r"C:\Tools\claude.exe");
    let (resolved_command, args) =
        ClaudeAdapter::windows_npm_shim_invocation(&command, vec!["--version".into()]);

    assert_eq!(resolved_command, command.to_string_lossy());
    assert_eq!(args, vec!["--version".to_string()]);
}
