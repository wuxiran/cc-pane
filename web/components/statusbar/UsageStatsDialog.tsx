// 详细使用统计（Token 构成 / 缓存命中率 / 趋势）：状态栏用量预览的「更多」打开。
// 原是设置里的「使用统计」页；它是数据看板而不是设置项，所以移出设置。
// HomeUsageStats 静态依赖 recharts，只在弹窗打开时懒加载。
import { Suspense } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { lazyWithRetry } from "@/lib/lazyRetry";
import { useUsageStatsDialogStore } from "./usageStatsDialogStore";

const HomeUsageStats = lazyWithRetry(() => import("@/components/home/HomeUsageStats"), "HomeUsageStats");

export default function UsageStatsDialog() {
  const { t } = useTranslation("settings");
  const open = useUsageStatsDialogStore((state) => state.open);
  const setOpen = useUsageStatsDialogStore((state) => state.setOpen);
  if (!open) return null;
  return (
    <Dialog open onOpenChange={setOpen}>
      <DialogContent
        data-testid="usage-stats-dialog"
        resizable
        className="flex max-h-[88vh] w-[min(1080px,92vw)] max-w-[95vw] flex-col overflow-hidden p-0"
      >
        <DialogHeader className="shrink-0 border-b border-[var(--app-border)] px-6 pb-3 pt-5">
          <DialogTitle>{t("usageStats.title")}</DialogTitle>
          <DialogDescription>{t("usageStats.description")}</DialogDescription>
        </DialogHeader>
        <div className="app-scrollbar min-h-0 flex-1 overflow-y-auto px-6 py-4">
          <Suspense fallback={<div role="status">{t("loading", { ns: "common" })}</div>}>
            <HomeUsageStats />
          </Suspense>
        </div>
      </DialogContent>
    </Dialog>
  );
}
