import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  BROWSER_IMPORT_ERROR_CODES,
  browserImportService,
  type BrowserCookieImportResult,
  type BrowserImportErrorCode,
  type BrowserImportSource,
} from "@/services/browserImportService";
import { getErrorMessage } from "@/utils";
import { getErrorCode } from "@/utils/errorTranslation";
import { SettingsBlock, SettingsHint, SettingsRow, SettingsSection } from "./layout";

type LoadState =
  | { status: "loading" }
  | { status: "ready"; sources: BrowserImportSource[] }
  | { status: "error"; message: string };

type ImportState =
  | { status: "idle" }
  | { status: "running" }
  | { status: "done"; result: BrowserCookieImportResult }
  | { status: "error"; message: string };

function isKnownCode(code: string | null): code is BrowserImportErrorCode {
  return code !== null && (BROWSER_IMPORT_ERROR_CODES as readonly string[]).includes(code);
}

function describeImportError(error: unknown, t: TFunction<"settings">): string {
  const code = getErrorCode(error);
  return isKnownCode(code) ? t(`browserImport.errors.${code}`) : getErrorMessage(error);
}

export default function BrowserImportSection() {
  const { t } = useTranslation("settings");
  const [load, setLoad] = useState<LoadState>({ status: "loading" });
  const [sourceId, setSourceId] = useState("");
  const [profileId, setProfileId] = useState("");
  const [importState, setImportState] = useState<ImportState>({ status: "idle" });

  const describeError = (error: unknown) => describeImportError(error, t);

  useEffect(() => {
    let cancelled = false;
    browserImportService.listSources().then(
      (sources) => {
        if (cancelled) return;
        setLoad({ status: "ready", sources });
        const first = sources[0];
        if (first) {
          setSourceId(first.id);
          setProfileId(first.profiles[0]?.id ?? "");
        }
      },
      (error: unknown) => {
        if (!cancelled) setLoad({ status: "error", message: describeImportError(error, t) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [t]);

  const sources = load.status === "ready" ? load.sources : [];
  const source = useMemo(() => sources.find((s) => s.id === sourceId), [sources, sourceId]);

  const selectSource = (next: string) => {
    setSourceId(next);
    setProfileId(sources.find((s) => s.id === next)?.profiles[0]?.id ?? "");
    setImportState({ status: "idle" });
  };

  const runImport = async () => {
    if (!sourceId || !profileId) return;
    setImportState({ status: "running" });
    try {
      const result = await browserImportService.importCookies(sourceId, profileId);
      setImportState({ status: "done", result });
    } catch (error) {
      setImportState({ status: "error", message: describeError(error) });
    }
  };

  const sourceName = source?.name ?? "Chrome";

  const selectClass = "w-56 shrink-0 bg-[var(--app-content)] text-[length:var(--text-row)]";

  // 分区标题/说明由多分区页的分区头承担（settingsPanes: browser）
  return (
    <SettingsSection
      sectionId="browser-import-sources"
      title={t("browserImport.importTitle")}
      description={t("browserImport.importHint")}
    >
      {load.status === "loading" && (
        <SettingsBlock className="py-3"><SettingsHint>{t("browserImport.loading")}</SettingsHint></SettingsBlock>
      )}
      {load.status === "error" && (
        <SettingsBlock className="py-3">
          <p role="alert" className="m-0 text-[length:var(--text-small)] text-[var(--app-status-danger)]">{load.message}</p>
        </SettingsBlock>
      )}
      {load.status === "ready" && sources.length === 0 && (
        <SettingsBlock className="py-3"><SettingsHint>{t("browserImport.noSources")}</SettingsHint></SettingsBlock>
      )}

      {load.status === "ready" && sources.length > 0 && (
        <>
          <SettingsRow
            title={t("browserImport.browser")}
            htmlFor="browser-import-source"
            control={(
              <Select value={sourceId} onValueChange={selectSource}>
                <SelectTrigger id="browser-import-source" aria-label={t("browserImport.browser")} className={selectClass}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {sources.map((s) => (
                    <SelectItem key={s.id} value={s.id}>{s.name}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          />
          <SettingsRow
            title={t("browserImport.profile")}
            htmlFor="browser-import-profile"
            control={(
              <Select value={profileId} onValueChange={(next) => { setProfileId(next); setImportState({ status: "idle" }); }}>
                <SelectTrigger id="browser-import-profile" aria-label={t("browserImport.profile")} className={selectClass}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {(source?.profiles ?? []).map((p) => (
                    <SelectItem key={p.id} value={p.id}>
                      {p.name === p.id ? p.name : `${p.name} (${p.id})`}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          />
          <SettingsBlock className="flex flex-col gap-3">
            <ul className="m-0 list-disc pl-5 text-[length:var(--text-small)] leading-5 text-[var(--app-text-secondary)]">
              <li>{t("browserImport.noteQuit", { browser: sourceName })}</li>
              <li>{t("browserImport.noteKeychain")}</li>
              <li>{t("browserImport.noteOneTime")}</li>
              <li>{t("browserImport.noteRelogin")}</li>
            </ul>
            <div className="flex items-center justify-end">
              <Button
                variant="secondary"
                size="sm"
                onClick={runImport}
                disabled={!profileId || importState.status === "running"}
              >
                {importState.status === "running"
                  ? t("browserImport.importing")
                  : t("browserImport.importButton", { browser: sourceName })}
              </Button>
            </div>
            {importState.status === "done" && (
              <p role="status" className="m-0 text-[length:var(--text-small)] text-[var(--app-text-secondary)]">
                {t("browserImport.result", {
                  imported: importState.result.imported,
                  domains: importState.result.domains,
                })}
                {importState.result.failed > 0 &&
                  ` ${t("browserImport.resultFailed", { failed: importState.result.failed })}`}
              </p>
            )}
            {importState.status === "error" && (
              <p role="alert" className="m-0 text-[length:var(--text-small)] text-[var(--app-status-danger)]">
                {importState.message}
              </p>
            )}
          </SettingsBlock>
        </>
      )}
    </SettingsSection>
  );
}
