//! 统一启动管线（docs/121 2.8）：REST `/api/launch-task` 与 MCP `launch_task` 共用的
//! `LaunchService::launch(LaunchSpec)`。输入输出类型在 [`spec`](super::spec)；
//! 进程相关能力经 [`LaunchEnvironment`] 端口（docs/121 3.3）。
//!
//! 两个入口只剩各自的传输层职责：REST 鉴权、限流、渲染 `LaunchTaskResponse` / `ApiError`；
//! MCP 带父字段改走持久化派发、取调用方 launchId、渲染 JSON 文本 / `错误: …`。
//! 合并前两条路径对外可见的差异原样保留，集中在 [`LaunchSurface`] 分支里
//! （由 src-tauri `session/launch_paths_tests.rs` 锁住）：
//! - 校验与建会话失败的错误文本、状态码（[`LaunchError::rest_message`] / [`LaunchError::mcp_message`]）；
//! - cliTool / providerSelection / permissionMode 同时出错时先报哪个（[`parse_launch_choices`]）；
//! - REST 在运行时校验**之前**把超长 prompt 落盘，MCP 在之后；
//! - launch_history：REST 用 `record_rest_launch`（失败带降级说明、绑定已知 resumeId），
//!   MCP 直接写行并给新本地 Codex 会话派 backfill；
//! - 只有 MCP 有 fork、内部 resume+prompt、派发环境变量与 adapter 选项、父会话推导；
//!   只有 REST 有 `workspacePath`（这些字段在另一侧的 spec 里恒为空）。
use super::*;

/// 建会话成功日志。放在提前挂派发绑定之后（见 `LaunchService::record`）。
fn log_session_created(env: &dyn LaunchEnvironment, surface: LaunchSurface, session_id: &str) {
    info!(surface = surface.log_tag(), session_id = %session_id, "launch_task session created");
    env.observe_step("log_session_created");
}

/// 校验通过后解析出的启动计划。
struct LaunchPlan {
    task_id: String,
    /// 同时是 launch_history 的 project_id 与子会话 MCP URL 上的 `?launchId=`。
    launch_id: String,
    cli_tool: CliTool,
    /// 调用方显式给了 cliTool 时，事件里带规范化后的 id。
    requested_cli_tool: Option<String>,
    provider_selection: LaunchProviderSelection,
    yolo_mode: Option<bool>,
    context: ProjectLaunchContext,
    runtime: ResolvedLaunchRuntime,
    launch_cwd: String,
    prompt: LaunchPromptDelivery,
    launch_profile_id: Option<String>,
}

/// 建好的会话。
struct CreatedLaunch {
    session_id: String,
    resolved_model_id: Option<String>,
    resolved_provider: ResolvedLaunchProvider,
    /// Codex backfill 的扫描起点，取于建 PTY 之前。
    backfill_after_ts: String,
    /// 本次预分配的出生锚点，随 launch 事件下发，前端原样采用。
    birth_anchors: crate::utils::BirthAnchors,
}

/// 校验请求形状并规范化 fork / resume id。两个入口的检查顺序相同（REST 的 spec 没有 fork）。
fn validate_launch_spec(ctx: &LaunchCtx, spec: &mut LaunchSpec) -> Result<(), LaunchError> {
    if spec.prompt.is_some() && spec.resume_id.is_some() && !spec.allow_resume_with_prompt {
        return Err(LaunchError::PromptAndResume);
    }
    if spec.resume_id.is_some() && spec.fork_session_id.is_some() {
        return Err(LaunchError::ResumeAndFork);
    }
    if spec.prompt.is_none() && spec.resume_id.is_none() && spec.fork_session_id.is_none() {
        return Err(LaunchError::MissingInput);
    }
    if let Some(fork_session_id) = spec.fork_session_id.as_mut() {
        *fork_session_id = fork_session_id.trim().to_string();
        if !cc_cli_adapters::is_valid_fork_session_id(fork_session_id) {
            return Err(LaunchError::InvalidForkSessionId);
        }
    }
    if spec
        .prompt
        .as_deref()
        .is_some_and(|prompt| prompt.trim().is_empty())
    {
        return Err(LaunchError::EmptyPrompt);
    }
    if spec
        .resume_id
        .as_deref()
        .is_some_and(|resume_id| resume_id.trim().is_empty())
    {
        return Err(LaunchError::EmptyResumeId);
    }
    if let Some(resume_id) = spec.resume_id.as_mut() {
        *resume_id = resume_id.trim().to_string();
    }
    // 白名单校验（DB 项目 + 工作空间项目）
    if !project_path_is_registered(
        &ctx.project_service,
        &ctx.workspace_service,
        &spec.project_path,
    ) {
        return Err(LaunchError::ProjectNotRegistered(spec.project_path.clone()));
    }
    Ok(())
}

