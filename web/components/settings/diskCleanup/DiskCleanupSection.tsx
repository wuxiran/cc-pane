import { useMemo, useState } from "react";
import { FolderPlus, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { open as openDirectoryDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button, buttonVariants } from "@/components/ui/button";
import { isLowDiskReminderEnabled, setLowDiskReminderEnabled } from "@/lib/lowDiskReminder";
import { useDiskCleanupStore, type CleanFailure } from "@/stores/useDiskCleanupStore";
import { formatSize } from "@/utils/format";
import { SettingsBlock, SettingsHint, SettingsRow, SettingsSection, SettingsSwitchRow } from "../layout";
import DiskProjectRow from "./DiskProjectRow";
import { buildProjectViews, buildVolumeViews, pathsOf, sumBytes, type VolumeView } from "./diskCleanupView";
import { useFreedTogether } from "./useFreedTogether";

export default function DiskCleanupSection() {
  const { t } = useTranslation("settings");
  const state = useDiskCleanupStore();
  const [confirming, setConfirming] = useState(false);
  const [reminder, setReminder] = useState(isLowDiskReminderEnabled);
  const singly = useMemo(
    () => buildProjectViews(state.projects, state.usage, state.unmeasured),
    [state.projects, state.usage, state.unmeasured],
  );
  const diskViews = useMemo(() => buildVolumeViews(state.volumes, singly), [state.volumes, singly]);
  const artifacts = singly.flatMap((project) => project.artifacts);
  const chosen = artifacts.filter((artifact) => state.selected[artifact.path]);
  const stale = artifacts.filter((artifact) => artifact.stale && artifact.selectable);
  const busy = state.phase !== "ready" && state.phase !== "idle";
  // 合计都按「一起清理」算：目录之间互相共用的部分，逐个相加会漏掉。
  const usage = state.phase === "ready" ? state.usage : null;
  const [staleBytes = sumBytes(stale), ...sizes] = useFreedTogether(
    [pathsOf(stale), ...singly.map((project) => pathsOf(project.artifacts)), ...diskViews.map((volume) => volume.paths)],
    usage,
  );
  const [chosenBytes = sumBytes(chosen)] = useFreedTogether([pathsOf(chosen)], usage);
  const projects = singly
    .map((project, index) => ({ ...project, sizeBytes: sizes[index] ?? project.sizeBytes }))
    .sort((a, b) => b.sizeBytes - a.sizeBytes);
  const volumes = diskViews.map((volume, index) => ({
    ...volume,
    reclaimableBytes: sizes[singly.length + index] ?? volume.reclaimableBytes,
  }));
  const scanned = state.phase !== "idle" && state.phase !== "scanning";

  const addFolder = async () => {
    const folder = await openDirectoryDialog({ directory: true, multiple: false });
    if (typeof folder === "string") state.addFolder(folder);
  };

  return (
    <>
      <SettingsSection sectionId="disk-cleanup-scan">
        <SettingsRow
          title={t("diskCleanup.scanTitle")}
          description={t("diskCleanup.scanDesc")}
          control={(
            <>
              <Button variant="secondary" size="sm" disabled={busy} onClick={() => void addFolder()}>
                <FolderPlus aria-hidden="true" />
                {t("diskCleanup.addFolder")}
              </Button>
              <Button size="sm" disabled={busy} onClick={() => void state.scan()}>
                {t(scanned || state.projects.length > 0 ? "diskCleanup.rescan" : "diskCleanup.scan")}
              </Button>
            </>
          )}
        >
          {state.folders.map((folder) => (
            <div key={folder} className="flex items-center gap-2 text-[length:var(--text-small)] text-[var(--app-text-secondary)]">
              <span className="min-w-0 flex-1 truncate" title={folder}>{folder}</span>
              <Button variant="ghost" size="icon-sm" disabled={busy} aria-label={t("diskCleanup.removeFolder", { path: folder })} onClick={() => state.removeFolder(folder)}>
                <X aria-hidden="true" />
              </Button>
            </div>
          ))}
          {state.phase === "scanning" || state.phase === "measuring" ? (
            <SettingsHint><span role="status">{t(`diskCleanup.${state.phase}Status`)}</span></SettingsHint>
          ) : null}
          {state.error ? (
            <p role="alert" className="m-0 break-all text-[length:var(--text-small)] text-[var(--app-status-danger)]">{state.error}</p>
          ) : null}
        </SettingsRow>
        {volumes.map((volume) => <VolumeRow key={volume.mount} volume={volume} />)}
        <SettingsSwitchRow
          id="disk-cleanup-reminder"
          title={t("diskCleanup.lowDisk.setting")}
          description={t("diskCleanup.lowDisk.settingDesc")}
          checked={reminder}
          onCheckedChange={(enabled) => {
            setLowDiskReminderEnabled(enabled);
            setReminder(enabled);
          }}
        />
      </SettingsSection>

      {scanned ? (
        <SettingsSection
          title={t("diskCleanup.projectsTitle")}
          sectionId="disk-cleanup-projects"
          actions={stale.length > 0 ? (
            <Button variant="ghost" size="sm" disabled={state.phase !== "ready"} onClick={() => state.setSelected(stale.map((artifact) => artifact.path), true)}>
              {t("diskCleanup.selectStale", { size: formatSize(staleBytes) })}
            </Button>
          ) : null}
        >
          {projects.length === 0 ? <SettingsBlock><SettingsHint>{t("diskCleanup.empty")}</SettingsHint></SettingsBlock> : null}
          {projects.map((project) => (
            <DiskProjectRow
              key={project.path}
              project={project}
              largestBytes={projects[0].sizeBytes}
              selected={state.selected}
              disabled={state.phase === "cleaning"}
              onSelect={state.setSelected}
            />
          ))}
          <div className="sticky bottom-0 flex flex-wrap items-center justify-between gap-3 rounded-b-lg bg-[var(--app-panel-bg)] px-4 py-3">
            <span role="status" className="text-[length:var(--text-small)] text-[var(--app-text-secondary)]">
              {state.phase === "cleaning"
                ? t("diskCleanup.cleaning", { count: chosen.length })
                : state.freedBytes !== null && chosen.length === 0
                  ? t("diskCleanup.freed", { size: formatSize(state.freedBytes) })
                  : t("diskCleanup.selected", { count: chosen.length, size: formatSize(chosenBytes) })}
            </span>
            <Button variant="destructive" size="sm" disabled={state.phase !== "ready" || chosen.length === 0} onClick={() => setConfirming(true)}>
              {t("diskCleanup.clean")}
            </Button>
          </div>
          {state.failures.length > 0 ? <FailureList failures={state.failures} /> : null}
        </SettingsSection>
      ) : null}

      <AlertDialog open={confirming} onOpenChange={setConfirming}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("diskCleanup.confirmTitle", { count: chosen.length, size: formatSize(chosenBytes) })}</AlertDialogTitle>
            <AlertDialogDescription>{t("diskCleanup.confirmDesc")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("diskCleanup.cancel")}</AlertDialogCancel>
            <AlertDialogAction className={buttonVariants({ variant: "destructive" })} onClick={() => void state.cleanSelected()}>{t("diskCleanup.confirm")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

function VolumeRow({ volume }: { volume: VolumeView }) {
  const { t } = useTranslation("settings");
  const share = (bytes: number) => `${volume.totalBytes > 0 ? (bytes / volume.totalBytes) * 100 : 0}%`;
  const otherBytes = Math.max(0, volume.totalBytes - volume.availableBytes - volume.reclaimableBytes);
  return (
    <SettingsBlock>
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 text-[length:var(--text-small)]">
        <span className="font-medium text-[var(--app-text-primary)]">{volume.name || volume.mount}</span>
        <span className="text-[var(--app-text-secondary)]">
          {t("diskCleanup.volume", {
            free: formatSize(volume.availableBytes),
            total: formatSize(volume.totalBytes),
            size: formatSize(volume.reclaimableBytes),
          })}
        </span>
      </div>
      <div aria-hidden="true" className="mt-2 flex h-2 overflow-hidden rounded-full bg-[var(--app-hover)]">
        <span className="bg-[var(--app-text-tertiary)]" style={{ width: share(otherBytes) }} />
        <span className="bg-[var(--app-accent)]" style={{ width: share(volume.reclaimableBytes) }} />
      </div>
    </SettingsBlock>
  );
}

function FailureList({ failures }: { failures: CleanFailure[] }) {
  const { t } = useTranslation("settings");
  const reason = ({ outcome }: CleanFailure) => {
    if (outcome.status === "inUse") return t("diskCleanup.inUse", { process: outcome.process });
    if (outcome.status === "failed") return outcome.detail;
    return t("diskCleanup.notCleanable");
  };
  return (
    <SettingsBlock>
      <div role="alert" className="flex flex-col gap-1 text-[length:var(--text-small)] text-[var(--app-status-danger)]">
        {failures.map((failure) => <span key={failure.path} className="break-all">{failure.path}：{reason(failure)}</span>)}
      </div>
    </SettingsBlock>
  );
}
