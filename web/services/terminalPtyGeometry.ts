// 每个会话的 PTY 实际网格（cols×rows）——本窗口所知的最新值。
//
// 为什么需要：同一 PTY 的镜像视图（星标页）不驱动 PTY 尺寸，CLI（Claude Code 的 Ink TUI）
// 按 PTY 的真实宽度画光标定位重绘。镜像若按自己的格子 fit 出别的 cols/rows，重绘就落到
// 错误的列上：表格行重叠、状态行重复、底栏跑到正文中间。镜像必须用 PTY 的网格渲染，
// 再缩放字号去适配格子（见 terminalMirrorGrid.ts）。
//
// 来源（谁知道 PTY 现在多大）：
// - terminalService.resize 成功：本窗口任何驱动 PTY 的视图（主视图、画布）下发的尺寸；
// - 输出帧的 geometry：后端在 PTY 被 resize 后的第一批输出上带（其他客户端/窗口的 resize）；
// - 恢复快照：delta 窗口内最后一次 resize，或 delta 起点尺寸，或照片尺寸。
import type { TerminalRecoverySnapshot } from "@/types";

export interface PtyGeometry {
  cols: number;
  rows: number;
}

type PtyGeometryListener = (sessionId: string, geometry: PtyGeometry) => void;

const geometries = new Map<string, PtyGeometry>();
const listeners = new Set<PtyGeometryListener>();

function isValidGeometry(cols: unknown, rows: unknown): boolean {
  return Number.isInteger(cols) && Number.isInteger(rows)
    && (cols as number) >= 2 && (rows as number) >= 1
    && (cols as number) <= 0xffff && (rows as number) <= 0xffff;
}

/** 记下会话的 PTY 网格；与已知值相同则不通知。非法尺寸忽略。 */
export function notePtyGeometry(sessionId: string, cols: number, rows: number): void {
  if (!sessionId || !isValidGeometry(cols, rows)) return;
  const previous = geometries.get(sessionId);
  if (previous && previous.cols === cols && previous.rows === rows) return;
  const geometry = { cols, rows };
  geometries.set(sessionId, geometry);
  for (const listener of [...listeners]) {
    try {
      listener(sessionId, geometry);
    } catch (error) {
      console.warn("[terminal-pty-geometry] listener failed", error);
    }
  }
}

export function getPtyGeometry(sessionId: string | null | undefined): PtyGeometry | null {
  if (!sessionId) return null;
  return geometries.get(sessionId) ?? null;
}

/** 订阅任意会话的 PTY 网格变化；返回 unsubscribe。 */
export function subscribePtyGeometry(listener: PtyGeometryListener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function clearPtyGeometry(sessionId: string): void {
  geometries.delete(sessionId);
}

/** 输出帧上可选的 geometry 字段（旧后端不发）。 */
export function notePtyGeometryFromFrame(sessionId: string, geometry: unknown): void {
  if (!geometry || typeof geometry !== "object") return;
  const { cols, rows } = geometry as { cols?: unknown; rows?: unknown };
  if (typeof cols === "number" && typeof rows === "number") notePtyGeometry(sessionId, cols, rows);
}

/** 快照读出时 PTY 的网格：窗口内最后一次 resize > delta 起点 > 照片。都没有返回 null。 */
export function ptyGeometryFromSnapshot(
  snapshot: Pick<TerminalRecoverySnapshot, "checkpoint" | "deltaGeometry" | "deltaResizes">,
): PtyGeometry | null {
  const resizes = snapshot.deltaResizes ?? [];
  const candidates = [
    resizes.length > 0 ? resizes[resizes.length - 1] : null,
    snapshot.deltaGeometry ?? null,
    snapshot.checkpoint ? { cols: snapshot.checkpoint.cols, rows: snapshot.checkpoint.rows } : null,
  ];
  for (const candidate of candidates) {
    if (candidate && isValidGeometry(candidate.cols, candidate.rows)) {
      return { cols: candidate.cols, rows: candidate.rows };
    }
  }
  return null;
}

/** 测试用。 */
export function _resetPtyGeometryForTest(): void {
  geometries.clear();
  listeners.clear();
}
