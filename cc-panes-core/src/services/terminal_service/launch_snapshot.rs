//! Freeze identifiers and deterministic digests, never raw settings, headers,
//! extra MCP definitions, argv, prompt, provider credentials or account directories.
use super::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn digest(mut value: Value) -> String {
    value.sort_all_objects();
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn remote(specs: &std::collections::BTreeMap<String, cc_cli_adapters::RemoteMcpSpec>) -> Value {
    Value::Object(
        specs
            .iter()
            .map(|(name, spec)| (name.clone(), json!([spec.transport, spec.headers])))
            .collect(),
    )
}

// Include the resolved login directory and non-sensitive overrides in the
// fingerprint, never key material or the values of secret environment variables.
fn account_hash(account: &crate::models::provider::ProviderAccount) -> String {
    let env = account
        .env
        .iter()
        .map(|entry| {
            let value = if entry.sensitive {
                None
            } else {
                entry.value.as_deref()
            };
            json!([entry.name, entry.sensitive, value])
        })
        .collect::<Vec<_>>();
    digest(json!([
        account.id,
        account.kind,
        account.cli_tool,
        account.config_dir,
        env
    ]))
}

pub(super) fn capture(input: &LaunchInputs<'_>, command: &str) -> String {
    let profile = input.scope.resolved_profile.as_ref();
    let plan = input.provider_plan;
    let account = plan
        .provider
        .as_ref()
        .and_then(|p| p.resolve_account(plan.account_id.as_deref(), input.scope.cli_tool.as_id()));
    let mut allowed = input.allowed_mcp_server_ids.clone();
    allowed.sort();
    let mcp = json!({
        "skip":input.effective_skip_mcp, "skipBuiltin":input.effective_skip_ccpanes_mcp,
        "builtin":input.orchestrator_info_for_launch.is_some(),
        "policy":profile.map(|p|&p.mcp_policy), "allowed":allowed,
        "isolated":input.disable_unlisted_mcp_servers,
        "workspace":input.workspace_mcp_servers, "shared":input.effective_shared_mcp_urls,
        "stdio":input.shared_mcp_stdio, "remote":remote(input.shared_mcp_remote),
        "extra":input.extra_mcp.urls, "extraRemote":remote(&input.extra_mcp.remote),
        "selected":input.selected_mcp_config_toml,
    });
    json!({
        "version":1,"cliTool":input.scope.cli_tool.as_id(),"runtimeKind":input.scope.runtime_kind,
        "profileId":profile.map(|p|&p.id),"profileHash":profile.map(|p|digest(json!(p))),
        "providerId":plan.provider.as_ref().map(|p|&p.id),
        "accountId":plan.account_id,"accountHash":account.as_deref().map(account_hash),"modelId":plan.model_id,"yolo":input.effective_yolo_mode,
        "launcherHash":digest(json!(command)),"mcpHash":digest(mcp)
    })
    .to_string()
}

/// 桌面通常先写启动行，编排入口等 create_session 返回后才写，所以写不到时稍后重试。
pub(super) fn record(paths: &AppPaths, launch: &str, pty: &str, snapshot: String) {
    let Some(repo) = history_link::history(paths) else {
        return;
    };
    let launch = launch.to_owned();
    let session = pty.to_owned();
    history_link::after_history_insert(pty, move || {
        repo.record_snapshot(&launch, &session, &snapshot)
    });
}

#[cfg(test)]
#[path = "launch_snapshot_tests.rs"]
mod tests;
