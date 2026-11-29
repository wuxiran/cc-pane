// 搜索面板（Ctrl+K，原命令面板）：快捷操作 / 历史会话 / 工作空间 / 命令 / 设置，
// 底部一排分类标签收窄范围。侧栏不再有单独的会话列表，找回会话走这里。
// 打开入口走 shortcuts 体系（action id: command-palette），终端聚焦时放行给终端。
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toastErr } from "@/lib/feedback";
import { Zap, FolderOpen, LayoutGrid, Play, History } from "lucide-react";
import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandShortcut,
} from "@/components/ui/command";
import {
  useSettingsStore,
  useWorkspacesStore,
  usePanesStore,
  useActivityBarStore,
  filterQuickCommandsForProject,
  useQuickCommandsStore,
} from "@/stores";
import { formatKeyCombo } from "@/stores/useShortcutsStore";
import { resolveCommandTitle, runCommand, useCommandsStore } from "@/lib/commands/registry";
import { COMMAND_GROUP_HEADING_KEYS, COMMAND_GROUP_ORDER } from "@/lib/commands/groups";
import { workspaceNameForProject } from "@/hooks/useQuickCommandsSync";
import { isTauriRuntime } from "@/services/runtime";
import { getVisibleSettingsPanes } from "@/components/settings/settingsRegistry";
import { navigateToSettings } from "@/components/settings/settingsNavigation";
import { getSettingsCommandTargets } from "@/components/settings/settingsSearch";
import { MODULE_CONSUMERS } from "@/modules/registry";
import { findPane } from "@/lib/paneTree";
import {
  executeQuickCommand,
  getQuickCommandSessionId,
} from "@/lib/quickCommandExecution";
import type { OpenTerminalOptions, ScopedQuickCommand } from "@/types";
import { COMMAND_PALETTE_TOGGLE_EVENT } from "@/lib/commands/paletteEvents";
import { preventCloseAutoFocusForPaneFocus } from "@/lib/paneContentFocus";
import { findSessionByValue, PaletteQuickActions, PaletteSessionPreview, PaletteSessionsGroup, RECENT_SESSION_LIMIT, usePaletteSessions } from "@/components/commandPalette/PaletteSessions";

export { COMMAND_PALETTE_TOGGLE_EVENT };

type PaletteScope = "all" | "actions" | "sessions" | "workspaces" | "settings";
const SCOPES = [
  { id: "all", labelKey: "paletteTabAll" },
  { id: "actions", labelKey: "paletteTabActions" },
  { id: "sessions", labelKey: "paletteSessions" },
  { id: "workspaces", labelKey: "commandGroupWorkspaces" },
  { id: "settings", labelKey: "paletteTabSettings" },
] as const satisfies ReadonlyArray<{ id: PaletteScope; labelKey: string }>;

interface CommandPaletteProps {
  /** 恢复 CLI 会话用；全应用只有 App 一处持有，从外面传进来。 */
  onOpenTerminal?: (opts: OpenTerminalOptions) => void;
}

