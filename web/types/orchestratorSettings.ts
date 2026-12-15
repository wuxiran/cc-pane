/** Orchestrator（HTTP+MCP server）绑定模式 */
export type OrchestratorBindMode = "auto" | "loopback" | "all";

/** Saved opt-ins. An omitted field is off. Runtime overrides stay in the host. */
export interface OrchestratorBackgroundSettings {
  acp?: boolean;
  bots?: boolean;
  automations?: boolean;
  im?: boolean;
  sharedMcp?: boolean;
  heavyJobs?: boolean;
  loginStartup?: boolean;
  meshDiscovery?: boolean;
  remoteApproval?: boolean;
  preparedEngines?: boolean;
}

export interface OrchestratorSettings {
  background?: OrchestratorBackgroundSettings;
  host?: "desktop" | "auto";
  bindMode: OrchestratorBindMode;
  /** 允许 agent 创建、绑定或显式启动带危险权限参数的 YOLO profile */
  allowMcpYoloProfiles: boolean;
  /**
   * agent 启动任务时界面是否跟随跳到目标布局。默认 false——
   * 关闭时 worker 仍建在目标布局，只是不抢当前视图，改发一条可跳转的提示。
   */
  followAgentLaunch: boolean;
  /** Claude worker 的权限请求先交给 leader 审，2 分钟没回再弹给用户（默认关） */
  leaderReviewsWorkerPermissions?: boolean;
  /** 编排宿主租约强制（docs/123 S1）：默认关；S1 开关都只记日志、不拦截。暂无设置界面。 */
  leaseEnforce?: boolean;
}

/** Orchestrator 运行状态（get_orchestrator_status） */
export interface OrchestratorBindDecision {
  host: string;
  mode: string;
  reason: string;
}

export type OrchestratorLifecycle = "binding" | "ready" | "failed";

export interface OrchestratorStatus {
  coordinated?: boolean;
  host?: "desktop" | "daemon" | "peer";
  epoch?: number;
  port: number | null;
  bind: OrchestratorBindDecision | null;
  lifecycle: OrchestratorLifecycle;
  attempt: number | null;
  lastError: string | null;
  nextRetryAt: number | null;
}
