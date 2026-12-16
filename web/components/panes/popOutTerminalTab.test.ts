import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Tab } from "@/types";

const popOutTab = vi.fn();
const detachOutput = vi.fn();
const detachExit = vi.fn();
vi.mock("@/services", () => ({
  popOutTab: (...args: unknown[]) => popOutTab(...args),
  terminalService: {
    detachOutput: (...args: unknown[]) => detachOutput(...args),
    detachExit: (...args: unknown[]) => detachExit(...args),
  },
}));
const markTabPoppedOut = vi.fn();
vi.mock("@/stores", () => ({
  usePanesStore: { getState: () => ({ isTabPoppedOut: () => false, markTabPoppedOut }) },
}));

import { popOutTerminalTab } from "./popOutTerminalTab";

// 分屏 tab：A 是当前激活的 leaf，B 是另一格。
const tab = {
  id: "tab-1",
  title: "T",
  contentType: "terminal",
  projectPath: "/p",
  sessionId: null,
  activeTerminalPaneId: "leaf-a",
  terminalRootPane: {
    type: "split", id: "s", direction: "horizontal", sizes: [50, 50],
    children: [
      { type: "leaf", id: "leaf-a", sessionId: "A", cliTool: "claude" },
      { type: "leaf", id: "leaf-b", sessionId: "B", cliTool: "codex" },
    ],
  },
} as unknown as Tab;

beforeEach(() => {
  vi.clearAllMocks();
  popOutTab.mockResolvedValue(undefined);
});

describe("popOutTerminalTab", () => {
  it("缺省弹当前激活 leaf（右键菜单语义不变）", async () => {
    await popOutTerminalTab(tab, "pane-1");
    expect(popOutTab).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "A", cliTool: "claude" }));
    expect(detachOutput).toHaveBeenCalledWith("A");
  });

  it("P2-4 指定会话：弹通知指向的那一格，而不是激活的 leaf", async () => {
    await popOutTerminalTab(tab, "pane-1", "B");
    expect(popOutTab).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "B", cliTool: "codex" }));
    expect(detachOutput).toHaveBeenCalledWith("B");
    expect(detachExit).toHaveBeenCalledWith("B");
    expect(markTabPoppedOut).toHaveBeenCalledWith("tab-1");
  });

  it("指定的会话不在本 tab：不弹", async () => {
    await popOutTerminalTab(tab, "pane-1", "ghost");
    expect(popOutTab).not.toHaveBeenCalled();
    expect(markTabPoppedOut).not.toHaveBeenCalled();
  });
});
