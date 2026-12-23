import { useState } from "react";
import { ChevronRight } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Checkbox } from "@/components/ui/checkbox";
import { cn } from "@/lib/utils";
import { lastActiveMs, MIN_LISTED_BYTES } from "@/stores/useDiskCleanupStore";
import { formatRelativeTime, formatSize } from "@/utils/format";
import { artifactLabel, type ArtifactView, type ProjectView } from "./diskCleanupView";

interface DiskProjectRowProps {
  project: ProjectView;
  /** 最大项目的大小，决定条形长度。 */
  largestBytes: number;
  selected: Readonly<Record<string, true>>;
  disabled: boolean;
  onSelect: (paths: string[], selected: boolean) => void;
}

const SMALL_TEXT = "text-[length:var(--text-small)] text-[var(--app-text-tertiary)]";

export default function DiskProjectRow({ project, largestBytes, selected, disabled, onSelect }: DiskProjectRowProps) {
  const { t } = useTranslation("settings");
  const [open, setOpen] = useState(false);
  const selectable = project.artifacts.filter((artifact) => artifact.selectable).map((artifact) => artifact.path);
  const chosen = selectable.filter((path) => selected[path]).length;
  const checked = chosen === 0 ? false : chosen === project.artifacts.length ? true : "indeterminate";
  const name = project.shared ? t("diskCleanup.sharedName", { name: project.name }) : project.name;
  return (
    <div className="px-4 py-3" data-testid="disk-project">
      <div className="flex items-center gap-3">
        <Checkbox
          aria-label={t("diskCleanup.selectProject", { name })}
          checked={checked}
          disabled={disabled || selectable.length === 0}
          onCheckedChange={() => onSelect(selectable, chosen < selectable.length)}
        />
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex min-w-0 flex-1 items-center gap-3 rounded-md text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
        >
          <ChevronRight aria-hidden="true" size={14} className={cn("shrink-0 text-[var(--app-text-tertiary)] transition-transform", open && "rotate-90")} />
          <span className="min-w-0 flex-1">
            <span className="flex items-baseline justify-between gap-3">
              <span className="truncate text-[length:var(--text-row)] font-medium text-[var(--app-text-primary)]">{name}</span>
              <span className="shrink-0 font-mono text-[length:var(--text-small)] tabular-nums text-[var(--app-text-primary)]">
                {project.sizeBytes > 0 ? formatSize(project.sizeBytes) : ""}
                {project.measuring ? ` ${t("diskCleanup.measuring")}` : ""}
              </span>
            </span>
            <span aria-hidden="true" className="my-1.5 block h-1.5 overflow-hidden rounded-full bg-[var(--app-hover)]">
              <span
                className="block h-full rounded-full bg-[var(--app-accent)] transition-[width]"
                style={{ width: `${largestBytes > 0 ? Math.max(1, (project.sizeBytes / largestBytes) * 100) : 0}%` }}
              />
            </span>
            <span className={cn("flex justify-between gap-3", SMALL_TEXT)}>
              <span className="truncate" title={project.path}>{project.path}</span>
              <span className="shrink-0">{t("diskCleanup.folderCount", { count: project.artifacts.length })}</span>
            </span>
          </span>
        </button>
      </div>
      {open ? (
        <ul className="m-0 mt-2 flex list-none flex-col p-0 pl-7">
          {project.artifacts.map((artifact) => (
            <ArtifactRow
              key={artifact.path}
              artifact={artifact}
              label={artifactLabel(artifact, project)}
              checked={Boolean(selected[artifact.path])}
              disabled={disabled}
              onSelect={onSelect}
            />
          ))}
        </ul>
      ) : null}
    </div>
  );
}

interface ArtifactRowProps {
  artifact: ArtifactView;
  label: string;
  checked: boolean;
  disabled: boolean;
  onSelect: (paths: string[], selected: boolean) => void;
}

function ArtifactRow({ artifact, label, checked, disabled, onSelect }: ArtifactRowProps) {
  const { t } = useTranslation("settings");
  const active = lastActiveMs(artifact, artifact.usage);
  const shared = artifact.usage?.sharedBytes ?? 0;
  const kept = artifact.usage?.kept ?? [];
  return (
    <li className="flex items-center gap-3 py-1.5">
      <Checkbox
        aria-label={t("diskCleanup.selectFolder", { path: label })}
        checked={checked}
        disabled={disabled || !artifact.selectable}
        onCheckedChange={(next) => onSelect([artifact.path], next === true)}
      />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[length:var(--text-small)] text-[var(--app-text-primary)]" title={artifact.path}>{label}</span>
        <span className={cn("block truncate", SMALL_TEXT)}>
          {artifact.tool} · {t(`diskCleanup.category.${artifact.category}`)}
          {active ? ` · ${t("diskCleanup.lastActive", { time: formatRelativeTime(new Date(active).toISOString()) })}` : ""}
        </span>
        {artifact.inUseBy ? (
          <span className="block text-[length:var(--text-small)] text-[var(--app-status-warning)]">
            {t("diskCleanup.inUse", { process: artifact.inUseBy })}
          </span>
        ) : null}
        {shared >= MIN_LISTED_BYTES ? (
          <span className={cn("block", SMALL_TEXT)}>{t("diskCleanup.shared", { size: formatSize(shared) })}</span>
        ) : null}
        {kept.length > 0 ? (
          <span className={cn("block", SMALL_TEXT)}>{t("diskCleanup.kept", { names: kept.join(", ") })}</span>
        ) : null}
      </span>
      <span className="shrink-0 font-mono text-[length:var(--text-small)] tabular-nums text-[var(--app-text-secondary)]">
        {artifact.sizeBytes === null ? t("diskCleanup.measuring") : formatSize(artifact.sizeBytes)}
      </span>
    </li>
  );
}
