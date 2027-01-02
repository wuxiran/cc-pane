//! 创建会话：恢复复用、出生证据、发布与超时清理；取消启动。

use super::*;

/// Server-side launch deadline. The handler returns promptly while the blocking worker is
/// cancelled/cleaned asynchronously, so a slow WSL or hook step cannot leave the client waiting.
const DAEMON_CREATE_DEADLINE: Duration = Duration::from_secs(45);

impl DaemonConfig {
    fn restore_creation_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.inner.restore_creation_locks.lock();
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(session_id).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(session_id.to_owned(), Arc::downgrade(&lock));
        lock
    }
}

fn normalized_resume_id(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "new")
}

pub(super) fn request_runtime_kind(request: &CoreCreateSessionRequest) -> &'static str {
    if request.ssh.is_some() {
        "ssh"
    } else if request.wsl.is_some() {
        "wsl"
    } else {
        "local"
    }
}

fn restore_identity_matches(
    request: &CoreCreateSessionRequest,
    provenance: &TerminalSessionProvenance,
) -> bool {
    project_paths_equivalent(&request.project_path, &provenance.project_path)
        && request_runtime_kind(request) == provenance.runtime_kind
        && request.effective_cli_tool().as_id() == provenance.cli_tool
        && normalized_resume_id(request.resume_id.as_deref())
            == normalized_resume_id(provenance.resume_id.as_deref())
}

fn reuse_expected_session(
    config: &DaemonConfig,
    request: &CoreCreateSessionRequest,
    owner: Option<&str>,
) -> Result<Option<String>, (StatusCode, Json<serde_json::Value>)> {
    let Some(expected_session_id) = request.expected_saved_session_id.as_deref() else {
        return Ok(None);
    };
    let direct_status = config
        .terminal_backend()
        .get_session_status(expected_session_id)
        .map_err(internal_error)?;
    let session_id = if direct_status.is_some_and(|status| status.status != SessionStatus::Exited) {
        expected_session_id.to_string()
    } else {
        let replacement = config
            .inner
            .restore_replacements
            .read()
            .get(expected_session_id)
            .cloned();
        let Some(replacement) = replacement else {
            return Ok(None);
        };
        let replacement_status = config
            .terminal_backend()
            .get_session_status(&replacement)
            .map_err(internal_error)?;
        if !replacement_status.is_some_and(|status| status.status != SessionStatus::Exited) {
            config
                .inner
                .restore_replacements
                .write()
                .remove(expected_session_id);
            return Ok(None);
        }
        replacement
    };

    let owner = owner.ok_or_else(|| {
        json_error(
            StatusCode::CONFLICT,
            "RESTORE_OWNER_MISSING",
            "live expected session requires an instance identity",
        )
    })?;
    let provenance = config
        .inner
        .session_provenance
        .read()
        .get(&session_id)
        .cloned()
        .ok_or_else(|| {
            json_error(
                StatusCode::CONFLICT,
                "RESTORE_PROVENANCE_MISSING",
                "live expected session has no immutable provenance",
            )
        })?;
    if !restore_identity_matches(request, &provenance) {
        return Err(json_error(
            StatusCode::CONFLICT,
            "RESTORE_IDENTITY_MISMATCH",
            "live expected session does not match the restore request",
        ));
    }
    config
        .try_claim_session(&session_id, owner, None)
        .map_err(|existing| {
            json_error(
                StatusCode::CONFLICT,
                "SESSION_CLAIMED",
                format!("expected session is already claimed by {existing}"),
            )
        })?;
    config.touch_session(&session_id);
    Ok(Some(session_id))
}

/// 记住 app 的 Tauri 资源目录；daemon 进程自己拿不到。
fn remember_sidecar_resource_dir(resource_dir: Option<&str>) {
    if let Some(resource_dir) = resource_dir {
        let path = std::path::Path::new(resource_dir);
        if !cc_panes_core::services::sidecar_resource::remember_process_resource_dir(path) {
            tracing::warn!(
                resource_dir,
                "create_session: ignoring invalid sidecar resource dir"
            );
        }
    }
}

