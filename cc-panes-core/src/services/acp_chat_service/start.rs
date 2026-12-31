//! Validating a launch, spawning the adapter and registering its session.
use super::*;
use crate::services::process_guard::{self, ProcessGuard};
use crate::utils::no_window_tokio_command;
use std::process::Stdio;
use stdio::{read_stderr, read_stdout};
use tokio::process::{Child, ChildStderr, ChildStdout};

impl AcpChatService {
    /// Spawn the adapter, run the `initialize` + `session/new` handshake and
    /// return the ready snapshot. On any failure the child is torn down.
    pub async fn start(
        &self,
        app: Arc<dyn EventEmitter>,
        chat_id: String,
        spec: AcpLaunchSpec,
    ) -> AppResult<AcpChatSnapshot> {
        if !self.allow_auth && crate::services::acp_engine::desktop_required(&spec.engine_id) {
            return Err(AppError::coded(
                "ACP_DESKTOP_REQUIRED",
                "This engine requires the desktop launch environment",
            ));
        }
        self.start_resolved(app, chat_id, spec, None).await
    }

    // Only the normal guarded entry point and the sealed, local preparation
    // path below may start a process. Both retain the same daemon auth policy.
    pub(super) async fn start_resolved(
        &self,
        app: Arc<dyn EventEmitter>,
        chat_id: String,
        spec: AcpLaunchSpec,
        prepared: Option<prepared::Grant>,
    ) -> AppResult<AcpChatSnapshot> {
        // Every start (guarded or prepared) counts as hosted work through the
        // handshake, and is refused once an idle shutdown has begun.
        let _work = self.admit_work()?;
        let chat_id_trimmed = validate_launch(&chat_id, &spec)?;
        let _lifecycle = self.lock_chat_lifecycle(&chat_id).await;
        self.refuse_active_daemon_chat(chat_id_trimmed).await?;
        if spec.engine_id == native::ENGINE && spec.remote.is_some() {
            return Err(AppError::coded(
                "ACP_REMOTE_UNSUPPORTED",
                "The built-in engine runs on this computer only; pick another engine for a remote device",
            ));
        }
        if spec.engine_id == native::ENGINE {
            return self.start_native(app, chat_id_trimmed, spec).await;
        }
        self.stop_replaced_chat(chat_id_trimmed).await?;

        let owner = Ownership::acquire(&self.chats_dir, chat_id_trimmed, &spec)?;
        let mut command = self.adapter_command(&spec);

        // Resolution and the lifecycle lock may both have taken time.
        if let Some(grant) = &prepared {
            grant.check().await?;
        }
        let (adapter, stdout, stderr) = spawn_adapter(&mut command, &spec.engine_id).await?;

        let session =
            Arc::new(self.new_session(app, chat_id_trimmed, &spec, prepared, owner, adapter));
        self.sessions
            .write()
            .await
            .insert(chat_id_trimmed.to_string(), session.clone());

        tokio::spawn(read_stdout(session.clone(), stdout));
        tokio::spawn(read_stderr(session.clone(), stderr));
        session.emit_state().await;

        match self.handshake(&session, &spec).await {
            Ok(snapshot) => Ok(snapshot),
            Err(error) => Err(self.abandon_start(&session, &spec, error).await),
        }
    }

