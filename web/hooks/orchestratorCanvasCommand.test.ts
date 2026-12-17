import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn(() => Promise.resolve());
const runCanvasCommand = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...(args as [])) }));
vi.mock("@/components/workbench/canvas/canvasCommands", () => ({
  runCanvasCommand: (...args: unknown[]) => runCanvasCommand(...args),
}));

import { CANVAS_COMMAND_EVENT, answerCanvasCommand, listenCanvasCommands } from "./orchestratorCanvasCommand";

describe("orchestratorCanvasCommand", () => {
  beforeEach(() => {
    invoke.mockClear();
    runCanvasCommand.mockReset();
  });

  it("执行命令并把回包按 requestId 送回后端", async () => {
    runCanvasCommand.mockResolvedValue({ ok: false, error: "unknown sheet" });
    await answerCanvasCommand({ requestId: "r1", command: { op: "get", sheetId: "x" } });
    expect(runCanvasCommand).toHaveBeenCalledWith({ op: "get", sheetId: "x" });
    expect(invoke).toHaveBeenCalledWith("respond_orchestrator_query", {
      requestId: "r1",
      data: JSON.stringify({ ok: false, error: "unknown sheet" }),
    });
  });

  it("监听画布命令事件", async () => {
    const listen = vi.fn(() => Promise.resolve(() => undefined));
    await listenCanvasCommands({ listen } as never);
    expect(listen).toHaveBeenCalledWith(CANVAS_COMMAND_EVENT, expect.any(Function));
  });
});