/// 出生证据里来自请求的部分：取**规范化之前**的值。
struct BirthEvidence {
    project_path: String,
    runtime_kind: String,
    cli_tool: String,
    resume_id: Option<String>,
    origin_layout_id: Option<String>,
    origin_tab_id: Option<String>,
    origin_terminal_pane_id: Option<String>,
}

impl BirthEvidence {
    fn into_provenance(
        self,
        config: &DaemonConfig,
        owner: Option<String>,
    ) -> TerminalSessionProvenance {
        TerminalSessionProvenance {
            session_id: String::new(),
            daemon_generation: config.inner.started_at,
            birth_nonce: generate_token(),
            origin_instance_id: owner,
            origin_layout_id: self.origin_layout_id,
            origin_tab_id: self.origin_tab_id,
            origin_terminal_pane_id: self.origin_terminal_pane_id,
            project_path: self.project_path,
            runtime_kind: self.runtime_kind,
            cli_tool: self.cli_tool,
            resume_id: self.resume_id,
            created_at_ms: current_epoch_millis(),
        }
    }
}

/// 把 HTTP 请求补全成 core 请求，并留下出生证据。
fn resolve_launch_request(
    req: CreateSessionRequest,
    default_cwd: &str,
) -> (CoreCreateSessionRequest, BirthEvidence) {
    let project_path = req
        .core
        .project_path
        .or(req.cwd)
        .unwrap_or_else(|| default_cwd.to_string());
    let provenance_project_path = project_path.clone();
    let provenance_runtime_kind = if req.core.ssh.is_some() {
        "ssh"
    } else if req.core.wsl.is_some() {
        "wsl"
    } else {
        "local"
    }
    .to_string();
    let provenance_cli_tool = req.core.cli_tool.as_id().to_string();
    let provenance_resume_id = req.core.resume_id.clone();
    let provenance_origin_layout_id = req.core.origin_layout_id.clone();
    // 兜底收口：任何创建路径都不能让会话生下来就没有出生锚点。缺锚点的会话在恢复期
    // 被身份核对拦下且**永远补不回来**——`save_provenance` 是 ON CONFLICT DO NOTHING，
    // 而 `list_sessions_missing_provenance` 只找整行缺失，NULL 锚点行不算「缺失」。
    // 调用方传了就用调用方的（那是前端会真正采用的 id），没传就在这里补一组。
    // 这里是唯一必经之路，新增创建路径不可能再漏。
    let fallback_anchors = mint_birth_anchors();
    let origin_tab_id = req
        .core
        .origin_tab_id
        .clone()
        .or(Some(fallback_anchors.tab_id));
    let origin_terminal_pane_id = req
        .core
        .origin_terminal_pane_id
        .clone()
        .or(Some(fallback_anchors.terminal_pane_id));
    let provenance_origin_tab_id = origin_tab_id.clone();
    let provenance_origin_terminal_pane_id = origin_terminal_pane_id.clone();
    let core_request = normalize_session_request_for_current_host(CoreCreateSessionRequest {
        launch_id: req.core.launch_id,
        launch_cwd: req.core.launch_cwd,
        project_path,
        cols: req.core.cols.unwrap_or(120),
        rows: req.core.rows.unwrap_or(30),
        workspace_name: req.core.workspace_name,
        provider_id: req.core.provider_id,
        provider_account_id: req.core.provider_account_id,
        model_id: req.core.model_id,
        provider_selection: req.core.provider_selection,
        launch_profile_id: req.core.launch_profile_id,
        workspace_path: req.core.workspace_path,
        workspace_snapshot_id: req.core.workspace_snapshot_id,
        origin_layout_id: req.core.origin_layout_id,
        origin_tab_id,
        origin_terminal_pane_id,
        expected_saved_session_id: req.core.expected_saved_session_id,
        launch_claude: req.core.launch_claude,
        cli_tool: req.core.cli_tool,
        resume_id: req.core.resume_id,
        skip_mcp: req.core.skip_mcp,
        append_system_prompt: req.core.append_system_prompt,
        initial_prompt: req.core.initial_prompt,
        yolo_mode: req.core.yolo_mode,
        adapter_options: req.core.adapter_options,
        extra_env: req.core.extra_env,
        ssh: req.core.ssh,
        wsl: req.core.wsl,
        extra_mcp_servers: req.core.extra_mcp_servers,
    });
    let birth = BirthEvidence {
        project_path: provenance_project_path,
        runtime_kind: provenance_runtime_kind,
        cli_tool: provenance_cli_tool,
        resume_id: provenance_resume_id,
        origin_layout_id: provenance_origin_layout_id,
        origin_tab_id: provenance_origin_tab_id,
        origin_terminal_pane_id: provenance_origin_terminal_pane_id,
    };
    (core_request, birth)
}

