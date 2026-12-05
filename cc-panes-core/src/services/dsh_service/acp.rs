//! dsh 作为 Agent Chat 的 ACP 引擎（`dsh --profile <acp 派生 profile>`）
//!
//! 与 web 窗格共用托管 home 与注入约定（`--patch` overlay、Provider → env、
//! 托管 skill 目录），差别在三处：
//!
//! - **profile**：用户（与 CC-Panes 的 dsh 标签）装插件的地方是 `web` profile，
//!   而 `--profile acp` 只加载 acp profile 自己的 bundle。为了让插件在 Agent Chat
//!   里同样可用，托管 home 里派生一个 CC-Panes 自有的 `ccpanes-acp` profile：
//!   bundle = `dsh-base` + `dsh-acp-app` + `web`/`acp` 两个 profile 里的第三方
//!   bundle（由依赖背书的那些），用户 patch 层取 acp profile 的。它只在
//!   托管 home 里、`sync` 不碰它（`ccpanes-*`），没有第三方插件时直接用 `acp`。
//! - **并发**：一个对话一个进程，同一个 home 上可以有多个 ACP 进程外加一个 web
//!   进程。实测 ACP 进程不写 `storages/workspace.json`（web 的单写者状态），只写
//!   每会话一个文件的投影缓存；会话日志本身由每会话的 `session.lock`（flock 写租约）
//!   保证同一会话只有一个写者。见 docs/91 §12.4。
//! - **MCP 不走 patch**：ACP 的 `session/new` 自带 `mcpServers`（dsh 只广告
//!   `mcpCapabilities.http`），由 Agent Chat 服务统一下发 ccpanes MCP 与共享 MCP。
//!   hooks 桥也不装——Agent Chat 自己就有工具卡片 + 权限审批这一层。

use super::sync::{apply_manifest, bundles_of, normalize_manifest, ManifestUpdate};
use super::{run_profile_install, workspace_key, DshCommand, DshService};
use crate::models::dsh::DshLaunchSpec;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use tracing::{info, warn};

/// CC-Panes 派生的 ACP profile 名。`ccpanes-` 前缀的 profile 不参与同步。
pub(crate) const DERIVED_ACP_PROFILE: &str = "ccpanes-acp";

/// 派生 profile 的固定 bundle 前缀（与 dsh 自带 `acp` 模板一致）。
const ACP_BASE_BUNDLES: &[&str] = &["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-acp-app"];

/// 派生 profile 缺 `pnpm-workspace.yaml` 时用的内容（与 dsh 初始化 profile 时写的一致）。
const DEFAULT_PNPM_WORKSPACE: &str =
    "packages:\n  - .\n\nnodeLinker: hoisted\nautoInstallPeers: false\n";

/// 一次 ACP 启动的完整描述（Agent Chat 服务直接拿去 spawn）。
#[derive(Debug, Clone)]
pub struct DshAcpLaunch {
    pub program: String,
    pub args: Vec<String>,
    /// 子进程环境：`DSH_HOME`、Provider 凭据、前置了合格 Node 的 `PATH`。
    pub env: Vec<(String, String)>,
    pub dsh_home: PathBuf,
    /// 实际启动的 profile（`ccpanes-acp` 或 `acp`）。
    pub profile: String,
    pub node_version: Option<String>,
    pub dsh_version: Option<String>,
}

