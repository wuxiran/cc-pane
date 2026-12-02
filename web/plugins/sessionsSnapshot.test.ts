import { describe, expect, it } from "vitest";
import type { TerminalStatusInfo, TerminalStatusType } from "@/types";
import { buildSessionsSnapshot, sameSnapshot } from "./sessionsSnapshot";

const info = (sessionId: string, status: TerminalStatusType): TerminalStatusInfo => ({
  sessionId,
  status,
  lastOutputAt: 0,
  updatedAt: 0,
});

const tabs: Record<string, { tabId: string; title: string; projectPath: string }> = {
  s1: { tabId: "t1", title: "api", projectPath: "/w/api" },
  s2: { tabId: "t2", title: "web", projectPath: "/w/web" },
  s3: { tabId: "t3", title: "ios", projectPath: "/w/ios" },
};

describe("buildSessionsSnapshot", () => {
  it("maps statuses, counts them and picks the most urgent", () => {
    const statuses = new Map([
      ["s1", info("s1", "thinking")],
      ["s2", info("s2", "idle")],
      ["s3", info("s3", "waitingInput")],
      ["gone", info("gone", "exited")],
    ]);
    const snap = buildSessionsSnapshot(statuses, {}, (id) => tabs[id] ?? null);
    expect(snap.state).toBe("needsInput");
    expect(snap.counts).toEqual({ idle: 1, running: 1, needsInput: 1, ready: 0, blocked: 0 });
    expect(snap.sessions.map((s) => [s.sessionId, s.state, s.title])).toEqual([
      ["s1", "running", "api"],
      ["s2", "idle", "web"],
      ["s3", "needsInput", "ios"],
    ]);
  });

  it("treats an idle session whose tab has a completed mark as ready", () => {
    const statuses = new Map([["s2", info("s2", "idle")]]);
    const snap = buildSessionsSnapshot(statuses, { t2: { reason: "completed", at: 1 } }, (id) => tabs[id] ?? null);
    expect(snap.state).toBe("ready");
    // 找不到标签的会话照常列出，只是没有 ready
    const orphan = buildSessionsSnapshot(new Map([["x", info("x", "idle")]]), { t2: { reason: "completed", at: 1 } }, () => null);
    expect(orphan.sessions[0]).toMatchObject({ state: "idle", tabId: null, title: null });
  });

  it("errors outrank running and ready", () => {
    const statuses = new Map([
      ["s1", info("s1", "toolRunning")],
      ["s2", info("s2", "error")],
    ]);
    expect(buildSessionsSnapshot(statuses, {}, (id) => tabs[id] ?? null).state).toBe("blocked");
  });

  it("sameSnapshot ignores irrelevant changes but sees status flips", () => {
    const tabOf = (id: string) => tabs[id] ?? null;
    const a = buildSessionsSnapshot(new Map([["s1", info("s1", "thinking")]]), {}, tabOf);
    const b = buildSessionsSnapshot(new Map([["s1", { ...info("s1", "thinking"), lastOutputAt: 99 }]]), {}, tabOf);
    const c = buildSessionsSnapshot(new Map([["s1", info("s1", "toolRunning")]]), {}, tabOf);
    expect(sameSnapshot(a, b)).toBe(true);
    expect(sameSnapshot(a, c)).toBe(false);
  });
});