export default function CommandPalette({ onOpenTerminal }: CommandPaletteProps = {}) {
  const { t } = useTranslation(["shortcuts", "sidebar", "common", "settings", "panes"]);
  const [open, setOpen] = useState(false);
  const [scope, setScope] = useState<PaletteScope>("all");
  const [query, setQuery] = useState("");
  const sessions = usePaletteSessions(open);
  // 高亮项（键盘或鼠标悬浮）是会话时，右侧显示它的内容预览。
  const [selectedValue, setSelectedValue] = useState("");
  const previewSession = open ? findSessionByValue(sessions, selectedValue) : null;
  // 每次打开都回到「全部」+ 空关键字。
  useEffect(() => {
    if (open) return;
    setScope("all");
    setQuery("");
    setSelectedValue("");
  }, [open]);
  const inScope = (...scopes: PaletteScope[]) => scope === "all" || scopes.includes(scope);
  const listedSessions = scope === "all" && !query.trim() ? sessions.slice(0, RECENT_SESSION_LIMIT) : sessions;

  useEffect(() => {
    const toggle = () => setOpen((prev) => !prev);
    window.addEventListener(COMMAND_PALETTE_TOGGLE_EVENT, toggle);
    return () => window.removeEventListener(COMMAND_PALETTE_TOGGLE_EVENT, toggle);
  }, []);

  const commands = useCommandsStore((s) => s.commands);
  const bindings = useSettingsStore((s) => s.settings?.shortcuts.bindings);
  const workspaces = useWorkspacesStore((s) => s.workspaces);
  const layouts = usePanesStore((s) => s.layouts);
  const currentLayoutId = usePanesStore((s) => s.currentLayoutId);
  const rootPane = usePanesStore((s) => s.rootPane);
  const activePaneId = usePanesStore((s) => s.activePaneId);
  const closedTabsCount = usePanesStore((s) => s.closedTabs.length);
  const quickCommands = useQuickCommandsStore((s) => s.commands);
  const quickCommandsProjectPath = useQuickCommandsStore((s) => s.activeProjectPath);
  const quickCommandsWorkspaceName = useQuickCommandsStore((s) => s.activeWorkspaceName);
  const activeContext = useMemo(() => {
    const pane = findPane(rootPane, activePaneId);
    if (pane?.type !== "panel") return null;
    const tab = pane.tabs.find((item) => item.id === pane.activeTabId);
    return tab ? { paneId: pane.id, tab } : null;
  }, [activePaneId, rootPane]);
  const settingsPanes = getVisibleSettingsPanes({
    isMac: navigator.platform.toUpperCase().includes("MAC"),
    isTauri: isTauriRuntime(),
  });
  const visibleQuickCommands = useMemo(
    () => filterQuickCommandsForProject(
      quickCommands,
      quickCommandsProjectPath,
      activeContext?.tab.projectPath,
      quickCommandsWorkspaceName,
      workspaceNameForProject(workspaces, activeContext?.tab.projectPath),
    ),
    [activeContext?.tab.projectPath, quickCommands, quickCommandsProjectPath, quickCommandsWorkspaceName, workspaces],
  );

  const runAndClose = useCallback((fn: () => void) => {
    setOpen(false);
    // 先关面板再执行，避免焦点被 Dialog 卸载抢回
    requestAnimationFrame(fn);
  }, []);

  const jumpToWorkspace = useCallback((workspaceId: string) => {
    runAndClose(() => {
      const activity = useActivityBarStore.getState();
      if (activity.appViewMode !== "panes" && activity.appViewMode !== "files") {
        activity.setAppViewMode("panes");
      }
      useActivityBarStore.setState({ activeView: "explorer", sidebarVisible: true });
      useWorkspacesStore.getState().expandWorkspace(workspaceId);
    });
  }, [runAndClose]);

  const quickCommandDisabledReason = useCallback((command: ScopedQuickCommand) => {
    if (!activeContext) return t("quickCommands.noActiveTab", { ns: "settings" });
    if (command.target === "currentPane" && !getQuickCommandSessionId(activeContext.tab)) {
      return t("quickCommands.noActiveTerminal", { ns: "settings" });
    }
    if (command.target === "newTab" && !activeContext.tab.projectPath) {
      return t("quickCommands.noActiveProject", { ns: "settings" });
    }
    if (
      command.kind === "agentPrompt"
      && command.target === "newTab"
      && (!command.cliTool || command.cliTool === "none")
    ) {
      return t("quickCommands.noCliTool", { ns: "settings" });
    }
    return undefined;
  }, [activeContext, t]);

  const runQuickCommand = useCallback((command: ScopedQuickCommand) => {
    if (!activeContext || quickCommandDisabledReason(command)) return;
    const { scope: _scope, ...quickCommand } = command;
    runAndClose(() => {
      void executeQuickCommand(quickCommand, activeContext).catch((error) => {
        toastErr(t("quickCommands.executeFailed", {
          ns: "settings",
          error: String(error),
        }));
      });
    });
  }, [activeContext, quickCommandDisabledReason, runAndClose, t]);

  // 面板打开的动作本身（command-palette）不列入清单；
  // reopen-closed-tab 走下方带计数/禁用态的专属条目，避免重复出现两条
  const listedCommands = Array.from(commands.values()).filter(
    (cmd) =>
      cmd.id !== "command-palette"
      && cmd.id !== "reopen-closed-tab"
      && !cmd.hiddenFromPalette,
  );
  // 按命令分组分节展示（标签/布局/终端/视图/系统），布局操作不再沉底难找
  const groupedCommands = COMMAND_GROUP_ORDER
    .map((group) => ({
      group,
      headingKey: COMMAND_GROUP_HEADING_KEYS[group],
      items: listedCommands.filter((cmd) => cmd.group === group),
    }))
    .filter(({ items }) => items.length > 0);

  return (
    <CommandDialog open={open} onOpenChange={setOpen} onCloseAutoFocus={preventCloseAutoFocusForPaneFocus} selectedValue={selectedValue} onSelectedChange={setSelectedValue} title={t("command-palette", { ns: "shortcuts", defaultValue: "命令面板" })}>
      <CommandInput
        value={query}
        onValueChange={setQuery}
        placeholder={t("commandPalettePlaceholder", {
          ns: "shortcuts",
          defaultValue: "输入命令、工作空间或布局名…",
        })}
      />
      <div className="flex min-h-0">
      <CommandList className="h-[min(560px,66vh)] max-h-none min-w-0 flex-1">
        <CommandEmpty>
          {t("commandPaletteEmpty", { ns: "shortcuts", defaultValue: "没有匹配的命令" })}
        </CommandEmpty>

        {inScope("actions") && <PaletteQuickActions run={runAndClose} newTabShortcut={bindings?.["new-tab"] ? formatKeyCombo(bindings["new-tab"]) : undefined} />}
        {inScope("sessions") && <PaletteSessionsGroup sessions={listedSessions} run={runAndClose} onOpenTerminal={onOpenTerminal} />}
        {inScope("workspaces") && workspaces.length > 0 && (
          <CommandGroup heading={t("commandGroupWorkspaces", { ns: "shortcuts", defaultValue: "工作空间" })}>
            {workspaces.filter((ws) => !ws.hidden).map((ws) => (
              <CommandItem
                key={ws.id}
                value={`workspace ${ws.alias || ws.name}`}
                onSelect={() => jumpToWorkspace(ws.id)}
              >
                <FolderOpen strokeWidth={1.5} />
                <span className="truncate">{ws.alias || ws.name}</span>
              </CommandItem>
            ))}
          </CommandGroup>
        )}

        {inScope("actions") && groupedCommands.map(({ group, headingKey, items }) => (
          <CommandGroup
            key={group}
            heading={t(headingKey as never, { ns: "shortcuts", defaultValue: group })}
          >
            {items.map((cmd) => {
              const Icon = cmd.icon ?? Zap;
              const title = resolveCommandTitle(cmd);
              return (
                <CommandItem
                  key={cmd.id}
                  value={`${title} ${cmd.id}`}
                  onSelect={() => runAndClose(() => runCommand(cmd.id))}
                >
                  <Icon strokeWidth={1.5} />
                  <span className="truncate">{title}</span>
                  {bindings?.[cmd.id] && (
                    <CommandShortcut>{formatKeyCombo(bindings[cmd.id])}</CommandShortcut>
                  )}
                </CommandItem>
              );
            })}
            {group === "tab" && (
              <CommandItem
                value={`${t("restoreClosedTabs", { ns: "panes", count: closedTabsCount })} reopen-closed-tab`}
                disabled={closedTabsCount === 0}
                onSelect={() => runAndClose(() => {
                  const s = usePanesStore.getState();
                  s.reopenClosedTab(s.activePaneId);
                })}
              >
                <History strokeWidth={1.5} />
                <span className="truncate">
                  {t("restoreClosedTabs", { ns: "panes", count: closedTabsCount })}
                </span>
                {bindings?.["reopen-closed-tab"] && (
                  <CommandShortcut>{formatKeyCombo(bindings["reopen-closed-tab"])}</CommandShortcut>
                )}
              </CommandItem>
            )}
          </CommandGroup>
        ))}

        {inScope("actions") && <CommandGroup heading={t("modules.commandGroup", { ns: "settings" })}>
          {MODULE_CONSUMERS.commandPalette.map((module) => {
            const Icon = module.icon;
            const moduleName = t(module.titleKey as never, { ns: "sidebar" });
            const actionLabel = t("modules.openAction", {
              ns: "settings",
              module: moduleName,
            });
            return (
              <CommandItem
                key={module.id}
                data-testid={`module-command-${module.id}`}
                value={`${actionLabel} ${module.id}`}
                onSelect={() => runAndClose(() => module.open("hidden"))}
              >
                <Icon strokeWidth={1.5} />
                <span className="truncate">{actionLabel}</span>
              </CommandItem>
            );
          })}
        </CommandGroup>}

        {inScope("actions") && visibleQuickCommands.length > 0 && (
          <CommandGroup heading={t("quickCommands.commandGroup", { ns: "settings" })}>
            {visibleQuickCommands.map((command) => {
              const disabledReason = quickCommandDisabledReason(command);
              return (
                <CommandItem
                  key={`${command.scope}-${command.id}`}
                  value={`${command.name} ${command.text} ${t(`quickCommands.scope.${command.scope}`, { ns: "settings" })}`}
                  disabled={Boolean(disabledReason)}
                  title={disabledReason}
                  onSelect={() => runQuickCommand(command)}
                >
                  <Play strokeWidth={1.5} />
                  <span className="min-w-0 flex-1 truncate">{command.name}</span>
                  <span className="truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
                    {t(`quickCommands.scope.${command.scope}`, { ns: "settings" })}
                  </span>
                </CommandItem>
              );
            })}
          </CommandGroup>
        )}

        {inScope("settings") && <CommandGroup heading={t("searchCommandGroup", { ns: "settings" })}>
          {getSettingsCommandTargets(settingsPanes).map(({ pane, entry }) => {
            const Icon = pane.icon;
            const paneTitle = t(pane.titleKey as never, { ns: "settings" });
            const title = t(entry.titleKey as never, { ns: "settings" });
            const description = entry.descriptionKey
              ? t(entry.descriptionKey as never, { ns: "settings" })
              : "";
            const keywords = entry.keywordsKey
              ? t(entry.keywordsKey as never, { ns: "settings" })
              : "";
            return (
              <CommandItem
                key={`settings-${pane.id}-${entry.id}`}
                value={`settings ${paneTitle} ${title} ${description} ${keywords}`}
                onSelect={() => runAndClose(() => navigateToSettings({
                  paneId: pane.id,
                  targetSectionId: entry.targetSectionId,
                }))}
              >
                <Icon strokeWidth={1.5} />
                <span className="min-w-0 flex-1 truncate">{title}</span>
                <span className="truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{paneTitle}</span>
              </CommandItem>
            );
          })}
        </CommandGroup>}

        {inScope("actions") && layouts.length > 1 && (
          <CommandGroup heading={t("commandGroupLayouts", { ns: "shortcuts", defaultValue: "布局" })}>
            {layouts.map((layout, index) => (
              <CommandItem
                key={layout.id}
                value={`layout ${layout.name ?? index + 1}`}
                disabled={layout.id === currentLayoutId}
                onSelect={() => runAndClose(() => usePanesStore.getState().switchLayout(layout.id))}
              >
                <LayoutGrid strokeWidth={1.5} />
                <span className="truncate">
                  {layout.name || `${t("layout", { ns: "common", defaultValue: "布局" })} ${index + 1}`}
                </span>
                {index < 9 && <CommandShortcut>{formatKeyCombo(`Alt+${index + 1}`)}</CommandShortcut>}
              </CommandItem>
            ))}
          </CommandGroup>
        )}
      </CommandList>
      {previewSession && <PaletteSessionPreview session={previewSession} />}
      </div>
      {/* 分类标签：收窄到一类（同 ChatGPT 桌面端搜索面板底部那一排） */}
      <div className="flex shrink-0 items-center gap-1 border-t border-[var(--app-border)] px-2 py-1.5" role="tablist" aria-label={t("command-palette", { ns: "shortcuts" })}>
        {SCOPES.map((item) => (
          <button
            key={item.id}
            type="button"
            role="tab"
            aria-selected={scope === item.id}
            // 点标签不抢输入框的焦点，方向键和回车照常作用于列表。
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => setScope(item.id)}
            className={`rounded-full px-2.5 py-1 text-[length:var(--text-caption)] transition-colors duration-[var(--dur-fast)] ${
              scope === item.id
                ? "bg-[var(--app-active-bg)] text-[var(--app-text-primary)]"
                : "text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)] hover:text-[var(--app-text-secondary)]"
            }`}
          >
            {t(item.labelKey, { ns: "shortcuts" })}
          </button>
        ))}
      </div>
    </CommandDialog>
  );
}
