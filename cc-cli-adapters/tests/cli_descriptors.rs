//! docs/124 descriptor 组的守护：每个已注册适配器都有一份、彼此自洽，且前端 JSON 与代码一致。

use cc_cli_adapters::descriptor::{descriptor_for, WslInstall, ALL};
use cc_cli_adapters::CliToolRegistry;
use serde_json::{json, Map, Value};

const WEB_JSON: &str = include_str!("../../web/lib/cliDescriptors.json");

#[test]
fn every_registered_adapter_declares_its_descriptor() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let registered: Vec<&str> = registry
        .list_tools()
        .iter()
        .map(|tool| tool.id.as_str())
        .collect();
    let declared: Vec<&str> = ALL.iter().map(|cli| cli.id).collect();
    assert_eq!(registered, declared);
    for cli in ALL {
        let adapter = registry.get(cli.id).unwrap();
        assert_eq!(adapter.descriptor(), cli, "{}", cli.id);
        let info = adapter.info();
        assert_eq!(info.display_name, cli.display_name);
        assert_eq!(info.executable, cli.executable);
    }
    assert!(descriptor_for("none").is_none());
}

/// 同一份知识在一个 descriptor 里出现多次的地方（包名、安装命令）不许对不上。
#[test]
fn install_knowledge_is_self_consistent() {
    for cli in ALL {
        let install = &cli.install;
        assert!(!install.methods.is_empty(), "{}", cli.id);
        for method in install.methods {
            if method.requires == Some("npm") {
                let package = install.npm_package.expect("npm method needs a package");
                assert!(method.command.ends_with(package), "{}", method.command);
            }
        }
        match install.wsl {
            Some(WslInstall::Npm) => assert!(install.npm_package.is_some(), "{}", cli.id),
            Some(WslInstall::Command(command)) => assert!(
                install.methods.iter().any(|item| item.command == command),
                "{command}"
            ),
            None => {}
        }
        if let Some(hint) = install.missing_hint {
            assert!(
                install
                    .methods
                    .iter()
                    .any(|item| hint.contains(item.command)),
                "{}: {hint}",
                cli.id
            );
        }
    }
    assert_eq!(
        descriptor_for("grok").unwrap().install.npm_package,
        Some("@xai-official/grok")
    );
}

/// 没有权限确认的 CLI 不可能再有「跳过确认」的参数。
#[test]
fn always_auto_approving_clis_have_no_yolo_flag() {
    let registry = CliToolRegistry::with_builtin_adapters();
    for cli in ALL.iter().filter(|cli| cli.always_auto_approves) {
        let caps = registry.get(cli.id).unwrap().capabilities();
        assert!(!caps.supports_yolo, "{}", cli.id);
    }
}

/// 前端要用的那部分，加上能力声明里的供应商类型。
fn web_descriptors() -> Value {
    let registry = CliToolRegistry::with_builtin_adapters();
    let entries: Map<String, Value> = ALL
        .iter()
        .map(|cli| {
            let caps = registry.get(cli.id).unwrap().capabilities();
            let value = json!({
                "productName": cli.product_name,
                "shortName": cli.short_name,
                "executable": cli.executable,
                "alwaysAutoApproves": cli.always_auto_approves,
                "compatibleProviderTypes": caps.compatible_provider_types,
                "loginDirEnvVar": cli.home.map(|home| home.dir_env_var),
                "install": {
                    "homepage": cli.install.homepage,
                    "methods": cli.install.methods,
                    "missingHint": cli.install.missing_hint,
                },
            });
            (cli.id.to_string(), value)
        })
        .collect();
    Value::Object(entries)
}

/// 改了 descriptor 之后用 `UPDATE_CLI_DESCRIPTORS=1 cargo test -p cc-cli-adapters --test cli_descriptors`
/// 重新生成。
#[test]
fn web_json_matches_descriptors() {
    let actual = web_descriptors();
    if std::env::var_os("UPDATE_CLI_DESCRIPTORS").is_some() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../web/lib/cliDescriptors.json"
        );
        let body = serde_json::to_string_pretty(&actual).unwrap();
        std::fs::write(path, format!("{body}\n")).unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(WEB_JSON).unwrap();
    assert_eq!(
        expected, actual,
        "web/lib/cliDescriptors.json is stale; regenerate with UPDATE_CLI_DESCRIPTORS=1"
    );
}
