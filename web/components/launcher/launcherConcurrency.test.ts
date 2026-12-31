import { describe, expect, it } from "vitest";
import type { LayoutEntry, PaneNode, Tab, TerminalPaneLeaf, TerminalStatusInfo } from "@/types";
import { countLocalAiSessionsAtCwd } from "./launcherConcurrency";

function tab(overrides: Partial<Tab> = {}): Tab {
  return {
    id: "tab", title: "Agent", contentType: "terminal", projectId: "project",
    projectPath: "/repo", sessionId: "pty", cliTool: "claude", ...overrides,
  };
}

function panel(tabs: Tab[]): PaneNode {
  return { type: "panel", id: "panel", tabs, activeTabId: tabs[0]?.id ?? "" };
}

function layout(id: string, tabs: Tab[], kind: LayoutEntry["kind"] = "normal"): LayoutEntry {
  return { id, name: id, rootPane: panel(tabs), activePaneId: "panel", kind };
}

function state(tabs: Tab[], extraLayouts: LayoutEntry[] = []) {
  return { layouts: [layout("current", []), ...extraLayouts], currentLayoutId: "current", rootPane: panel(tabs) };
}

function status(sessionId: string, value: TerminalStatusInfo["status"]): TerminalStatusInfo {
  return { sessionId, status: value, updatedAt: 1, lastOutputAt: 1 };
}

describe("countLocalAiSessionsAtCwd", () => {
  it("counts current working copies and other layouts once, excluding starred mirrors", () => {
    const snapshot = state([tab()], [
      layout("background", [tab({ id: "second", sessionId: "other", cliTool: "codex" })]),
      layout("duplicate", [tab()]),
      layout("starred", [tab({ sessionId: "mirror-only" })], "starred"),
    ]);
    expect(countLocalAiSessionsAtCwd(snapshot, new Map(), "/repo/")).toBe(2);
  });

  it("uses every split leaf and its actual cwd without counting stale tab runtime fields", () => {
    const leaves: TerminalPaneLeaf[] = [
      { type: "leaf", id: "first", sessionId: "first", launchExtras: { launchCwd: "/isolated" } },
      { type: "leaf", id: "second", sessionId: "second", workspacePath: "/workspace" },
      { type: "leaf", id: "third", sessionId: "third" },
    ];
    const snapshot = state([tab({ terminalRootPane: {
      type: "split", id: "split", direction: "horizontal", children: leaves, sizes: [34, 33, 33],
    } })]);
    for (const cwd of ["/repo", "/isolated", "/workspace"]) {
      expect(countLocalAiSessionsAtCwd(snapshot, new Map(), cwd)).toBe(1);
    }
  });

  it.each<Partial<Tab>>([
    { contentType: "agent-chat" }, { cliTool: "none", launchClaude: true },
    { cliTool: undefined, launchClaude: false }, { disconnected: true },
    { ssh: { machineId: "host" } as Tab["ssh"] }, { wsl: { remotePath: "/repo" } },
    { sessionId: null }, { projectPath: "/other" },
  ])("excludes inactive, remote, shell or unrelated terminal %j", (overrides) => {
    expect(countLocalAiSessionsAtCwd(state([tab(overrides)]), new Map(), "/repo")).toBe(0);
  });

  it("excludes exited sessions and requires a live status for saved sessions", () => {
    const snapshot = state([
      tab(), tab({ id: "saved", sessionId: null, savedSessionId: "saved" }),
      tab({ id: "stale", sessionId: null, savedSessionId: "stale" }),
    ]);
    const statuses = new Map([["pty", status("pty", "exited")], ["saved", status("saved", "idle")]]);
    expect(countLocalAiSessionsAtCwd(snapshot, statuses, "/repo")).toBe(1);
  });

  it.each(["ssh", "wsl"])("excludes %s status when remote launch metadata is missing", (runtimeKind) => {
    const statuses = new Map([["pty", { ...status("pty", "idle"), runtimeKind }]]);
    expect(countLocalAiSessionsAtCwd(state([tab()]), statuses, "/repo")).toBe(0);
  });

  it.each(["local", null, undefined])("counts local sessions with runtime kind %s", (runtimeKind) => {
    const statuses = new Map([["pty", { ...status("pty", "idle"), runtimeKind }]]);
    expect(countLocalAiSessionsAtCwd(state([tab()]), statuses, "/repo")).toBe(1);
  });

  it("supports legacy Claude flags and normalized Windows paths", () => {
    const snapshot = state([tab({ cliTool: undefined, launchClaude: true, projectPath: "C:\\Repo\\App" })]);
    expect(countLocalAiSessionsAtCwd(snapshot, new Map(), "c:/repo/app/")).toBe(1);
    expect(countLocalAiSessionsAtCwd(snapshot, new Map(), "")).toBe(0);
  });

  it("honours leaf-specific shell and remote settings", () => {
    const snapshot = state([tab({ terminalRootPane: {
      type: "leaf", id: "leaf", sessionId: "pty", cliTool: "none",
    } })]);
    expect(countLocalAiSessionsAtCwd(snapshot, new Map(), "/repo")).toBe(0);
    snapshot.rootPane = panel([tab({ terminalRootPane: {
      type: "leaf", id: "leaf", sessionId: "pty", wsl: { remotePath: "/repo" },
    } })]);
    expect(countLocalAiSessionsAtCwd(snapshot, new Map(), "/repo")).toBe(0);
  });
});
