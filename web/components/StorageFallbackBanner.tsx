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

/** 健康查询最多尝试几次（含首次）。 */
export const STORAGE_HEALTH_MAX_ATTEMPTS = 3;
/** 第 n 次失败后等待 `BASE * 2^(n-1)` 毫秒再试。 */
export const STORAGE_HEALTH_RETRY_BASE_MS = 1_000;

/**
 * 主库/记忆库退回内存库时的常驻告警。
 *
 * 后端为了让 app 还能打开会改用内存库，但内存库退出即整体丢弃——此前只写一行
 * error 日志，用户会白干一整天。这里用 danger 横幅钉在顶部，没有关闭叉，
 * 只能点「我知道了」确认（确认只在本次运行内生效，下次启动仍降级会再出现）。
 * 文案按组件说明丢什么（主库记录 / 记忆），不声称项目文件会丢。
 *
 * 健康查询失败时按指数退避重试有限次；仍失败就保持隐藏并记 error 日志。
 */
export default function StorageFallbackBanner() {
  const { t } = useTranslation("common");
  const [health, setHealth] = useState<StorageHealthSnapshot | null>(null);
  const [acknowledged, setAcknowledged] = useState(false);

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const attempt = (n: number) => {
      storageHealthService
        .getStorageHealth()
        .then((snapshot) => {
          if (!cancelled) setHealth(snapshot);
        })
        .catch((error: unknown) => {
          if (cancelled) return;
          if (n >= STORAGE_HEALTH_MAX_ATTEMPTS) {
            console.error(
              `[storage-health] failed to query storage health after ${n} attempts; banner stays hidden`,
              error,
            );
            return;
          }
          console.warn(`[storage-health] query attempt ${n} failed, retrying`, error);
          timer = setTimeout(() => attempt(n + 1), STORAGE_HEALTH_RETRY_BASE_MS * 2 ** (n - 1));
        });
    };
    attempt(1);
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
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
            data-component={fallback.component}
            className={alertBannerDescClass}
          >
            <span className="font-medium text-[var(--app-text-primary)]">
              {t(`storageFallback.component.${fallback.component}`)}
            </span>
            {": "}
            {t(`storageFallback.loss.${fallback.component}`)}
            <br />
            <code className="break-all">{fallback.path}</code>
            {" — "}
            <span className="break-all">{fallback.error}</span>
          </li>
        ))}
      </ul>
    </AlertBannerShell>
  );
}
