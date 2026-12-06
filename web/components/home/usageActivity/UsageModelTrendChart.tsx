// 按模型的 token 趋势折线（recharts）。由 HomeUsageActivity 懒加载，
// 首页首屏不为图表库付下载成本。
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { CartesianGrid, Line, LineChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import type { UsageModelDayPoint } from "@/types/usageStats";
import {
  buildModelSeries,
  formatCompactNumber,
  formatLongDate,
  formatShortDate,
  OTHER_MODELS_KEY,
} from "./usageActivityMath";

/** 主题图表色（--chart-1..5 随亮 / 暗主题切换），第 6 条留给「其他模型」。 */
const SERIES_COLORS = ["var(--chart-1)", "var(--chart-2)", "var(--chart-3)", "var(--chart-4)", "var(--chart-5)"];
const OTHER_COLOR = "var(--app-text-tertiary)";

interface UsageModelTrendChartProps {
  models: readonly UsageModelDayPoint[];
  today: string;
  rangeDays: number;
}

export default function UsageModelTrendChart({ models, today, rangeDays }: UsageModelTrendChartProps) {
  const { t, i18n } = useTranslation("home");
  const language = i18n.resolvedLanguage ?? i18n.language;
  const series = useMemo(() => buildModelSeries(models, today, rangeDays), [models, today, rangeDays]);
  const label = (model: string) => (model === OTHER_MODELS_KEY ? t("usageActivity.trend.other") : model);
  const color = (model: string, index: number) =>
    model === OTHER_MODELS_KEY ? OTHER_COLOR : SERIES_COLORS[index % SERIES_COLORS.length];

  if (series.models.length === 0) {
    return (
      <div className="flex h-[220px] items-center justify-center text-[length:var(--text-row)] text-[var(--app-text-tertiary)]">
        {t("usageActivity.trend.noData")}
      </div>
    );
  }

  return (
    <div data-testid="usage-model-trend">
      <ul className="mb-2 flex flex-wrap gap-x-4 gap-y-1 text-[length:var(--text-small)] text-[var(--app-text-secondary)]">
        {series.models.map((model, index) => (
          <li key={model} className="inline-flex items-center gap-1.5">
            <span aria-hidden="true" className="size-2 rounded-full" style={{ background: color(model, index) }} />
            <span className="font-mono">{label(model)}</span>
          </li>
        ))}
      </ul>
      <div className="h-[220px] min-w-0">
        <ResponsiveContainer width="100%" height="100%">
          <LineChart data={series.rows} margin={{ top: 8, right: 12, left: 0, bottom: 0 }}>
            <CartesianGrid stroke="var(--app-home-row-border)" strokeDasharray="3 4" vertical={false} />
            <XAxis
              dataKey="date"
              tick={{ fill: "var(--app-text-tertiary)", fontSize: 11 }}
              tickFormatter={(value) => formatShortDate(String(value), language)}
              tickLine={false}
              axisLine={false}
              minTickGap={16}
            />
            <YAxis
              tick={{ fill: "var(--app-text-tertiary)", fontSize: 11 }}
              tickFormatter={(value) => formatCompactNumber(Number(value) || 0, language)}
              width={64}
              axisLine={false}
              tickLine={false}
            />
            <Tooltip
              labelFormatter={(value) => formatLongDate(String(value), language)}
              formatter={(value, name) => [formatCompactNumber(Number(value) || 0, language), label(String(name ?? ""))]}
              contentStyle={{
                background: "var(--app-panel-bg)",
                border: "1px solid var(--app-home-border)",
                borderRadius: 8,
                color: "var(--app-text-primary)",
                fontSize: 12,
              }}
            />
            {series.models.map((model, index) => (
              <Line
                key={model}
                type="monotone"
                dataKey={model}
                name={model}
                stroke={color(model, index)}
                strokeWidth={2}
                dot={rangeDays <= 7}
                activeDot={{ r: 3.5 }}
                isAnimationActive={false}
              />
            ))}
          </LineChart>
        </ResponsiveContainer>
      </div>
    </div>
  );
}
