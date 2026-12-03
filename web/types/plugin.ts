// 界面插件（docs/101 方案 A）。字段与 Rust `cc_panes_core::services::plugin_service` 对应。

export interface PluginLocale {
  name?: string;
  description?: string;
}

export interface PluginManifest {
  id: string;
  apiVersion: number;
  name: string;
  version: string;
  description: string;
  author: string;
  repository?: string;
  permissions: string[];
  locales: Record<string, PluginLocale>;
  entries: { web: string; styles: string[] };
}

export type PluginSource = "installed" | "example";

export interface PluginInfo {
  id: string;
  source: PluginSource;
  manifest: PluginManifest | null;
  enabled: boolean;
  /** 清单坏了、接口版本太新等；有值时不加载。 */
  error: string | null;
  dir: string;
}

/** 宿主支持的最高插件接口版本，与 Rust `PLUGIN_HOST_API_VERSION` 同步。 */
export const PLUGIN_HOST_API_VERSION = 1;

/** 挂载点。新增时同步 docs/plugins.md。 */
export type PluginSlotName = "app.overlay" | "statusbar.item";

/** 会话在插件眼里的状态，按紧急程度：needsInput > blocked > ready > running > idle。 */
export type PluginSessionState = "idle" | "running" | "needsInput" | "ready" | "blocked";

export interface PluginSessionView {
  sessionId: string;
  /** 原始终端状态（thinking / toolRunning / waitingInput / error …）。 */
  status: string;
  state: PluginSessionState;
  tabId: string | null;
  title: string | null;
  projectPath: string | null;
}

export interface PluginSessionsSnapshot {
  /** 所有会话里最急的那个状态。 */
  state: PluginSessionState;
  counts: Record<PluginSessionState, number>;
  sessions: PluginSessionView[];
}