/// cliTool、providerSelection、permissionMode 三个解析器都是纯函数，差别只在同时出错时
/// 先报哪个：REST 按 cliTool → providerSelection → permissionMode，MCP 按
/// permissionMode → providerSelection → cliTool（合并前两边的代码顺序）。
fn parse_launch_choices(
    ctx: &LaunchCtx,
    spec: &LaunchSpec,
) -> Result<(CliTool, LaunchProviderSelection, Option<bool>), LaunchError> {
    let cli_tool = || {
        parse_launch_cli_tool(&ctx.cli_registry, spec.cli_tool.as_deref())
            .map_err(LaunchError::Invalid)
    };
    let selection = || {
        parse_provider_selection(spec.provider_selection.as_deref()).map_err(LaunchError::Invalid)
    };
    let yolo = || {
        dispatch_permission_yolo_mode(spec.permission_mode.as_deref()).map_err(LaunchError::Invalid)
    };
    match spec.surface {
        LaunchSurface::Rest => {
            let cli_tool = cli_tool()?;
            let selection = selection()?;
            Ok((cli_tool, selection, yolo()?))
        }
        LaunchSurface::Mcp => {
            let yolo_mode = yolo()?;
            let selection = selection()?;
            Ok((cli_tool()?, selection, yolo_mode))
        }
    }
}

/// 统一启动管线；见模块文档。共享服务在 [`LaunchCtx`]（只克隆 `Arc`），进程相关的能力
/// （建会话、backfill、前端通告）经 [`LaunchEnvironment`] 端口。
pub struct LaunchService {
    ctx: LaunchCtx,
    env: Arc<dyn LaunchEnvironment>,
}

impl LaunchService {
    pub fn new(ctx: LaunchCtx, env: Arc<dyn LaunchEnvironment>) -> Self {
        Self { ctx, env }
    }

    pub async fn launch(&self, mut spec: LaunchSpec) -> Result<LaunchOutcome, LaunchError> {
        validate_launch_spec(&self.ctx, &mut spec)?;
        let plan = self.plan(&mut spec)?;
        // S4 fencing（docs/123 §5.6）。只有 enforce 的 fence 才进关键路径：建会话前、粘贴
        // deferred prompt 前、粘贴超时重建前、建会话后各查一次，失败就补偿（kill 并确认退出）、
        // 不写 running。enforce 关时建会话与挂绑定之间不插任何 await（否则 worker 秒退的
        // exit 找不到绑定，被记成 running）；只在挂绑定之后异步记一条日志。
        let enforced = spec.launch_fence.clone().filter(LaunchFence::enforce);
        if let Some(fence) = &enforced {
            self.fence_before_create(fence).await?;
        }
        let created = self.create(&spec, &plan, enforced.as_ref()).await?;
        if let Some(fence) = &enforced {
            self.fence_after_create(fence, FenceStage::AfterCreate, &created.session_id)
                .await?;
        }
        let degraded_notice = self.record(&spec, &plan, &created);
        if let Some(fence) = spec.launch_fence.clone().filter(|fence| !fence.enforce()) {
            observe_unenforced_fence(fence);
        }
        let parent_session_id = resolve_parent_session(
            self.env.as_ref(),
            &self.ctx.launch_history_service,
            spec.caller_launch_id.clone(),
        );
        self.announce(&spec, &plan, &created, parent_session_id);
        Ok(LaunchOutcome {
            task_id: plan.task_id,
            session_id: created.session_id,
            launch_id: plan.launch_id,
            runtime_kind: plan.runtime.kind.as_str(),
            runtime_source: plan.runtime.source,
            launch_profile_id: plan.launch_profile_id,
            notice: rest_launch_history::merge_notice(plan.runtime.notice, degraded_notice),
            provider_id: created.resolved_provider.provider_id,
            provider_account_id: created.resolved_provider.account_id,
        })
    }

