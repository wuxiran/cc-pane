// 拖拽落边分屏：拖 tab 到 pane 右/下边缘时显示半格预览，松手在旁开新窗格。
// 落点条只在拖拽 tab 期间渲染（draggingTab），且 pointer-events-none——
// dnd-kit 用 DOM rect 做碰撞（rectIntersection），不依赖指针命中，
// 常驻渲染会与 tab 落点竞争、还可能挡住终端内容区的正常右键。
import { useDroppable } from "@dnd-kit/core";
import { Link } from "lucide-react";
import { useTranslation } from "react-i18next";
import { usePaneEdgeDropStore } from "@/stores/usePaneEdgeDropStore";
import type { Tab } from "@/types";
import { canReferenceTerminal } from "./terminalReference";

interface EdgeStripProps {
  paneId: string;
  edge: "right" | "bottom";
}

function EdgeStrip({ paneId, edge }: EdgeStripProps) {
  const { setNodeRef } = useDroppable({
    id: `pane-edge-${paneId}-${edge}`,
    data: { type: "pane-edge", paneId, edge },
  });
  return (
    <div
      ref={setNodeRef}
      data-testid={`pane-edge-${edge}`}
      className={`pointer-events-none absolute z-20 ${
        edge === "right" ? "top-0 bottom-0 right-0 w-8" : "left-0 right-0 bottom-0 h-8"
      }`}
    />
  );
}

/** 内容区落点：把终端标签拖进来 = 在这个对话 / CLI 的输入框里引用它。 */
function ReferenceZone({ paneId, tabId }: { paneId: string; tabId: string }) {
  const { t } = useTranslation("panes");
  const over = usePaneEdgeDropStore((s) => s.referencePaneId === paneId);
  const { setNodeRef } = useDroppable({
    id: `pane-reference-${paneId}`,
    data: { type: "pane-reference", paneId, tabId },
  });
  return (
    <div
      ref={setNodeRef}
      data-testid="pane-reference-zone"
      className={`pointer-events-none absolute inset-x-0 bottom-0 top-10 z-10 flex items-center justify-center border-2 border-dashed ${
        over
          ? "border-[var(--app-accent)] bg-[color-mix(in_srgb,var(--app-accent)_15%,transparent)]"
          : "border-[color-mix(in_srgb,var(--app-accent)_35%,transparent)]"
      }`}
    >
      <span className={`flex items-center gap-2 rounded-lg border border-[var(--app-border)] bg-[var(--app-overlay)] px-3 py-2 text-xs shadow-md ${
        over ? "text-[var(--app-text-primary)]" : "text-[var(--app-text-secondary)]"
      }`}>
        <Link className="size-3.5 shrink-0" aria-hidden="true" />
        {t("terminalReference.drop")}
      </span>
    </div>
  );
}

export default function PaneEdgeDropZones({ paneId, activeTab }: { paneId: string; activeTab?: Tab }) {
  const draggedTab = usePaneEdgeDropStore((s) => s.draggedTab);
  const dragging = usePaneEdgeDropStore((s) => s.draggingTab);
  const preview = usePaneEdgeDropStore((s) =>
    s.preview?.paneId === paneId ? s.preview : null
  );
  if (!dragging) return null;
  return (
    <>
      {activeTab && canReferenceTerminal(draggedTab ?? undefined, activeTab) && (
        <ReferenceZone paneId={paneId} tabId={activeTab.id} />
      )}
      <EdgeStrip paneId={paneId} edge="right" />
      <EdgeStrip paneId={paneId} edge="bottom" />
      {preview && (
        <div
          data-testid="pane-edge-preview"
          className={`pointer-events-none absolute z-10 border-2 border-[color-mix(in_srgb,var(--app-accent)_60%,transparent)] bg-[color-mix(in_srgb,var(--app-accent)_15%,transparent)] ${
            preview.edge === "right"
              ? "top-0 bottom-0 right-0 left-1/2"
              : "left-0 right-0 bottom-0 top-1/2"
          }`}
        />
      )}
    </>
  );
}
