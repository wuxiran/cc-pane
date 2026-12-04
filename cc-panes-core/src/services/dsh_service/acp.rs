//! dsh 作为 Agent Chat 的 ACP 引擎（`dsh --profile acp`）
//!
//! 与 web 窗格共用注入约定（`--patch` overlay、Provider → env、托管 skill 目录），
//! 差别只在三处：
//!
//! - **`$DSH_HOME` 另起一棵树**（`<data>/dsh-acp/<workspaceKey>/`）：Agent Chat
//!   每个对话一个进程。acp profile 的会话是「每会话一个目录 + `session.lock`」，
//!   多进程共享一个 home 没问题；但 web profile 的 `storage-json` 是单写者模型，
//!   与它共用 home 就回到了「静默丢数据」那条坑（见 `models::dsh`）。仍按工作空间
//!   分 home：同工作空间的对话共享会话目录，`session/resume` 才找得到旧会话。
//! - **MCP 不走 patch**：ACP 的 `session/new` 自带 `mcpServers`（dsh 只广告
//!   `mcpCapabilities.http`），由 Agent Chat 服务统一下发 ccpanes MCP 与共享 MCP。
//! - **不装 hooks 桥**：Agent Chat 自己就有工具卡片 + 权限审批这一层，hooks 桥
//!   还要往 profile 里 `pnpm add` 两个包，得不偿失。

use super::{workspace_key, DshService};
use crate::models::dsh::DshLaunchSpec;
use std::path::PathBuf;

/// 一次 ACP 启动的完整描述（Agent Chat 服务直接拿去 spawn）。
#[derive(Debug, Clone)]
pub struct DshAcpLaunch {
    pub program: String,
    pub args: Vec<String>,
    /// 子进程环境：`DSH_HOME`、Provider 凭据、前置了合格 Node 的 `PATH`。
    pub env: Vec<(String, String)>,
    pub dsh_home: PathBuf,
    pub node_version: Option<String>,
    pub dsh_version: Option<String>,
}

impl DshService {
    /// 该工作空间 Agent Chat 专用的 `$DSH_HOME`。
    fn acp_home_for(&self, workspace_key: &str) -> PathBuf {
        self.acp_root.join(workspace_key)
    }

    /// 组装 `dsh --profile acp` 的启动描述并把 patch 写进它的 `$DSH_HOME`。
    pub fn prepare_acp(&self, spec: &DshLaunchSpec) -> Result<DshAcpLaunch, String> {
        let command = self.resolve_command(spec.executable_override.as_deref())?;
        let home = self.acp_home_for(&workspace_key(spec.workspace_path.as_deref()));

        let mut materials = spec.clone();
        materials.mcp_url = None;
        materials.hooks_config_path = None;
        let patch_path = Self::write_launch_materials(&home, &materials)?;

        let mut args = command.prefix_args.clone();
        // 启动器 flag 必须排在 app 参数之前（同 web 的 `--patch` 规矩）。
        args.extend(["--profile".to_string(), "acp".to_string()]);
        if let Some(patch) = &patch_path {
            args.push("--patch".to_string());
            args.push(patch.to_string_lossy().into_owned());
        }

        let mut env = vec![("DSH_HOME".to_string(), home.to_string_lossy().into_owned())];
        env.extend(spec.env.iter().cloned());
        if let Some(path) = command.child_path() {
            env.push(("PATH".to_string(), path.to_string_lossy().into_owned()));
        }

        Ok(DshAcpLaunch {
            program: command.program.to_string_lossy().into_owned(),
            args,
            env,
            dsh_home: home,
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
    fn acp_launch_runs_bin_js_on_the_chosen_node_with_an_isolated_home() {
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

        // 与 web 实例不同的根，且仍按工作空间分。
        assert!(launch.dsh_home.starts_with(temp.path().join("dsh-acp")));
        assert!(launch
            .dsh_home
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("demo-"));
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
        assert!(launch.dsh_home.ends_with("default"));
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
