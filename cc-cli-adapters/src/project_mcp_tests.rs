use super::*;
use crate::project_mcp_dialects::{CURSOR, GROK, KIMI};

/// 只做判定、不写文件：`$HOME`、它之上的目录与 `/` 即便被登记也不写。
#[test]
fn home_and_filesystem_root_are_never_project_file_targets() {
    let temp = tempfile::tempdir().unwrap();
    let mut ctx = crate::tests_support::bare_context(temp.path());
    let home = dirs::home_dir().expect("home dir");
    for (dir, reason) in [
        (home.clone(), "homeDir"),
        (home.parent().unwrap().to_path_buf(), "homeDir"),
        (Path::new("/").to_path_buf(), "filesystemRoot"),
    ] {
        ctx.project_path = dir.to_string_lossy().into_owned();
        for dialect in [&KIMI, &GROK, &CURSOR] {
            assert_eq!(
                project_file_allowed(&ctx, dialect, &dir),
                Err(reason),
                "{}",
                dir.display()
            );
        }
    }
}

#[test]
fn registered_launch_root_is_allowed_and_other_dirs_are_not() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("proj");
    let other = temp.path().join("other");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let mut ctx = crate::tests_support::bare_context(temp.path());
    ctx.project_path = project.to_string_lossy().into_owned();
    assert_eq!(project_file_allowed(&ctx, &GROK, &project), Ok(()));
    // 不是启动目录
    assert_eq!(
        project_file_allowed(&ctx, &GROK, &other),
        Err("launchDirMismatch")
    );
    // 是启动目录但没登记
    ctx.adapter_options.insert(
        crate::LAUNCH_CWD_OPTION.to_string(),
        json!(other.to_string_lossy()),
    );
    assert_eq!(
        project_file_allowed(&ctx, &GROK, &other),
        Err("launchDirNotRegistered")
    );
    // Cursor 钉死项目路径：只看项目是否登记
    assert_eq!(project_file_allowed(&ctx, &CURSOR, &project), Ok(()));
}
