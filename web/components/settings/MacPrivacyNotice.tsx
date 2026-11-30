// macOS 隐私保护（TCC）提示：CC-Panes 没有「完全磁盘访问权限」时，CLI 访问桌面/文稿/下载/
// iCloud/外接盘会在电脑屏幕上弹系统确认框——远程（iPad/手机）看不到，会话卡住或报无权限。
// 非强制：不授权也能用。App 不能代点系统弹窗，只能把设置面板打开。
// variant="home" 可关闭 + 不再提示；variant="settings" 常驻展示状态（设置页是找回入口）。
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ShieldAlert, ShieldCheck, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useWorkspacesStore } from "@/stores";
import { dismissMacPrivacyHint, isMacPrivacyHintDismissed, isMacProtectedPath } from "@/lib/macPrivacy";
import {
  getMacPrivacyStatus,
  openFullDiskAccessSettings,
  type MacPrivacyStatus,
} from "@/services/macPrivacyService";

const MAX_LISTED_PROJECTS = 5;

/** 读一次 + 窗口重新获得焦点时重读（用户从系统设置回来）。 */
function useMacPrivacyStatus(): MacPrivacyStatus | null {
  const [status, setStatus] = useState<MacPrivacyStatus | null>(null);
  useEffect(() => {
    let cancelled = false;
    const load = () => {
      getMacPrivacyStatus()
        .then((next) => {
          if (!cancelled) setStatus(next);
        })
        .catch(() => undefined);
    };
    load();
    window.addEventListener("focus", load);
    return () => {
      cancelled = true;
      window.removeEventListener("focus", load);
    };
  }, []);
  return status;
}

function useProtectedProjectNames(): string[] {
  const workspaces = useWorkspacesStore((s) => s.workspaces);
  return useMemo(() => {
    const names = new Set<string>();
    for (const workspace of workspaces) {
      for (const project of workspace.projects) {
        if (project.archivedAt || project.ssh || !isMacProtectedPath(project.path)) continue;
        names.add(project.alias || project.path.split("/").filter(Boolean).pop() || project.path);
      }
    }
    return [...names];
  }, [workspaces]);
}

interface MacPrivacyNoticeProps {
  variant: "home" | "settings";
}

export default function MacPrivacyNotice({ variant }: MacPrivacyNoticeProps) {
  const { t } = useTranslation("settings");
  const status = useMacPrivacyStatus();
  const protectedProjects = useProtectedProjectNames();
  const [hidden, setHidden] = useState(() => variant === "home" && isMacPrivacyHintDismissed());

  const handleOpenSettings = useCallback(() => {
    void openFullDiskAccessSettings().catch(() => undefined);
  }, []);
  const handleDismissForever = useCallback(() => {
    dismissMacPrivacyHint();
    setHidden(true);
  }, []);

  if (!status || hidden) return null;
  const denied = status.fullDiskAccess === "denied";
  const drifted = status.daemonAttributionDrifted;
  if (variant === "home" && !denied) return null;
  if (variant === "settings" && !denied && !drifted && status.fullDiskAccess !== "granted") return null;

  const listed = protectedProjects.slice(0, MAX_LISTED_PROJECTS).join(t("macPrivacy.listSeparator"));
  const more = protectedProjects.length - MAX_LISTED_PROJECTS;

  return (
    <div
      role="note"
      data-testid={`mac-privacy-notice-${variant}`}
      className="shape-card relative flex items-start gap-3 rounded-lg border px-4 py-3"
      style={{
        borderColor: denied ? "var(--app-status-warning-border)" : "var(--app-border)",
        background: denied ? "var(--app-status-warning-bg)" : undefined,
      }}
    >
      {denied ? (
        <ShieldAlert aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-[var(--app-status-warning)]" />
      ) : (
        <ShieldCheck aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-[var(--app-status-success)]" />
      )}
      <div className="min-w-0 flex-1 space-y-1.5 text-[length:var(--text-small)] leading-5">
        <p className="m-0 font-medium text-[var(--app-text-primary)]">
          {denied ? t("macPrivacy.deniedTitle") : t("macPrivacy.grantedTitle")}
        </p>
        {denied && <p className="m-0 text-[var(--app-text-secondary)]">{t("macPrivacy.deniedBody")}</p>}
        {denied && variant === "settings" && (
          <p className="m-0 text-[var(--app-text-tertiary)]">{t("macPrivacy.afterGrant")}</p>
        )}
        {drifted && variant === "settings" && (
          <p className="m-0 text-[var(--app-text-secondary)]">{t("macPrivacy.daemonDrifted")}</p>
        )}
        {variant === "settings" && protectedProjects.length > 0 && (
          <p className="m-0 text-[var(--app-text-tertiary)]">
            {t("macPrivacy.protectedProjects", { names: listed })}
            {more > 0 ? t("macPrivacy.protectedProjectsMore", { count: more }) : ""}
          </p>
        )}
        {denied && (
          <div className="flex flex-wrap gap-2 pt-1">
            <Button size="sm" variant="outline" onClick={handleOpenSettings} data-testid="mac-privacy-open-settings">
              {t("macPrivacy.openSettings")}
            </Button>
            {variant === "home" && (
              <Button size="sm" variant="ghost" onClick={handleDismissForever} data-testid="mac-privacy-dismiss">
                {t("macPrivacy.dontShowAgain")}
              </Button>
            )}
          </div>
        )}
      </div>
      {variant === "home" && (
        <button
          type="button"
          aria-label={t("macPrivacy.close")}
          className="shrink-0 rounded p-0.5 text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)]"
          onClick={() => setHidden(true)}
        >
          <X aria-hidden="true" className="size-4" />
        </button>
      )}
    </div>
  );
}