    /// 前检：租约已不属于派发宿主就不建会话。只对 enforce 的 fence 调用。
    async fn fence_before_create(&self, fence: &LaunchFence) -> Result<(), LaunchError> {
        self.env.observe_step("fence_before_create");
        fence
            .admit(FenceStage::BeforeCreate)
            .await
            .map_err(|reason| LaunchError::Fenced {
                stage: FenceStage::BeforeCreate,
                epoch: fence.epoch(),
                reason,
                session_id: None,
                kill_error: None,
            })
    }

    /// 后检：租约易主就补偿 `session_id`。只对 enforce 的 fence 调用。
    pub(super) async fn fence_after_create(
        &self,
        fence: &LaunchFence,
        stage: FenceStage,
        session_id: &str,
    ) -> Result<(), LaunchError> {
        self.env.observe_step("fence_after_create");
        let Err(reason) = fence.admit(stage).await else {
            return Ok(());
        };
        Err(self.compensate(fence, stage, reason, session_id).await)
    }

    /// 关掉被 fence 掉的启动建出的会话，并且要确认进程退出（docs/123 S4 复审 MUST-FIX 2）：
    /// 只有 [`KillConfirmation::Exited`] 才是干净补偿；kill 失败、超时未见退出、后端无法确认、
    /// 会话已查不到（看不到它的退出）都记成 unclean，恢复不会据此重派。
    async fn compensate(
        &self,
        fence: &LaunchFence,
        stage: FenceStage,
        reason: String,
        session_id: &str,
    ) -> LaunchError {
        let doomed = session_id.to_string();
        let confirmed = blocking_backend_call(self.env.backend(), move |backend| {
            match backend.kill_and_confirm(
                &doomed,
                KillReason::LaunchTimeout,
                FENCED_KILL_CONFIRM_TIMEOUT,
            ) {
                Err(crate::utils::AppError::NotFound(_)) => Ok(KillConfirmation::Unconfirmed(
                    "session not found; its exit was not observed".into(),
                )),
                other => other,
            }
        })
        .await;
        let kill_error = match confirmed {
            Ok(KillConfirmation::Exited(_)) => None,
            Ok(KillConfirmation::Unconfirmed(why)) => Some(why),
            Err(error) => Some(error),
        };
        if let Some(error) = &kill_error {
            error!(session_id, err = %error, "fenced launch: session not confirmed dead");
        }
        LaunchError::Fenced {
            stage,
            epoch: fence.epoch(),
            reason,
            session_id: Some(session_id.to_string()),
            kill_error,
        }
    }

    /// prompt 的投递方式；resume（非内部 resume+prompt）时不投 prompt。超长 prompt 会落盘。
    fn prepare_prompt(&self, spec: &mut LaunchSpec, task_id: &str) -> LaunchPromptDelivery {
        let is_resume = spec.resume_id.is_some();
        let prompt = spec.prompt.take();
        prepare_launch_prompt(
            &spec.project_path,
            task_id,
            if is_resume && !spec.allow_resume_with_prompt {
                None
            } else {
                prompt
            },
            self.env.backend_kind(),
        )
    }

    /// resume / fork 回到源会话当时的账号（调用方没点名时）。账号已删除不在这里兜底：
    /// 解析层会报 PROVIDER_ACCOUNT_NOT_FOUND，经建会话失败原样返回。
    fn replay_account(
        &self,
        spec: &mut LaunchSpec,
        source_session_id: Option<&str>,
        provider_selection: LaunchProviderSelection,
    ) {
        self.env.observe_step("replay_account");
        replay_account::replay_recorded_account(
            &self.ctx.launch_history_service,
            source_session_id,
            provider_selection,
            &mut spec.provider_id,
            &mut spec.provider_account_id,
        );
    }

    /// 工作空间和项目绑定由共享解析器决定；Provider、模型和推理强度仍由 TerminalService 解析。
    fn resolve_context(&self, spec: &LaunchSpec) -> ProjectLaunchContext {
        self.env.observe_step("resolve_context");
        resolve_project_launch_context(
            &spec.project_path,
            spec.workspace_name.as_deref(),
            spec.profile_id.as_deref(),
            &self.ctx.workspace_service,
        )
    }

