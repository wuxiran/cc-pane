// 资源库 · 插件（docs/101 方案 A）：已装的界面插件（开关、设置、卸载）+ 随包示例 + 从文件夹安装。
// 插件和 CC-Panes 同权，安装前的确认框把这件事说清楚；安装 / 启用前用人话列出它申请的能力。
import { useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { FolderOpen, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { toastErr, toastOk } from "@/lib/feedback";
import { clearPluginStorage, currentLang } from "@/plugins/pluginHost";
import { PluginSettingsPanel } from "@/plugins/PluginSlot";
import { forgetPluginRun, usePluginRuntimeStore } from "@/plugins/usePluginRuntimeStore";
import { pluginService } from "@/services/pluginService";
import { isTauriRuntime } from "@/services/runtime";
import { useActivityBarStore } from "@/stores";
import type { PluginInfo, PluginManifest } from "@/types/plugin";
import { translateError } from "@/utils/errorTranslation";
import { LibraryTitle, openExternalUrl } from "./libraryChrome";
import { localized, matchesQuery, rowStatus, splitPlugins, type PluginRowStatus } from "./pluginLibraryModel";

type PendingInstall =
  | { kind: "dir"; path: string; manifest: PluginManifest }
  | { kind: "example"; manifest: PluginManifest }
  /** 从停用切到启用：再确认一次它申请的能力。 */
  | { kind: "enable"; manifest: PluginManifest };

const STATUS_COLOR: Record<PluginRowStatus["kind"], string> = {
  off: "var(--app-text-tertiary)",
  loading: "var(--app-text-tertiary)",
  active: "var(--app-status-success)",
  invalid: "var(--app-status-danger)",
  crashed: "var(--app-status-danger)",
};

export default function PluginsLibraryPage() {
  const { t } = useTranslation("settings");
  const lang = currentLang();
  const active = useActivityBarStore((s) => s.appViewMode === "resources");
  const plugins = usePluginRuntimeStore((s) => s.plugins);
  const listError = usePluginRuntimeStore((s) => s.listError);
  const refresh = usePluginRuntimeStore((s) => s.refresh);
  const [query, setQuery] = useState("");
  const [pending, setPending] = useState<PendingInstall | null>(null);
  const [removing, setRemoving] = useState<PluginInfo | null>(null);
  const [purgeData, setPurgeData] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (active) void refresh();
  }, [active, refresh]);

  const { installed, examples } = useMemo(() => {
    const shown = plugins.filter((plugin) => matchesQuery(plugin, query, lang));
    return splitPlugins(shown);
  }, [plugins, query, lang]);

  const run = async (action: () => Promise<unknown>, ok?: string) => {
    setBusy(true);
    try {
      await action();
      if (ok) toastOk(ok);
      return true;
    } catch (cause) {
      toastErr(t("plugins.failed", { error: translateError(cause) }));
      return false;
    } finally {
      setBusy(false);
      await refresh();
    }
  };

  const pickFolder = async () => {
    const selected = await open({ directory: true, multiple: false, title: t("plugins.pickFolder") });
    if (typeof selected !== "string") return;
    try {
      setPending({ kind: "dir", path: selected, manifest: await pluginService.inspect(selected) });
    } catch (cause) {
      toastErr(t("plugins.failed", { error: translateError(cause) }));
    }
  };

  const confirmInstall = async () => {
    if (!pending) return;
    const { manifest } = pending;
    forgetPluginRun(manifest.id);
    const action = pending.kind === "dir"
      ? () => pluginService.install(pending.path)
      : pending.kind === "example"
        ? () => pluginService.installExample(manifest.id)
        : () => pluginService.setEnabled(manifest.id, true);
    const done = await run(
      action,
      pending.kind === "enable" ? undefined : t("plugins.installed", { name: localized(manifest, manifest.id, lang).name }),
    );
    if (done) setPending(null);
  };

  const toggle = (plugin: PluginInfo, enabled: boolean) => {
    // 停用 → 启用：先列出申请的能力再启用（重新加载出错的插件不再问）
    if (enabled && !plugin.enabled && plugin.manifest) {
      setPending({ kind: "enable", manifest: plugin.manifest });
      return;
    }
    forgetPluginRun(plugin.id);
    void run(() => pluginService.setEnabled(plugin.id, enabled));
  };

  const update = (plugin: PluginInfo) => {
    forgetPluginRun(plugin.id);
    void run(() => pluginService.installExample(plugin.id), t("plugins.updated", { version: plugin.bundledVersion }));
  };

  const confirmUninstall = async () => {
    if (!removing) return;
    const { id } = removing;
    forgetPluginRun(id);
    const done = await run(async () => {
      await pluginService.uninstall(id, purgeData);
      if (purgeData) clearPluginStorage(id);
    });
    if (done) {
      setRemoving(null);
      setPurgeData(false);
    }
  };

  return (
    <div className="flex h-full flex-col" data-testid="plugins-library-page" style={{ background: "var(--app-panel-bg)" }}>
      <header className="flex shrink-0 flex-wrap items-center gap-2 px-6 pb-3 pt-5">
        <LibraryTitle title={t("resourceLibrary.plugins")} intro={t("resourceLibrary.pluginsIntro")} noProfiles={false} />
        <Input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t("plugins.search")}
          className="h-7 w-48 text-xs"
        />
        <Button size="sm" variant="ghost" className="h-7 w-7 p-0" aria-label={t("plugins.refresh")} disabled={busy} onClick={() => void refresh()}>
          <RefreshCw className="h-3.5 w-3.5" />
        </Button>
        <Button size="sm" className="h-7 text-xs" disabled={busy || !isTauriRuntime()} onClick={() => void pickFolder()}>
          <FolderOpen className="mr-1 h-3.5 w-3.5" />
          {t("plugins.installFromFolder")}
        </Button>
      </header>
      <div className="app-scrollbar flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-6 pb-6">
        <p className="m-0 text-[length:var(--text-micro)]" style={{ color: "var(--app-status-warning)" }}>{t("plugins.trust")}</p>
        {!isTauriRuntime() && <p className="m-0 text-xs" style={{ color: "var(--app-text-tertiary)" }}>{t("plugins.desktopOnly")}</p>}
        {listError && <p role="alert" className="m-0 text-xs" style={{ color: "var(--app-status-danger)" }}>{listError}</p>}

        <section aria-label={t("plugins.installedTitle")} className="flex flex-col gap-2">
          <h2 className="m-0 text-[length:var(--text-row)] font-medium" style={{ color: "var(--app-text-primary)" }}>
            {t("plugins.installedTitle")} <span style={{ color: "var(--app-text-tertiary)" }}>{installed.length}</span>
          </h2>
          {installed.length === 0 && (
            <p className="m-0 text-xs" style={{ color: "var(--app-text-tertiary)" }}>{t("plugins.empty")}</p>
          )}
          {installed.map((plugin) => (
            <InstalledRow key={plugin.id} plugin={plugin} lang={lang} busy={busy} onToggle={toggle} onRemove={setRemoving} onUpdate={update} />
          ))}
        </section>

        {examples.length > 0 && (
          <section aria-label={t("plugins.examplesTitle")} className="flex flex-col gap-2">
            <h2 className="m-0 text-[length:var(--text-row)] font-medium" style={{ color: "var(--app-text-primary)" }}>{t("plugins.examplesTitle")}</h2>
            {examples.map((plugin) => {
              const text = localized(plugin.manifest, plugin.id, lang);
              return (
                <div key={plugin.id} className="flex items-start gap-3 rounded-lg border px-3 py-2.5" style={{ borderColor: "var(--app-border)" }} data-testid={`plugin-example-${plugin.id}`}>
                  <div className="min-w-0 flex-1">
                    <span className="text-[length:var(--text-row)] font-medium" style={{ color: "var(--app-text-primary)" }}>{text.name}</span>
                    <p className="m-0 mt-0.5 text-[length:var(--text-micro)]" style={{ color: "var(--app-text-tertiary)" }}>{text.description}</p>
                    {plugin.manifest && plugin.manifest.permissions.length > 0 && (
                      <div className="mt-1 flex flex-wrap items-center gap-1">
                        <PermissionChips permissions={plugin.manifest.permissions} />
                      </div>
                    )}
                  </div>
                  <Button size="sm" variant="outline" className="h-7 text-xs" disabled={busy} onClick={() => plugin.manifest && setPending({ kind: "example", manifest: plugin.manifest })}>
                    {t("plugins.install")}
                  </Button>
                </div>
              );
            })}
          </section>
        )}
      </div>

      {pending && (
        <InstallDialog pending={pending} lang={lang} busy={busy} onCancel={() => setPending(null)} onConfirm={() => void confirmInstall()} />
      )}
      {removing && (
        <Dialog open onOpenChange={(next) => { if (!next) { setRemoving(null); setPurgeData(false); } }}>
          <DialogContent className="sm:max-w-md">
            <DialogHeader>
              <DialogTitle className="text-base">{t("plugins.uninstallTitle", { name: localized(removing.manifest, removing.id, lang).name })}</DialogTitle>
              <DialogDescription className="text-xs leading-relaxed">{t("plugins.uninstallBody")}</DialogDescription>
            </DialogHeader>
            <label className="flex items-center gap-2 text-xs" style={{ color: "var(--app-text-secondary)" }}>
              <input
                type="checkbox"
                checked={purgeData}
                onChange={(e) => setPurgeData(e.target.checked)}
                data-testid="plugin-uninstall-purge"
              />
              {t("plugins.purgeData")}
            </label>
            <DialogFooter>
              <Button size="sm" variant="ghost" onClick={() => setRemoving(null)}>{t("plugins.cancel")}</Button>
              <Button size="sm" variant="destructive" disabled={busy} onClick={() => void confirmUninstall()}>{t("plugins.uninstall")}</Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </div>
  );
}

function PermissionChips({ permissions }: { permissions: readonly string[] }) {
  const { t } = useTranslation("settings");
  return (
    <>
      {permissions.map((permission) => (
        <span
          key={permission}
          className="rounded px-1 text-[length:var(--text-micro)]"
          style={{ background: "var(--app-hover)", color: "var(--app-text-secondary)" }}
          title={t(`plugins.permissionHint.${permission}`, { defaultValue: permission })}
          data-permission={permission}
        >
          {t(`plugins.permission.${permission}`, { defaultValue: permission })}
        </span>
      ))}
    </>
  );
}

/** 安装 / 启用确认框里的权限清单：每条一句人话。 */
function PermissionList({ permissions }: { permissions: readonly string[] }) {
  const { t } = useTranslation("settings");
  if (permissions.length === 0) return <div>{t("plugins.noPermissions")}</div>;
  return (
    <ul className="m-0 flex list-none flex-col gap-1 p-0" data-testid="plugin-permission-list">
      {permissions.map((permission) => (
        <li key={permission} className="flex items-baseline gap-1.5">
          <span className="shrink-0 rounded px-1 text-[length:var(--text-micro)]" style={{ background: "var(--app-hover)", color: "var(--app-text-secondary)" }}>
            {t(`plugins.permission.${permission}`, { defaultValue: permission })}
          </span>
          <span>{t(`plugins.permissionHint.${permission}`, { defaultValue: permission })}</span>
        </li>
      ))}
    </ul>
  );
}

function InstalledRow({
  plugin,
  lang,
  busy,
  onToggle,
  onRemove,
  onUpdate,
}: {
  plugin: PluginInfo;
  lang: "zh" | "en";
  busy: boolean;
  onToggle: (plugin: PluginInfo, enabled: boolean) => void;
  onRemove: (plugin: PluginInfo) => void;
  onUpdate: (plugin: PluginInfo) => void;
}) {
  const { t } = useTranslation("settings");
  const runState = usePluginRuntimeStore((s) => s.run[plugin.id]);
  const hasSettings = usePluginRuntimeStore((s) => Boolean(s.settings[plugin.id]));
  const [showSettings, setShowSettings] = useState(false);
  const status = rowStatus(plugin, runState);
  const text = localized(plugin.manifest, plugin.id, lang);
  const manifest = plugin.manifest;

  return (
    <div className="rounded-lg border px-3 py-2.5" style={{ borderColor: "var(--app-border)" }} data-testid={`plugin-row-${plugin.id}`} data-status={status.kind}>
      <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
        <div className="min-w-48 flex-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-[length:var(--text-row)] font-medium" style={{ color: "var(--app-text-primary)" }}>{text.name}</span>
            {manifest && <span className="text-[length:var(--text-micro)]" style={{ color: "var(--app-text-tertiary)" }}>v{manifest.version}{manifest.author ? ` · ${manifest.author}` : ""}</span>}
            <span className="text-[length:var(--text-micro)]" style={{ color: STATUS_COLOR[status.kind] }}>{t(`plugins.status.${status.kind}`)}</span>
            {manifest && <PermissionChips permissions={manifest.permissions} />}
          </div>
          {text.description && <p className="m-0 mt-0.5 text-[length:var(--text-micro)]" style={{ color: "var(--app-text-tertiary)" }}>{text.description}</p>}
          {(status.kind === "invalid" || status.kind === "crashed") && (
            <p role="alert" className="m-0 mt-0.5 break-all text-[length:var(--text-micro)]" style={{ color: "var(--app-status-danger)" }}>{status.message}</p>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {manifest?.repository && (
            <Button size="sm" variant="ghost" className="h-7 text-xs" onClick={() => void openExternalUrl(manifest.repository!)}>{t("plugins.details")}</Button>
          )}
          {hasSettings && (
            <Button size="sm" variant="ghost" className="h-7 text-xs" aria-expanded={showSettings} onClick={() => setShowSettings((v) => !v)}>
              {t("plugins.settings")}
            </Button>
          )}
          {plugin.bundledVersion && (
            <Button size="sm" variant="outline" className="h-7 text-xs" disabled={busy} onClick={() => onUpdate(plugin)} data-testid={`plugin-update-${plugin.id}`}>
              {t("plugins.update", { version: plugin.bundledVersion })}
            </Button>
          )}
          {status.kind === "crashed" && (
            <Button size="sm" variant="outline" className="h-7 text-xs" disabled={busy} onClick={() => onToggle(plugin, true)}>{t("plugins.retry")}</Button>
          )}
          <Button size="sm" variant="ghost" className="h-7 text-xs" disabled={busy} onClick={() => onRemove(plugin)}>{t("plugins.uninstall")}</Button>
          <Switch
            aria-label={t("plugins.enable")}
            checked={plugin.enabled}
            disabled={busy || status.kind === "invalid"}
            onCheckedChange={(checked) => onToggle(plugin, checked)}
          />
        </div>
      </div>
      {hasSettings && showSettings && (
        <div className="mt-2 border-t pt-2" style={{ borderColor: "var(--app-border)" }}>
          <PluginSettingsPanel pluginId={plugin.id} />
        </div>
      )}
    </div>
  );
}

function InstallDialog({
  pending,
  lang,
  busy,
  onCancel,
  onConfirm,
}: {
  pending: PendingInstall;
  lang: "zh" | "en";
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const { t } = useTranslation("settings");
  const { manifest } = pending;
  const text = localized(manifest, manifest.id, lang);
  return (
    <Dialog open onOpenChange={(next) => { if (!next) onCancel(); }}>
      <DialogContent className="sm:max-w-md" data-testid="plugin-install-dialog">
        <DialogHeader>
          <DialogTitle className="text-base">
            {t(pending.kind === "enable" ? "plugins.enableTitle" : "plugins.installTitle", { name: text.name, version: manifest.version })}
          </DialogTitle>
          <DialogDescription className="text-xs leading-relaxed">{text.description}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-1.5 text-xs" style={{ color: "var(--app-text-secondary)" }}>
          {manifest.author && <div>{t("plugins.author", { author: manifest.author })}</div>}
          {pending.kind === "dir" && <div className="break-all">{t("plugins.from", { path: pending.path })}</div>}
          <div className="flex flex-col gap-1">
            {t("plugins.permissions")}
            <PermissionList permissions={manifest.permissions} />
          </div>
          <p className="m-0 mt-1" style={{ color: "var(--app-status-warning)" }}>{t("plugins.trustConfirm")}</p>
        </div>
        <DialogFooter>
          <Button size="sm" variant="ghost" onClick={onCancel}>{t("plugins.cancel")}</Button>
          <Button size="sm" disabled={busy} onClick={onConfirm} data-testid="plugin-install-confirm">
            {t(pending.kind === "enable" ? "plugins.enable" : "plugins.install")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
