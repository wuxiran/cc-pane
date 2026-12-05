/** 编排管道事件（Rust `orchestration-pipe-event`）：派发 / 消息 / 汇报在会话间流动的轨迹。 */
export type PipeEventKind = "dispatch" | "message" | "report";
export type PipeEventPhase = "queued" | "flowing" | "delivered" | "failed";

/** Rust orchestration-pipe-event wire contract. */
export interface PipeEventWire {
  schemaVersion: number;
  eventId: string;
  correlationId: string;
  attempt?: number;
  sequence: number;
  workspaceId: string;
  kind: PipeEventKind;
  phase: PipeEventPhase;
  fromBinding?: string;
  toBinding?: string;
  fromSession?: string;
  toSession?: string;
  summary: string;
  reason?: string;
  createdAt: string;
}

/** 校验后的事件：补上 `binding:<id>` / `session:<id>` 形式的端点 id，供界面插件（host.layout.onPipeEvent）使用。 */
export interface PipeEvent extends PipeEventWire {
  sourceId?: string;
  targetId?: string;
}