/// 由 web / acp 两个 profile 的清单算出派生 profile 应有的清单；没有第三方
/// bundle 时返回 None（直接用 `acp`）。
pub(crate) fn derived_acp_manifest(home: &Path) -> Option<Value> {
    let mut deps = Map::new();
    let mut extra: Vec<String> = Vec::new();
    for profile in ["web", "acp"] {
        let dir = home.join("profiles").join(profile);
        let Some(raw) = std::fs::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        else {
            continue;
        };
        let normalized = normalize_manifest(&raw, &dir);
        let own: Map<String, Value> = normalized
            .get("dependencies")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for bundle in bundles_of(&normalized) {
            if own.contains_key(&bundle) && !extra.contains(&bundle) {
                extra.push(bundle);
            }
        }
        for (name, spec) in own {
            deps.entry(name).or_insert(spec);
        }
    }
    if extra.is_empty() {
        return None;
    }
    let bundles: Vec<String> = ACP_BASE_BUNDLES
        .iter()
        .map(|b| b.to_string())
        .chain(extra)
        .collect();
    Some(json!({
        "name": format!("dsh-profile-{DERIVED_ACP_PROFILE}"),
        "private": true,
        "dependencies": deps,
        "dsh": { "profile": { "bundles": bundles } },
    }))
}

impl DshService {
    /// 让派生 profile 与 web/acp 的插件集合一致，返回这次要启动的 profile 名。
    ///
    /// 清单没变且已装好时只是两次读文件；变了才跑一次 `pnpm install`。
    fn ensure_acp_profile(&self, command: &DshCommand) -> Result<String, String> {
        let home = self.managed_home();
        let Some(desired) = derived_acp_manifest(home) else {
            return Ok("acp".to_string());
        };
        let dir = home.join("profiles").join(DERIVED_ACP_PROFILE);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

        // 用户 patch 层：acp profile 自己的（用户给 `dsh acp` 配的模型等）。
        let patch = std::fs::read(home.join("profiles/acp/cordis.patch.yml"))
            .unwrap_or_else(|_| b"[]\n".to_vec());
        if std::fs::read(dir.join("cordis.patch.yml")).ok().as_deref() != Some(patch.as_slice()) {
            super::sync::write_atomic(&dir.join("cordis.patch.yml"), &patch)?;
        }
        if !dir.join("pnpm-workspace.yaml").exists() {
            let workspace = std::fs::read(home.join("profiles/web/pnpm-workspace.yaml"))
                .unwrap_or_else(|_| DEFAULT_PNPM_WORKSPACE.as_bytes().to_vec());
            super::sync::write_atomic(&dir.join("pnpm-workspace.yaml"), &workspace)?;
        }

        let current = std::fs::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        if current.as_ref() == Some(&desired) && dir.join("node_modules").is_dir() {
            return Ok(DERIVED_ACP_PROFILE.to_string());
        }
        info!(bundles = ?bundles_of(&desired), "refreshing the derived dsh ACP profile");
        let update = ManifestUpdate {
            home: home.to_path_buf(),
            profile: DERIVED_ACP_PROFILE.to_string(),
            manifest: desired,
            baseline_key: String::new(),
            baseline_hash: String::new(),
        };
        apply_manifest(&update, &|home, profile| {
            run_profile_install(command, home, profile)
        })?;
        Ok(DERIVED_ACP_PROFILE.to_string())
    }

