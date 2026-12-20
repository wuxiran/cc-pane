import { describe, expect, it, vi } from "vitest";
import { runScheduleFire, type ScheduleRunnerDeps } from "./scheduleRunner";
import type { ScheduleFire } from "@/types/workbenchSchedule";
import type { OpenTerminalOptions } from "@/types";

vi.mock("@/services/terminalService", () => ({ terminalService: { submitToSession: vi.fn() } }));
vi.mock("@/services/workbenchScheduleService", () => ({ workbenchScheduleService: { reportRun: vi.fn() } }));

function fire(overrides: Partial<ScheduleFire> = {}): ScheduleFire {
  return {
    runId: "run-1",
    scheduleId: "ws-1",
    taskId: "wt-1",
    action: "launch",
    sessionId: null,
    prompt: "检查一下有没有新报错",
    cli: "codex",
    projectPath: "/repo/a",
    workspaceName: "ws",
    ...overrides,
  };
}

function deps(overrides: Partial<ScheduleRunnerDeps> = {}) {
  const bound: string[] = [];
  const value: ScheduleRunnerDeps = {
    submit: vi.fn().mockResolvedValue(undefined),
    report: vi.fn().mockResolvedValue(undefined),
    bindLaunch: (taskId) => (launchId) => bound.push(`${taskId}:${launchId}`),
    waitForSession: vi.fn().mockResolvedValue("s-new"),
    ...overrides,
  };
  return { value, bound };
}

describe("runScheduleFire", () => {
  it("发进空闲会话并回报 sent", async () => {
    const { value } = deps();
    const open = vi.fn();
    expect(await runScheduleFire(fire({ action: "send", sessionId: "s1" }), open, value)).toBe("sent");
    expect(value.submit).toHaveBeenCalledWith("s1", "检查一下有没有新报错");
    expect(value.report).toHaveBeenCalledWith("run-1", "sent", "s1", undefined);
    expect(open).not.toHaveBeenCalled();
  });

  it("在卡的工作空间用卡的 CLI 开新会话，prompt 当第一句话，找到会话后补报", async () => {
    const { value, bound } = deps();
    const open = vi.fn((opts: OpenTerminalOptions) => opts.onLaunchId?.("launch-1"));
    expect(await runScheduleFire(fire(), open, value)).toBe("launched");
    expect(open).toHaveBeenCalledWith(
      expect.objectContaining({ path: "/repo/a", workspaceName: "ws", cliTool: "codex", initialPrompt: "检查一下有没有新报错", layoutPlacement: "workspace" }),
    );
    expect(bound).toEqual(["wt-1:launch-1"]);
    expect(value.report).toHaveBeenNthCalledWith(1, "run-1", "launched", undefined, undefined);
    expect(value.report).toHaveBeenNthCalledWith(2, "run-1", "launched", "s-new", undefined);
  });

  it("发送失败（会话刚没了）就退回开新会话", async () => {
    const { value } = deps({ submit: vi.fn().mockRejectedValue(new Error("gone")) });
    const open = vi.fn((opts: OpenTerminalOptions) => opts.onLaunchId?.("launch-2"));
    expect(await runScheduleFire(fire({ action: "send", sessionId: "s1" }), open, value)).toBe("launched");
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("启动被拒绝（没有 launch id）或没有启动器：回报 failed", async () => {
    const { value } = deps();
    expect(await runScheduleFire(fire(), vi.fn(), value)).toBe("failed");
    expect(value.report).toHaveBeenCalledWith("run-1", "failed", null, "terminal launch was rejected");
    const second = deps();
    expect(await runScheduleFire(fire(), null, second.value)).toBe("failed");
  });
});
