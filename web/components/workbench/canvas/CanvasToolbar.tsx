import { useTranslation } from "react-i18next";
import { useReactFlow, useViewport } from "@xyflow/react";
import {
  Expand,
  Hand,
  PanelsTopLeft,
  Keyboard,
  LayoutGrid,
  WandSparkles,
  Magnet,
  Map as MapIcon,
  Maximize,
  Minus,
  MousePointer2,
  Plus,
  SquareDashed,
  SquarePlus,
} from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { CANVAS_SHORTCUTS } from "./shortcuts";
import type { ZoneBy } from "@/lib/workbench/zoning";

export type CanvasTool = "select" | "hand";

interface CanvasToolbarProps {
  tool: CanvasTool;
  onToolChange: (tool: CanvasTool) => void;
  onNewTask: () => void;
  onNewZone: () => void;
  onTidy: () => void;
  autoBind: boolean;
  onAutoBindChange: (value: boolean) => void;
  autoTidy: boolean;
  onAutoTidyChange: (value: boolean) => void;
  autoFit: boolean;
  onAutoFitChange: (value: boolean) => void;
  /** 手动缩放（放大 / 缩小按钮）：自动适应开着就关掉 */
  onManualZoom?: () => void;
  zoneBy: ZoneBy;
  onZoneByChange: (value: ZoneBy) => void;
  minimap: boolean;
  onMinimapChange: (value: boolean) => void;
  helpOpen: boolean;
  onHelpOpenChange: (open: boolean) => void;
}

const ICON = "size-4";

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
 * 缩放 · 适应 · 自动适应 · 小地图 · 快捷键说明。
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
      <IconTooltipButton
        label={props.zoneBy === "layout" ? t("toolbar.zoneByLayout") : t("toolbar.zoneByWorkspace")}
        aria-pressed={props.zoneBy === "layout"}
        data-testid="workbench-zoneby-toggle"
        className={toolClass(props.zoneBy === "layout")}
        onClick={() => props.onZoneByChange(props.zoneBy === "layout" ? "workspace" : "layout")}
      >
        <PanelsTopLeft className={ICON} />
      </IconTooltipButton>
      <span className="mx-1 h-5 w-px bg-[var(--app-border)]" aria-hidden="true" />
      <IconTooltipButton
        label={t("toolbar.zoomOut")}
        onClick={() => {
          props.onManualZoom?.();
          void flow.zoomOut({ duration: 150 });
        }}
      >
        <Minus className={ICON} />
      </IconTooltipButton>
      <ZoomLabel />
      <IconTooltipButton
        label={t("toolbar.zoomIn")}
        onClick={() => {
          props.onManualZoom?.();
          void flow.zoomIn({ duration: 150 });
        }}
      >
        <Plus className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton label={t("toolbar.fit")} kbd="0" onClick={() => void flow.fitView({ padding: 0.15, duration: 250 })}>
        <Maximize className={ICON} />
      </IconTooltipButton>
      <IconTooltipButton
        label={props.autoFit ? t("toolbar.autoFitOn") : t("toolbar.autoFitOff")}
        aria-pressed={props.autoFit}
        data-testid="workbench-autofit-toggle"
        className={toolClass(props.autoFit)}
        onClick={() => props.onAutoFitChange(!props.autoFit)}
      >
        <Expand className={ICON} />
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
