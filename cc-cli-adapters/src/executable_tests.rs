use super::*;
use crate::tests_support::fresh_dir;

#[test]
fn find_executable_prefers_cmd_shim_over_bare_sh_script_on_windows() {
    let dir = fresh_dir("bare_sh");
    // npm 全局安装同时生成扩展名缺失的 sh 脚本与 .cmd shim
    std::fs::write(dir.join("opencode"), b"#!/bin/sh\n").unwrap();
    std::fs::write(dir.join("opencode.cmd"), b"@ECHO off\r\n").unwrap();

    // Windows 语义（extensions 非空）：必须选 .cmd，不能命中裸 sh 脚本
    let found = find_executable_in_dirs(
        "opencode",
        std::slice::from_ref(&dir),
        &[".exe".to_string(), ".cmd".to_string()],
    )
    .expect("should find executable");
    assert_eq!(found, dir.join("opencode.cmd"));

    // 非 Windows 语义（extensions 为空）：裸文件即真实二进制，保持原行为
    let found_unix = find_executable_in_dirs("opencode", std::slice::from_ref(&dir), &[])
        .expect("should find executable");
    assert_eq!(found_unix, dir.join("opencode"));
}

/// `find_executable_in_dirs` 早就会避开裸 sh 脚本，但 `resolve_executable`
/// 先调 `which`，命中裸文件就直接返回，那段修复永远执行不到 ——
/// 实测导致 claude 被解析成 `...\nodejs\claude`（sh shim），
/// spawn 报 `os error 193`。这个守卫就是让 which 的结果必须先过扩展名这关。
#[test]
fn which_result_without_executable_extension_is_rejected_on_windows() {
    let dir = fresh_dir("which_guard");
    let bare = dir.join("claude");
    let cmd = dir.join("claude.cmd");
    std::fs::write(&bare, b"#!/bin/sh\n").unwrap();
    std::fs::write(&cmd, b"@ECHO off\r\n").unwrap();

    #[cfg(windows)]
    {
        assert!(
            !is_directly_executable(&bare),
            "裸 sh shim 不可直接 spawn，必须被拒"
        );
        assert!(is_directly_executable(&cmd), ".cmd 应被接受");
        assert!(is_directly_executable(&dir.join("claude.exe")));
        // 被拒之后应落到扩展名感知的查找，选中 .cmd
        let fallback = find_executable_in_dirs(
            "claude",
            std::slice::from_ref(&dir),
            &[".exe".to_string(), ".cmd".to_string()],
        )
        .expect("should fall back to the .cmd shim");
        assert_eq!(fallback, cmd);
    }

    #[cfg(not(windows))]
    {
        // 非 Windows 上可执行位由 OS 判断，不做扩展名限制
        assert!(is_directly_executable(&bare));
    }
}
