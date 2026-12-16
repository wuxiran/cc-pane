use super::*;

#[test]
fn resolved_program_keeps_arguments_separate() {
    let args = vec!["a&b".into(), "say \"hi\"".into(), "%PATH%".into()];
    let command = command_for_resolved(Path::new("npm.cmd"), &args);
    assert_eq!(command.get_program(), "npm.cmd");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        args.iter().map(std::ffi::OsStr::new).collect::<Vec<_>>()
    );
}

/// bare 名按 PATH 目录 × PATHEXT 顺序解析：`npm` → `npm.cmd`，`.exe` 优先于 `.cmd`。
/// 只在 Windows 跑：PATHEXT 是大写而文件名小写，靠的是 NTFS 不分大小写。
#[cfg(windows)]
#[test]
fn resolves_bare_names_through_path_and_pathext() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let other = dir.path().join("other");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(bin.join("npm.cmd"), "@echo off\r\n").unwrap();
    std::fs::write(bin.join("both.cmd"), "").unwrap();
    std::fs::write(bin.join("both.exe"), "").unwrap();
    std::fs::write(other.join("later.cmd"), "").unwrap();
    std::fs::write(bin.join("noext"), "").unwrap();
    let path = format!("{};\"{}\"", bin.display(), other.display());
    let pathext = ".COM;.EXE;.BAT;.CMD";
    let cwd = dir.path();

    assert_eq!(
        resolve_program("npm", &path, pathext, cwd),
        Some(bin.join("npm.cmd"))
    );
    assert_eq!(
        resolve_program("both", &path, pathext, cwd),
        Some(bin.join("both.exe")),
        "PATHEXT order wins inside a directory"
    );
    assert_eq!(
        resolve_program("later", &path, pathext, cwd),
        Some(other.join("later.cmd")),
        "quoted PATH entries are honoured"
    );
    assert_eq!(
        resolve_program("npm.cmd", &path, pathext, cwd),
        Some(bin.join("npm.cmd")),
        "explicit extension found as-is"
    );
    assert_eq!(resolve_program("missing", &path, pathext, cwd), None);
    assert_eq!(
        resolve_program("noext", &path, pathext, cwd),
        None,
        "a file without an executable extension is not a program"
    );
    // 带路径的名字只在原地找并补扩展名
    let relative = format!("bin{}npm", std::path::MAIN_SEPARATOR);
    assert_eq!(
        resolve_program(&relative, "", pathext, cwd),
        Some(cwd.join("bin").join("npm.cmd"))
    );
    assert_eq!(
        resolve_program(&bin.join("npm").to_string_lossy(), "", pathext, cwd),
        Some(bin.join("npm.cmd"))
    );
    // 空 PATHEXT 用默认表
    assert_eq!(
        resolve_program("npm", &path, "", cwd),
        Some(bin.join("npm.cmd"))
    );
}

#[cfg(windows)]
#[test]
fn batch_arguments_cannot_inject_commands() {
    let dir = tempfile::tempdir().unwrap();
    let shim = dir.path().join("echoargs.cmd");
    std::fs::write(&shim, "@echo off\r\necho %*\r\nexit /b 7\r\n").unwrap();
    let output = command_for_resolved(&shim, &["hello world".into(), "a&b".into()])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(String::from_utf8_lossy(&output.stdout).contains("a&b"));
    for arg in [
        "x\" & echo INJECTED > marker & \"",
        "x\r\necho INJECTED > marker",
        "%REVIEW_INJECTION%",
    ] {
        let result = command_for_resolved(&shim, &[arg.into()])
            .current_dir(dir.path())
            .env("REVIEW_INJECTION", "& echo INJECTED > marker &")
            .output();
        if let Err(error) = result {
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        }
        assert!(
            !dir.path().join("marker").exists(),
            "unsafe batch argument: {arg:?}"
        );
    }
}

#[test]
fn parses_three_outcomes_and_rejects_garbage() {
    assert!(matches!(
        parse_acquire_reply(&json!({ "outcome": "granted", "leaseId": "L1", "forced": true })),
        AcquireReply::Granted { ref lease_id, forced: true } if lease_id == "L1"
    ));
    assert!(matches!(
        parse_acquire_reply(&json!({ "outcome": "queued", "position": 2, "total": 4 })),
        AcquireReply::Queued {
            position: 2,
            total: 4
        }
    ));
    assert!(matches!(
        parse_acquire_reply(&json!({ "outcome": "passthrough", "reason": "gate disabled" })),
        AcquireReply::Passthrough(ref reason) if reason == "gate disabled"
    ));
    assert!(matches!(
        parse_acquire_reply(&json!({ "outcome": "granted" })),
        AcquireReply::Unreachable(_)
    ));
    assert!(matches!(
        parse_acquire_reply(&json!({ "hello": 1 })),
        AcquireReply::Unreachable(_)
    ));
}
