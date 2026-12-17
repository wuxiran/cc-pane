import { useTranslation } from "react-i18next";
import { useReactFlow, useViewport } from "@xyflow/react";
import {
  Hand,
  History,
  Keyboard,
  LayoutGrid,
  WandSparkles,
  Magnet,
  Map as MapIcon,
  Maximize,
  Minus,
  MousePointer2,
  Plus,
  Redo2,
  SquareDashed,
  SquarePlus,
  Undo2,
} from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { CanvasHistoryPanel } from "./CanvasHistoryPanel";
import { CANVAS_SHORTCUTS, MOD_KEY } from "./shortcuts";
import type { CanvasHistory } from "./useCanvasHistory";

export type CanvasTool = "select" | "hand";

interface CanvasToolbarProps {
  tool: CanvasTool;
  onToolChange: (tool: CanvasTool) => void;
  onNewTask: () => void;
  onNewZone: () => void;
  onTidy: () => void;
  history: CanvasHistory;
  autoBind: boolean;
  onAutoBindChange: (value: boolean) => void;
  autoTidy: boolean;
  onAutoTidyChange: (value: boolean) => void;
  minimap: boolean;
  onMinimapChange: (value: boolean) => void;
  helpOpen: boolean;
  onHelpOpenChange: (open: boolean) => void;
}

const ICON = "size-4";
const MOD = MOD_KEY;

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

/**
 * 画布底部工具条（docs/118 §7.1）：选择/抓手 ｜ 新建任务 · 区域框 · 默认绑定 ｜ 整理 · 撤销 · 重做 · 历史 ｜
 * 缩放 · 适应 · 小地图 · 快捷键说明。
 */
export function CanvasToolbar(props: CanvasToolbarProps) {
  const { t } = useTranslation("workbench");
  const flow = useReactFlow();
  const toolClass = (active: boolean) => cn(active && "bg-[var(--app-hover)] text-[var(--app-accent)]");
  return (
    <div
      data-testid="workbench-canvas-toolbar"
      className="absolute inset-x-2 bottom-4 z-10 mx-auto flex w-fit flex-wrap items-center justify-center gap-0.5 rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] p-1 shadow-md"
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
      <IconTooltipButton label={t("toolbar.newZone")} onClick={props.onNewZone}>
        <SquareDashed className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton
        label={props.autoBind ? t("toolbar.autoBindOn") : t("toolbar.autoBindOff")}
        aria-pressed={props.autoBind}
        data-testid="workbench-autobind-toggle"
        className={toolClass(props.autoBind)}
        onClick={() => props.onAutoBindChange(!props.autoBind)}
      >
        <Magnet className={ICON} />
      </IconTooltipButton>
      <span className="mx-1 h-5 w-px bg-[var(--app-border)]" aria-hidden="true" />
      <IconTooltipButton label={t("toolbar.tidy")} onClick={props.onTidy}>
        <LayoutGrid className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton
        label={props.autoTidy ? t("toolbar.autoTidyOn") : t("toolbar.autoTidyOff")}
        aria-pressed={props.autoTidy}
        data-testid="workbench-autotidy-toggle"
        className={toolClass(props.autoTidy)}
        onClick={() => props.onAutoTidyChange(!props.autoTidy)}
      >
        <WandSparkles className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.undo")} kbd={`${MOD}Z`} disabled={!props.history.canUndo} onClick={() => void props.history.undo()}>
        <Undo2 className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.redo")} kbd={`${MOD}⇧Z`} disabled={!props.history.canRedo} onClick={() => void props.history.redo()}>
        <Redo2 className={ICON} />
      </IconTooltipButton>
      <Popover>
        <PopoverTrigger asChild>
          <IconTooltipButton label={t("toolbar.history")} data-testid="workbench-history-button">
            <History className={ICON} />
          </IconTooltipButton>
        </PopoverTrigger>
        <PopoverContent side="top" className="w-80 p-2">
          <p className="mb-1 px-1 text-[length:var(--text-small)] font-semibold text-[var(--app-text-primary)]">{t("historyPanel.title")}</p>
          <CanvasHistoryPanel history={props.history} />
        </PopoverContent>
      </Popover>
      <span className="mx-1 h-5 w-px bg-[var(--app-border)]" aria-hidden="true" />
      <IconTooltipButton label={t("toolbar.zoomOut")} onClick={() => void flow.zoomOut({ duration: 150 })}>
        <Minus className={ICON} />
      </IconTooltipButton>
      <ZoomLabel />
      <IconTooltipButton label={t("toolbar.zoomIn")} onClick={() => void flow.zoomIn({ duration: 150 })}>
        <Plus className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.fit")} kbd="0" onClick={() => void flow.fitView({ padding: 0.15, duration: 250 })}>
        <Maximize className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton
        label={t("toolbar.minimap")}
        kbd="M"
        aria-pressed={props.minimap}
        data-testid="workbench-minimap-toggle"
        className={toolClass(props.minimap)}
        onClick={() => props.onMinimapChange(!props.minimap)}
      >
        <MapIcon className={ICON} />
      </IconTooltipButton>
      <Popover open={props.helpOpen} onOpenChange={props.onHelpOpenChange}>
        <PopoverTrigger asChild>
          <IconTooltipButton label={t("toolbar.shortcuts")} kbd="?" data-testid="workbench-shortcuts-button">
            <Keyboard className={ICON} />
          </IconTooltipButton>
        </PopoverTrigger>
        <PopoverContent side="top" align="end" className="w-64 p-3" data-testid="workbench-shortcuts-help">
          <p className="mb-2 text-[length:var(--text-small)] font-semibold text-[var(--app-text-primary)]">{t("toolbar.shortcuts")}</p>
          <dl className="grid grid-cols-[auto_1fr] items-center gap-x-3 gap-y-1">
            {CANVAS_SHORTCUTS.map((item) => (
              <div key={item.id} className="contents">
                <dt>
                  <kbd className="rounded border border-[var(--app-border)] bg-[var(--app-hover)] px-1 py-px font-mono text-[length:var(--text-micro)] text-[var(--app-text-secondary)]">
                    {item.keys}
                  </kbd>
                </dt>
                <dd className="text-[length:var(--text-small)] text-[var(--app-text-secondary)]">{t(`shortcuts.${item.id}`)}</dd>
              </div>
            ))}
          </dl>
        </PopoverContent>
      </Popover>
    </div>
  );
}
