use super::*;

#[test]
fn classify_recognizes_supported_shells() {
    assert_eq!(classify("pwsh"), Some(ShellKind::Pwsh));
    assert_eq!(classify("pwsh.exe"), Some(ShellKind::Pwsh));
    assert_eq!(classify("powershell"), Some(ShellKind::Pwsh));
    assert_eq!(classify("/bin/zsh"), Some(ShellKind::Zsh));
    assert_eq!(classify("cmd.exe"), None);
    assert_eq!(classify("wsl"), None);
    assert_eq!(classify("/usr/bin/fish"), None);
    // 反斜杠路径的 file_name 解析只在 Windows 成立（Linux 下 \ 是普通字符）
    #[cfg(windows)]
    {
        assert_eq!(
            classify(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            Some(ShellKind::Pwsh)
        );
        assert_eq!(
            classify(r"C:\Program Files\Git\bin\bash.exe"),
            Some(ShellKind::Bash)
        );
    }
    #[cfg(not(windows))]
    assert_eq!(classify("/usr/bin/bash"), Some(ShellKind::Bash));
}

#[test]
fn apply_pwsh_appends_file_args_and_writes_script() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = HashMap::new();
    let (cmd, args) = apply(tmp.path(), "pwsh".to_string(), vec![], &mut env);
    assert_eq!(cmd, "pwsh");
    assert_eq!(args[0], "-NoExit");
    assert_eq!(args[1], "-File");
    assert!(std::path::Path::new(&args[2]).exists());
    assert!(env.is_empty());
}

#[test]
fn apply_bash_uses_rcfile_with_forward_slashes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = HashMap::new();
    let (_, args) = apply(tmp.path(), "bash".to_string(), vec![], &mut env);
    assert_eq!(args[0], "--rcfile");
    assert!(!args[1].contains('\\'));
    assert!(std::path::Path::new(&args[1].replace('/', std::path::MAIN_SEPARATOR_STR)).exists());
}

#[test]
fn apply_zsh_sets_zdotdir_env() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = HashMap::new();
    let (_, args) = apply(tmp.path(), "/bin/zsh".to_string(), vec![], &mut env);
    assert!(args.is_empty());
    let zdotdir = env.get("ZDOTDIR").expect("ZDOTDIR set");
    assert!(std::path::Path::new(zdotdir).join(".zshrc").exists());
}

#[test]
fn user_zdotdir_skips_ccpanes_integration_dirs() {
    // 宿主跑在正式版终端里：继承到的 ZDOTDIR 是正式版集成目录，原值是 $HOME
    assert_eq!(
        resolve_user_zdotdir(
            Some("/Users/me/.cc-panes/shell-integration/zsh".into()),
            Some("/Users/me".into()),
        ),
        Some("/Users/me".into())
    );
    // 两个都指向集成目录（嵌套多层）：交给脚本回落 $HOME
    assert_eq!(
        resolve_user_zdotdir(
            Some("/Users/me/.cc-panes-dev/shell-integration/zsh".into()),
            Some("/Users/me/.cc-panes/shell-integration/zsh/".into()),
        ),
        None
    );
    // 用户自己的 ZDOTDIR 原样保留
    assert_eq!(
        resolve_user_zdotdir(Some("/Users/me/.config/zsh".into()), None),
        Some("/Users/me/.config/zsh".into())
    );
    assert_eq!(resolve_user_zdotdir(None, Some(" ".into())), None);
}

#[test]
fn user_zdotdir_detects_integration_by_marker() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join(".zshenv"), ZSHENV_SCRIPT).unwrap();
    let marked = tmp.path().to_string_lossy().to_string();
    assert_eq!(resolve_user_zdotdir(Some(marked), None), None);
}

#[test]
fn zsh_scripts_guard_against_self_sourcing() {
    for script in [ZSHENV_SCRIPT, ZPROFILE_SCRIPT, ZLOGIN_SCRIPT, ZSHRC_SCRIPT] {
        assert!(script.contains("if [ -z \"$__CCPANES_IN_"), "{script}");
    }
    assert!(ZSHENV_SCRIPT.contains("= \"$ZDOTDIR\" ]"));
}

/// 真实 zsh：用户目录指回集成目录时不再无限递归，并且用户的 .zshrc 照常被加载。
#[cfg(unix)]
#[test]
fn zsh_does_not_recurse_when_inherited_zdotdir_is_integration_dir() {
    let Ok(zsh) = which_zsh() else { return };
    let data = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".zshrc"), "echo user-zshrc-loaded\n").unwrap();
    let mut env = HashMap::new();
    apply(data.path(), zsh.clone(), vec![], &mut env);
    let zdotdir = env["ZDOTDIR"].clone();
    // 模拟最坏情况：继承来的原值就是集成目录本身
    let output = std::process::Command::new(&zsh)
        .args(["-i", "-c", "true"])
        .env_clear()
        .env("HOME", home.path())
        .env("ZDOTDIR", &zdotdir)
        .env("__CCPANES_USER_ZDOTDIR", &zdotdir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stderr.contains("recursion"), "{stderr}");
    assert!(
        stdout.contains("user-zshrc-loaded"),
        "stdout={stdout} stderr={stderr}"
    );
}

#[cfg(unix)]
fn which_zsh() -> Result<String, ()> {
    ["/bin/zsh", "/usr/bin/zsh"]
        .into_iter()
        .find(|path| Path::new(path).exists())
        .map(str::to_string)
        .ok_or(())
}

#[test]
fn apply_unknown_shell_passes_through() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = HashMap::new();
    let (cmd, args) = apply(tmp.path(), "cmd.exe".to_string(), vec![], &mut env);
    assert_eq!(cmd, "cmd.exe");
    assert!(args.is_empty());
    assert!(env.is_empty());
    assert!(!tmp.path().join("shell-integration").exists());
}
