//! docs/124 descriptor 组的迁移守护：对外函数按 CLI 给出的值，与迁移前的快照逐项一致。
//!
//! `cli_descriptor_golden.json` 由迁移前的代码（`dev/v0.13.10` 68a99163）用本文件的 `dump()` 生成。
//! 有意改动某个值时，直接改快照里对应那一项，并在 PR 里写明依据。
//!
//! 迁移时的有意修正（快照里已是新值）：
//! - `wslInstallHints.grok`：`@vibe-kit/grok-cli` → `@xai-official/grok`（前者是第三方项目）。

use std::path::Path;

use serde_json::{json, Map, Value};

use super::login_account::layout_for;
use super::provider_resolver::managed_provider_conflict_env_keys;
use super::provider_service::telemetry_opt_out_vars;
use crate::models::provider::{
    login_dir_env_var, login_isolation_env, EndpointKind, Provider, ProviderAccount, ProviderType,
};
use crate::models::CliTool;
use crate::utils::AppPaths;

const GOLDEN: &str = include_str!("cli_descriptor_golden.json");

const PROVIDER_TYPES: [&str; 12] = [
    "anthropic",
    "bedrock",
    "vertex",
    "proxy",
    "config_profile",
    "open_ai",
    "gemini",
    "kimi",
    "cursor",
    "opencode",
    "grok",
    "local_gateway",
];

/// 四种接口都填了的供应商：地址里带接口名，便于看出取了哪一个。
fn provider(type_id: &str, wire_api: Option<&str>) -> Provider {
    let mut provider = Provider {
        id: "p".into(),
        provider_type: ProviderType::from_id(type_id).unwrap(),
        codex_wire_api: wire_api.map(str::to_string),
        ..Provider::default()
    };
    for kind in EndpointKind::ALL {
        provider
            .endpoints
            .set(kind, Some(format!("https://{kind:?}")));
    }
    provider
}

fn layout(cli: &str) -> Value {
    let Some(layout) = layout_for(cli) else {
        return Value::Null;
    };
    let dir = Path::new("acc");
    let show = |path: std::path::PathBuf| path.to_string_lossy().replace('\\', "/");
    json!({
        "cliTool": layout.cli_tool,
        "dirEnvVar": layout.dir_env_var,
        "defaultRelHome": layout.default_rel_home,
        "shared": layout.shared,
        "isolated": layout.isolated,
        "executable": layout.executable,
        "dataDir": show(layout.data_dir(dir)),
        "transcriptDir": layout.transcript_dir(dir).map(show),
    })
}

/// 供应商类型（`+chat` = wire API 为 chat）→ 接口顺序与生成的环境变量。
fn provider_env(cli: &str) -> Value {
    let account = ProviderAccount::default();
    let mut out = Map::new();
    for type_id in PROVIDER_TYPES {
        for (suffix, wire_api) in [("", None), ("+chat", Some("chat"))] {
            let provider = provider(type_id, wire_api);
            let env: Vec<String> = provider
                .generated_env(cli, &account, Some("KEY"))
                .into_iter()
                .map(|(name, value, _)| format!("{name}={value}"))
                .collect();
            out.insert(
                format!("{type_id}{suffix}"),
                json!({ "endpoints": provider.endpoint_kinds_for_cli(cli), "env": env }),
            );
        }
    }
    Value::Object(out)
}

fn dump() -> Value {
    let mut clis = Map::new();
    let ids = CliTool::ALL
        .iter()
        .map(|cli| {
            (
                cli.as_id().to_string(),
                managed_provider_conflict_env_keys(*cli),
            )
        })
        .chain([("unknown".to_string(), &[][..])]);
    for (cli, conflict_vars) in ids {
        clis.insert(
            cli.clone(),
            json!({
                "conflictVars": conflict_vars,
                "loginDirEnvVar": login_dir_env_var(&cli),
                "isolationEnv": login_isolation_env(&cli),
                "layout": layout(&cli),
                "telemetryOptOut": telemetry_opt_out_vars(&cli),
                "update": super::cli_update_service::known_agent_for_tests(&cli),
                "providerEnv": provider_env(&cli),
            }),
        );
    }

    let wsl_hints: Map<String, Value> = [
        "claude",
        "codex",
        "gemini",
        "kimi",
        "opencode",
        "cursor-agent",
        "cursor",
        "grok",
        "pi",
        "omp",
        "jcode",
        "agy",
        "kiro-cli",
        "fx",
        "muse",
        "freehand",
    ]
    .into_iter()
    .map(|name| {
        let hint = super::terminal_service::native_cli_install_hint(name);
        (name.to_string(), Value::String(hint))
    })
    .collect();

    let data_dir = tempfile::tempdir().unwrap();
    let app_paths = AppPaths::new(Some(data_dir.path().to_string_lossy().into_owned()));
    let engines: Vec<Value> = super::acp_engine::resolved_engines(&app_paths)
        .into_iter()
        .map(|engine| {
            json!({
                "id": engine.id,
                "label": engine.label,
                "executable": engine.executable,
                "args": engine.args,
                "requirement": engine.requirement,
                "env": engine.env,
            })
        })
        .collect();

    json!({ "clis": clis, "wslInstallHints": wsl_hints, "acpEngines": engines })
}

#[test]
fn values_match_the_pre_migration_snapshot() {
    let actual = dump();
    if let Ok(path) = std::env::var("CLI_DESCRIPTOR_GOLDEN_OUT") {
        std::fs::write(path, serde_json::to_string_pretty(&actual).unwrap()).unwrap();
        return;
    }
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    for section in ["clis", "wslInstallHints"] {
        for (key, expected) in golden[section].as_object().unwrap() {
            assert_eq!(&actual[section][key], expected, "{section}.{key}");
        }
    }
    assert_eq!(actual, golden);
}
