// 首页活跃度面板的纯计算：连续天数、热力图分桶（每日 / 每周 / 累计）、模型趋势序列、数字格式。
// 日期一律用本地日历日的 "YYYY-MM-DD" 字符串，避免时区把某天挪到前一格。
import type { UsageActivityDay, UsageModelDayPoint } from "@/types/usageStats";

export type HeatmapMode = "daily" | "weekly" | "cumulative";
/** 0 = 周日开头（en），1 = 周一开头（zh）。 */
export type WeekStart = 0 | 1;

const DAY_MS = 86_400_000;

export function parseDate(value: string): Date {
  const [y, m, d] = value.split("-").map(Number);
  return new Date(y, (m ?? 1) - 1, d ?? 1);
}

export function formatDateKey(date: Date): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

export function addDays(value: string, delta: number): string {
  const date = parseDate(value);
  date.setDate(date.getDate() + delta);
  return formatDateKey(date);
}

function dayDiff(a: string, b: string): number {
  return Math.round((parseDate(b).getTime() - parseDate(a).getTime()) / DAY_MS);
}

export function isActiveDay(day: UsageActivityDay): boolean {
  return day.tokens > 0 || day.turns > 0;
}

export interface Streaks {
  current: number;
  longest: number;
}

/**
 * 连续活跃天数。当前连续从今天往回数；今天还没用但昨天有用时，从昨天开始数
 * （一天刚开始不该把连续记录清零）。
 */
export function computeStreaks(days: readonly UsageActivityDay[], today: string): Streaks {
  const active = new Set(days.filter(isActiveDay).map((day) => day.date));
  const sorted = [...active].sort();
  let longest = 0;
  let run = 0;
  let previous: string | null = null;
  for (const date of sorted) {
    run = previous !== null && dayDiff(previous, date) === 1 ? run + 1 : 1;
    longest = Math.max(longest, run);
    previous = date;
  }
  let cursor = active.has(today) ? today : addDays(today, -1);
  let current = 0;
  while (active.has(cursor)) {
    current += 1;
    cursor = addDays(cursor, -1);
  }
  return { current, longest };
}

export interface ActivitySummary {
  totalTokens: number;
  totalTurns: number;
  peak: UsageActivityDay | null;
  activeDays: number;
}

export function summarize(days: readonly UsageActivityDay[]): ActivitySummary {
  let totalTokens = 0;
  let totalTurns = 0;
  let activeDays = 0;
  let peak: UsageActivityDay | null = null;
  for (const day of days) {
    totalTokens += day.tokens;
    totalTurns += day.turns;
    if (isActiveDay(day)) activeDays += 1;
    if (day.tokens > 0 && (peak === null || day.tokens > peak.tokens)) peak = day;
  }
  return { totalTokens, totalTurns, peak, activeDays };
}

export interface HeatmapCell {
  date: string;
  /** 今天之后 / 区间之前的占位格：不画色块。 */
  outside: boolean;
  tokens: number;
  turns: number;
  /** 当前模式下用于着色的值（每周 = 本周合计，累计 = 截至当天的累计）。 */
  value: number;
  /** 当前模式下 tooltip 展示的提问数（与 value 同口径）。 */
  valueTurns: number;
  level: 0 | 1 | 2 | 3 | 4;
  /** 每周模式下该周的起止日期。 */
  weekStart: string;
  weekEnd: string;
}

export interface HeatmapGrid {
  weeks: HeatmapCell[][];
  /** 月份标签：列号 + 该列首次出现的月份（1 号所在列）。 */
  months: Array<{ column: number; date: string }>;
}

type Level = HeatmapCell["level"];

function clampLevel(value: number): Level {
  return Math.min(4, Math.max(1, Math.ceil(value))) as Level;
}

/**
 * 着色分级。每日 / 每周：按非零值里的百分位排名分四档（峰值必为 4 档，长尾不会把所有格子压成浅色）；
 * 累计：单调递增，用最大值的线性四等分。0 值但有提问的格子给 1 档，仍算「有活动」。
 */
function levelScale(values: number[], mode: HeatmapMode): (value: number, active: boolean) => Level {
  const positive = values.filter((value) => value > 0).sort((a, b) => a - b);
  const max = positive[positive.length - 1] ?? 0;
  const rankOf = (value: number) => {
    let lo = 0;
    let hi = positive.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (positive[mid] <= value) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  };
  return (value, active) => {
    if (value <= 0) return active ? 1 : 0;
    if (mode === "cumulative") return clampLevel((4 * value) / max);
    return clampLevel((4 * rankOf(value)) / positive.length);
  };
}

/**
 * GitHub 风格热力图：列 = 周，行 = 星期。最后一列是今天所在周，向前取 `weekCount` 列。
 */
