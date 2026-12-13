//! 边界护栏（docs/121 3.2）：`orchestration` 只放纯逻辑，daemon 以后也要能直接用。
//! 这里守 core 的清单不依赖 tauri；生产代码不许出现 tauri / 自起线程或任务 / 终端后端 /
//! 事件服务的源码护栏在 src-tauri `refactor_guard_tests`
//! （`core_orchestration_production_is_free_of_desktop_and_runtime_dependencies`），
//! 复用那里按 `syn` 结构化剔除 `#[cfg(test)]` 项的扫描器。
use std::path::Path;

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
