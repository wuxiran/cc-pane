import { invoke } from "@tauri-apps/api/core";

/**
 * 一个托管中的 DeepSeek Harness（dsh）实例。
 *
 * dsh 是 profile 启动器而非 TUI——它的界面是浏览器 UI，所以这里承载的是
 * 「一个本地 Web 服务的地址」，由浏览器窗格导航过去。CC-Panes 只有**一个**
 * 托管 `$DSH_HOME`、一个 web 进程，所有 dsh 标签共享（dsh 的持久化是单写者
 * 模型，同一个 home 两个进程会静默丢数据）。
 */
export interface DshInstance {
  workspaceKey: string;
  port: number;
  pid: number;
  dshHome: string;
  /** 浏览器窗格要导航的地址，形如 `http://127.0.0.1:<port>` */
  url: string;
}

/** 对「关联用户自己的 dsh 环境」的决定。 */
export type DshLinkDecision = "none" | "linked" | "declined";

/** dsh 可用性与用户环境的关联状态。 */
export interface DshEnvironmentInfo {
  available: boolean;
  unavailableReason: string | null;
  /** 探测到的用户 dsh 环境（`$DSH_HOME` 或 `~/.dsh`），没有则为 null */
  userHome: string | null;
  link: DshLinkDecision;
  /** CC-Panes 托管的 `$DSH_HOME` */
  managedHome: string;
}

/** 一轮同步的结果（只含项名，不含任何凭据值）。 */
export interface DshSyncSummary {
  userHome: string | null;
  changes: string[];
  conflicts: string[];
  skippedLive: string[];
  errors: string[];
}

export const dshService = {
  /**
   * 启动（或复用）共享的 dsh 实例并返回其地址。
   *
   * 幂等：实例已在跑就复用它（只登记一次引用），所以窗格重挂载不会起第二个
   * 进程——React 19 严格模式 dev 下双挂载时尤其重要。API key、插件与会话历史
   * 在所有工作空间与 Agent Chat 之间共享。
   *
   * 注入（MCP / skills / hooks / provider）全部在 Rust 侧装配，各项**可缺失**：
   * orchestrator 没起来就没有 MCP，hook 桥装不上就没有 hooks，都不阻断启动。
   */
  start(tabId: string, projectDir?: string, workspacePath?: string): Promise<DshInstance> {
    return invoke("start_dsh_instance", {
      tabId,
      projectDir: projectDir ?? null,
      workspacePath: workspacePath ?? null,
    });
  },

  /**
   * 释放该标签对实例的引用。**最后一个标签走了才真停进程**——其他 dsh 标签
   * 还开着时返回 false（没有真停）。
   */
  stop(tabId: string): Promise<boolean> {
    return invoke("stop_dsh_instance", { tabId });
  },

  list(): Promise<DshInstance[]> {
    return invoke("list_dsh_instances");
  },

  get(tabId: string): Promise<DshInstance | null> {
    return invoke("get_dsh_instance", { tabId });
  },

  /** dsh 是否可用、是否探测到用户自己的 dsh 环境、关联状态。 */
  getEnvironment(): Promise<DshEnvironmentInfo> {
    return invoke("get_dsh_environment");
  },

  /** 关联用户的 dsh 环境：复制进 CC-Panes，之后双向同步。重复调用 = 立即同步一轮。 */
  link(): Promise<DshSyncSummary> {
    return invoke("link_dsh_environment");
  },

  /** 不关联，且不再询问。 */
  decline(): Promise<void> {
    return invoke("decline_dsh_environment");
  },
};