export function buildHeatmap(
  days: readonly UsageActivityDay[],
  today: string,
  mode: HeatmapMode,
  weekStart: WeekStart,
  weekCount = 53,
): HeatmapGrid {
  const byDate = new Map(days.map((day) => [day.date, day]));
  const firstData = days.length > 0 ? days[0].date : today;
  const todayDow = parseDate(today).getDay();
  const offsetInWeek = (todayDow - weekStart + 7) % 7;
  const lastWeekStart = addDays(today, -offsetInWeek);
  const gridStart = addDays(lastWeekStart, -7 * (weekCount - 1));

  const weeks: HeatmapCell[][] = [];
  let running = 0;
  let runningTurns = 0;
  for (let w = 0; w < weekCount; w += 1) {
    const start = addDays(gridStart, w * 7);
    const end = addDays(start, 6);
    const column: HeatmapCell[] = [];
    let weekTokens = 0;
    let weekTurns = 0;
    for (let d = 0; d < 7; d += 1) {
      const date = addDays(start, d);
      const outside = date > today || date < firstData;
      const day = outside ? undefined : byDate.get(date);
      const tokens = day?.tokens ?? 0;
      const turns = day?.turns ?? 0;
      weekTokens += tokens;
      weekTurns += turns;
      if (!outside) {
        running += tokens;
        runningTurns += turns;
      }
      column.push({
        date,
        outside,
        tokens,
        turns,
        value: mode === "cumulative" ? running : tokens,
        valueTurns: mode === "cumulative" ? runningTurns : turns,
        level: 0,
        weekStart: start,
        weekEnd: end,
      });
    }
    if (mode === "weekly") {
      for (const cell of column) {
        cell.value = weekTokens;
        cell.valueTurns = weekTurns;
      }
    }
    weeks.push(column);
  }

  const cells = weeks.flat().filter((cell) => !cell.outside);
  const levelOf = levelScale(cells.map((cell) => cell.value), mode);
  for (const cell of cells) {
    cell.level = levelOf(cell.value, cell.valueTurns > 0);
  }

  const months: HeatmapGrid["months"] = [];
  weeks.forEach((column, index) => {
    const first = column.find((cell) => cell.date.endsWith("-01"));
    if (first) months.push({ column: index, date: first.date });
  });
  // 首列落在月中时补一个标签，但离下一个标签太近（< 3 列）就省掉，免得叠字。
  if (months.length === 0 || months[0].column >= 3) {
    months.unshift({ column: 0, date: weeks[0][0].date });
  }
  return { weeks, months };
}

export interface ModelSeries {
  dates: string[];
  models: string[];
  /** recharts 用的行：{ date, [model]: tokens }。 */
  rows: Array<Record<string, string | number>>;
}

export const OTHER_MODELS_KEY = "__other__";

/** 近 N 日按模型的趋势：取总量前 `maxModels` 个模型，其余并入「其他」。 */
export function buildModelSeries(
  points: readonly UsageModelDayPoint[],
  today: string,
  rangeDays: number,
  maxModels = 5,
): ModelSeries {
  const start = addDays(today, -(rangeDays - 1));
  const dates = Array.from({ length: rangeDays }, (_, index) => addDays(start, index));
  const inRange = points.filter((point) => point.date >= start && point.date <= today && point.tokens > 0);
  const totals = new Map<string, number>();
  for (const point of inRange) totals.set(point.model, (totals.get(point.model) ?? 0) + point.tokens);
  const ranked = [...totals.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  const kept = ranked.slice(0, maxModels).map(([model]) => model);
  const keptSet = new Set(kept);
  const models = ranked.length > maxModels ? [...kept, OTHER_MODELS_KEY] : kept;
  const rows = dates.map((date) => {
    const row: Record<string, string | number> = { date };
    for (const model of models) row[model] = 0;
    return row;
  });
  const rowByDate = new Map(rows.map((row) => [row.date as string, row]));
  for (const point of inRange) {
    const row = rowByDate.get(point.date);
    if (!row) continue;
    const key = keptSet.has(point.model) ? point.model : OTHER_MODELS_KEY;
    row[key] = (row[key] as number) + point.tokens;
  }
  return { dates, models, rows };
}

function intlLocale(language: string): string {
  return language.startsWith("zh") ? "zh-CN" : "en-US";
}

/**
 * 紧凑数字：zh 用万 / 亿（"67.3 亿"），en 用 K / M / B（"6.7B"）。
 * 单位由 Intl 给出，源码里不写死中文。
 */
export function formatCompactNumber(value: number, language: string): string {
  const zh = language.startsWith("zh");
  const parts = new Intl.NumberFormat(intlLocale(language), {
    notation: "compact",
    maximumFractionDigits: 1,
  }).formatToParts(value);
  if (!zh) return parts.map((part) => part.value).join("");
  const unit = parts.find((part) => part.type === "compact")?.value;
  const number = parts.filter((part) => part.type !== "compact" && part.type !== "literal").map((part) => part.value).join("");
  return unit ? `${number} ${unit}` : number;
}

export function formatFullNumber(value: number, language: string): string {
  return new Intl.NumberFormat(intlLocale(language), { maximumFractionDigits: 0 }).format(value);
}

export function formatLongDate(value: string, language: string): string {
  return new Intl.DateTimeFormat(intlLocale(language), { year: "numeric", month: "long", day: "numeric" }).format(parseDate(value));
}

export function formatMonthLabel(value: string, language: string): string {
  return new Intl.DateTimeFormat(intlLocale(language), { month: "short" }).format(parseDate(value));
}

export function formatShortDate(value: string, language: string): string {
  return new Intl.DateTimeFormat(intlLocale(language), {
    month: language.startsWith("zh") ? "numeric" : "short",
    day: "numeric",
  }).format(parseDate(value));
}

export interface DurationParts {
  days: number;
  hours: number;
  minutes: number;
}

/** 时长拆成天 / 小时 / 分钟（向下取整）。 */
export function splitDuration(ms: number): DurationParts {
  const totalMinutes = Math.max(0, Math.floor(ms / 60_000));
  return {
    days: Math.floor(totalMinutes / 1440),
    hours: Math.floor((totalMinutes % 1440) / 60),
    minutes: totalMinutes % 60,
  };
}