    fn plan(&self, spec: &mut LaunchSpec) -> Result<LaunchPlan, LaunchError> {
        let ctx = &self.ctx;
        let (cli_tool, provider_selection, yolo_mode) = parse_launch_choices(ctx, spec)?;
        let source_session_id = spec.source_session_id().map(str::to_string);
        // 账号回放（读 launch_history）与工作空间解析（读工作空间配置）的先后保持合并前
        // 各自的顺序：REST 先回放后解析，MCP 先解析后回放。
        let context = match spec.surface {
            LaunchSurface::Rest => {
                self.replay_account(spec, source_session_id.as_deref(), provider_selection);
                self.resolve_context(spec)
            }
            LaunchSurface::Mcp => {
                let context = self.resolve_context(spec);
                self.replay_account(spec, source_session_id.as_deref(), provider_selection);
                context
            }
        };
        debug!(surface = spec.surface.log_tag(), workspace = ?context.workspace_name, path = ?context.workspace_path, profile = ?context.launch_profile_id, "launch_task resolved launch context");
        let task_id = uuid::Uuid::new_v4().to_string();
        // launch_id 必须在 create_session 之前生成，作为 `?launchId=` 注入子 CLI 的 MCP URL；
        // 子会话再调 launch_task 时才能反查到它，串成 #N.M.K 的级联。
        let launch_id = format!("orch-{}", uuid::Uuid::new_v4());
        let requested_cli_tool = spec.cli_tool.as_ref().map(|_| cli_tool.as_id().to_string());

        // REST 在运行时 / cwd / 启动档校验之前就准备 prompt（超长 prompt 此时已落盘，校验失败
        // 也会留下文件）；MCP 放到 fork 校验之后。保持合并前的行为。
        let early_prompt =
            (spec.surface == LaunchSurface::Rest).then(|| self.prepare_prompt(spec, &task_id));
        let runtime = resolve_launch_runtime(
            &spec.project_path,
            context.workspace_name.as_deref(),
            Some(cli_tool.as_id()),
            spec.runtime_kind.as_deref(),
            source_session_id.as_deref(),
            ctx,
        )
        .map_err(LaunchError::Invalid)?;
        let launch_cwd =
            resolve_runtime_launch_cwd(&spec.project_path, spec.cwd.as_deref(), &runtime)
                .map_err(LaunchError::Invalid)?;
        self.apply_fork(spec, cli_tool, &runtime, &launch_cwd)?;
        let prompt = match early_prompt {
            Some(prompt) => prompt,
            None => self.prepare_prompt(spec, &task_id),
        };
        let launch_profile_id = resolve_orchestrator_launch_profile(
            &ctx.launch_profile_service,
            context.launch_profile_id.as_deref(),
            cli_tool.as_id(),
            runtime.kind.as_str(),
            yolo_mode,
            ctx.settings_service
                .get_settings()
                .orchestrator
                .allow_mcp_yolo_profiles,
        )
        .map_err(LaunchError::Invalid)?;
        Ok(LaunchPlan {
            task_id,
            launch_id,
            cli_tool,
            requested_cli_tool,
            provider_selection,
            yolo_mode,
            context,
            runtime,
            launch_cwd,
            prompt,
            launch_profile_id,
        })
    }

    /// 分叉：适配器按 forkSessionId 生成原生分叉启动（claude `--resume <id> --fork-session`、
    /// codex `fork <id>`）。不设 resume_id——子会话有自己的 ID，重启时恢复的是子会话。
    fn apply_fork(
        &self,
        spec: &mut LaunchSpec,
        cli_tool: CliTool,
        runtime: &ResolvedLaunchRuntime,
        launch_cwd: &str,
    ) -> Result<(), LaunchError> {
        let Some(fork_session_id) = spec.fork_session_id.clone() else {
            return Ok(());
        };
        if !cc_cli_adapters::supports_session_fork(cli_tool.as_id()) {
            return Err(LaunchError::ForkUnsupported(cli_tool.as_id().to_string()));
        }
        validate_fork_runtime(&self.ctx.launch_history_service, &fork_session_id, runtime)
            .map_err(LaunchError::Invalid)?;
        let options = spec.adapter_options.get_or_insert_with(HashMap::new);
        options.insert(
            "forkSessionId".to_string(),
            serde_json::Value::String(fork_session_id),
        );
        options.insert(
            "forkCwd".to_string(),
            serde_json::Value::String(launch_cwd.to_string()),
        );
        Ok(())
    }