    /// 组装 ACP 的启动描述并把 patch 写进 overlay 目录。
    ///
    /// 先同步一轮（用户刚在自己 dsh 里装的插件、填的 key 这次就生效），再对齐派生
    /// profile。两步都允许失败：最坏退回 `--profile acp`，Agent Chat 照样能开。
    pub fn prepare_acp(&self, spec: &DshLaunchSpec) -> Result<DshAcpLaunch, String> {
        let command = self.resolve_command(spec.executable_override.as_deref())?;
        self.touch_activity();
        self.sync_now();
        let home = self.managed_home().to_path_buf();
        std::fs::create_dir_all(&home)
            .map_err(|e| format!("failed to create dsh home {}: {e}", home.display()))?;
        let profile = self.ensure_acp_profile(&command).unwrap_or_else(|error| {
            warn!(%error, "derived dsh ACP profile unavailable; falling back to the acp profile");
            "acp".to_string()
        });

        let mut materials = spec.clone();
        materials.mcp_url = None;
        materials.hooks_config_path = None;
        let layers = self.user_patch_layers(&profile);
        self.yield_to_user_config(&mut materials, &layers);
        let patch_name = format!(
            "acp-{}.patch.json",
            workspace_key(spec.workspace_path.as_deref())
        );
        let patch_path = Self::write_launch_materials(&self.overlay_dir, &patch_name, &materials)?;

        let mut args = command.prefix_args.clone();
        // 启动器 flag 必须排在 app 参数之前（同 web 的 `--patch` 规矩）。
        args.extend(["--profile".to_string(), profile.clone()]);
        if let Some(patch) = &patch_path {
            args.push("--patch".to_string());
            args.push(patch.to_string_lossy().into_owned());
        }

        let mut env = vec![("DSH_HOME".to_string(), home.to_string_lossy().into_owned())];
        env.extend(materials.env.iter().cloned());
        if let Some(path) = command.child_path() {
            env.push(("PATH".to_string(), path.to_string_lossy().into_owned()));
        }

        Ok(DshAcpLaunch {
            program: command.program.to_string_lossy().into_owned(),
            args,
            env,
            dsh_home: home,
            profile,
            node_version: command.node_version.clone(),
            dsh_version: command.dsh_version.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::DshCommand;
    use super::*;
    use crate::utils::AppPaths;
    use std::sync::Mutex;

    fn service_with(command: DshCommand) -> (tempfile::TempDir, DshService) {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
        let mut service = DshService::new(&paths);
        service.command = Mutex::new(Some((None, command)));
        (temp, service)
    }

    fn fake_command() -> DshCommand {
        DshCommand {
            program: PathBuf::from("/opt/node26/bin/node"),
            prefix_args: vec!["/opt/node26/lib/node_modules/@deepseek-ai/dsh/lib/bin.js".into()],
            node_bin_dir: Some(PathBuf::from("/opt/node26/bin")),
            node_version: Some("v26.13.1".into()),
            dsh_version: Some("0.2.2-rc.5".into()),
        }
    }

    #[test]
    fn acp_launch_runs_bin_js_on_the_chosen_node_in_the_shared_home() {
        let (temp, service) = service_with(fake_command());
        let spec = DshLaunchSpec {
            workspace_path: Some("/ws/demo".into()),
            skill_dirs: vec!["/managed/skills".into()],
            mcp_url: Some("http://127.0.0.1:1/mcp".into()),
            env: vec![("DEEPSEEK_API_KEY".into(), "sk-x".into())],
            ..Default::default()
        };
        let launch = service.prepare_acp(&spec).unwrap();

        assert_eq!(launch.program, "/opt/node26/bin/node");
        assert!(launch.args[0].ends_with("lib/bin.js"));
        assert_eq!(&launch.args[1..3], ["--profile", "acp"]);
        assert_eq!(launch.args[3], "--patch");

        // 与 web 窗格同一个托管 home；patch 在 overlay 目录、按工作空间分文件。
        assert_eq!(launch.dsh_home, temp.path().join("dsh-home"));
        assert_eq!(launch.profile, "acp", "没有第三方插件时直接用 acp profile");
        assert!(launch.args[4].contains("dsh-overlay"));
        assert!(launch.args[4].contains("acp-demo-"));
        let env: std::collections::HashMap<_, _> = launch.env.iter().cloned().collect();
        assert_eq!(
            env["DSH_HOME"],
            launch.dsh_home.to_string_lossy().into_owned()
        );
        assert_eq!(env["DEEPSEEK_API_KEY"], "sk-x");
        assert!(env["PATH"].starts_with("/opt/node26/bin"));

        // MCP 走 ACP 的 mcpServers，不进 patch；skills 进 patch。
        let patch = std::fs::read_to_string(&launch.args[4]).unwrap();
        assert!(!patch.contains("dsh-mcp-client"), "{patch}");
        assert!(patch.contains("/managed/skills"), "{patch}");
    }

    #[test]
    fn acp_launch_without_materials_has_no_patch_flag() {
        let (_temp, service) = service_with(fake_command());
        let launch = service.prepare_acp(&DshLaunchSpec::default()).unwrap();
        assert_eq!(launch.args.len(), 3);
        assert!(launch.dsh_home.ends_with("dsh-home"));
    }

    #[test]
    fn derived_profile_carries_third_party_bundles_from_web_and_acp() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let write = |profile: &str, manifest: Value| {
            let dir = home.join("profiles").join(profile);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("package.json"), manifest.to_string()).unwrap();
        };
        write(
            "web",
            json!({
                "dependencies": {"web-plugin": "link:/p/web", "@deepseek-ai/dsh-hooks-claude-code": "0.2.2-rc.5", "a-lib": "^1"},
                "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app",
                    "@deepseek-ai/dsh-experimental-session-search", "web-plugin"]}}
            }),
        );
        assert!(derived_acp_manifest(&home.join("nowhere")).is_none());
        write(
            "acp",
            json!({
                "dependencies": {"acp-plugin": "^2"},
                "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-acp-app", "acp-plugin"]}}
            }),
        );
        let manifest = derived_acp_manifest(home).unwrap();
        assert_eq!(
            bundles_of(&manifest),
            [
                "@deepseek-ai/dsh-base",
                "@deepseek-ai/dsh-acp-app",
                "web-plugin",
                "acp-plugin"
            ],
            "只带依赖背书的第三方 bundle；web 专属的官方 bundle 不进 ACP"
        );
        let deps = manifest["dependencies"].as_object().unwrap();
        assert!(deps.contains_key("a-lib"));
        assert!(!deps.contains_key("@deepseek-ai/dsh-hooks-claude-code"));
    }

    /// 本机联调：把真实解析出的启动描述写成 JSON，交给外部 ACP 探针去跑。
    /// `DSH_LIVE_DATA=<dir> DSH_LIVE_OUT=<file> cargo test -p cc-panes-core live_acp_launch -- --ignored`
    #[test]
    #[ignore = "needs a real dsh install"]
    fn live_acp_launch() {
        use crate::models::provider::{Provider, ProviderModel, ProviderType};
        let data = std::env::var("DSH_LIVE_DATA").expect("DSH_LIVE_DATA");
        let out = std::env::var("DSH_LIVE_OUT").expect("DSH_LIVE_OUT");
        let paths = AppPaths::new(Some(data.clone()));
        let service = DshService::new(&paths);
        let skills = PathBuf::from(&data).join("skills");
        std::fs::create_dir_all(skills.join("ccpanes-probe")).unwrap();
        std::fs::write(
            skills.join("ccpanes-probe").join("SKILL.md"),
            "---\nname: ccpanes-probe\ndescription: probe skill injected by CC-Panes\n---\nSay probe.\n",
        )
        .unwrap();
        let mut spec = DshLaunchSpec {
            workspace_path: Some("/ws/live-probe".into()),
            skill_dirs: vec![skills.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let fake = Provider {
            id: "probe-gw".into(),
            name: "Probe Gateway".into(),
            provider_type: ProviderType::OpenAI,
            api_key: Some("sk-not-a-real-key".into()),
            base_url: Some("http://127.0.0.1:9/v1".into()),
            models: vec![ProviderModel {
                id: "probe-model".into(),
                ..Default::default()
            }],
            ..Provider::default()
        };
        DshService::apply_providers(&mut spec, &[fake]);
        let launch = service.prepare_acp(&spec).unwrap();
        let json = serde_json::json!({
            "profile": launch.profile,
            "program": launch.program,
            "args": launch.args,
            "env": launch.env.iter().cloned().collect::<std::collections::HashMap<_, _>>(),
            "dshHome": launch.dsh_home,
            "node": launch.node_version,
            "dsh": launch.dsh_version,
        });
        std::fs::write(out, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    }
}
