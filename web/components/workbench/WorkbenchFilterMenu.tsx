import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Filter, Monitor, Server, SquareTerminal } from "lucide-react";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Checkbox } from "@/components/ui/checkbox";
import { cn } from "@/lib/utils";
import { useWorkbenchFilterStore } from "@/stores/useWorkbenchFilterStore";
import {
  facetsOf,
  FILTER_GROUPS,
  hiddenCount,
  isFilterActive,
  type FacetOption,
  type FilterGroup,
} from "@/lib/workbench/hostFilter";
import type { MachineKind } from "@/lib/workbench/machine";
import { useMachineResolver } from "./useMachineResolver";
import type { TaskThread } from "@/types/workbench";

interface WorkbenchFilterMenuProps {
  /** 筛选前的任务（列出可选的主机 / 工作空间 / 项目和数量） */
  threads: readonly TaskThread[];
}

function HostIcon({ kind }: { kind?: MachineKind }) {
  const Icon = kind === "ssh" ? Server : kind === "wsl" ? SquareTerminal : Monitor;
  return <Icon className="size-3.5 shrink-0 text-[var(--app-text-tertiary)]" aria-hidden="true" />;
}

/** 工作台头部的筛选：主机、工作空间、项目三组勾选，三者都勾着的任务才显示。 */
export function WorkbenchFilterMenu({ threads }: WorkbenchFilterMenuProps) {
  const { t } = useTranslation("workbench");
  const hidden = useWorkbenchFilterStore((s) => s.hidden);
  const toggle = useWorkbenchFilterStore((s) => s.toggle);
  const setGroup = useWorkbenchFilterStore((s) => s.setGroup);
  const reset = useWorkbenchFilterStore((s) => s.reset);
  const resolve = useMachineResolver();
  const facets = useMemo(() => facetsOf(threads, resolve), [threads, resolve]);
  const active = isFilterActive(hidden, facets);
  const filteredOut = useMemo(() => hiddenCount(threads, hidden, resolve), [threads, hidden, resolve]);

  const labelOf = (group: FilterGroup, option: FacetOption) => {
    if (group === "host") return option.kind === "local" || !option.label ? t("filter.localHost") : option.label;
    if (group === "workspace" && !option.label) return t("filter.noWorkspace");
    return option.label;
  };

  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="workbench-filter"
          aria-label={t("filter.button")}
          className={cn(
            "inline-flex h-7 items-center gap-1.5 rounded-md border px-2 text-[length:var(--text-caption)] hover:bg-[var(--app-hover)]",
            active
              ? "border-[var(--app-accent)] bg-[var(--app-panel-bg)] text-[var(--app-accent)]"
              : "border-[var(--app-border)] bg-[var(--app-panel-bg)] text-[var(--app-text-secondary)]",
          )}
        >
          <Filter className="size-3.5" aria-hidden="true" />
          {active ? t("filter.active", { count: filteredOut }) : t("filter.button")}
        </button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-80 p-0" data-testid="workbench-filter-panel">
        <div className="flex items-center justify-between border-b border-[var(--app-border)] px-3 py-2">
          <span className="text-[length:var(--text-small)] font-semibold text-[var(--app-text-primary)]">{t("filter.title")}</span>
          <button
            type="button"
            data-testid="workbench-filter-reset"
            disabled={!active}
            className="rounded px-1.5 py-0.5 text-[length:var(--text-caption)] text-[var(--app-accent)] hover:bg-[var(--app-hover)] disabled:opacity-40"
            onClick={reset}
          >
            {t("filter.reset")}
          </button>
        </div>
        <div className="max-h-[60vh] overflow-y-auto py-1">
          {threads.length === 0 && (
            <p className="px-3 py-2 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("filter.empty")}</p>
          )}
          {threads.length > 0 &&
            FILTER_GROUPS.map((group) => {
              const options = facets[group];
              const keys = options.map((option) => option.key);
              return (
                <section key={group} className="px-3 py-1.5" data-testid={`workbench-filter-group-${group}`}>
                  <div className="mb-1 flex items-center gap-2">
                    <span className="text-[length:var(--text-caption)] font-semibold uppercase tracking-wide text-[var(--app-text-tertiary)]">
                      {t(`filter.groups.${group}`)}
                    </span>
                    <span className="ml-auto flex gap-1">
                      <button
                        type="button"
                        className="rounded px-1 text-[length:var(--text-caption)] text-[var(--app-text-secondary)] hover:bg-[var(--app-hover)]"
                        onClick={() => setGroup(group, keys, true)}
                      >
                        {t("filter.selectAll")}
                      </button>
                      <button
                        type="button"
                        className="rounded px-1 text-[length:var(--text-caption)] text-[var(--app-text-secondary)] hover:bg-[var(--app-hover)]"
                        onClick={() => setGroup(group, keys, false)}
                      >
                        {t("filter.selectNone")}
                      </button>
                    </span>
                  </div>
                  <ul className="flex flex-col">
                    {options.map((option) => {
                      const checked = !hidden[group].includes(option.key);
                      const label = labelOf(group, option);
                      return (
                        <li key={option.key}>
                          <label
                            className="flex items-center gap-2 rounded px-1 py-1 text-[length:var(--text-small)] text-[var(--app-text-primary)] hover:bg-[var(--app-hover)]"
                            title={option.detail || label}
                          >
                            <Checkbox
                              checked={checked}
                              aria-label={label}
                              data-testid={`workbench-filter-option-${group}`}
                              onCheckedChange={() => toggle(group, option.key)}
                            />
                            {group !== "workspace" && <HostIcon kind={option.kind} />}
                            <span className="min-w-0 flex-1 truncate">{label}</span>
                            <span className="shrink-0 tabular-nums text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
                              {option.count}
                            </span>
                          </label>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              );
            })}
        </div>
      </PopoverContent>
    </Popover>
  );
}