    /// 建 PTY 会话（resume 时传 resume_id）。launch_id 进 `CC_PANES_LAUNCH_ID` 与 MCP URL 的
    /// `?launchId=`；出生锚点在此预分配——PTY 建在前端决定落点之前，缺锚点的会话重启后无法
    /// 被自动接管，且凭证不可改写。
    async fn create(
        &self,
        spec: &LaunchSpec,
        plan: &LaunchPlan,
        fence: Option<&LaunchFence>,
    ) -> Result<CreatedLaunch, LaunchError> {
        let birth_anchors = mint_birth_anchors();
        let mut create_request = CoreCreateSessionRequest {
            launch_id: Some(plan.launch_id.clone()),
            project_path: spec.project_path.clone(),
            launch_cwd: Some(plan.launch_cwd.clone()),
            cols: 120,
            rows: 30,
            workspace_name: None,
            provider_id: spec.provider_id.clone(),
            provider_account_id: spec.provider_account_id.clone(),
            model_id: spec.model_id.clone(),
            provider_selection: plan.provider_selection,
            launch_profile_id: None,
            workspace_path: spec.workspace_path.clone(),
            workspace_snapshot_id: None,
            // layout 由前端按「显式 layoutId > layoutName > 父会话所在布局 > 工作空间
            // 绑定 > 当前布局」解析，后端此刻无从得知；它也是唯一会合法移动的一维，
            // 本就不属于出生事实，故留空。
            origin_layout_id: None,
            origin_tab_id: Some(birth_anchors.tab_id.clone()),
            origin_terminal_pane_id: Some(birth_anchors.terminal_pane_id.clone()),
            expected_saved_session_id: None,
            launch_claude: plan.cli_tool != CliTool::None,
            cli_tool: plan.cli_tool,
            resume_id: spec.resume_id.clone(),
            skip_mcp: false,
            append_system_prompt: None,
            initial_prompt: plan.prompt.initial_prompt.clone(),
            yolo_mode: plan.yolo_mode,
            adapter_options: spec.adapter_options.clone(),
            extra_env: dispatch_task_environment(
                spec.dispatch_binding_id.as_deref(),
                spec.dispatch_task_id.as_deref(),
            ),
            ssh: plan.runtime.ssh.clone(),
            wsl: plan.runtime.wsl.clone(),
        };
        apply_project_launch_context_to_request(&mut create_request, &plan.context);
        create_request.launch_profile_id = plan.launch_profile_id.clone();
        let failed = |error: String| {
            error!(surface = spec.surface.log_tag(), project = %spec.project_path, err = %error, "launch_task failed to create session");
            LaunchError::CreateSession {
                runtime_notice: plan.runtime.notice.clone(),
                error,
            }
        };
        match launch_session_with_backfill_start_fenced(
            self.env.clone(),
            Some(self.ctx.session_restore_service.clone()),
            create_request,
            plan.prompt.deferred_prompt.clone(),
            PASTE_READY_WAIT_TIMEOUT,
            fence,
        )
        .await
        {
            Ok(((session_id, resolved_model_id, resolved_provider), backfill_after_ts)) => {
                Ok(CreatedLaunch {
                    session_id,
                    resolved_model_id,
                    resolved_provider,
                    backfill_after_ts,
                    birth_anchors,
                })
            }
            Err(LaunchSessionError::Failed(error)) => Err(failed(error)),
            // A session exists but pasting / submitting / retrying failed: an enforced
            // launch still runs its post-check, so a lost lease compensates it.
            Err(LaunchSessionError::FailedWithSession { session_id, error }) => {
                if let Some(fence) = fence {
                    self.fence_after_create(fence, FenceStage::AfterCreate, &session_id)
                        .await?;
                }
                Err(failed(error))
            }
            Err(LaunchSessionError::Fenced {
                stage,
                reason,
                live,
            }) => match (fence, live) {
                (Some(fence), Some(session_id)) => {
                    Err(self.compensate(fence, stage, reason, &session_id).await)
                }
                (fence, None) => Err(LaunchError::Fenced {
                    stage,
                    epoch: fence.map_or(0, LaunchFence::epoch),
                    reason,
                    session_id: None,
                    kill_error: None,
                }),
                (None, Some(_)) => Err(failed(reason)),
            },
        }
    }
    /// 建会话之后的记账：派发绑定提前挂上会话、启动本地 history watcher、`tasks` 表与
    /// launch_history。返回 REST 的 launch_history 降级说明（MCP 恒为 None）。
    fn record(
        &self,
        spec: &LaunchSpec,
        plan: &LaunchPlan,
        created: &CreatedLaunch,
    ) -> Option<String> {
        let ctx = &self.ctx;
        let session_id = created.session_id.as_str();
        // 派发绑定先挂上会话：极短命的 worker 可能在 dispatch_task 最终回写之前就 terminal-exit。
        // dispatch_task 的最终回写仍会写完整信封，这里只是更早的一次。
        if let Some(binding_id) = spec.dispatch_binding_id.as_deref() {
            self.env.observe_step("attach_dispatch_binding");
            if let Err(error) =
                mark_dispatch_binding_started(&ctx.task_binding_service, binding_id, session_id)
            {
                warn!(
                    binding_id,
                    session_id,
                    err = %error,
                    "mcp::launch_task could not persist early dispatch binding"
                );
            }
        }
        // 成功日志放在提前挂会话之后：不在建会话与挂绑定之间多插一步同步工作，
        // 免得拉长极短命 worker 的 terminal-exit 竞态窗口。
        log_session_created(self.env.as_ref(), spec.surface, session_id);
        if let Err(error) = ctx
            .history_watch_manager
            .on_session_created(session_id, &spec.project_path)
        {
            warn!(surface = spec.surface.log_tag(), session_id = %session_id, err = %error, "launch_task failed to start local history watcher");
        }
        let workspace_path = self.workspace_path(spec, plan);
        let wsl_distro = plan
            .runtime
            .wsl
            .as_ref()
            .and_then(|wsl| wsl.distro.as_deref());
        match spec.surface {
            LaunchSurface::Rest => {
                // launch_history 回写（含已知 resume id 直落 + 失败降级说明），见 rest_launch_history。
                let degraded = rest_launch_history::record_rest_launch(
                    &ctx.launch_history_service,
                    rest_launch_history::RestLaunchRecord {
                        project_id: &plan.launch_id,
                        project_path: &spec.project_path,
                        launch_cwd: Some(&plan.launch_cwd),
                        session_id,
                        cli_tool: plan.cli_tool.as_id(),
                        runtime_kind: plan.runtime.kind.as_str(),
                        wsl_distro,
                        workspace_name: plan.context.workspace_name.as_deref(),
                        workspace_path: workspace_path.as_deref(),
                        provider_id: created.resolved_provider.provider_id.as_deref(),
                        provider_account_id: created.resolved_provider.account_id.as_deref(),
                        model_id: created.resolved_model_id.as_deref(),
                        provider_selection: spec.provider_selection.as_deref(),
                        launch_profile_id: plan.launch_profile_id.as_deref(),
                        resume_id: spec.resume_id.as_deref(),
                    },
                );
                record_launching_task(&ctx.tasks, &plan.task_id, session_id);
                degraded
            }
            LaunchSurface::Mcp => {
                record_launching_task(&ctx.tasks, &plan.task_id, session_id);
                self.record_mcp_history(spec, plan, created, workspace_path.as_deref(), wsl_distro);
                None
            }
        }
    }

