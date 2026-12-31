//! Offline launch material for the two desktop-prepared ACP engines.
//! No provider lookup, account selection, npm execution, profile sync or writes.
//! An adapter can still report ACP_AUTH_REQUIRED. The daemon never authenticates.
use super::{AcpChatService, AcpChatSnapshot, AcpLaunchSpec, AppError, AppResult};
use crate::{
    events::NoopEmitter,
    models::{orchestrator_settings::BackgroundSettings, settings::AppSettings},
    services::{
        acp_engine::{ccpanes_mcp_servers, cli_executable_env, CLAUDE_ACP_PACKAGE},
        dsh_service::{resolve_dsh_command, DshCommand},
        DshService,
    },
    utils::AppPaths,
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

/// Opaque so a caller cannot substitute an arbitrary command, profile or env
/// for a successfully prepared engine.
pub struct PreparedEngine {
    adapter: Adapter,
    grant: Grant,
}

struct Adapter {
    id: &'static str,
    command: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

impl PreparedEngine {
    /// Blocking. Both discovery and launch check local readiness, independently.
    pub fn resolve(enabled: bool, id: &str, paths: &AppPaths, config_path: &Path) -> Option<Self> {
        if !enabled {
            return None;
        }
        let source = GrantSource {
            path: config_path.to_path_buf(),
            effective: BackgroundSettings::effective,
        };
        let settings = source.read(id)?;
        let adapter = match id {
            "claude" => {
                let entry = local_claude_entry()?;
                let node = cc_cli_adapters::resolve_executable("node").ok()?;
                if cfg!(windows) && !node.extension()?.to_str()?.eq_ignore_ascii_case("exe") {
                    return None;
                }
                Adapter::claude(&node, &entry).map(|mut adapter| {
                    adapter.env.extend(
                        settings
                            .cli_launchers
                            .command_for("claude")
                            .and_then(|command| cli_executable_env(id, command)),
                    );
                    adapter
                })
            }
            "dsh" => {
                let dsh = DshService::new(paths);
                let home = dsh.managed_home();
                let profile = installed_profile(home)?;
                let command =
                    resolve_dsh_command(settings.cli_launchers.command_for("dsh")).ok()?;
                Adapter::dsh(home, profile, command)
            }
            _ => None,
        }?;
        Some(Self {
            grant: Grant::new(source, adapter.id),
            adapter,
        })
    }
}

impl Adapter {
    fn claude(node: &Path, entry: &Path) -> Option<Self> {
        if !node.is_absolute() || !node.is_file() || !entry.is_absolute() || !entry.is_file() {
            return None;
        }
        Some(Self {
            id: "claude",
            command: node.to_str()?.to_owned(),
            args: vec![entry.to_str()?.to_owned()],
            env: Vec::new(),
        })
    }

    fn dsh(home: &Path, profile: &str, command: DshCommand) -> Option<Self> {
        // Only a recognized local Node + DSH entry, never an opaque launcher
        // shim that could install or select another runtime on first use.
        let [entry] = command.prefix_args.as_slice() else {
            return None;
        };
        if !command.program.is_absolute()
            || !command.program.is_file()
            || !Path::new(entry).is_absolute()
            || !Path::new(entry).is_file()
        {
            return None;
        }
        Some(Self {
            id: "dsh",
            command: command.program.to_str()?.to_owned(),
            args: vec![entry.clone(), "--profile".into(), profile.into()],
            env: vec![
                ("DSH_HOME".into(), home.to_str()?.to_owned()),
                ("PATH".into(), command.child_path()?.into_string().ok()?),
            ],
        })
    }

    fn into_spec(self, cwd: String, resume: Option<String>) -> AcpLaunchSpec {
        AcpLaunchSpec {
            engine_id: self.id.to_owned(),
            command: self.command,
            args: self.args,
            cwd,
            mcp_servers: Vec::new(),
            resume_acp_session_id: resume,
            fork_acp_session_id: None,
            auto_approve_kinds: Vec::new(),
            remote: None,
            env: self.env,
            env_remove: Vec::new(),
            launch_profile_id: None,
            transport_fallback: None,
        }
    }
}

impl PreparedEngine {
    pub async fn start(
        self,
        service: &AcpChatService,
        paths: &AppPaths,
        chat_id: String,
        cwd: String,
        resume: Option<String>,
    ) -> AppResult<AcpChatSnapshot> {
        if service.allow_auth
            || resume
                .as_deref()
                .is_some_and(|id| service.chat_launch_meta(id).launch_profile_id.is_some())
        {
            return Err(desktop_required());
        }
        let mut spec = self.adapter.into_spec(cwd, resume);
        spec.mcp_servers = ccpanes_mcp_servers(paths, &chat_id);
        service
            .start_resolved(Arc::new(NoopEmitter), chat_id, spec, Some(self.grant))
            .await
    }
}

// The daemon only creates a grant when both startup flags were enabled.
// A new disk setting cannot expand that ceiling. Do not mutate SettingsService
// or use its last good snapshot when a desktop has revoked access.
#[derive(Clone)]
struct GrantSource {
    path: PathBuf,
    effective: fn(BackgroundSettings) -> BackgroundSettings,
}

impl GrantSource {
    fn read(&self, engine: &str) -> Option<AppSettings> {
        let settings: AppSettings = toml::from_str(&fs::read_to_string(&self.path).ok()?).ok()?;
        let current = (self.effective)(settings.orchestrator.background);
        (current.acp
            && current.prepared_engines
            && !(engine == "claude" && settings.privacy.redact_gateway))
            .then_some(settings)
    }
}

pub(super) struct Grant {
    source: GrantSource,
    engine: &'static str,
    mode_changed: AtomicBool,
}

impl Grant {
    fn new(source: GrantSource, engine: &'static str) -> Self {
        Self {
            source,
            engine,
            mode_changed: AtomicBool::new(false),
        }
    }

    pub(super) async fn check(&self) -> AppResult<()> {
        let source = self.source.clone();
        let engine = self.engine;
        let enabled = tokio::task::spawn_blocking(move || source.read(engine).is_some())
            .await
            .unwrap_or(false);
        if !enabled || self.mode_changed.load(Ordering::Acquire) {
            return Err(desktop_required());
        }
        Ok(())
    }

    // The adapter can change its own mode even while the host refuses changes.
    // Do not interrupt the running turn. An unsafe update retires this session
    // for future prompts, even if the adapter later advertises a safe mode.
    pub(super) fn observe_update(&self, update: &Value) {
        if matches!(
            update["sessionUpdate"].as_str(),
            Some("current_mode_update" | "config_option_update")
        ) && check_initial_mode(update).is_err()
        {
            self.mode_changed.store(true, Ordering::Release);
        }
    }
}

pub(super) fn desktop_required() -> AppError {
    AppError::coded(
        "ACP_DESKTOP_REQUIRED",
        "This engine requires desktop preparation",
    )
}

// A generic config id can alias the legacy mode control. Keep both routes
// locked, and leave model selection and individual permission replies intact.
pub(super) async fn check_policy_change(session: &super::AcpChatSession) -> AppResult<()> {
    if !session.allow_auth
        && crate::services::acp_engine::desktop_required(&session.snapshot.read().await.engine_id)
    {
        return Err(desktop_required());
    }
    Ok(())
}

pub(super) fn check_initial_mode(response: &Value) -> AppResult<()> {
    let unsafe_mode = |mode: &Value| {
        matches!(
            mode.as_str(),
            Some("bypassPermissions" | "dontAsk" | "yolo" | "auto" | "acceptEdits")
        )
    };
    if unsafe_mode(&response["currentModeId"])
        || unsafe_mode(&response["modes"]["currentModeId"])
        || response["configOptions"].as_array().is_some_and(|options| {
            options.iter().any(|opt| {
                ["category", "configId", "id"].into_iter().any(|field| {
                    matches!(
                        opt[field].as_str(),
                        Some("mode" | "permission-mode" | "permissionMode" | "permission_mode")
                    )
                }) && unsafe_mode(&opt["currentValue"])
            })
        })
    {
        return Err(desktop_required());
    }
    Ok(())
}

// Inspect only package metadata and launch the pinned JS entry directly with
// Node. Neither npx nor a Windows npm shim is ever executed.
fn claude_entry(root: &Path) -> Option<PathBuf> {
    let (name, version) = CLAUDE_ACP_PACKAGE.rsplit_once('@')?;
    let package = root.join(name).canonicalize().ok()?;
    let manifest: Value =
        serde_json::from_slice(&fs::read(package.join("package.json")).ok()?).ok()?;
    if manifest["name"] != name || manifest["version"] != version {
        return None;
    }
    let bin = manifest["bin"]
        .as_str()
        .or_else(|| manifest["bin"]["claude-agent-acp"].as_str())?;
    let entry = package.join(bin).canonicalize().ok()?;
    (entry.starts_with(&package) && entry.is_file()).then_some(entry)
}

fn local_claude_entry() -> Option<PathBuf> {
    cached_claude_entry().or_else(installed_claude_entry)
}

fn installed_claude_entry() -> Option<PathBuf> {
    let shim = cc_cli_adapters::resolve_executable("claude-agent-acp").ok()?;
    let dir = shim.parent()?;
    claude_entry(&dir.join("node_modules"))
        .or_else(|| claude_entry(&dir.parent()?.join("lib/node_modules")))
        .or_else(|| claude_entry(dir.parent()?))
}

fn cached_claude_entry() -> Option<PathBuf> {
    // A previous desktop launch normally leaves this exact dependency under
    // npm's _npx cache. No npm config or authentication files are opened.
    let cache = std::env::var_os("npm_config_cache")
        .or_else(|| std::env::var_os("NPM_CONFIG_CACHE"))
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                dirs::cache_dir().map(|dir| dir.join("npm-cache"))
            } else {
                dirs::home_dir().map(|dir| dir.join(".npm"))
            }
        })?;
    if !cache.is_absolute() {
        return None;
    }
    fs::read_dir(cache.join("_npx"))
        .ok()?
        .flatten()
        .find_map(|dir| claude_entry(&dir.path().join("node_modules")))
}

fn installed_profile(home: &Path) -> Option<&'static str> {
    if !home.is_absolute() {
        return None;
    }
    ["ccpanes-acp", "acp"].into_iter().find(|name| {
        let dir = home.join("profiles").join(name);
        let Some(manifest) = fs::read(dir.join("package.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            return false;
        };
        let Some(bundles) = manifest
            .pointer("/dsh/profile/bundles")
            .and_then(Value::as_array)
        else {
            return false;
        };
        ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-acp-app"]
            .iter()
            .all(|name| bundles.iter().any(|v| v.as_str() == Some(*name)))
            && bundles.iter().all(|bundle| {
                bundle.as_str().is_some_and(|name| {
                    !name.is_empty()
                        && Path::new(name)
                            .components()
                            .all(|c| matches!(c, std::path::Component::Normal(_)))
                        && dir
                            .join("node_modules")
                            .join(name)
                            .join("package.json")
                            .is_file()
                })
            })
    })
}

#[cfg(test)]
mod tests;
