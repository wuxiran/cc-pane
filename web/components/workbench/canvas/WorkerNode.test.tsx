import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { ReactFlowProvider } from "@xyflow/react";
import { WorkerNode, workerPhase, type WorkerData } from "./WorkerNode";

const focusTaskSession = vi.fn<(sessionId: string) => Promise<void>>(async () => {});
vi.mock("../workbenchActions", () => ({ focusTaskSession: (sessionId: string) => focusTaskSession(sessionId) }));

function renderWorker(data: Partial<WorkerData> = {}) {
  const full: WorkerData = { sessionId: "w1", cli: "codex", status: "thinking", alive: true, label: "实现登录页", ...data };
  const props = { id: "worker:t:w1", data: full, width: 220, height: 24 } as unknown as Parameters<typeof WorkerNode>[0];
  return render(
    <ReactFlowProvider>
      <WorkerNode {...props} />
    </ReactFlowProvider>,
  );
}

describe("WorkerNode", () => {
  it("显示状态、worker 自己的标题和 CLI；点一下跳到那个会话", () => {
    renderWorker();
    expect(screen.getByTestId("workbench-worker-title").textContent).toBe("实现登录页");
    expect(screen.getByTestId("workbench-worker")).toHaveTextContent("codex");
    fireEvent.click(screen.getByTestId("workbench-worker"));
    expect(focusTaskSession).toHaveBeenCalledWith("w1");
  });

  it("没有输入时退回通用名", () => {
    renderWorker({ label: null });
    expect(screen.getByTestId("workbench-worker-title").textContent).not.toBe("");
  });

  it("终端状态归成三档", () => {
    expect(workerPhase("thinking")).toBe("running");
    expect(workerPhase("executing")).toBe("running");
    expect(workerPhase("waitingInput")).toBe("waiting");
    expect(workerPhase("idle")).toBe("idle");
    expect(workerPhase(null)).toBe("idle");
  });
});
