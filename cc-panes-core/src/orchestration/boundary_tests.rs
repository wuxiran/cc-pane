//! 边界护栏（docs/121 3.2）：`orchestration` 只放纯逻辑，daemon 以后也要能直接用。
//! 不许依赖 tauri、不许自己起线程或任务、不许碰终端后端与事件服务——这些属于投递，
//! 留在桌面端（或将来 daemon 自己的端口实现）。
use std::path::Path;

/// 生产代码里不该出现的片段。按「搬进来的东西会用到什么」列的，不是穷举。
const FORBIDDEN: &[&str] = &[
    "tauri::",
    "AppHandle",
    "thread::spawn",
    "tokio::spawn",
    "spawn_blocking",
    "TerminalBackend",
    "PipeEventService",
    "Emitter",
];

/// 只在测试构建里编译的文件，整文件跳过。
const TEST_ONLY_FILES: &[&str] = &["boundary_tests.rs", "test_support.rs"];
/// 各文件的单元测试模块都放在文件末尾，从这里截断即为生产代码。
const TEST_MODULE_MARKER: &str = "\n#[cfg(test)]\nmod tests {";

/// `src/orchestration/` 下各文件的生产代码：（文件名, 文本）。
fn orchestration_sources() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/orchestration");
    let mut files: Vec<(String, String)> = std::fs::read_dir(&dir)
        .expect("read src/orchestration")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).expect("read source");
            (name, text)
        })
        .filter(|(name, _)| !TEST_ONLY_FILES.contains(&name.as_str()))
        .map(|(name, text)| match text.find(TEST_MODULE_MARKER) {
            Some(index) => (name, text[..index].to_string()),
            None => (name, text),
        })
        .collect();
    files.sort();
    files
}

#[test]
fn orchestration_sources_stay_free_of_desktop_and_runtime_dependencies() {
    let files = orchestration_sources();
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    for expected in [
        "directive_queue.rs",
        "mod.rs",
        "pipe.rs",
        "report_delivery_cache.rs",
        "report_queue.rs",
        "wait.rs",
    ] {
        assert!(names.contains(&expected), "{expected} 未被扫描: {names:?}");
    }
    for (name, text) in &files {
        for needle in FORBIDDEN {
            assert!(
                !text.contains(needle),
                "orchestration/{name} 出现了 `{needle}`：投递 / 运行时依赖不属于 core::orchestration"
            );
        }
    }
}

#[test]
fn core_manifest_has_no_tauri_dependency() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("read Cargo.toml");
    let manifest: toml::Value = toml::from_str(&manifest).expect("parse Cargo.toml");
    let mut tables = Vec::new();
    for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(table) = manifest.get(key) {
            tables.push((key.to_string(), table.clone()));
        }
    }
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for (cfg, target) in targets {
            for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(table) = target.get(key) {
                    tables.push((format!("target.{cfg}.{key}"), table.clone()));
                }
            }
        }
    }
    assert!(!tables.is_empty());
    for (section, table) in tables {
        let table = table.as_table().expect("dependency table");
        for name in table.keys() {
            assert!(
                !name.starts_with("tauri"),
                "cc-panes-core 不能依赖 tauri（[{section}] {name}）"
            );
        }
    }
}
