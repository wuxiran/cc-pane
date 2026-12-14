import { useTranslation } from "react-i18next";
import { useReactFlow, useViewport } from "@xyflow/react";
import { Hand, LayoutGrid, Maximize, Minus, MousePointer2, Plus, Redo2, SquarePlus, Undo2 } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { cn } from "@/lib/utils";

export type CanvasTool = "select" | "hand";

interface CanvasToolbarProps {
  tool: CanvasTool;
  onToolChange: (tool: CanvasTool) => void;
  onNewTask: () => void;
  onTidy: () => void;
  onUndo: () => void;
  onRedo: () => void;
  canUndo: boolean;
  canRedo: boolean;
}

const ICON = "size-4";
const MOD = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform) ? "⌘" : "Ctrl+";

function ZoomLabel() {
  const { t } = useTranslation("workbench");
  const { zoom } = useViewport();
  return (
    <span
      className="w-11 text-center text-[length:var(--text-caption)] tabular-nums text-[var(--app-text-secondary)]"
      aria-label={t("toolbar.zoomLevel")}
    >
      {Math.round(zoom * 100)}%
    </span>
  );
}

/** 画布底部工具条（docs/118 §7.1）：选择/抓手、新建、整理、撤销/重做、缩放、适应窗口。 */
export function CanvasToolbar(props: CanvasToolbarProps) {
  const { t } = useTranslation("workbench");
  const flow = useReactFlow();
  const toolClass = (active: boolean) => cn(active && "bg-[var(--app-hover)] text-[var(--app-accent)]");
  return (
    <div
      data-testid="workbench-canvas-toolbar"
      className="absolute bottom-4 left-1/2 z-10 flex -translate-x-1/2 items-center gap-0.5 rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] p-1 shadow-md"
    >
      <IconTooltipButton
        label={t("toolbar.select")}
        kbd="V"
        aria-pressed={props.tool === "select"}
        className={toolClass(props.tool === "select")}
        onClick={() => props.onToolChange("select")}
      >
        <MousePointer2 className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton
        label={t("toolbar.hand")}
        kbd="H"
        aria-pressed={props.tool === "hand"}
        className={toolClass(props.tool === "hand")}
        onClick={() => props.onToolChange("hand")}
      >
        <Hand className={ICON} />
      </IconTooltipButton>
      <span className="mx-1 h-5 w-px bg-[var(--app-border)]" aria-hidden="true" />
      <IconTooltipButton label={t("toolbar.newTask")} kbd="N" onClick={props.onNewTask}>
        <SquarePlus className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.tidy")} onClick={props.onTidy}>
        <LayoutGrid className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.undo")} kbd={`${MOD}Z`} disabled={!props.canUndo} onClick={props.onUndo}>
        <Undo2 className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.redo")} kbd={`${MOD}⇧Z`} disabled={!props.canRedo} onClick={props.onRedo}>
        <Redo2 className={ICON} />
      </IconTooltipButton>
      <span className="mx-1 h-5 w-px bg-[var(--app-border)]" aria-hidden="true" />
      <IconTooltipButton label={t("toolbar.zoomOut")} onClick={() => void flow.zoomOut({ duration: 150 })}>
        <Minus className={ICON} />
      </IconTooltipButton>
      <ZoomLabel />
      <IconTooltipButton label={t("toolbar.zoomIn")} onClick={() => void flow.zoomIn({ duration: 150 })}>
        <Plus className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.fit")} onClick={() => void flow.fitView({ padding: 0.15, duration: 250 })}>
        <Maximize className={ICON} />
      </IconTooltipButton>
    </div>
  );
}
