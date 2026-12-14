import { Suspense } from "react";
import { useTranslation } from "react-i18next";
import { lazyWithRetry } from "@/lib/lazyRetry";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { OpenTerminalOptions } from "@/types";
import HomeDashboard from "./HomeDashboard";

// 画布依赖 @xyflow/react，首次进首页才加载。
const WorkbenchView = lazyWithRetry(() => import("@/components/workbench/WorkbenchView"), "WorkbenchView");

interface HomeRootProps {
  onOpenTerminal: (opts: OpenTerminalOptions) => void;
}

/**
 * 首页（docs/118 §7.1）：默认是工作台；原来的概览仪表盘保留，HUD 上一键切过去、再切回来。
 * 选择记在本地，下次打开沿用。
 */
export default function HomeRoot({ onOpenTerminal }: HomeRootProps) {
  const { t } = useTranslation("workbench");
  const homeMode = useWorkbenchStore((s) => s.homeMode);
  const setHomeMode = useWorkbenchStore((s) => s.setHomeMode);

  if (homeMode === "overview") {
    return <HomeDashboard onOpenTerminal={onOpenTerminal} onOpenWorkbench={() => setHomeMode("workbench")} />;
  }
  return (
    <Suspense
      fallback={
        <div role="status" className="flex h-full items-center justify-center text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
          {t("loading")}
        </div>
      }
    >
      <WorkbenchView onOpenTerminal={onOpenTerminal} onShowOverview={() => setHomeMode("overview")} />
    </Suspense>
  );
}