    /// MCP：同步落 launch_history 行（project_id 就是 launch_id，pty_session_id 一并写入），
    /// 子 CLI 立即再调 launch_task 时 `find_by_launch_id` 能直接命中，孙标签认成 #N.M.K。
    /// 失败只告警（孙标签编号可能降级）。之后给新的本地 / WSL Codex 会话派 backfill：它们不装
    /// hook、不会自报 resume id，扫 ~/.codex/sessions 反查 rollout id 回填。
    ///
    /// 极窄竞态（已知）：PTY 已 spawn，子进程理论上可能在 INSERT 之前发出第一次 launch_task；
    /// 实测窗口是亚毫秒 insert 对秒级冷启动。
    fn record_mcp_history(
        &self,
        spec: &LaunchSpec,
        plan: &LaunchPlan,
        created: &CreatedLaunch,
        workspace_path: Option<&str>,
        wsl_distro: Option<&str>,
    ) {
        let ctx = &self.ctx;
        let project_name = std::path::Path::new(&spec.project_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(spec.project_path.as_str())
            .to_string();
        if let Err(error) = ctx.launch_history_service.add_with_pty_session(
            &plan.launch_id,
            &project_name,
            &spec.project_path,
            &created.session_id,
            plan.cli_tool.as_id(),
            plan.runtime.kind.as_str(),
            wsl_distro,
            plan.context.workspace_name.as_deref(),
            workspace_path,
            Some(&plan.launch_cwd),
            created.resolved_provider.provider_id.as_deref(),
            created.resolved_provider.account_id.as_deref(),
            created.resolved_model_id.as_deref(),
            spec.provider_selection.as_deref(),
            plan.launch_profile_id.as_deref(),
            None,
        ) {
            warn!(
                child_launch_id = %plan.launch_id,
                err = %error,
                "mcp::launch_task: failed to insert launch_history; grandchild numbering may degrade"
            );
        }
        spawn_codex_backfill_if_needed(
            self.env.as_ref(),
            ctx.launch_history_service.clone(),
            plan.cli_tool,
            spec.resume_id.as_deref(),
            plan.runtime.kind.as_str(),
            wsl_distro,
            &plan.launch_id,
            &created.session_id,
            &spec.project_path,
            &plan.launch_cwd,
            &created.backfill_after_ts,
        );
    }

    /// 事件与 launch_history 用的工作空间根：REST 显式 `workspacePath` 优先，其次工作空间解析
    /// 结果（MCP 的 spec 里没有显式值，只用解析结果）。
    fn workspace_path(&self, spec: &LaunchSpec, plan: &LaunchPlan) -> Option<String> {
        spec.workspace_path
            .clone()
            .or_else(|| plan.context.workspace_path.clone())
    }

    /// 通知前端建标签（`orchestrator-launch-task`，只发一次）。
    fn announce(
        &self,
        spec: &LaunchSpec,
        plan: &LaunchPlan,
        created: &CreatedLaunch,
        parent_session_id: Option<String>,
    ) {
        let event = OrchestratorLaunchEvent {
            task_id: plan.task_id.clone(),
            session_id: created.session_id.clone(),
            project_path: spec.project_path.clone(),
            launch_cwd: Some(plan.launch_cwd.clone()),
            project_id: plan.launch_id.clone(),
            workspace_name: plan.context.workspace_name.clone(),
            provider_id: created.resolved_provider.provider_id.clone(),
            provider_account_id: created.resolved_provider.account_id.clone(),
            model_id: created.resolved_model_id.clone(),
            provider_selection: spec.provider_selection.clone(),
            launch_profile_id: plan.launch_profile_id.clone(),
            workspace_path: self.workspace_path(spec, plan),
            title: spec.title.clone(),
            resume_id: spec.resume_id.clone(),
            pane_id: spec.pane_id.clone(),
            layout_id: spec.layout_id.clone(),
            layout_name: spec.layout_name.clone(),
            tab_id: Some(created.birth_anchors.tab_id.clone()),
            terminal_pane_id: Some(created.birth_anchors.terminal_pane_id.clone()),
            cli_tool: plan.requested_cli_tool.clone(),
            runtime_kind: plan.runtime.kind.as_str().to_string(),
            runtime_source: plan.runtime.source.to_string(),
            notice: plan.runtime.notice.clone(),
            wsl: plan.runtime.wsl.clone(),
            ssh: plan.runtime.ssh.clone(),
            placement: spec.placement.clone(),
            // 只有 MCP 调用带 caller launchId；REST（GUI / 外部客户端直连）落到顶层编号。
            parent_session_id,
        };
        let _ = self.env.announce_launch(&event);
    }
}
