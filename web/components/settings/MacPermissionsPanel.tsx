// macOS 系统权限面板：完全磁盘访问权限 + 辅助功能（操作桌面）。
// 设置 →「隐私与安全」常驻展示；启动时缺权限的弹框（MacPermissionsDialog）复用同一块内容。
// App 不能代用户在系统设置里打开开关，只能探测状态、把对应面板打开；从系统设置回来（窗口重新获得焦点）时重读。
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { CircleCheck, CircleAlert, CircleHelp, HardDrive, MousePointerClick } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useWorkspacesStore } from "@/stores";
import { isMacProtectedPath } from "@/lib/macPrivacy";
import {
  getMacPrivacyStatus,
  openAccessibilitySettings,
  openFullDiskAccessSettings,
  requestAccessibilityAccess,
  type MacPrivacyStatus,
} from "@/services/macPrivacyService";

const MAX_LISTED_PROJECTS = 5;

/** 读一次 + 窗口重新获得焦点时重读（用户从系统设置回来）。null = 非 macOS / 非桌面端。 */
export function useMacPrivacyStatus(): { status: MacPrivacyStatus | null; loaded: boolean; reload: () => void } {
  const [status, setStatus] = useState<MacPrivacyStatus | null>(null);
  const [loaded, setLoaded] = useState(false);
  const reload = useCallback(() => {
    getMacPrivacyStatus()
      .then((next) => setStatus(next))
      .catch(() => undefined)
      .finally(() => setLoaded(true));
  }, []);
  useEffect(() => {
    reload();
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [reload]);
  return { status, loaded, reload };
}

/** 是否有需要用户处理的权限（弹框据此决定弹不弹）。无法判断的不算。 */
export function missingMacPermissions(status: MacPrivacyStatus | null): boolean {
  if (!status) return false;
  return status.fullDiskAccess === "denied" || status.accessibility === false;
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

type RowState = "granted" | "denied" | "unknown";

function StateBadge({ state }: { state: RowState }) {
  const { t } = useTranslation("settings");
  const Icon = state === "granted" ? CircleCheck : state === "denied" ? CircleAlert : CircleHelp;
  const color =
    state === "granted"
      ? "var(--app-status-success)"
      : state === "denied"
        ? "var(--app-status-warning)"
        : "var(--app-text-tertiary)";
  return (
    <span className="inline-flex shrink-0 items-center gap-1 text-[length:var(--text-small)]" style={{ color }}>
      <Icon aria-hidden="true" className="size-3.5" />
      {t(`macPermissions.state.${state}`)}
    </span>
  );
}

interface PermissionRowProps {
  testId: string;
  icon: React.ReactNode;
  title: string;
  description: string;
  state: RowState;
  actionLabel: string;
  onAction: () => void;
}

function PermissionRow({ testId, icon, title, description, state, actionLabel, onAction }: PermissionRowProps) {
  return (
    <div data-testid={testId} className="flex items-start gap-3 py-3">
      <span className="mt-0.5 shrink-0 text-[var(--app-text-secondary)]">{icon}</span>
      <div className="min-w-0 flex-1 space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="font-medium text-[var(--app-text-primary)]">{title}</span>
          <StateBadge state={state} />
        </div>
        <p className="m-0 text-[length:var(--text-small)] leading-5 text-[var(--app-text-secondary)]">{description}</p>
      </div>
      {state !== "granted" && (
        <Button size="sm" variant="outline" className="shrink-0" onClick={onAction} data-testid={`${testId}-action`}>
          {actionLabel}
        </Button>
      )}
    </div>
  );
}

interface MacPermissionsPanelProps {
  status: MacPrivacyStatus;
  /** 授权动作之后重读（辅助功能授权是即时生效的）。 */
  onChanged?: () => void;
}

export default function MacPermissionsPanel({ status, onChanged }: MacPermissionsPanelProps) {
  const { t } = useTranslation("settings");
  const protectedProjects = useProtectedProjectNames();
  const fda: RowState = status.fullDiskAccess;
  const ax: RowState = status.accessibility === undefined ? "unknown" : status.accessibility ? "granted" : "denied";

  const handleFullDisk = useCallback(() => {
    void openFullDiskAccessSettings().catch(() => undefined);
  }, []);
  const handleAccessibility = useCallback(() => {
    // 先让系统把 CC-Panes 加进列表（并弹它自己的提示），再把面板打开，用户只需拨开关
    void requestAccessibilityAccess()
      .then((granted) => {
        if (!granted) return openAccessibilitySettings();
        return undefined;
      })
      .catch(() => undefined)
      .finally(() => onChanged?.());
  }, [onChanged]);

  const listed = protectedProjects.slice(0, MAX_LISTED_PROJECTS).join(t("macPrivacy.listSeparator"));
  const more = protectedProjects.length - MAX_LISTED_PROJECTS;

  return (
    <div data-testid="mac-permissions-panel" className="divide-y divide-[var(--app-border)]">
      <PermissionRow
        testId="mac-permission-full-disk"
        icon={<HardDrive aria-hidden="true" className="size-4" />}
        title={t("macPermissions.fullDisk.title")}
        description={t("macPermissions.fullDisk.desc")}
        state={fda}
        actionLabel={t("macPrivacy.openSettings")}
        onAction={handleFullDisk}
      />
      <PermissionRow
        testId="mac-permission-accessibility"
        icon={<MousePointerClick aria-hidden="true" className="size-4" />}
        title={t("macPermissions.accessibility.title")}
        description={t("macPermissions.accessibility.desc")}
        state={ax}
        actionLabel={t("macPermissions.accessibility.action")}
        onAction={handleAccessibility}
      />
      <div className="space-y-1.5 py-3 text-[length:var(--text-small)] leading-5 text-[var(--app-text-tertiary)]">
        <p className="m-0">{t("macPermissions.afterGrant")}</p>
        {status.daemonAttributionDrifted && (
          <p className="m-0 text-[var(--app-text-secondary)]">{t("macPrivacy.daemonDrifted")}</p>
        )}
        {protectedProjects.length > 0 && fda !== "granted" && (
          <p className="m-0">
            {t("macPrivacy.protectedProjects", { names: listed })}
            {more > 0 ? t("macPrivacy.protectedProjectsMore", { count: more }) : ""}
          </p>
        )}
      </div>
    </div>
  );
}
