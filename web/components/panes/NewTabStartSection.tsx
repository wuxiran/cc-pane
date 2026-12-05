import { useMemo } from "react";
import { Bot, MessagesSquare, MoreHorizontal, Terminal } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import CliBrandIcon from "@/components/CliBrandIcon";
import { useCliTools } from "@/hooks/useCliTools";
import { useSettingsStore } from "@/stores/useSettingsStore";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { useDshEnvironment } from "@/hooks/useDshEnvironment";
import type { LaunchProfile } from "@/types";
import { getAvailableSidebarCliToolIds, SIDEBAR_LAUNCH_CLI_TOOLS, type SidebarLaunchCliTool } from "@/components/sidebar/launchMenu";
import {
  NEW_TAB_AGENT_CHAT_ITEM, NEW_TAB_TERMINAL_ITEM, useNewTabLaunchUsage, useUsageOrderedItems,
} from "./newTabStartOrder";

/** DeepSeek Harness 按钮的 id（不在启动历史里，只占默认位置）。 */
const NEW_TAB_DSH_ITEM = "dsh";

const pillClass = "inline-flex h-9 min-w-0 max-w-full items-center gap-2 rounded-full border border-[var(--app-border)] "
  + "bg-[var(--app-panel-bg-effective)] px-3.5 text-sm text-[var(--app-text-primary)] transition-colors duration-[var(--dur-fast)] "
  + "hover:bg-[var(--app-hover)] "
  + "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]";

/** 只列已探测到（或配置了自定义启动命令）的 CLI；探测未完成前不列，避免点到不存在的命令。 */
export function useInstalledNewTabCliTools(): SidebarLaunchCliTool[] {
  const { tools, loading } = useCliTools();
  const overrides = useSettingsStore((s) => s.settings?.cliLaunchers.overrides);
  return useMemo(() => {
    const available = getAvailableSidebarCliToolIds(loading && tools.length === 0 ? undefined : tools, overrides);
    if (!available) return [];
    return SIDEBAR_LAUNCH_CLI_TOOLS.filter((tool) => available.has(tool.id)).map((tool) => tool.id);
  }, [loading, overrides, tools]);
}

/**
 * 「开始」按钮不带运行配置也不带 YOLO，后端按该 CLI 的默认配置解析（与
 * `LaunchProfileService::resolve_launch_profile` 的默认分支同口径：列表里第一个
 * isDefault 且 targetTools 为空或包含该 CLI 的）。
 */
export function defaultProfileYolo(profiles: LaunchProfile[], cliTool: string): boolean {
  const cli = cliTool.trim().toLowerCase();
  const profile = profiles.find((item) => item.isDefault
    && ((item.targetTools ?? []).length === 0 || (item.targetTools ?? []).includes(cli)));
  return profile?.yoloMode === true;
}

function Pill({ label, onClick, icon: Icon, cliTool, yoloHint }: {
  label: string; onClick: () => void; icon?: LucideIcon; cliTool?: string; yoloHint?: string;
}) {
  const title = yoloHint ? `${label} · ${yoloHint}` : label;
  return <button type="button" aria-label={label} title={title} onClick={onClick} className={pillClass}>
    {cliTool ? <CliBrandIcon cliTool={cliTool} className="size-4 shrink-0 text-[var(--app-text-secondary)]" />
      : Icon && <Icon className="size-4 shrink-0 text-[var(--app-text-secondary)]" aria-hidden="true" />}
    <span className="truncate">{label}</span>
    {yoloHint && <span data-testid="new-tab-yolo-badge"
      className="shrink-0 rounded-full bg-[var(--app-hover)] px-1.5 text-[10px] font-medium leading-4 text-[var(--app-text-secondary)]">YOLO</span>}
  </button>;
}

export default function NewTabStartSection({ projectPath = "", onLaunchCli, onTerminal, onAgentChat, onDsh, onMore }: {
  projectPath?: string;
  onLaunchCli: (cliTool: SidebarLaunchCliTool) => void;
  onTerminal: () => void;
  onAgentChat: () => void;
  /** 开 DeepSeek Harness 标签；只在 dsh 可用（找得到且 Node 满足）时显示 */
  onDsh?: () => void;
  onMore: () => void;
}) {
  const { t } = useTranslation(["panes", "sidebar"]);
  const cliTools = useInstalledNewTabCliTools();
  const { info: dsh } = useDshEnvironment();
  const profiles = useLaunchProfilesStore((s) => s.profiles);
  const labelOf = (id: SidebarLaunchCliTool) =>
    t(SIDEBAR_LAUNCH_CLI_TOOLS.find((tool) => tool.id === id)!.labelKey as never, { ns: "sidebar" });
  // 默认顺序：CLI（注册表顺序）→ 终端 → DeepSeek Harness（可用时）→ Agent 对话；
  // 再按使用频率重排。「更多…」固定在最后。dsh 不进启动历史，计数为 0，保持默认位置。
  const showDsh = Boolean(onDsh && dsh?.available);
  const defaultOrder = useMemo<string[]>(
    () => [...cliTools, NEW_TAB_TERMINAL_ITEM, ...(showDsh ? [NEW_TAB_DSH_ITEM] : []), NEW_TAB_AGENT_CHAT_ITEM],
    [cliTools, showDsh],
  );
  const usage = useNewTabLaunchUsage(projectPath);
  const items = useUsageOrderedItems(defaultOrder, usage);

  const renderItem = (id: string) => {
    if (id === NEW_TAB_TERMINAL_ITEM) return <Pill key={id} icon={Terminal} label={t("newTabPage.terminal")} onClick={onTerminal} />;
    if (id === NEW_TAB_DSH_ITEM && onDsh) return <Pill key={id} icon={Bot} label={t("newTabPage.dsh")} onClick={onDsh} />;
    if (id === NEW_TAB_AGENT_CHAT_ITEM) return <Pill key={id} icon={MessagesSquare} label={t("newTabPage.agent")} onClick={onAgentChat} />;
    const cli = id as SidebarLaunchCliTool;
    return <Pill key={id} cliTool={cli} label={labelOf(cli)} onClick={() => onLaunchCli(cli)}
      yoloHint={defaultProfileYolo(profiles, cli) ? t("newTabPage.yoloDefault") : undefined} />;
  };

  return <section aria-labelledby="new-tab-start-heading">
    <h2 id="new-tab-start-heading" className="mb-3 text-xs font-medium text-[var(--app-text-tertiary)]">{t("newTabPage.start")}</h2>
    <div className="flex flex-wrap gap-2">
      {items.map(renderItem)}
      <button type="button" onClick={onMore} aria-label={t("newTabPage.moreLaunch")} title={t("newTabPage.moreLaunchHint")}
        className={`${pillClass} border-dashed bg-transparent text-[var(--app-text-secondary)]`}>
        <MoreHorizontal className="size-4 shrink-0" aria-hidden="true" />
        <span className="truncate">{t("newTabPage.more")}</span>
      </button>
    </div>
  </section>;
}
