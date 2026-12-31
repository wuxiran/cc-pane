import { AlertTriangle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { Button } from "@/components/ui/button";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { countLocalAiSessionsAtCwd } from "./launcherConcurrency";

export default function LauncherConcurrencyHint({ cwd, onConfigure }: {
  cwd: string;
  onConfigure: () => void;
}) {
  const { t } = useTranslation("launcher");
  const layoutState = usePanesStore(useShallow((state) => ({
    layouts: state.layouts, rootPane: state.rootPane, currentLayoutId: state.currentLayoutId,
  })));
  const statuses = useTerminalStatusStore((state) => state.statusMap);
  const sessionCount = countLocalAiSessionsAtCwd(layoutState, statuses, cwd);
  if (sessionCount === 0) return null;
  return (
    <div role="status" className="rounded-xl border border-[var(--app-status-warning)]/30 bg-[var(--app-sidebar)] p-3 text-[length:var(--text-small)]">
      <div className="flex items-start gap-2">
        <AlertTriangle className="mt-0.5 size-4 shrink-0 text-[var(--app-status-warning)]" aria-hidden="true" />
        <div className="min-w-0">
          <p>{t("sharedCwdWarning", { count: sessionCount })}</p>
          <p className="mt-1 break-all text-[var(--app-text-tertiary)]">{cwd}</p>
          <p className="mt-1 text-[var(--app-text-secondary)]">{t("sharedCwdHint")}</p>
          <Button variant="outline" size="sm" className="mt-2" onClick={onConfigure}>{t("sharedCwdConfigure")}</Button>
        </div>
      </div>
    </div>
  );
}
