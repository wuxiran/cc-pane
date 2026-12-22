// 首页「用量活跃度」：统计条 + 过去一年热力图 + 按模型的用量趋势。
// 数据异步加载（骨架占位），不阻塞首页其它区块；recharts 只在趋势图里，懒加载。
// 详细的 Token 构成 / 缓存命中率在状态栏用量预览「更多」打开的使用统计弹窗（HomeUsageStats）。
import { Suspense, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, RefreshCw } from "lucide-react";
import { lazyWithRetry } from "@/lib/lazyRetry";
import { cn } from "@/lib/utils";
import { Skeleton } from "@/components/ui/skeleton";
import { SegmentedTabs } from "@/components/ui/segmented";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useUsageActivityStore, useWorkspacesStore } from "@/stores";
import { waitForTauri } from "@/utils";
import UsageActivityHeatmap from "./UsageActivityHeatmap";
import {
  computeStreaks,
  formatCompactNumber,
  formatDateKey,
  formatFullNumber,
  formatLongDate,
  splitDuration,
  summarize,
} from "./usageActivityMath";

const UsageModelTrendChart = lazyWithRetry(() => import("./UsageModelTrendChart"), "UsageModelTrendChart");

const GLOBAL_WORKSPACE = "_global";

interface StatCell {
  key: string;
  label: string;
  value: string;
  title?: string;
}

