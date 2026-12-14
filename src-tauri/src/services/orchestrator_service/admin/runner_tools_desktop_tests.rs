//! `admin/runner_tools.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
use cc_panes_orchestrator::service::runner_tools::*;

#[cfg(test)]
mod tests {
    use super::super::test_support::local_runtime;
    use super::*;

    #[derive(Clone, Default)]
    struct FakeTerminal {
        state: Arc<Mutex<FakeTerminalState>>,
    }

    #[derive(Default)]
    struct FakeTerminalState {
        statuses: Vec<SessionStatusInfo>,
        created_sessions: Vec<String>,
        submitted: Vec<(String, String)>,
        killed: Vec<String>,
        next_pid: Option<u32>,
        pid_after_polls: usize,
        get_status_calls: usize,
    }

    impl FakeTerminal {
        fn with_next_pid(pid: Option<u32>) -> Self {
            let fake = Self::default();
            fake.state.lock().unwrap().next_pid = pid;
            fake
        }

        fn with_pid_after_polls(pid: u32, polls: usize) -> Self {
            let fake = Self::with_next_pid(Some(pid));
            fake.state.lock().unwrap().pid_after_polls = polls;
            fake
        }

        fn add_status(&self, session_id: &str, pid: Option<u32>, status: SessionStatus) {
            self.state.lock().unwrap().statuses.push(SessionStatusInfo {
                session_id: session_id.to_string(),
                status,
                last_output_at: 0,
                pid,
                exit_code: None,
                current_tool_name: None,
                current_tool_use_id: None,
                current_tool_summary: None,
                updated_at: 0,
                osc_progress: None,
                resource_policy: None,
                job_memory_warning: None,
                runtime_kind: None,
                wsl_distro: None,
                heavy_queue: None,
            });
        }

        fn created_count(&self) -> usize {
            self.state.lock().unwrap().created_sessions.len()
        }

        fn submitted_count(&self) -> usize {
            self.state.lock().unwrap().submitted.len()
        }

        fn killed_count(&self) -> usize {
            self.state.lock().unwrap().killed.len()
        }
    }

    impl RunnerTerminal for FakeTerminal {
        fn create_shell_session(
            &self,
            _profile: &RunnerProfile,
            _runtime: &ResolvedLaunchRuntime,
        ) -> std::result::Result<String, String> {
            let mut state = self.state.lock().unwrap();
            let session_id = format!("session-{}", state.created_sessions.len() + 1);
            let pid = if state.pid_after_polls == 0 {
                state.next_pid
            } else {
                None
            };
            state.created_sessions.push(session_id.clone());
            state.statuses.push(SessionStatusInfo {
                session_id: session_id.clone(),
                status: SessionStatus::Initializing,
                last_output_at: 0,
                pid,
                exit_code: None,
                current_tool_name: None,
                current_tool_use_id: None,
                current_tool_summary: None,
                updated_at: 0,
                osc_progress: None,
                resource_policy: None,
                job_memory_warning: None,
                runtime_kind: None,
                wsl_distro: None,
                heavy_queue: None,
            });
            Ok(session_id)
        }

