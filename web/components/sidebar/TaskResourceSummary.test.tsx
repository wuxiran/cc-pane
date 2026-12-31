import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { useResourcePopoverStore } from "@/stores/useResourcePopoverStore";
import type { TerminalStatusInfo } from "@/types";
import type { TerminalRowWithWorkspace } from "./workspaceTerminals";
import { collectTaskResourceSignals } from "./taskResourceSignals";
import TaskResourceSummary from "./TaskResourceSummary";

function row(overrides: Partial<TerminalRowWithWorkspace> = {}): TerminalRowWithWorkspace {
  return {
    tabId: "tab", layoutId: "layout", kind: "terminal", title: "Claude task",
    titleRenamed: false, firstPrompt: null, sessionTitle: null, pinned: false,
    status: "idle", toolName: null, oscProgress: null, sessionCount: 1,
    projectName: "repo", engines: [], lastActivityAt: null, primarySessionId: "pty",
    workspaceId: null, projectPath: "/repo", sessionIds: ["pty"], ...overrides,
  };
}

function status(overrides: Partial<TerminalStatusInfo> = {}): TerminalStatusInfo {
  return { sessionId: "pty", status: "idle", updatedAt: 1, lastOutputAt: 1, ...overrides };
}

beforeEach(() => useResourcePopoverStore.setState({ open: false, highlightSessionId: null }));

describe("collectTaskResourceSignals", () => {
  it("counts split sessions across layouts and deduplicates shared PTYs", () => {
    const rows = [row({ sessionIds: ["first", "second"] }), row({ tabId: "mirror", sessionIds: ["first"] })];
    const statuses = new Map([
      ["first", status({ sessionId: "first", heavyQueue: { position: 2, total: 3 } })],
      ["second", status({ sessionId: "second", heavyQueue: { position: 3, total: 3 } })],
    ]);
    expect(collectTaskResourceSignals(rows, statuses).queued.map((signal) => signal.sessionId)).toEqual(["first", "second"]);
  });

  it("keeps independent alerts for the same session and reports unsupported policies", () => {
    const statuses = new Map([["pty", status({
      heavyQueue: { position: 1, total: 1 }, jobMemoryWarning: { bytes: 100, limitBytes: 80, at: 1 },
      resourcePolicy: { outcome: "unsupported", reason: "unsupported platform", lowerPriority: false, ecoQos: false },
    })]]);
    const signals = collectTaskResourceSignals([row()], statuses);
    expect(signals.queued).toHaveLength(1);
    expect(signals.memory).toHaveLength(1);
    expect(signals.policy[0].reason).toBe("unsupported platform");
  });

  it("ignores exited, absent and Agent sessions without inventing missing telemetry", () => {
    const statuses = new Map([["pty", status({ status: "exited", heavyQueue: { position: 1, total: 1 } })]]);
    expect(collectTaskResourceSignals([row(), row({ kind: "agent-chat" })], statuses)).toEqual({ queued: [], memory: [], policy: [] });
    expect(collectTaskResourceSignals([row()], new Map())).toEqual({ queued: [], memory: [], policy: [] });
    expect(collectTaskResourceSignals([row()], new Map([["pty", status()]]))).toEqual({ queued: [], memory: [], policy: [] });
  });

  it.each([{ position: 0, total: 1 }, { position: 2, total: 1 }, { position: 1.5, total: 3 }])("ignores malformed queue telemetry %j", (heavyQueue) => {
    expect(collectTaskResourceSignals([row()], new Map([["pty", status({ heavyQueue })]])).queued).toEqual([]);
  });

  it("supports legacy rows with only the primary session and ignores applied policies", () => {
    const statuses = new Map([["pty", status({
      heavyQueue: { position: 1, total: 2 },
      resourcePolicy: { outcome: "applied", lowerPriority: true, ecoQos: true },
    })]]);
    const signals = collectTaskResourceSignals([row({ sessionIds: undefined })], statuses);
    expect(signals.queued).toHaveLength(1);
    expect(signals.policy).toHaveLength(0);
  });
});

describe("TaskResourceSummary", () => {
  it("shows queue position and opens the existing resource manager at the affected session", () => {
    render(<TaskResourceSummary rows={[row()]} statuses={new Map([["pty", status({ heavyQueue: { position: 2, total: 4 } })]])} />);
    const button = screen.getByRole("button", { name: "1 个排队" });
    expect(button).toHaveAttribute("title", "Claude task · 排队 2 / 4");
    expect(useResourcePopoverStore.getState().open).toBe(false);
    fireEvent.click(button);
    expect(useResourcePopoverStore.getState()).toMatchObject({ open: true, highlightSessionId: "pty" });
  });

  it("shows memory and policy alerts, then removes them when live state clears", () => {
    const { rerender } = render(<TaskResourceSummary rows={[row()]} statuses={new Map([["pty", status({
      jobMemoryWarning: { bytes: 100, limitBytes: 80, at: 1 },
      resourcePolicy: { outcome: "degraded", reason: "scope unavailable", lowerPriority: true, ecoQos: false },
    })]])} />);
    expect(screen.getByRole("button", { name: "1 个内存告警" })).toBeInTheDocument();
    const policy = screen.getByRole("button", { name: "1 个资源策略未完全生效" });
    expect(policy.title).toContain("scope unavailable");
    fireEvent.click(policy);
    expect(useResourcePopoverStore.getState().highlightSessionId).toBe("pty");
    rerender(<TaskResourceSummary rows={[row()]} statuses={new Map([["pty", status()]])} />);
    expect(screen.queryByRole("group")).not.toBeInTheDocument();
  });
});
