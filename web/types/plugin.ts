// 界面插件（docs/101 方案 A）。字段与 Rust `cc_panes_core::services::plugin_service` 对应。
import type { ComponentType } from "react";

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
  /** 已装插件随包也带了一份且版本不同时：随包那份的版本（可一键更新）。 */
  bundledVersion?: string;
}

/** 宿主支持的最高插件接口版本，与 Rust `PLUGIN_HOST_API_VERSION` 同步。 */
export const PLUGIN_HOST_API_VERSION = 2;

/** 权限词表，与 Rust `KNOWN_PLUGIN_PERMISSIONS` 同步。 */
export const PLUGIN_PERMISSIONS = ["ui", "sessions", "layout", "data", "llm", "files", "workspaces", "launch", "fs"] as const;
export type PluginPermission = (typeof PLUGIN_PERMISSIONS)[number];

/**
 * 组件挂载点（`host.register(slot, Component)`）。新增时同步 docs/plugins.md 和 plugins/types/host.d.ts。
 * 活动栏全屏视图走单独的 `host.register("activitybar.view", spec)`。
 */
export type PluginSlotName = "app.overlay" | "statusbar.item" | "app.background" | "panes.overlay";

/** 插件的活动栏全屏视图。 */
export interface PluginViewSpec {
  /** 插件内唯一，小写字母 / 数字 / -。 */
  id: string;
  /** lucide 图标名（见 docs/plugins.md 里的列表，如 "Clapperboard"）或一段 `<svg …>` 字符串。 */
  icon: string;
  title: { zh: string; en: string };
  component: ComponentType<object>;
}

/** 插件视图在 appViewMode 里的名字。 */
export type PluginViewMode = `plugin:${string}:${string}`;

export function pluginViewMode(pluginId: string, viewId: string): PluginViewMode {
  return `plugin:${pluginId}:${viewId}`;
}

export interface PluginRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** `host.layout` 快照里的一个窗格。 */
export interface PluginLayoutPane {
  paneId: string;
  /** 窗格当前显示的标签。 */
  tabId: string | null;
  /** 当前标签的终端会话（不是终端时为 null）。 */
  sessionId: string | null;
  /** 当前标签的标题。 */
  title: string | null;
  /** 当前标签是谁派生的（编排派发的子任务）。 */
  parentTabId: string | null;
  /** 相对 `container` 左上角的位置。 */
  rect: PluginRect;
  focused: boolean;
  /** 原始终端状态（thinking / waitingInput …）；没有会话时为 "none"。 */
  status: string;
}

/** 窗格之间的父子连线（编排派发关系），canvas 模式画管道用的同一份数据。 */
export interface PluginLayoutEdge {
  fromPaneId: string;
  toPaneId: string;
}

export interface PluginLayoutSnapshot {
  /** 分屏区域是否在显示（主区在 panes、且不是 canvas 模式）。 */
  visible: boolean;
  /** 分屏区域在窗口里的位置（视口坐标）。 */
  container: PluginRect;
  panes: PluginLayoutPane[];
  edges: PluginLayoutEdge[];
}

/** `host.layout.onPipeEvent` 的事件：与 canvas 监听的 `orchestration-pipe-event` 同一份载荷，外加解析出的窗格。 */
export interface PluginPipeEvent {
  schemaVersion: number;
  eventId: string;
  correlationId: string;
  attempt?: number;
  sequence: number;
  workspaceId: string;
  kind: "dispatch" | "message" | "report";
  phase: "queued" | "flowing" | "delivered" | "failed";
  fromBinding?: string;
  toBinding?: string;
  fromSession?: string;
  toSession?: string;
  summary: string;
  reason?: string;
  createdAt: string;
  fromPaneId: string | null;
  toPaneId: string | null;
}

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
