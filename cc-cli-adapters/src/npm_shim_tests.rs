use super::*;
use crate::tests_support::{fresh_dir, NPM_SHIM_CMD};

#[test]
fn parse_npm_shim_entry_extracts_js_entry() {
    let dir = fresh_dir("parse");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 入口文件必须真实存在（parser 会 is_file() 校验）。
    let entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, b"#!/usr/bin/env node\n").unwrap();

    let parsed = parse_npm_shim_entry(&shim).expect("should parse npm shim entry");
    assert_eq!(parsed, entry);
}

#[test]
fn parse_npm_shim_entry_returns_none_when_entry_missing() {
    let dir = fresh_dir("parse_missing");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();
    // 不创建 node_modules 入口 → 解析应失败。
    assert!(parse_npm_shim_entry(&shim).is_none());
}

#[test]
fn rewrite_passes_through_non_batch_command() {
    let args = vec!["--help".to_string()];
    let (command, out_args) =
        rewrite_windows_npm_shim("C:\\bin\\codex.exe".to_string(), args.clone());
    assert_eq!(command, "C:\\bin\\codex.exe");
    assert_eq!(out_args, args);
}

#[cfg(windows)]
#[test]
fn rewrite_batch_shim_runs_node_with_entry() {
    let dir = fresh_dir("rewrite");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 相邻 node.exe（node_for_npm_shim 优先选用）。
    let node = dir.join("node.exe");
    std::fs::write(&node, b"").unwrap();

    let entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, b"").unwrap();

    let (command, out_args) = rewrite_windows_npm_shim(
        shim.to_string_lossy().into_owned(),
        vec!["hello prompt".to_string()],
    );

    assert_eq!(command, node.to_string_lossy());
    assert_eq!(
        out_args,
        vec![
            entry.to_string_lossy().into_owned(),
            "hello prompt".to_string()
        ]
    );
}

#[test]
fn parse_npm_shim_entry_falls_back_to_sibling_exe() {
    let dir = fresh_dir("parse_exe");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 只创建 PE 二进制入口（无扩展名的入口文件不存在），parser 应回退到 .exe。
    let exe_entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode.exe");
    std::fs::create_dir_all(exe_entry.parent().unwrap()).unwrap();
    std::fs::write(&exe_entry, b"MZ").unwrap();

    let parsed = parse_npm_shim_entry(&shim).expect("should resolve .exe entry");
    assert_eq!(parsed, exe_entry);
}

#[cfg(windows)]
#[test]
fn rewrite_batch_shim_runs_exe_entry_directly() {
    let dir = fresh_dir("rewrite_exe");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 相邻 node.exe 存在也不应被选用——入口是 PE 二进制时必须直接运行。
    let node = dir.join("node.exe");
    std::fs::write(&node, b"").unwrap();

    let exe_entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode.exe");
    std::fs::create_dir_all(exe_entry.parent().unwrap()).unwrap();
    std::fs::write(&exe_entry, b"MZ").unwrap();

    let (command, out_args) = rewrite_windows_npm_shim(
        shim.to_string_lossy().into_owned(),
        vec!["hello prompt".to_string()],
    );

    // 直接运行 .exe，不经 node，参数原样透传。
    assert_eq!(command, exe_entry.to_string_lossy());
    assert_eq!(out_args, vec!["hello prompt".to_string()]);
}