    async fn refuse_active_daemon_chat(&self, chat_id_trimmed: &str) -> AppResult<()> {
        if !self.allow_auth
            && self
                .snapshot(chat_id_trimmed)
                .await
                .is_some_and(|snapshot| {
                    !matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed)
                })
        {
            return Err(AppError::coded(
                "ACP_CHAT_OWNED",
                "This daemon chat is already active. Attach or stop it before restarting.",
            ));
        }
        Ok(())
    }

    async fn stop_replaced_chat(&self, chat_id_trimmed: &str) -> AppResult<()> {
        if self
            .native_sessions
            .read()
            .await
            .contains_key(chat_id_trimmed)
        {
            self.stop_locked(chat_id_trimmed).await?;
        }
        if self.sessions.read().await.contains_key(chat_id_trimmed) {
            // Replace semantics keep the tab as the single owner of one live
            // conversation: restarting a chat stops the previous process.
            self.stop_locked(chat_id_trimmed).await?;
        }
        Ok(())
    }

    fn adapter_command(&self, spec: &AcpLaunchSpec) -> tokio::process::Command {
        let mut command = no_window_tokio_command(&spec.command);
        // 远端会话的 cwd 在对方机器上；本机 ssh 进程放在家目录跑即可。
        let local_cwd = match &spec.remote {
            Some(_) => dirs::home_dir().unwrap_or_else(std::env::temp_dir),
            None => PathBuf::from(&spec.cwd),
        };
        command
            .args(&spec.args)
            .current_dir(&local_cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // A CC-Panes dev instance may itself run under a Claude session; these
        // block or reshape nested CLI startup.
        command.env_remove("CLAUDECODE");
        command.env_remove("CLAUDE_CODE_ENTRYPOINT");
        for key in &spec.env_remove {
            command.env_remove(key);
        }
        command.envs(spec.env.iter().map(|(key, value)| (key, value)));
        // 与 PTY 终端同一条控制通道：ctl 可解析就注入 CC_PANES_CTL，agent 即使
        // 不会 MCP 也能经 CLI 触达 cc-panes；与下面的 stdio MCP 降级共用逃生阀
        // CCPANES_SESSION_CTL_ENV（关掉则两者同时消失）。解析失败静默跳过——
        // 控制通道缺失绝不该阻断会话启动。
        let ctl_path = spec.remote.is_none().then(|| self.ctl_env_path()).flatten();
        if let Some(ctl) = &ctl_path {
            command.env(crate::services::SESSION_CTL_ENV_KEY, ctl);
        }
        process_guard::configure_command(command.as_std_mut());
        command
    }

    fn new_session(
        &self,
        app: Arc<dyn EventEmitter>,
        chat_id_trimmed: &str,
        spec: &AcpLaunchSpec,
        prepared: Option<prepared::Grant>,
        owner: Ownership,
        adapter: SpawnedAdapter,
    ) -> AcpChatSession {
        let SpawnedAdapter {
            child,
            guard,
            stdin,
        } = adapter;
        AcpChatSession {
            prepared,
            allow_auth: self.allow_auth,
            owner: parking_lot::Mutex::new(Some(owner)),
            chat_id: chat_id_trimmed.to_string(),
            app,
            snapshot: RwLock::new(starting_snapshot(chat_id_trimmed, spec)),
            stdin: Mutex::new(stdin),
            process: AcpProcess::new(child, guard),
            turn_control: Mutex::new(()),
            turn_cancelled: std::sync::atomic::AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
            next_request_id: AtomicU64::new(1),
            steering: std::sync::atomic::AtomicBool::new(false),
            rate_limit: std::sync::Mutex::default(),
            pending_permissions: PendingPermissions::default(),
            pending_elicitations: elicitation::PendingElicitations::default(),
            stderr_tail: Mutex::new(VecDeque::new()),
            auto_approve_kinds: std::sync::RwLock::new(spec.auto_approve_kinds.clone()),
            turn_auto_approve: std::sync::Mutex::new(None),
            tool_kinds: std::sync::Mutex::new(HashMap::new()),
            edits: std::sync::Mutex::new(edits::ObservedEdits::default()),
            chats_dir: self.chats_dir.clone(),
            turn_notifier: self.turn_notifier.clone(),
            terminals: Arc::new(crate::services::acp_client_ops::AcpTerminalManager::default()),
            cwd: PathBuf::from(&spec.cwd),
            remote: spec.remote.is_some(),
            journal: self.journal.clone(),
            checkpoints: self.checkpoints.clone(),
            active_run: std::sync::Mutex::new(None),
            client_writes: Arc::new(RwLock::new(())),
            event_tap: self.event_tap.clone(),
            instance_id: uuid::Uuid::new_v4().to_string(),
        }
    }

    /// Tear the failed session down and return the error its caller should see.
    async fn abandon_start(
        &self,
        session: &Arc<AcpChatSession>,
        spec: &AcpLaunchSpec,
        error: AppError,
    ) -> AppError {
        if !self.allow_auth && crate::services::acp_engine::desktop_required(&spec.engine_id) {
            // Never surface adapter stderr or an interactive sign-in link to
            // a mobile caller when local preparation proves insufficient.
            let failure =
                if is_auth_required(&error) || error.code() == Some("ACP_DESKTOP_REQUIRED") {
                    prepared::desktop_required()
                } else {
                    AppError::coded("ACP_HANDSHAKE_FAILED", "Local adapter handshake failed")
                };
            self.teardown(session, AcpChatPhase::Failed, Some(failure.to_string()))
                .await;
            return failure;
        }
        warn!(chat_id = %session.chat_id, engine = %spec.engine_id, error = %error, "ACP handshake failed");
        let stderr_tail = session.stderr_tail().await;
        let detail = if stderr_tail.trim().is_empty() {
            error.to_string()
        } else {
            format!("{error}\n{stderr_tail}")
        };
        self.teardown(session, AcpChatPhase::Failed, Some(detail.clone()))
            .await;
        AppError::coded("ACP_HANDSHAKE_FAILED", detail)
    }
}

