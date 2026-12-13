import { useEffect, useState } from "react";
import { DatabaseZap } from "lucide-react";
import { useTranslation } from "react-i18next";
import AlertBannerShell, {
  alertBannerDescClass,
  alertBannerTitleClass,
} from "@/components/layout/AlertBannerShell";
import {
  storageHealthService,
  type StorageHealthSnapshot,
} from "@/services/storageHealthService";

/**
 * 主库/记忆库退回内存库时的常驻告警。
 *
 * 后端为了让 app 还能打开会改用内存库，但内存库退出即整体丢弃——此前只写一行
 * error 日志，用户会白干一整天。这里用 danger 横幅钉在顶部，没有关闭叉，
 * 只能点「我知道了」确认（确认只在本次运行内生效，下次启动仍降级会再出现）。
 */
export default function StorageFallbackBanner() {
  const { t } = useTranslation("common");
  const [health, setHealth] = useState<StorageHealthSnapshot | null>(null);
  const [acknowledged, setAcknowledged] = useState(false);

  useEffect(() => {
    let cancelled = false;
    storageHealthService
      .getStorageHealth()
      .then((snapshot) => {
        if (!cancelled) setHealth(snapshot);
      })
      .catch((error: unknown) => {
        console.error("[storage-health] failed to query storage health", error);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  if (acknowledged || !health?.degraded || health.fallbacks.length === 0) return null;

  return (
    <AlertBannerShell
      tone="danger"
      role="alert"
      ariaLive="assertive"
      icon={<DatabaseZap className="size-3.5" strokeWidth={1.6} />}
      action={
        <button
          type="button"
          onClick={() => setAcknowledged(true)}
          className="shrink-0 rounded-md border border-[var(--app-status-danger-border)] px-2 py-0.5 text-[length:var(--text-caption)] text-[var(--app-text-primary)] hover:bg-[var(--app-hover)]"
        >
          {t("storageFallback.acknowledge")}
        </button>
      }
    >
      <p className={alertBannerTitleClass}>{t("storageFallback.title")}</p>
      <p className={alertBannerDescClass}>{t("storageFallback.impact")}</p>
      <ul className="m-0 mt-1 list-none space-y-0.5 p-0">
        {health.fallbacks.map((fallback) => (
          <li
            key={`${fallback.component}:${fallback.path}`}
            className={alertBannerDescClass}
          >
            <span className="font-medium text-[var(--app-text-primary)]">
              {t(`storageFallback.component.${fallback.component}`)}
            </span>
            {": "}
            <code className="break-all">{fallback.path}</code>
            {" — "}
            <span className="break-all">{fallback.error}</span>
          </li>
        ))}
      </ul>
    </AlertBannerShell>
  );
}