export default function HomeUsageActivity() {
  const { t, i18n } = useTranslation("home");
  const language = i18n.resolvedLanguage ?? i18n.language;
  const { data, loading, refreshing, error, workspaceFilter, refresh, setWorkspaceFilter } = useUsageActivityStore();
  const workspaces = useWorkspacesStore((state) => state.workspaces);
  const [trendDays, setTrendDays] = useState<"7" | "30">("7");

  useEffect(() => {
    let cancelled = false;
    void waitForTauri().then((ready) => {
      if (!cancelled && ready) void useUsageActivityStore.getState().load();
    });
    return () => {
      cancelled = true;
    };
  }, []);

  // 用后端的最后一天当「今天」：与聚合用同一个本地日历，跨午夜也不会错位。
  const today = data?.days[data.days.length - 1]?.date ?? formatDateKey(new Date());
  const summary = useMemo(() => summarize(data?.days ?? []), [data?.days]);
  const streaks = useMemo(() => computeStreaks(data?.days ?? [], today), [data?.days, today]);

  const workspaceOptions = useMemo(() => {
    const names = new Set<string>(data?.workspaces ?? []);
    for (const workspace of workspaces) names.add(workspace.name);
    return [...names].sort((a, b) => (a === GLOBAL_WORKSPACE ? -1 : b === GLOBAL_WORKSPACE ? 1 : a.localeCompare(b)));
  }, [data?.workspaces, workspaces]);
  const workspaceLabel = (name: string | null) =>
    name === null ? t("usage.allWorkspaces") : name === GLOBAL_WORKSPACE ? t("usage.unmatchedSessions") : name;

  const formatDuration = (ms: number) => {
    const { days, hours, minutes } = splitDuration(ms);
    if (days === 0 && hours === 0 && minutes === 0) return t("usageActivity.duration.lessThanMinute");
    const parts: string[] = [];
    if (days > 0) parts.push(t("usageActivity.duration.days", { count: days }));
    if (days > 0 || hours > 0) parts.push(t("usageActivity.duration.hours", { count: hours }));
    parts.push(t("usageActivity.duration.minutes", { count: minutes }));
    return parts.join(" ");
  };

  const empty = t("usageActivity.empty");
  const longest = data?.longestSession ?? null;
  const cells: StatCell[] = [
    {
      key: "totalTokens",
      label: t("usageActivity.stats.totalTokens"),
      value: formatCompactNumber(summary.totalTokens, language),
      title: formatFullNumber(summary.totalTokens, language),
    },
    {
      key: "peakTokens",
      label: t("usageActivity.stats.peakTokens"),
      value: summary.peak ? formatCompactNumber(summary.peak.tokens, language) : empty,
      title: summary.peak
        ? t("usageActivity.stats.peakHint", { date: formatLongDate(summary.peak.date, language) })
        : undefined,
    },
    {
      key: "sessions",
      label: t("usageActivity.stats.sessions"),
      value: formatCompactNumber(data?.sessionCount ?? 0, language),
      title: formatFullNumber(data?.sessionCount ?? 0, language),
    },
    {
      key: "turns",
      label: t("usageActivity.stats.turns"),
      value: formatCompactNumber(summary.totalTurns, language),
      title: t("usageActivity.stats.turnsHint"),
    },
    {
      key: "longestSession",
      label: t("usageActivity.stats.longestSession"),
      value: longest ? formatDuration(longest.durationMs) : empty,
      title: t("usageActivity.stats.longestSessionHint"),
    },
    {
      key: "currentStreak",
      label: t("usageActivity.stats.currentStreak"),
      value: t("usageActivity.days", { count: streaks.current }),
    },
    {
      key: "longestStreak",
      label: t("usageActivity.stats.longestStreak"),
      value: t("usageActivity.days", { count: streaks.longest }),
    },
  ];

  const chartSkeleton = <Skeleton className="h-[244px] w-full" />;

  return (
    <section data-testid="home-usage-activity" aria-label={t("usageActivity.title")} className="space-y-3">
      <header className="flex flex-wrap items-center gap-3">
        <div className="min-w-0">
          <h2 className="text-[length:var(--text-title)] font-semibold text-[var(--app-text-primary)]">{t("usageActivity.title")}</h2>
          <p className="text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{t("usageActivity.subtitle")}</p>
        </div>
        <div className="ml-auto flex items-center gap-1.5">
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                data-testid="usage-activity-workspace"
                className="inline-flex h-8 max-w-[180px] items-center gap-1.5 rounded-md border border-[var(--app-home-border)] bg-[var(--app-home-surface)] px-2.5 text-[length:var(--text-small)] text-[var(--app-text-primary)]"
              >
                <span className="min-w-0 truncate">{workspaceLabel(workspaceFilter)}</span>
                <ChevronDown className="size-3.5 shrink-0 opacity-60" aria-hidden="true" />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="max-h-[320px] min-w-[200px] overflow-y-auto">
              <DropdownMenuItem onSelect={() => void setWorkspaceFilter(null)}>{workspaceLabel(null)}</DropdownMenuItem>
              {workspaceOptions.map((name) => (
                <DropdownMenuItem key={name} onSelect={() => void setWorkspaceFilter(name)}>
                  {workspaceLabel(name)}
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
          <IconTooltipButton label={t("usage.refresh")} onClick={() => void refresh()} disabled={refreshing} className="size-8">
            <RefreshCw className={cn("size-3.5", refreshing && "animate-spin")} aria-hidden="true" />
          </IconTooltipButton>
        </div>
      </header>

      {error && !data ? (
        <div role="alert" className="rounded-xl border border-[var(--app-home-border)] px-4 py-6 text-center text-[length:var(--text-row)] text-[var(--destructive)]">
          {t("usageActivity.loadFailed", { error })}
        </div>
      ) : !data ? (
        <div data-testid="usage-activity-skeleton" aria-busy={loading} className="space-y-3">
          <Skeleton className="h-[76px] w-full rounded-xl" />
          <Skeleton className="h-[190px] w-full rounded-xl" />
          <Skeleton className="h-[290px] w-full rounded-xl" />
        </div>
      ) : (
        <>
          {/* 统计条：一张卡、细分隔线。gap-px + 边框色底 = 任意换行下都有 1px 分隔。 */}
          <dl
            data-testid="usage-activity-stats"
            className="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-[var(--app-home-border)] bg-[var(--app-home-border)] sm:grid-cols-4 xl:grid-cols-7"
          >
            {cells.map((cell) => (
              <div key={cell.key} data-stat={cell.key} className="flex min-w-0 flex-col-reverse bg-[var(--app-home-surface-light)] px-3.5 py-3" title={cell.title}>
                <dt className="mt-0.5 truncate text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{cell.label}</dt>
                <dd className="truncate text-lg font-semibold tabular-nums text-[var(--app-text-primary)]">{cell.value}</dd>
              </div>
            ))}
          </dl>

          <UsageActivityHeatmap days={data.days} today={today} />

          <section className="rounded-xl border border-[var(--app-home-border)] bg-[var(--app-home-surface)] px-4 py-4">
            <header className="mb-3 flex items-center justify-between gap-3">
              <h3 className="text-[length:var(--text-row)] font-semibold text-[var(--app-text-primary)]">{t("usageActivity.trend.title")}</h3>
              <SegmentedTabs
                size="sm"
                aria-label={t("usageActivity.trend.rangeLabel")}
                value={trendDays}
                onValueChange={setTrendDays}
                items={[
                  { value: "7", label: t("usageActivity.trend.last7") },
                  { value: "30", label: t("usageActivity.trend.last30") },
                ]}
              />
            </header>
            <Suspense fallback={chartSkeleton}>
              <UsageModelTrendChart models={data.models} today={today} rangeDays={Number(trendDays)} />
            </Suspense>
          </section>
        </>
      )}
    </section>
  );
}
