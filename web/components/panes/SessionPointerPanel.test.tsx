import "@/i18n";
import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePanesStore } from "@/stores";
import { useSessionOwnershipStore } from "@/stores/useSessionOwnershipStore";
import type { Panel, Tab, TerminalPaneLeaf } from "@/types";
import { SessionPointerPanel, useSessionPointers } from "./SessionPointerPanel";

const focusTab = vi.fn();
vi.mock("@/hooks/useFocusTab", () => ({ focusTab: (...args: unknown[]) => focusTab(...args) }));

const S = "770cae85";

function tab(id: string, fields: Partial<TerminalPaneLeaf>): Tab {
  const leaf: TerminalPaneLeaf = { type: "leaf", id: `${id}-leaf`, sessionId: null, ...fields };
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: "/ws/p",
    sessionId: leaf.sessionId ?? null, terminalRootPane: leaf, activeTerminalPaneId: leaf.id,
  };
}

function install(current: Tab[], other: Tab[]) {
  const panel = (id: string, tabs: Tab[]): Panel => ({ type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "" });
  const first = panel("p1", current);
  usePanesStore.setState({
    rootPane: first, activePaneId: "p1", currentLayoutId: "l1", poppedOutTabs: new Set(), closedTabs: [],
    layouts: [
      { id: "l1", name: "Main", kind: "normal", rootPane: first, activePaneId: "p1" },
      { id: "l2", name: "Other", kind: "normal", rootPane: panel("p2", other), activePaneId: "p2" },
    ],
  });
}

beforeEach(() => {
  focusTab.mockClear();
  useSessionOwnershipStore.setState({ owners: {} });
});

describe("useSessionPointers", () => {
  it("marks the non-owning reference as a pointer and releases it when the owner closes", () => {
    const pointerTab = tab("tab-99e38cb5", { savedSessionId: S, restoring: true });
    install([tab("tab-c386f262", { sessionId: S })], [pointerTab]);
    const { result } = renderHook(() => useSessionPointers(pointerTab));
    expect(result.current.get("tab-99e38cb5-leaf")).toMatchObject({ tabId: "tab-c386f262", layoutName: "Main" });

    // 拥有者关闭：指针格子不再是指针（TerminalView 挂载并接管会话）。
    act(() => install([], [pointerTab]));
    expect(result.current.size).toBe(0);
  });

  it("the owning leaf itself is never a pointer", () => {
    const owner = tab("tab-c386f262", { sessionId: S });
    install([owner], [tab("tab-99e38cb5", { savedSessionId: S, restoring: true })]);
    const { result } = renderHook(() => useSessionPointers(owner));
    expect(result.current.size).toBe(0);
  });
});

describe("SessionPointerPanel", () => {
  it("names the owner location and focuses it on Go", () => {
    render(
      <SessionPointerPanel
        owner={{ tabId: "tab-c386f262", leafId: "l", layoutId: "l1", layoutName: "Main", tabTitle: "claude" }}
        leaf={{ sessionId: null, savedSessionId: S }}
      />,
    );
    expect(screen.getByText(/Main \/ claude/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button"));
    expect(focusTab).toHaveBeenCalledWith("tab-c386f262", expect.objectContaining({ switchAppView: true }));
  });
});