/// 后端准备好 PTY 后的发布步骤：在可见性写锁内登记、认领并记录出生证据。
struct SessionPublication {
    config: DaemonConfig,
    cancelled: Arc<AtomicBool>,
    owner: Option<String>,
    provenance: TerminalSessionProvenance,
    expected_saved_session_id: Option<String>,
}

impl SessionPublication {
    fn publish(
        &self,
        session_id: &str,
        register: &mut dyn FnMut() -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let _visibility = self.config.inner.session_visibility.blocking_write();
        if self.cancelled.load(Ordering::Acquire) {
            anyhow::bail!("Terminal launch cancelled before publication");
        }
        if !self
            .config
            .may_write_session(session_id, self.owner.as_deref())
        {
            anyhow::bail!("Session is already claimed");
        }
        register()?;
        if let Some(owner) = self.owner.as_deref() {
            self.config
                .try_claim_session(session_id, owner, None)
                .map_err(|existing| anyhow::anyhow!("Session is already claimed by {existing}"))?;
        }
        let mut evidence = self.provenance.clone();
        evidence.session_id = session_id.to_owned();
        self.config
            .inner
            .session_provenance
            .write()
            .insert(session_id.to_owned(), evidence);
        if let Some(expected) = self.expected_saved_session_id.as_ref() {
            self.config
                .inner
                .restore_replacements
                .write()
                .insert(expected.clone(), session_id.to_owned());
        }
        self.config.touch_session(session_id);
        Ok(())
    }
}

/// 启动超时后在后台收尾（杀掉迟到的会话、取消仍在准备的启动），并给出超时响应。
fn abandon_timed_out_launch(
    config: &DaemonConfig,
    create_task: tokio::task::JoinHandle<
        cc_panes_core::utils::AppResult<cc_panes_core::services::CreateSessionOutcome>,
    >,
    launch_id: Option<String>,
    runtime_kind: String,
) -> (StatusCode, Json<serde_json::Value>) {
    let late_backend = config.terminal_backend_arc();
    tokio::spawn(async move {
        if let Ok(Ok(outcome)) = create_task.await {
            let _ = tokio::task::spawn_blocking(move || {
                late_backend.kill_with_reason(&outcome.session_id, KillReason::LaunchTimeout)
            })
            .await;
        }
    });
    if let Some(launch_id) = launch_id.clone() {
        let cancel_backend = config.terminal_backend_arc();
        tokio::spawn(async move {
            let _ =
                tokio::task::spawn_blocking(move || cancel_backend.cancel_launch(&launch_id)).await;
        });
    }
    json_error_with_params(
        StatusCode::GATEWAY_TIMEOUT,
        "LAUNCH_TIMEOUT",
        format!(
            "Terminal launch exceeded {}ms",
            DAEMON_CREATE_DEADLINE.as_millis()
        ),
        serde_json::json!({
            "launchId": launch_id,
            "runtime": runtime_kind,
            "stage": "backend.create_session",
            "timeoutMs": DAEMON_CREATE_DEADLINE.as_millis().to_string(),
        }),
    )
}

