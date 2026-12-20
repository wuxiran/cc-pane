/** Orchestrator（HTTP+MCP server）绑定模式 */
export type OrchestratorBindMode = "auto" | "loopback" | "all";

/** Saved opt-ins. An omitted field is off. Runtime overrides stay in the host. */
export const BACKGROUND_SERVICE_KEYS = [
  "acp", "preparedEngines", "bots", "web", "meshDiscovery", "im", "automations", "sharedMcp", "heavyJobs",
] as const;
export const BACKGROUND_CONTROL_KEYS = ["loginStartup", "remoteApproval"] as const;

export type OrchestratorBackgroundSettings = Partial<Record<
  typeof BACKGROUND_SERVICE_KEYS[number] | typeof BACKGROUND_CONTROL_KEYS[number], boolean
>>;

/** Only the settings form can supply an explicit change to these desktop preferences. */
export type BackgroundChanges = OrchestratorBackgroundSettings & {
  host?: "desktop" | "auto";
  daemonEnabled?: boolean;
};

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
  /**
   * 允许别的电脑上由本机启动的会话回连本机编排 MCP（docs/111 direct 设备）。默认关；
   * 开启后监听 0.0.0.0，原本只绑回环时非回环来源只认 `/mcp` 访客令牌。下次编排启动生效。设置在「设备与访问 → 编排器」（AllowRemoteCallersToggle）。
   */
  allowRemoteCallers?: boolean;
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
