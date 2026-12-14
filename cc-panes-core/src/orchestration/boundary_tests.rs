//! 边界护栏（docs/121 3.2）：`orchestration` 只放纯逻辑，daemon 以后也要能直接用。
//! 这里守 core 的清单不依赖 tauri；生产代码不许出现 tauri / 自起线程或任务 / 终端后端 /
//! 事件服务的源码护栏在 src-tauri `refactor_guard_tests`
//! （`core_orchestration_production_is_free_of_desktop_and_runtime_dependencies`），
//! 复用那里按 `syn` 结构化剔除 `#[cfg(test)]` 项的扫描器。
use std::path::Path;

const DEPENDENCY_KINDS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// 清单里所有依赖解析后的 crate 名为 `tauri*` 的条目，返回「段 / 键 → 包名」。
/// 键可以改名（`desktop = { package = "tauri" }`），所以按 `package` 解析；
/// `workspace = true` 时到工作区根的 `[workspace.dependencies]` 里取同一键的 `package`。
fn tauri_dependencies(manifest: &toml::Value, workspace: Option<&toml::Value>) -> Vec<String> {
    let mut tables = Vec::new();
    for kind in DEPENDENCY_KINDS {
        if let Some(table) = manifest.get(kind).and_then(toml::Value::as_table) {
            tables.push((kind.to_string(), table));
        }
    }
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for (cfg, target) in targets {
            for kind in DEPENDENCY_KINDS {
                if let Some(table) = target.get(kind).and_then(toml::Value::as_table) {
                    tables.push((format!("target.{cfg}.{kind}"), table));
                }
            }
        }
    }
    let workspace_deps = workspace
        .and_then(|root| root.get("workspace"))
        .and_then(|ws| ws.get("dependencies"))
        .and_then(toml::Value::as_table);
    let mut found = Vec::new();
    for (section, table) in tables {
        for (key, spec) in table {
            let inherits = spec
                .get("workspace")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            let package = spec
                .get("package")
                .and_then(toml::Value::as_str)
                .or_else(|| {
                    inherits
                        .then(|| workspace_deps?.get(key)?.get("package")?.as_str())
                        .flatten()
                })
                .unwrap_or(key);
            if key.starts_with("tauri") || package.starts_with("tauri") {
                found.push(format!("[{section}] {key} -> {package}"));
            }
        }
    }
    found
}

fn read_toml(path: &Path) -> toml::Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    toml::from_str(&text).unwrap_or_else(|error| panic!("parse {}: {error}", path.display()))
}

#[test]
fn core_manifest_has_no_tauri_dependency() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = read_toml(&crate_dir.join("Cargo.toml"));
    let workspace = read_toml(&crate_dir.join("../Cargo.toml"));
    assert!(manifest.get("dependencies").is_some());
    let found = tauri_dependencies(&manifest, Some(&workspace));
    assert!(found.is_empty(), "cc-panes-core 不能依赖 tauri：{found:?}");
}

#[test]
fn tauri_detection_resolves_renamed_targeted_and_workspace_dependencies() {
    let manifest: toml::Value = toml::from_str(
        r#"
        [dependencies]
        serde = "1"
        desktop = { package = "tauri", version = "2" }
        shell = { workspace = true }
        [build-dependencies]
        tauri-build = "2"
        [target.'cfg(windows)'.dev-dependencies]
        plugin = { package = "tauri-plugin-shell", version = "2" }
        "#,
    )
    .unwrap();
    let workspace: toml::Value = toml::from_str(
        r#"
        [workspace.dependencies]
        shell = { package = "tauri-plugin-opener", version = "2" }
        "#,
    )
    .unwrap();
    let mut found = tauri_dependencies(&manifest, Some(&workspace));
    found.sort();
    assert_eq!(
        found,
        [
            "[build-dependencies] tauri-build -> tauri-build",
            "[dependencies] desktop -> tauri",
            "[dependencies] shell -> tauri-plugin-opener",
            "[target.cfg(windows).dev-dependencies] plugin -> tauri-plugin-shell",
        ]
    );
    let clean: toml::Value = toml::from_str("[dependencies]\nserde = \"1\"\n").unwrap();
    assert!(tauri_dependencies(&clean, None).is_empty());
}