pub(super) async fn create_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(req): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<CreateSessionResponse>), (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let creation = config.begin_create().map_err(|_| stopping())?;
    if req.core.ssh.is_some() && req.core.wsl.is_some() {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_LAUNCH_OPTIONS",
            "SSH and WSL launch options cannot be combined",
        ));
    }
    // app 刚保存的性能/终端设置要对这条新会话生效；限频 2 s，批量恢复不会狂读文件。
    config.reload_settings_if_due();
    remember_sidecar_resource_dir(req.sidecar_resource_dir.as_deref());

    let owner = caller_instance(&headers);
    let (core_request, birth) = resolve_launch_request(req, config.default_cwd());
    // Only requests restoring the same old session serialize across slow preparation.
    let restore_lock = core_request
        .expected_saved_session_id
        .as_deref()
        .map(|id| config.restore_creation_lock(id));
    let _restore_guard = match restore_lock {
        Some(lock) => Some(lock.lock_owned().await),
        None => None,
    };
    {
        let _visibility = config.inner.session_visibility.write().await;
        if let Some(session_id) = reuse_expected_session(&config, &core_request, owner.as_deref())?
        {
            return Ok((
                StatusCode::CREATED,
                Json(CreateSessionResponse {
                    session_id,
                    reused_existing: true,
                    resolved_model_id: None,
                    resolved_account_id: None,
                    resolved_provider_id: None,
                    issued_resume_id: None,
                    launch_warnings: Vec::new(),
                }),
            ));
        }
    }
    let expected_saved_session_id = core_request.expected_saved_session_id.clone();
    // create_session 里 WSL 冷启动 + 探活 + spawn_pty 是同步阻塞操作，
    // 挪到 blocking 线程池，避免慢请求占死 tokio worker。
    let launch_id = core_request.launch_id.clone();
    let runtime_kind = birth.runtime_kind.clone();
    let backend = config.terminal_backend_arc();
    let publication_cancelled = Arc::new(AtomicBool::new(false));
    let provenance = birth.into_provenance(&config, owner.clone());
    let publication = SessionPublication {
        config: config.clone(),
        cancelled: publication_cancelled.clone(),
        owner,
        provenance,
        expected_saved_session_id,
    };
    let publisher = move |session_id: &str,
                          register: &mut dyn FnMut() -> anyhow::Result<()>|
          -> anyhow::Result<()> { publication.publish(session_id, register) };
    let mut create_task = tokio::task::spawn_blocking(move || {
        // The blocking launch can outlive an HTTP timeout or disconnected caller.
        let _creation = creation;
        backend.create_session_published(core_request, &publisher)
    });
    let outcome = match tokio::time::timeout(DAEMON_CREATE_DEADLINE, &mut create_task).await {
        Ok(result) => result
            .map_err(|error| {
                json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "JOIN_ERROR",
                    error.to_string(),
                )
            })?
            .map_err(app_error)?,
        Err(_) => {
            publication_cancelled.store(true, Ordering::Release);
            return Err(abandon_timed_out_launch(
                &config,
                create_task,
                launch_id,
                runtime_kind,
            ));
        }
    };
    let session_id = outcome.session_id;
    let resolved_model_id = outcome.resolved_model_id;
    let resolved_account_id = outcome.resolved_account_id;
    let resolved_provider_id = outcome.resolved_provider_id;
    let launch_warnings = outcome.launch_warnings;
    let issued_resume_id = config.ws_emitter().issued_resume_id(&session_id);
    Ok((
        StatusCode::CREATED,
        Json(CreateSessionResponse {
            session_id,
            reused_existing: false,
            resolved_model_id,
            resolved_account_id,
            resolved_provider_id,
            issued_resume_id,
            launch_warnings,
        }),
    ))
}

pub(super) async fn cancel_launch(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(launch_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let backend = config.terminal_backend_arc();
    tokio::task::spawn_blocking(move || backend.cancel_launch(&launch_id))
        .await
        .map_err(|error| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "JOIN_ERROR",
                error.to_string(),
            )
        })?
        .map_err(internal_error)?;
    Ok(StatusCode::NO_CONTENT)
}
