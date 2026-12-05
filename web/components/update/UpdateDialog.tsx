import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  ExternalLink,
  LoaderCircle,
  RotateCcw,
  Sparkles,
  Wrench,
  Zap,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import packageJson from "../../../package.json";
import logoUrl from "@/assets/logo.svg";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { Progress } from "@/components/ui/progress";
import { hasBusySessions } from "@/lib/interruptGate";
import { useSettingsStore, useUpdateDialogStore } from "@/stores";
import {
  downloadAndInstallUpdate,
  getUpdateErrorHint,
  type UpdateInstallProgress,
} from "@/services/updaterService";
import { isTauriRuntime } from "@/services/runtime";
import { getErrorMessage, handleErrorSilent } from "@/utils";
import {
  parseReleaseHighlights,
  releasePageUrl,
  type ReleaseSectionKind,
} from "./releaseHighlights";

type DialogView = "confirm" | "progress" | "error";

const SECTION_META: Record<ReleaseSectionKind, { labelKey: "updateDialogSectionAdded" | "updateDialogSectionImproved" | "updateDialogSectionFixed"; icon: typeof Sparkles; tone: string }> = {
  added: { labelKey: "updateDialogSectionAdded", icon: Sparkles, tone: "text-[var(--app-accent)]" },
  improved: { labelKey: "updateDialogSectionImproved", icon: Zap, tone: "text-[var(--app-status-success)]" },
  fixed: { labelKey: "updateDialogSectionFixed", icon: Wrench, tone: "text-[var(--app-status-warning)]" },
};

function formatMb(bytes: number): string {
  return (bytes / 1024 / 1024).toFixed(1);
}

/**
 * 应用内更新弹框：替代原生 ask()。由 useUpdateDialogStore 驱动，
 * updaterService.promptAndInstallUpdate 打开；同一个弹框里走完 确认 → 下载 → 安装 → 重启。
 * 挂在 AppShell 一次。
 */
