/**
 * MCP 画布命令的前端入口：后端 `canvas_get` / `canvas_edit` 发 `orchestrator-canvas-command`，
 * 这里交给画布命令执行器，再把回包经 `respond_orchestrator_query` 送回去（与 list_panes 同一条往返）。
 */
import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { runCanvasCommand, type CanvasCommand } from "@/components/workbench/canvas/canvasCommands";

export const CANVAS_COMMAND_EVENT = "orchestrator-canvas-command";

export interface CanvasCommandEvent {
  requestId: string;
  command: CanvasCommand;
}

export async function answerCanvasCommand(payload: CanvasCommandEvent): Promise<void> {
  const reply = await runCanvasCommand(payload.command);
  await invoke("respond_orchestrator_query", {
    requestId: payload.requestId,
    data: JSON.stringify(reply),
  }).catch((error: unknown) => console.error("[Orchestrator] respond canvas-command failed:", error));
}

export function listenCanvasCommands(webview: {
  listen: <T>(event: string, handler: (event: { payload: T }) => void) => Promise<UnlistenFn>;
}): Promise<UnlistenFn> {
  return webview.listen<CanvasCommandEvent>(CANVAS_COMMAND_EVENT, (event) => void answerCanvasCommand(event.payload));
}