        fn submit_text_to_session<'a>(
            &'a self,
            session_id: &'a str,
            text: &'a str,
        ) -> Pin<Box<dyn Future<Output = std::result::Result<(), String>> + Send + 'a>> {
            Box::pin(async move {
                self.state
                    .lock()
                    .unwrap()
                    .submitted
                    .push((session_id.to_string(), text.to_string()));
                Ok(())
            })
        }

        fn get_all_status(&self) -> std::result::Result<Vec<SessionStatusInfo>, String> {
            let mut state = self.state.lock().unwrap();
            state.get_status_calls += 1;
            if state.pid_after_polls > 0 && state.get_status_calls >= state.pid_after_polls {
                let next_pid = state.next_pid;
                for status in &mut state.statuses {
                    if status.pid.is_none() {
                        status.pid = next_pid;
                    }
                }
            }
            Ok(state.statuses.clone())
        }

        fn kill_session(&self, session_id: &str) -> std::result::Result<(), String> {
            self.state
                .lock()
                .unwrap()
                .killed
                .push(session_id.to_string());
            Ok(())
        }
    }

    fn make_runner_service() -> cc_panes_core::services::RunnerService {
        let db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
        let repo = Arc::new(cc_panes_core::repository::RunnerRepository::new(db));
        let monitor = Arc::new(cc_panes_core::services::ProcessMonitorService::new());
        cc_panes_core::services::RunnerService::new(repo, monitor)
    }

    fn runner_draft(
        profile_id: Option<String>,
        name: &str,
        expected_ports: Vec<u16>,
    ) -> cc_panes_core::models::RunnerProfileDraft {
        cc_panes_core::models::RunnerProfileDraft {
            id: profile_id,
            project_path: "/tmp/cc-panes-runner-project".to_string(),
            workspace_name: Some("runner-ws".to_string()),
            name: name.to_string(),
            command: "sleep 5".to_string(),
            cwd: "/tmp/cc-panes-runner-project".to_string(),
            runtime_kind: "local".to_string(),
            wsl_distro: None,
            ssh_machine_id: None,
            env: HashMap::new(),
            expected_ports,
            tool_hint: Some("sh".to_string()),
        }
    }

    #[tokio::test]
    async fn start_runner_returns_reused_when_alive_instance_exists() {
        let service = make_runner_service();
        let profile = service
            .upsert_profile(runner_draft(None, "dev", vec![]))
            .expect("profile");
        let instance = service
            .register_instance(
                Some(&profile.id),
                &profile.project_path,
                profile.workspace_name.as_deref(),
                Some("session-live"),
                4242,
                "local",
                &profile.command,
                &profile.cwd,
            )
            .expect("instance");
        let terminal = FakeTerminal::default();
        terminal.add_status("session-live", Some(4242), SessionStatus::Active);
        let locks = StartLocks::default();

        let result = start_runner_coordinator_with_terminal(
            profile,
            &service,
            &terminal,
            &local_runtime(),
            &locks,
        )
        .await
        .expect("start runner");

        assert_eq!(result.status, RunnerStartStatus::Reused);
        assert_eq!(result.instance_id.as_deref(), Some(instance.id.as_str()));
        assert_eq!(result.session_id.as_deref(), Some("session-live"));
        assert_eq!(terminal.created_count(), 0);
    }

    #[tokio::test]
    async fn start_runner_returns_blocked_when_port_conflict() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let service = make_runner_service();
        let profile = service
            .upsert_profile(runner_draft(None, "dev", vec![port]))
            .expect("profile");
        let terminal = FakeTerminal::with_next_pid(Some(5151));
        let locks = StartLocks::default();

        let result = start_runner_coordinator_with_terminal(
            profile,
            &service,
            &terminal,
            &local_runtime(),
            &locks,
        )
        .await
        .expect("start runner");

        assert_eq!(result.status, RunnerStartStatus::Blocked);
        let plan = result.launch_plan.expect("launch plan");
        assert!(plan.conflicts.iter().any(|conflict| conflict.port == port));
        assert_eq!(terminal.created_count(), 0);
        drop(listener);
    }

    #[tokio::test]
    async fn start_runner_launches_when_clean() {
        let service = make_runner_service();
        let profile = service
            .upsert_profile(runner_draft(None, "dev", vec![]))
            .expect("profile");
        let terminal = FakeTerminal::with_next_pid(Some(7777));
        let locks = StartLocks::default();

        let result = start_runner_coordinator_with_terminal(
            profile.clone(),
            &service,
            &terminal,
            &local_runtime(),
            &locks,
        )
        .await
        .expect("start runner");

        assert_eq!(result.status, RunnerStartStatus::Launched);
        assert_eq!(result.session_id.as_deref(), Some("session-1"));
        assert_eq!(terminal.created_count(), 1);
        assert_eq!(terminal.submitted_count(), 1);
        let active = service.list_active_by_profile(&profile.id).expect("active");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].root_pid, 7777);
        assert_eq!(active[0].session_id.as_deref(), Some("session-1"));
    }

    #[tokio::test]
    async fn start_runner_concurrent_same_profile_serializes() {
        let service = make_runner_service();
        let profile = service
            .upsert_profile(runner_draft(None, "dev", vec![]))
            .expect("profile");
        let terminal = FakeTerminal::with_pid_after_polls(8888, 1);
        let locks = StartLocks::default();
        let runtime = local_runtime();

        let (first, second) = tokio::join!(
            start_runner_coordinator_with_terminal(
                profile.clone(),
                &service,
                &terminal,
                &runtime,
                &locks,
            ),
            start_runner_coordinator_with_terminal(
                profile.clone(),
                &service,
                &terminal,
                &runtime,
                &locks,
            )
        );

        let mut statuses = vec![first.unwrap().status, second.unwrap().status];
        statuses.sort_by_key(|status| match status {
            RunnerStartStatus::Launched => 0,
            RunnerStartStatus::Reused => 1,
            RunnerStartStatus::Blocked => 2,
        });
        assert_eq!(
            statuses,
            vec![RunnerStartStatus::Launched, RunnerStartStatus::Reused]
        );
        assert_eq!(terminal.created_count(), 1);
        assert_eq!(
            service.list_active_by_profile(&profile.id).unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn start_runner_dead_instance_cleared_and_relaunches() {
        let service = make_runner_service();
        let profile = service
            .upsert_profile(runner_draft(None, "dev", vec![]))
            .expect("profile");
        let stale = service
            .register_instance(
                Some(&profile.id),
                &profile.project_path,
                profile.workspace_name.as_deref(),
                Some("session-stale"),
                1000,
                "local",
                &profile.command,
                &profile.cwd,
            )
            .expect("stale");
        let terminal = FakeTerminal::with_next_pid(Some(2000));
        let locks = StartLocks::default();

        let result = start_runner_coordinator_with_terminal(
            profile.clone(),
            &service,
            &terminal,
            &local_runtime(),
            &locks,
        )
        .await
        .expect("start runner");

        assert_eq!(result.status, RunnerStartStatus::Launched);
        let stale_after = service
            .list_active_instances(None)
            .unwrap()
            .into_iter()
            .any(|instance| instance.id == stale.id);
        assert!(!stale_after);
        assert_eq!(terminal.created_count(), 1);
    }

    #[tokio::test]
    async fn start_runner_pid_resolve_failure_rolls_back() {
        let service = make_runner_service();
        let profile = service
            .upsert_profile(runner_draft(None, "dev", vec![]))
            .expect("profile");
        let terminal = FakeTerminal::with_next_pid(None);
        let locks = StartLocks::default();

        let error = start_runner_coordinator_with_terminal(
            profile.clone(),
            &service,
            &terminal,
            &local_runtime(),
            &locks,
        )
        .await
        .expect_err("pid resolve should fail");

        assert!(error.contains("Failed to resolve root pid"));
        assert_eq!(terminal.killed_count(), 1);
        assert!(service
            .list_active_by_profile(&profile.id)
            .unwrap()
            .is_empty());
    }
}
