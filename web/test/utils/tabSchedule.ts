import type { TabSchedule } from "@/types/tabSchedule";

export function makeTabSchedule(overrides: Partial<TabSchedule> = {}): TabSchedule {
  return {
    id: "ts-1", tabId: "tab-1", tabTitle: "Tab", tabKind: "terminal", paneId: null, sessionId: null,
    projectPath: "/repo", cliTool: "claude", name: null, prompt: "check CI",
    rule: { kind: "interval", every: 30, unit: "minutes", days: [] },
    options: { missed: "catch_up", overlap: "skip" },
    enabled: true, nextRunAt: "2026-12-30T10:00:00.000Z", queuedFor: null, runRequestedAt: null, lastRunAt: null,
    runCount: 0, closedAt: null, createdBy: "user", createdAt: "", updatedAt: "", active: true, summary: "", recentRuns: [],
    ...overrides,
  };
}
