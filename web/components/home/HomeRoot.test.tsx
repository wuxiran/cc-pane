import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import HomeRoot from "./HomeRoot";
import { isWorkbenchShownInDock } from "@/components/workbench/workbenchDock";
import { createDefaultModulePreferences, useModulePrefsStore } from "@/stores/useModulePrefsStore";
import { useRightDockStore } from "@/stores/useRightDockStore";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";

vi.mock("@/components/workbench/WorkbenchView", () => ({
  default: () => <div data-testid="home-workbench-view" />,
}));
vi.mock("./HomeDashboard", () => ({
  default: () => <div data-testid="home-overview" />,
}));

function dockWorkbench() {
  const preferences = createDefaultModulePreferences();
  useModulePrefsStore.setState({ preferences: { ...preferences, workbench: { enabled: true, position: "rightDock" } } });
}

describe("HomeRoot × 右侧面板工作台", () => {
  beforeEach(() => {
    useModulePrefsStore.setState({ preferences: createDefaultModulePreferences() });
    useRightDockStore.setState({ visible: false, activeView: "chat" });
    useWorkbenchStore.setState({ homeMode: "workbench" });
  });

  it("只有工作台挂在右坞、面板展开且正显示它时才算在右坞里", () => {
    const docked = { ...createDefaultModulePreferences(), workbench: { enabled: true, position: "rightDock" as const } };
    expect(isWorkbenchShownInDock({ visible: true, activeView: "workbench" }, docked)).toBe(true);
    expect(isWorkbenchShownInDock({ visible: false, activeView: "workbench" }, docked)).toBe(false);
    expect(isWorkbenchShownInDock({ visible: true, activeView: "git" }, docked)).toBe(false);
    expect(isWorkbenchShownInDock({ visible: true, activeView: "workbench" }, createDefaultModulePreferences())).toBe(false);
    expect(isWorkbenchShownInDock(
      { visible: true, activeView: "workbench" },
      { ...docked, workbench: { enabled: false, position: "rightDock" } },
    )).toBe(false);
  });

  it("平时首页挂画布", async () => {
    render(<HomeRoot onOpenTerminal={vi.fn()} />);
    expect(await screen.findByTestId("home-workbench-view")).toBeInTheDocument();
  });

  it("右坞正显示工作台时首页只放占位（画布同一时刻只挂一份），点「在这里显示」挂回来", async () => {
    dockWorkbench();
    useRightDockStore.setState({ visible: true, activeView: "workbench" });
    render(<HomeRoot onOpenTerminal={vi.fn()} />);

    expect(screen.getByTestId("workbench-in-dock-placeholder")).toBeInTheDocument();
    expect(screen.queryByTestId("home-workbench-view")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("workbench-move-out-of-dock"));
    expect(useRightDockStore.getState().activeView).toBe("chat");
    expect(await screen.findByTestId("home-workbench-view")).toBeInTheDocument();
  });

  it("概览模式不受右坞影响", () => {
    dockWorkbench();
    useRightDockStore.setState({ visible: true, activeView: "workbench" });
    useWorkbenchStore.setState({ homeMode: "overview" });
    render(<HomeRoot onOpenTerminal={vi.fn()} />);
    expect(screen.getByTestId("home-overview")).toBeInTheDocument();
  });
});