/// A guarded adapter process whose stdout / stderr were handed to the readers.
struct SpawnedAdapter {
    child: Child,
    guard: Option<ProcessGuard>,
    stdin: ChildStdin,
}

fn validate_launch<'a>(chat_id: &'a str, spec: &AcpLaunchSpec) -> AppResult<&'a str> {
    let chat_id_trimmed = chat_id.trim();
    if chat_id_trimmed.is_empty() {
        return Err(AppError::coded(
            "ACP_CHAT_ID_REQUIRED",
            "ACP chat id cannot be empty",
        ));
    }
    // portable-pty style silent-HOME-fallback bug class: validate cwd
    // before spawning so the agent never runs in the wrong repository.
    let cwd = Path::new(&spec.cwd);
    if spec.remote.is_none() && !cwd.is_dir() {
        return Err(AppError::coded_with_params(
            "ACP_CWD_INVALID",
            format!(
                "ACP chat cwd does not exist or is not a directory: {}",
                spec.cwd
            ),
            HashMap::from([("cwd".to_string(), spec.cwd.clone())]),
        ));
    }
    Ok(chat_id_trimmed)
}

async fn spawn_adapter(
    command: &mut tokio::process::Command,
    engine_id: &str,
) -> AppResult<(SpawnedAdapter, ChildStdout, ChildStderr)> {
    let mut child = command.spawn().map_err(|error| {
        AppError::coded(
            "ACP_SPAWN_FAILED",
            format!("Unable to start ACP agent '{engine_id}': {error}"),
        )
    })?;
    let guard = match attach_guard(&child) {
        Ok(guard) => guard,
        Err(error) => {
            // Fail closed like web-access: an unguarded adapter could
            // outlive the app together with the CLI tree it spawned.
            let _ = child.kill().await;
            return Err(error);
        }
    };
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| AppError::coded("ACP_SPAWN_FAILED", "ACP agent stdin was not captured"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::coded("ACP_SPAWN_FAILED", "ACP agent stdout was not captured"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AppError::coded("ACP_SPAWN_FAILED", "ACP agent stderr was not captured"))?;
    let adapter = SpawnedAdapter {
        child,
        guard,
        stdin,
    };
    Ok((adapter, stdout, stderr))
}

fn starting_snapshot(chat_id_trimmed: &str, spec: &AcpLaunchSpec) -> AcpChatSnapshot {
    AcpChatSnapshot {
        chat_id: chat_id_trimmed.to_string(),
        engine_id: spec.engine_id.clone(),
        phase: AcpChatPhase::Starting,
        acp_session_id: None,
        codex_thread_id: None,
        agent_capabilities: None,
        protocol_version: None,
        modes: None,
        models: None,
        config_options: None,
        auto_approve_kinds: spec.auto_approve_kinds.clone(),
        exit_code: None,
        error: None,
        launch_profile_id: spec.launch_profile_id.clone(),
        transport_fallback: spec.transport_fallback.clone(),
        goal: None,
        goal_actions: Vec::new(),
    }
}
