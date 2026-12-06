// GitHub 风格的过去一年活跃热力图：列 = 周、行 = 星期，色阶取主题强调色。
// 纯 CSS 网格，不依赖图表库，首页首屏不为它多下 recharts。
import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { SegmentedTabs } from "@/components/ui/segmented";
import type { UsageActivityDay } from "@/types/usageStats";
import {
  buildHeatmap,
  formatCompactNumber,
  formatFullNumber,
  formatLongDate,
  formatMonthLabel,
  formatShortDate,
  type HeatmapCell,
  type HeatmapMode,
} from "./usageActivityMath";

const LEVEL_BACKGROUND = [
  "color-mix(in srgb, var(--app-text-primary) 8%, transparent)",
  "color-mix(in srgb, var(--app-accent) 28%, transparent)",
  "color-mix(in srgb, var(--app-accent) 50%, transparent)",
  "color-mix(in srgb, var(--app-accent) 75%, transparent)",
  "var(--app-accent)",
] as const;

interface UsageActivityHeatmapProps {
  days: readonly UsageActivityDay[];
  today: string;
}

interface HoverState {
  cell: HeatmapCell;
  left: number;
  top: number;
}

export default function UsageActivityHeatmap({ days, today }: UsageActivityHeatmapProps) {
  const { t, i18n } = useTranslation("home");
  const language = i18n.resolvedLanguage ?? i18n.language;
  const [mode, setMode] = useState<HeatmapMode>("daily");
  const [hover, setHover] = useState<HoverState | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const weekStart = language.startsWith("zh") ? 1 : 0;
  const grid = useMemo(() => buildHeatmap(days, today, mode, weekStart), [days, today, mode, weekStart]);
  const columns = grid.weeks.length;

  const showTooltip = (cell: HeatmapCell, target: HTMLElement) => {
    const container = containerRef.current;
    if (!container) return;
    const box = container.getBoundingClientRect();
    const rect = target.getBoundingClientRect();
    setHover({ cell, left: rect.left - box.left + rect.width / 2, top: rect.top - box.top });
  };

  const tooltipTitle = (cell: HeatmapCell) => {
    if (mode === "weekly") {
      return t("usageActivity.heatmap.weekRange", {
        start: formatShortDate(cell.weekStart, language),
        end: formatShortDate(cell.weekEnd, language),
      });
    }
    const date = formatLongDate(cell.date, language);
    return mode === "cumulative" ? t("usageActivity.heatmap.cumulativeUntil", { date }) : date;
  };

  return (
    <section
      data-testid="usage-activity-heatmap"
      className="rounded-xl border border-[var(--app-home-border)] bg-[var(--app-home-surface)] px-4 py-4"
    >
      <header className="mb-3 flex items-center justify-between gap-3">
        <h3 className="text-[length:var(--text-row)] font-semibold text-[var(--app-text-primary)]">
          {t("usageActivity.heatmap.title")}
        </h3>
        <SegmentedTabs
          size="sm"
          aria-label={t("usageActivity.heatmap.modeLabel")}
          value={mode}
          onValueChange={setMode}
          items={[
            { value: "daily", label: t("usageActivity.heatmap.daily") },
            { value: "weekly", label: t("usageActivity.heatmap.weekly") },
            { value: "cumulative", label: t("usageActivity.heatmap.cumulative") },
          ]}
        />
      </header>

      <div ref={containerRef} className="relative" onMouseLeave={() => setHover(null)}>
        <div
          role="img"
          aria-label={t("usageActivity.heatmap.gridLabel")}
          className="grid grid-flow-col gap-[3px]"
          style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`, gridTemplateRows: "repeat(7, auto)" }}
        >
          {grid.weeks.flat().map((cell) => (
            <div
              key={cell.date}
              data-date={cell.date}
              data-level={cell.outside ? undefined : cell.level}
              className="aspect-square rounded-[3px]"
              style={{ background: cell.outside ? "transparent" : LEVEL_BACKGROUND[cell.level] }}
              onMouseEnter={cell.outside ? () => setHover(null) : (event) => showTooltip(cell, event.currentTarget)}
            />
          ))}
        </div>

        <div
          aria-hidden="true"
          className="mt-1.5 grid text-[length:var(--text-small)] text-[var(--app-text-tertiary)]"
          style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}
        >
          {grid.months.map((month) => (
            <span key={month.date} className="whitespace-nowrap" style={{ gridColumn: `${month.column + 1} / span 3`, gridRow: 1 }}>
              {formatMonthLabel(month.date, language)}
            </span>
          ))}
        </div>

        {hover ? (
          <div
            role="tooltip"
            data-testid="usage-activity-tooltip"
            className="pointer-events-none absolute z-10 -translate-x-1/2 -translate-y-full whitespace-nowrap rounded-md border border-[var(--app-home-border)] bg-[var(--app-panel-bg)] px-2.5 py-1.5 text-[length:var(--text-small)] shadow-md"
            style={{ left: hover.left, top: hover.top - 6 }}
          >
            <div className="font-medium text-[var(--app-text-primary)]">{tooltipTitle(hover.cell)}</div>
            <div className="tabular-nums text-[var(--app-text-secondary)]" title={formatFullNumber(hover.cell.value, language)}>
              {t("usageActivity.heatmap.tooltipDetail", {
                tokens: formatCompactNumber(hover.cell.value, language),
                turns: formatFullNumber(hover.cell.valueTurns, language),
              })}
            </div>
          </div>
        ) : null}
      </div>

      <footer className="mt-2 flex items-center justify-end gap-1.5 text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
        <span>{t("usageActivity.heatmap.less")}</span>
        {LEVEL_BACKGROUND.map((background) => (
          <span key={background} aria-hidden="true" className="size-2.5 rounded-[2px]" style={{ background }} />
        ))}
        <span>{t("usageActivity.heatmap.more")}</span>
      </footer>
    </section>
  );
}
