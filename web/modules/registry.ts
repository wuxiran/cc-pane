import {
  History,
  MonitorSmartphone,
  ListTodo,
  Bell,
  Network,
  Workflow,
  type LucideIcon,
} from "lucide-react";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useAiPanelStore } from "@/stores/useAiPanelStore";
import { useDialogStore } from "@/stores/useDialogStore";
import { useDockChatStore } from "@/stores/useDockChatStore";
import { useRightDockStore } from "@/stores/useRightDockStore";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskBinding } from "@/types";

// `ssh` 是「设备」模块：SSH 主机与其他电脑上的 CC-Panes 合并后的唯一入口（0.12.23 起不再有独立的 devices 模块）。
// `workbench` 是工作台画布的独立入口：与首页（House）共用同一块画布，可放活动栏或右侧面板。
export const MODULE_IDS = [
  "workbench",
  "ssh",
  "orchestration",
  "todo",
  "aiPanel",
  "sessionHistory",
] as const;

export type ModuleId = (typeof MODULE_IDS)[number];
export type ModulePosition = "activityBar" | "rightDock" | "hidden";
export type ModuleSurface =
  | "activityBar"
  | "rightDock"
  | "settings"
  | "commandPalette"
  | "dialog"
  | "overlay"
  | "fullscreen";
export type ModuleBadge = number | { tone: "red" | "blue" | "amber"; value?: number };

export interface ModuleBadgeContext {
  bindings: readonly TaskBinding[];
  aiPanelUnreadCount?: number;
}

export type BadgeSource = (context: ModuleBadgeContext) => ModuleBadge | undefined;

export interface ModuleDef {
  id: ModuleId;
  icon: LucideIcon;
  titleKey: string;
  surfaces: readonly ModuleSurface[];
  defaultPosition: ModulePosition;
  open: (position: ModulePosition) => void;
  badge?: BadgeSource;
  minimal: boolean;
  configurable?: boolean;
}

/**
 * 工作台：放在右侧面板时在面板里显示画布；否则（活动栏 / 隐藏后的命令面板入口）在主区打开首页的
 * 工作台画布——复用首页那一层而不是另起一个主区视图，主区里永远只有一块画布。
 * 只有活动栏图标是开关（再点一次回到分屏）；命令面板等入口（"hidden"）永远是「打开」。
 */
function openWorkbench(position: ModulePosition) {
  if (position === "rightDock") {
    useRightDockStore.setState({ visible: true, activeView: "workbench" });
    return;
  }
  const activity = useActivityBarStore.getState();
  const workbench = useWorkbenchStore.getState();
  if (position === "activityBar" && activity.appViewMode === "home" && workbench.homeMode === "workbench") {
    activity.setAppViewMode("panes");
    return;
  }
  workbench.setHomeMode("workbench");
  activity.setAppViewMode("home");
}

function openSsh(position: ModulePosition) {
  if (position === "rightDock") {
    useRightDockStore.setState({ visible: true, activeView: "ssh" });
    return;
  }
  if (position === "activityBar") {
    useActivityBarStore.getState().toggleView("ssh");
    return;
  }
  useActivityBarStore.setState({
    activeView: "ssh",
    sidebarVisible: true,
    appViewMode: "panes",
    orchestrationOverlayOpen: false,
  });
}

function openOrchestration(_position: ModulePosition) {
  const activity = useActivityBarStore.getState();
  activity.closeOrchestrationOverlay();
  useRightDockStore.setState({ visible: true, activeView: "orchestration" });
}

function openTodo(position: ModulePosition) {
  const activity = useActivityBarStore.getState();
  if (position === "activityBar") {
    activity.toggleTodoMode();
    return;
  }
  useActivityBarStore.setState({
    appViewMode: "todo",
    sidebarVisible: true,
    orchestrationOverlayOpen: false,
  });
}

function openAiPanel(position: ModulePosition) {
  if (position === "rightDock") {
    useRightDockStore.setState({ visible: true, activeView: "aiPanel" });
  } else {
    useDialogStore.getState().openAiPanel();
  }
  useAiPanelStore.getState().markActiveRead();
}

/** 会话历史已并进右侧面板对话的历史面板（「终端会话」页）。 */
function openSessionHistory() {
  useRightDockStore.setState({ visible: true, activeView: "chat" });
  useDockChatStore.getState().openHistory("terminal");
}

function orchestrationBadge({ bindings }: ModuleBadgeContext): ModuleBadge | undefined {
  if (bindings.some((binding) => binding.status === "failed")) {
    return { tone: "red" };
  }
  const activeCount = bindings.filter(
    (binding) => binding.status === "running" || binding.status === "waiting",
  ).length;
  return activeCount > 0 ? { tone: "blue", value: activeCount } : undefined;
}

function aiPanelBadge({ aiPanelUnreadCount = 0 }: ModuleBadgeContext): ModuleBadge | undefined {
  return aiPanelUnreadCount > 0
    ? { tone: "amber", value: aiPanelUnreadCount }
    : undefined;
}

export const MODULE_REGISTRY: readonly ModuleDef[] = [
  {
    id: "workbench",
    icon: Workflow,
    titleKey: "moduleNames.workbench",
    surfaces: ["activityBar", "rightDock"],
    defaultPosition: "activityBar",
    open: openWorkbench,
    minimal: false,
  },
  {
    id: "ssh",
    icon: MonitorSmartphone,
    titleKey: "moduleNames.ssh",
    surfaces: ["activityBar", "rightDock"],
    defaultPosition: "activityBar",
    open: openSsh,
    minimal: false,
  },
  {
    id: "orchestration",
    icon: Network,
    titleKey: "moduleNames.orchestration",
    surfaces: ["rightDock", "overlay"],
    defaultPosition: "rightDock",
    open: openOrchestration,
    badge: orchestrationBadge,
    minimal: false,
    configurable: false,
  },
  {
    id: "todo",
    icon: ListTodo,
    titleKey: "moduleNames.todo",
    surfaces: ["activityBar", "rightDock", "fullscreen"],
    defaultPosition: "activityBar",
    open: openTodo,
    minimal: false,
  },
  {
    id: "aiPanel",
    icon: Bell,
    titleKey: "moduleNames.aiPanel",
    surfaces: ["rightDock", "dialog"],
    defaultPosition: "rightDock",
    open: openAiPanel,
    badge: aiPanelBadge,
    minimal: false,
  },
  {
    id: "sessionHistory",
    icon: History,
    titleKey: "moduleNames.sessionHistory",
    surfaces: ["activityBar", "rightDock", "commandPalette", "settings"],
    defaultPosition: "rightDock",
    open: openSessionHistory,
    minimal: false,
  },
];

export const MODULE_CONSUMERS = {
  activityBar: MODULE_REGISTRY,
  contextMenu: MODULE_REGISTRY,
  rightDock: MODULE_REGISTRY,
  settings: MODULE_REGISTRY,
  commandPalette: MODULE_REGISTRY,
} as const;
