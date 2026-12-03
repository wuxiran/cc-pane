import { describe, expect, it } from "vitest";
import { buildTablessRows } from "./TablessSessionsSection";
import type { LaunchRecord } from "@/services/historyService";
import type { TerminalStatusInfo } from "@/types";

const status = (sessionId: string, state: TerminalStatusInfo["status"]): TerminalStatusInfo => ({
  sessionId, status: state, lastOutputAt: 1, updatedAt: 1,
});

const record: LaunchRecord = {
  id: 955, projectId: "ios-5ee6", projectName: "sub2api-product", projectPath: "/ws/sub2api-product",
  launchedAt: "2026-12-03T23:12:45Z", ptySessionId: "pty-phone", resumeSessionId: "conv", cliTool: "claude",
  runtimeKind: "local", workspaceName: "sub2api-product",
};

describe("buildTablessRows", () => {
  it("titles a phone-started PTY from the session index via its launch record's resume id", () => {
    const rows = buildTablessRows(
      [status("pty-phone", "thinking")],
      new Map([["pty-phone", record]]),
      {},
      new Map([["conv", { title: "group priority", firstPrompt: "", cliTool: "claude", mtimeMs: 1 }]]),
    );
    expect(rows).toEqual([expect.objectContaining({
      sessionId: "pty-phone", title: "group priority", meta: "sub2api-product · Claude", busy: true, record,
    })]);
  });

  it("falls back to project · CLI when the conversation has no indexed title yet", () => {
    const rows = buildTablessRows([status("pty-phone", "idle")], new Map([["pty-phone", record]]), {}, new Map());
    expect(rows[0].title).toBe("sub2api-product · Claude");
    expect(rows[0].busy).toBe(false);
  });
});
