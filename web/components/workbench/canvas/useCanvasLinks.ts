/**
 * 画布连线交互（ComfyUI 式）：从卡片右口拖到另一张卡左口 → 弹出小框选种类（默认流程）；
 * 点线选中，Delete / Backspace 删除；右键线：删除 / 改种类。连线存在后端，改完整表重拉。
 */
import { useCallback, useMemo, useState, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";
import type { Connection, Edge, ReactFlowInstance } from "@xyflow/react";
import i18n from "@/i18n";
import { toast } from "@/components/ui/toast";
import { workbenchService } from "@/services/workbenchService";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskThread, WorkbenchLinkKind } from "@/types/workbench";
import { linkEdgeData, type LinkEdgeData } from "./linkEdges";

/** 刚连好、等选种类的一条线；x / y 是相对画布容器的像素位置。 */
export interface PendingLink {
  from: string;
  to: string;
  x: number;
  y: number;
}

/** 后端错误（`{ code, message }`）→ 本地化文案。 */
export function linkErrorText(error: unknown): string {
  const raw = error as { code?: unknown; message?: unknown } | null;
  const code = raw && typeof raw === "object" && typeof raw.code === "string" ? raw.code : null;
  const key = `workbench:links.errors.${code ?? ""}`;
  if (code && i18n.exists(key)) return i18n.t(key as "workbench:links.errors.failed");
  const message =
    raw && typeof raw === "object" && typeof raw.message === "string" ? raw.message : error instanceof Error ? error.message : String(error);
  return i18n.t("workbench:links.errors.failed", { message });
}

async function run(action: () => Promise<unknown>): Promise<boolean> {
  try {
    await action();
    return true;
  } catch (error) {
    toast.error(linkErrorText(error));
    return false;
  } finally {
    void useWorkbenchStore.getState().load();
  }
}

interface Options {
  flow: Pick<ReactFlowInstance, "getNode" | "flowToScreenPosition">;
  containerRef: RefObject<HTMLElement | null>;
  byId: ReadonlyMap<string, TaskThread>;
}

export function useCanvasLinks({ flow, containerRef, byId }: Options) {
  const [selectedLinkId, setSelectedLinkId] = useState<string | null>(null);
  const [pending, setPending] = useState<PendingLink | null>(null);
  const [menuLink, setMenuLink] = useState<LinkEdgeData | null>(null);

  const create = useCallback(async (kind: WorkbenchLinkKind) => {
    if (!pending) return;
    setPending(null);
    await run(() => workbenchService.createLink({ from: pending.from, to: pending.to, kind }));
  }, [pending]);

  const remove = useCallback(async (linkId: string) => {
    setSelectedLinkId((current) => (current === linkId ? null : current));
    await run(() => workbenchService.deleteLink(linkId));
  }, []);

  const changeKind = useCallback(async (linkId: string, kind: WorkbenchLinkKind) => {
    const ok = await run(() => workbenchService.updateLink(linkId, kind));
    // 父子 ↔ 流程 / 关联会换 id：选中跟不上就清掉
    if (ok) setSelectedLinkId(null);
  }, []);

  const clear = useCallback(() => {
    setSelectedLinkId(null);
    setPending(null);
  }, []);

  /** 画布键盘：处理了返回 true。 */
  const onKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLElement>): boolean => {
      if (event.key === "Escape" && (pending || selectedLinkId)) {
        clear();
        return true;
      }
      if ((event.key === "Delete" || event.key === "Backspace") && selectedLinkId) {
        event.preventDefault();
        void remove(selectedLinkId);
        return true;
      }
      return false;
    },
    [clear, pending, remove, selectedLinkId],
  );

  const flowProps = useMemo(
    () => ({
      nodesConnectable: true,
      isValidConnection: (connection: Connection | Edge) =>
        connection.source !== connection.target && byId.has(connection.source) && byId.has(connection.target),
      onConnect: (connection: Connection) => {
        const target = flow.getNode(connection.target);
        const rect = containerRef.current?.getBoundingClientRect();
        const at = target ? flow.flowToScreenPosition({ x: target.position.x, y: target.position.y }) : null;
        setSelectedLinkId(null);
        setPending({
          from: connection.source,
          to: connection.target,
          x: at && rect ? at.x - rect.left : 0,
          y: at && rect ? at.y - rect.top : 0,
        });
      },
      onEdgeClick: (_event: unknown, edge: Edge) => {
        const data = linkEdgeData(edge);
        setSelectedLinkId(data && data.kind !== "follows" ? data.linkId : null);
      },
      onEdgeContextMenu: (_event: unknown, edge: Edge) => {
        const data = linkEdgeData(edge);
        const editable = data && data.kind !== "follows" ? data : null;
        setMenuLink(editable);
        if (editable) setSelectedLinkId(editable.linkId);
      },
    }),
    [byId, containerRef, flow],
  );

  return {
    selectedLinkId,
    pending,
    menuLink,
    closeMenu: () => setMenuLink(null),
    create,
    remove,
    changeKind,
    clear,
    onKeyDown,
    flowProps,
  };
}

export type CanvasLinks = ReturnType<typeof useCanvasLinks>;
