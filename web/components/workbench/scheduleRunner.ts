/**
 * 执行后端发来的定时触发（`workbench-schedule-fire`）：发进卡上空闲的会话，或在卡的工作空间
 * 用卡的 CLI 开新会话把 prompt 当第一句话。执行结果回报后端记进运行历史；回报不了后端会按超时记错过。
 */
import { terminalService } from "@/services/terminalService";
import { workbenchScheduleService } from "@/services/workbenchScheduleService";
import type { ScheduleFire, ScheduleReportStatus } from "@/types/workbenchSchedule";
import { bindLaunchToTask, findResumedSession, type OpenTerminal } from "./workbenchActions";

const SESSION_WAIT_MS = 60_000;
const SESSION_POLL_MS = 500;

export interface ScheduleRunnerDeps {
  submit: (sessionId: string, text: string) => Promise<unknown>;
  report: (runId: string, status: ScheduleReportStatus, sessionId?: string | null, detail?: string | null) => Promise<void>;
  bindLaunch: (taskId: string) => (launchId: string) => void;
  /** 等新会话出现（按这次启动的 launch id 在窗格里找）；找不到返回 null */
  waitForSession: (launchId: string) => Promise<string | null>;
}

async function pollForSession(launchId: string): Promise<string | null> {
  const deadline = Date.now() + SESSION_WAIT_MS;
  while (Date.now() < deadline) {
    const sessionId = findResumedSession(launchId, null, new Set());
    if (sessionId) return sessionId;
    await new Promise((resolve) => setTimeout(resolve, SESSION_POLL_MS));
  }
  return null;
}

const defaultDeps: ScheduleRunnerDeps = {
  submit: (sessionId, text) => terminalService.submitToSession(sessionId, text),
  report: (runId, status, sessionId, detail) => workbenchScheduleService.reportRun(runId, status, sessionId, detail),
  bindLaunch: bindLaunchToTask,
  waitForSession: pollForSession,
};

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export type ScheduleRunOutcome = "sent" | "launched" | "failed";

export async function runScheduleFire(
  fire: ScheduleFire,
  openTerminal: OpenTerminal | null,
  deps: ScheduleRunnerDeps = defaultDeps,
): Promise<ScheduleRunOutcome> {
  const report = (status: ScheduleReportStatus, sessionId?: string | null, detail?: string | null) =>
    deps.report(fire.runId, status, sessionId, detail).catch((error) => console.warn("[workbench] schedule report failed:", error));
  if (fire.action === "send" && fire.sessionId) {
    try {
      await deps.submit(fire.sessionId, fire.prompt);
      await report("sent", fire.sessionId);
      return "sent";
    } catch (error) {
      // 会话刚好没了：退回开新会话
      console.warn("[workbench] schedule send failed, launching instead:", error);
    }
  }
  if (!openTerminal) {
    await report("failed", null, "no terminal launcher");
    return "failed";
  }
  let launchId: string | null = null;
  try {
    openTerminal({
      path: fire.projectPath,
      workspaceName: fire.workspaceName ?? undefined,
      cliTool: fire.cli ?? undefined,
      initialPrompt: fire.prompt,
      layoutPlacement: "workspace",
      onLaunchId: (id) => {
        launchId = id;
        deps.bindLaunch(fire.taskId)(id);
      },
    });
  } catch (error) {
    await report("failed", null, message(error));
    return "failed";
  }
  const launched = launchId as string | null;
  if (!launched) {
    await report("failed", null, "terminal launch was rejected");
    return "failed";
  }
  await report("launched");
  const sessionId = await deps.waitForSession(launched);
  if (sessionId) await report("launched", sessionId);
  return "launched";
}
