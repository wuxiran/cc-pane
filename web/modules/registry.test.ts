import { beforeEach, describe, expect, it } from "vitest";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useDockChatStore } from "@/stores/useDockChatStore";
import { useRightDockStore } from "@/stores/useRightDockStore";
import { useDialogStore } from "@/stores/useDialogStore";
import { useAiPanelStore } from "@/stores/useAiPanelStore";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskBinding } from "@/types";
import {
  MODULE_IDS,
  MODULE_CONSUMERS,
  MODULE_REGISTRY,
  type ModuleBadgeContext,
} from "./registry";

function binding(status: TaskBinding["status"]): TaskBinding {
  return { status } as TaskBinding;
}

function badgeContext(...statuses: TaskBinding["status"][]): ModuleBadgeContext {
  return { bindings: statuses.map(binding) };
}

describe("module registry", () => {
  beforeEach(() => {
    useActivityBarStore.setState({
      activeView: "explorer",
      sidebarVisible: true,
      appViewMode: "home",
      orchestrationOverlayOpen: false,
    });
    useRightDockStore.setState({
      visible: false,
      activeView: "git",
    });
  });

  it("defines the v1 module list once with compatible defaults", () => {
    expect(MODULE_IDS).toEqual([
      "workbench",
      "ssh",
      "orchestration",
      "todo",
      "aiPanel",
      "sessionHistory",
    ]);
    expect(MODULE_REGISTRY.map((module) => module.id)).toEqual(MODULE_IDS);
    expect(MODULE_REGISTRY).toHaveLength(6);
    expect(MODULE_REGISTRY.every((module) => module.minimal === false)).toBe(true);
    expect(MODULE_REGISTRY.find((module) => module.id === "aiPanel")?.defaultPosition)
      .toBe("rightDock");
    expect(MODULE_REGISTRY.find((module) => module.id === "orchestration")?.defaultPosition)
      .toBe("rightDock");
  });

  it("declares the presentation shape with orchestration fixed to the right dock", () => {
    expect(MODULE_REGISTRY.map(({ id, surfaces }) => [id, surfaces])).toEqual([
      ["workbench", ["activityBar", "rightDock"]],
      ["ssh", ["activityBar", "rightDock"]],
      ["orchestration", ["rightDock", "overlay"]],
      ["todo", ["activityBar", "rightDock", "fullscreen"]],
      ["aiPanel", ["rightDock", "dialog"]],
      ["sessionHistory", ["activityBar", "rightDock", "commandPalette", "settings"]],
    ]);
  });

  it("lets session history reach the activity bar without moving it there by default", () => {
    const history = MODULE_REGISTRY.find((module) => module.id === "sessionHistory");

    expect(history?.surfaces).toContain("activityBar");
    // 默认位置刻意不动：入口由用户经活动栏的 `+` 自行添加，不擅自改已有布局。
    expect(history?.defaultPosition).toBe("rightDock");
  });

  it("shares one registry instance across every entry consumer", () => {
    expect(Object.keys(MODULE_CONSUMERS)).toEqual([
      "activityBar",
      "contextMenu",
      "rightDock",
      "settings",
      "commandPalette",
    ]);
    expect(Object.values(MODULE_CONSUMERS).every((modules) => modules === MODULE_REGISTRY)).toBe(true);
  });

  it("keeps the orchestration badge source in its module declaration", () => {
    const orchestration = MODULE_REGISTRY.find((module) => module.id === "orchestration");

    expect(orchestration?.badge?.(badgeContext("running", "waiting"))).toEqual({
      tone: "blue",
      value: 2,
    });
    expect(orchestration?.badge?.(badgeContext("running", "failed"))).toEqual({
      tone: "red",
    });
    expect(orchestration?.badge?.(badgeContext("completed"))).toBeUndefined();
  });

  it("declares an amber unread badge for AI panels", () => {
    const aiPanel = MODULE_REGISTRY.find((module) => module.id === "aiPanel");

    expect(aiPanel?.badge?.({ bindings: [], aiPanelUnreadCount: 2 })).toEqual({
      tone: "amber",
      value: 2,
    });
    expect(aiPanel?.badge?.({ bindings: [], aiPanelUnreadCount: 0 })).toBeUndefined();
  });

  it("opens hidden modules through their existing views", () => {
    MODULE_REGISTRY.find((module) => module.id === "orchestration")?.open("hidden");
    expect(useActivityBarStore.getState().orchestrationOverlayOpen).toBe(false);
    expect(useRightDockStore.getState()).toMatchObject({
      visible: true,
      activeView: "orchestration",
    });

    MODULE_REGISTRY.find((module) => module.id === "todo")?.open("hidden");
    expect(useActivityBarStore.getState().appViewMode).toBe("todo");
  });

  it("opens orchestration in the right dock and closes any existing overlay", () => {
    useActivityBarStore.setState({ orchestrationOverlayOpen: true });

    MODULE_REGISTRY.find((module) => module.id === "orchestration")?.open("rightDock");

    expect(useActivityBarStore.getState().orchestrationOverlayOpen).toBe(false);
    expect(useRightDockStore.getState()).toMatchObject({
      visible: true,
      activeView: "orchestration",
    });
  });

  it("opens ssh in its selected host surface", () => {
    const ssh = MODULE_REGISTRY.find((module) => module.id === "ssh");

    ssh?.open("activityBar");
    expect(useActivityBarStore.getState()).toMatchObject({
      activeView: "ssh",
      appViewMode: "panes",
      sidebarVisible: true,
    });

    ssh?.open("rightDock");
    expect(useRightDockStore.getState()).toMatchObject({
      activeView: "ssh",
      visible: true,
    });

    ssh?.open("hidden");
    expect(useActivityBarStore.getState()).toMatchObject({
      activeView: "ssh",
      appViewMode: "panes",
      sidebarVisible: true,
    });
  });

  it("opens the workbench canvas in the main area (via home) or in the right dock", () => {
    const workbench = MODULE_REGISTRY.find((module) => module.id === "workbench");
    expect(workbench?.defaultPosition).toBe("activityBar");

    useActivityBarStore.setState({ appViewMode: "panes" });
    useWorkbenchStore.setState({ homeMode: "overview" });
    workbench?.open("activityBar");
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
    expect(useWorkbenchStore.getState().homeMode).toBe("workbench");

    // 已经在看工作台：再点一次回到分屏
    workbench?.open("activityBar");
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");

    workbench?.open("hidden");
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
    // 命令面板（hidden）入口永远是「打开」：已经在看工作台时不会被关回分屏
    workbench?.open("hidden");
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
    expect(useWorkbenchStore.getState().homeMode).toBe("workbench");

    useActivityBarStore.setState({ appViewMode: "panes" });
    workbench?.open("rightDock");
    expect(useRightDockStore.getState()).toMatchObject({ visible: true, activeView: "workbench" });
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });

  it("opens AI panels in right dock or dialog surfaces", () => {
    useAiPanelStore.setState({
      panels: [],
      activePanelId: null,
      unreadPanelIds: ["panel-1"],
    });
    useDialogStore.setState({ aiPanelOpen: false });
    const aiPanel = MODULE_REGISTRY.find((module) => module.id === "aiPanel");

    aiPanel?.open("rightDock");
    expect(useRightDockStore.getState()).toMatchObject({ visible: true, activeView: "aiPanel" });

    aiPanel?.open("hidden");
    expect(useDialogStore.getState().aiPanelOpen).toBe(true);
  });

  it("opens session history as the terminal page of the dock chat history from every entry surface", () => {
    const history = MODULE_REGISTRY.find((module) => module.id === "sessionHistory");

    history?.open("rightDock");
    expect(useRightDockStore.getState()).toMatchObject({ visible: true, activeView: "chat" });
    expect(useDockChatStore.getState()).toMatchObject({ historyOpen: true, historyTab: "terminal" });

    useRightDockStore.setState({ visible: false, activeView: "git" });
    useDockChatStore.setState({ historyOpen: false, historyTab: "chat" });
    history?.open("hidden");
    expect(useRightDockStore.getState()).toMatchObject({ visible: true, activeView: "chat" });
    expect(useDockChatStore.getState()).toMatchObject({ historyOpen: true, historyTab: "terminal" });
  });
});
