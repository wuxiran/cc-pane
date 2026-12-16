import { Suspense } from "react";
import { useTranslation } from "react-i18next";
import { lazyWithRetry } from "@/lib/lazyRetry";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { moveWorkbenchOutOfDock, useWorkbenchShownInDock } from "@/components/workbench/workbenchDock";
import { Button } from "@/components/ui/button";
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
  const shownInDock = useWorkbenchShownInDock();

  if (homeMode === "overview") {
    return <HomeDashboard onOpenTerminal={onOpenTerminal} onOpenWorkbench={() => setHomeMode("workbench")} />;
  }
  // 画布同一时刻只挂一份（原因见 workbenchDock.ts）：右侧面板正显示着，这里只放占位。
  if (shownInDock) {
    return (
      <div
        data-testid="workbench-in-dock-placeholder"
        className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center"
        style={{ background: "var(--app-bg-deep)" }}
      >
        <p className="text-[length:var(--text-title)] font-semibold text-[var(--app-text-secondary)]">{t("inDock.title")}</p>
        <p className="max-w-md text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{t("inDock.hint")}</p>
        <div className="flex gap-2">
          <Button size="sm" variant="outline" onClick={moveWorkbenchOutOfDock} data-testid="workbench-move-out-of-dock">
            {t("inDock.showHere")}
          </Button>
          <Button size="sm" variant="ghost" onClick={() => setHomeMode("overview")}>
            {t("enterOverview")}
          </Button>
        </div>
      </div>
    );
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
