import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Eraser } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { toastErr, toastOk } from "@/lib/feedback";
import { localHistoryService } from "@/services";
import { nativeConfirm } from "@/services/nativeDialog";
import { formatSize, getErrorMessage } from "@/utils";

interface LegacyCacheCleanupButtonProps {
  projectPath: string;
}

/**
 * 删除项目里旧版本留下的 `.ccpanes/.cache`（快照已改存 CC-Panes 数据目录，旧的只读兜底）。
 * 放在同步盘里的项目清掉它能减轻同步客户端负担。
 */
export default function LegacyCacheCleanupButton({ projectPath }: LegacyCacheCleanupButtonProps) {
  const { t } = useTranslation(["dialogs", "common"]);
  const [busy, setBusy] = useState(false);

  const run = async () => {
    const confirmed = await nativeConfirm(t("legacyCacheCleanupConfirm"), {
      title: t("legacyCacheCleanupTitle"),
      kind: "warning",
    });
    if (!confirmed) return;
    setBusy(true);
    try {
      const report = await localHistoryService.cleanupLegacyProjectCache(projectPath);
      if (report.removedFiles === 0 && report.failedFiles === 0) {
        toastOk(t("legacyCacheCleanupNothing"));
      } else if (report.failedFiles > 0) {
        toastErr(
          t("legacyCacheCleanupPartial", {
            count: report.removedFiles,
            size: formatSize(report.freedBytes),
            failed: report.failedFiles,
          }),
        );
      } else {
        toastOk(
          t("legacyCacheCleanupDone", {
            count: report.removedFiles,
            size: formatSize(report.freedBytes),
          }),
        );
      }
    } catch (error) {
      toastErr(t("legacyCacheCleanupFailed", { error: getErrorMessage(error) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          className="h-7 w-7 p-0"
          disabled={busy}
          onClick={() => void run()}
          aria-label={t("legacyCacheCleanupTitle")}
        >
          <Eraser size={14} />
        </Button>
      </TooltipTrigger>
      <TooltipContent>{t("legacyCacheCleanupTitle")}</TooltipContent>
    </Tooltip>
  );
}