export default function UpdateDialog() {
  const { t, i18n } = useTranslation("settings");
  const open = useUpdateDialogStore((s) => s.open);
  const update = useUpdateDialogStore((s) => s.update);
  const busyAtOpen = useUpdateDialogStore((s) => s.busy);
  const setMounted = useUpdateDialogStore((s) => s.setMounted);
  const close = useUpdateDialogStore((s) => s.close);
  const [currentVersion, setCurrentVersion] = useState(packageJson.version);
  const [view, setView] = useState<DialogView>("confirm");
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<UpdateInstallProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const primaryRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    setMounted(true);
    return () => setMounted(false);
  }, [setMounted]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    getVersion().then(setCurrentVersion).catch((reason) => {
      handleErrorSilent(reason, "get app version for update dialog");
    });
  }, []);

  // 每次打开重置到确认态
  useEffect(() => {
    if (!open) return;
    setView("confirm");
    setBusy(busyAtOpen);
    setProgress(null);
    setError(null);
  }, [open, busyAtOpen, update]);

  const highlights = useMemo(() => parseReleaseHighlights(update?.body), [update?.body]);

  const install = useCallback(async () => {
    if (!update) return;
    // 打开后才开始跑的会话：先亮出警告，让用户再点一次
    if (!busy && hasBusySessions()) {
      setBusy(true);
      return;
    }
    setView("progress");
    setProgress(null);
    setError(null);
    try {
      await downloadAndInstallUpdate(update, setProgress);
    } catch (reason) {
      const message = getErrorMessage(reason);
      const hint = getUpdateErrorHint(message, i18n.language).trim();
      setError(hint ? `${message}\n\n${hint}` : message);
      setView("error");
    }
  }, [busy, i18n.language, update]);

  const skipVersion = useCallback(() => {
    const store = useSettingsStore.getState();
    if (update && store.settings) {
      void store
        .saveSettings({
          ...store.settings,
          update: {
            ...store.settings.update,
            skippedVersion: update.version,
            lastNotifiedAt: new Date().toISOString(),
          },
        })
        .catch((reason) => handleErrorSilent(reason, "persist skipped update version"));
    }
    close();
  }, [close, update]);

  const openReleasePage = useCallback(async () => {
    if (!update) return;
    const url = releasePageUrl(update.version);
    try {
      if (isTauriRuntime()) {
        await openUrl(url);
      } else {
        window.open(url, "_blank", "noopener,noreferrer");
      }
    } catch (reason) {
      handleErrorSilent(reason, "open release page");
    }
  }, [update]);

  if (!update) return null;

  const nextVersion = update.version.replace(/^v/i, "");
  const installing = view === "progress";
  const progressLabel = !progress || progress.phase === "starting"
    ? t("updateDialogPreparing")
    : progress.phase === "downloading"
      ? t("updateDialogDownloading")
      : progress.phase === "installing"
        ? t("updateInstalling")
        : t("updateDialogRelaunching");
  const finishing = progress?.phase === "installing" || progress?.phase === "relaunching";

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        // 下载安装中不允许关（关了进度就丢了，安装照样会重启）
        if (!next && !installing) close();
      }}
    >
      <DialogContent
        showCloseButton={false}
        // 默认焦点落在主按钮：落到正文里的链接会把滚动区顶下去，还多一圈焦点框
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          primaryRef.current?.focus();
        }}
        onEscapeKeyDown={(event) => {
          if (installing) event.preventDefault();
        }}
        onPointerDownOutside={(event) => {
          if (installing) event.preventDefault();
        }}
        // 进度态没有描述段，显式置空以免 Radix 报缺 Description
        {...(view === "progress" ? { "aria-describedby": undefined } : {})}
        className="w-[460px] max-w-[92vw] gap-0 overflow-hidden rounded-xl border-[var(--app-border)] bg-[var(--app-panel-bg)] p-0"
      >
        {/* 头部：图标 + 新版本号 + 当前版本 */}
        <div className="flex items-center gap-3 border-b border-[var(--app-border)] px-5 py-4">
          <img src={logoUrl} alt="" aria-hidden="true" className="size-10 shrink-0 rounded-lg" />
          <div className="min-w-0 flex-1">
            <DialogTitle className="text-[length:var(--text-body)] font-semibold text-[var(--app-text-primary)]">
              {view === "error" ? t("updateFailed") : t("updateDialogTitle", { version: nextVersion })}
            </DialogTitle>
            <p className="mt-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
              {t("updateDialogCurrent", { version: currentVersion.replace(/^v/i, "") })}
              <span aria-hidden="true" className="mx-1.5">→</span>
              <span className="text-[var(--app-accent)]">v{nextVersion}</span>
            </p>
          </div>
        </div>

        {view === "confirm" && (
          <div className="max-h-[52vh] space-y-4 overflow-y-auto px-5 py-4">
            <DialogDescription className="line-clamp-3 text-[length:var(--text-small)] leading-5 text-[var(--app-text-secondary)]">
              {highlights.summary || t("updateBodyFallback")}
            </DialogDescription>

            {highlights.sections.length > 0 && (
              <div className="space-y-3" data-testid="update-highlights">
                {highlights.sections.map((section) => {
                  const meta = SECTION_META[section.kind];
                  const Icon = meta.icon;
                  return (
                    <section key={section.kind}>
                      <h3 className={`flex items-center gap-1.5 text-[length:var(--text-caption)] font-semibold uppercase tracking-wide ${meta.tone}`}>
                        <Icon aria-hidden="true" size={13} />
                        {t(meta.labelKey)}
                      </h3>
                      <ul className="mt-1.5 space-y-1 pl-5">
                        {section.items.map((item, index) => (
                          <li
                            key={`${section.kind}-${index}`}
                            className="relative text-[length:var(--text-small)] leading-5 text-[var(--app-text-primary)] before:absolute before:-left-3 before:top-[9px] before:size-1 before:rounded-full before:bg-[var(--app-text-tertiary)]"
                          >
                            {item}
                          </li>
                        ))}
                        {section.total > section.items.length && (
                          <li className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
                            {t("updateDialogMore", { count: section.total - section.items.length })}
                          </li>
                        )}
                      </ul>
                    </section>
                  );
                })}
              </div>
            )}

            <button
              type="button"
              className="inline-flex items-center gap-1 text-[length:var(--text-caption)] text-[var(--app-accent)] hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
              onClick={() => void openReleasePage()}
            >
              {t("updateDialogFullNotes")}
              <ExternalLink aria-hidden="true" size={12} />
            </button>

          </div>
        )}

        {/* 忙碌警告放在滚动区外，长更新说明也不会把它挤出视野 */}
        {view === "confirm" && busy && (
          <div className="px-5 pb-4">
            <div
              role="alert"
              className="flex items-start gap-2 rounded-md border border-[var(--app-status-warning)]/40 bg-[var(--app-status-warning)]/10 px-3 py-2 text-[length:var(--text-small)] leading-5 text-[var(--app-status-warning)]"
            >
              <AlertTriangle aria-hidden="true" size={15} className="mt-0.5 shrink-0" />
              <span>{t("updaterBusyWarning")}</span>
            </div>
          </div>
        )}

        {view === "progress" && (
          <div className="space-y-3 px-5 py-5" aria-live="polite">
            <div className="flex items-center gap-2 text-[length:var(--text-small)] text-[var(--app-text-secondary)]">
              {finishing
                ? <CheckCircle2 aria-hidden="true" size={16} className="text-[var(--app-status-success)]" />
                : <LoaderCircle aria-hidden="true" size={16} className="text-[var(--app-accent)] motion-safe:animate-spin" />}
              <span>{progressLabel}</span>
              {progress?.percent != null && (
                <span className="ml-auto tabular-nums">{progress.percent}%</span>
              )}
            </div>
            <Progress
              value={progress?.percent ?? null}
              aria-label={progressLabel}
              className="h-1.5 bg-[var(--app-hover)] [&>[data-slot=progress-indicator]]:bg-[var(--app-accent)]"
            />
            <p className="flex justify-between text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
              <span>{t("updateDialogRestartHint")}</span>
              {progress && progress.downloadedBytes > 0 && (
                <span className="tabular-nums">
                  {formatMb(progress.downloadedBytes)}
                  {progress.totalBytes ? ` / ${formatMb(progress.totalBytes)}` : ""} MB
                </span>
              )}
            </p>
          </div>
        )}

        {view === "error" && (
          <div className="px-5 py-4">
            <DialogDescription className="whitespace-pre-wrap text-[length:var(--text-small)] leading-5 text-[var(--app-text-secondary)]">
              {error}
            </DialogDescription>
          </div>
        )}

        {/* 底部按钮 */}
        {view !== "progress" && (
          <div className="flex items-center gap-2 border-t border-[var(--app-border)] px-5 py-3">
            {view === "confirm" ? (
              <>
                <Button size="sm" variant="ghost" className="mr-auto text-[var(--app-text-tertiary)]" onClick={skipVersion}>
                  {t("updateSkipVersion")}
                </Button>
                <Button size="sm" variant="secondary" onClick={close}>{t("updateLater")}</Button>
                <Button ref={primaryRef} size="sm" onClick={() => void install()}>
                  <Download aria-hidden="true" size={14} />
                  {t("updateNow")}
                </Button>
              </>
            ) : (
              <>
                <Button size="sm" variant="ghost" className="mr-auto" onClick={() => void openReleasePage()}>
                  <ExternalLink aria-hidden="true" size={14} />
                  {t("updateDownloadPage")}
                </Button>
                <Button size="sm" variant="secondary" onClick={close}>{t("updateDialogClose")}</Button>
                <Button ref={primaryRef} size="sm" onClick={() => void install()}>
                  <RotateCcw aria-hidden="true" size={14} />
                  {t("updateRetry")}
                </Button>
              </>
            )}
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
