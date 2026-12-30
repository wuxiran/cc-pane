import { useMemo, type ReactNode } from "react";
import { ArrowRight, Bot, MessagesSquare, MoreHorizontal, Terminal } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import CliBrandIcon from "@/components/CliBrandIcon";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { launchProfileDisplayName } from "@/lib/launchProfileDisplay";
import { useCliTools } from "@/hooks/useCliTools";
import { useSettingsStore } from "@/stores/useSettingsStore";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { startProfileChoiceKey, useStartProfileChoiceStore } from "@/stores/useStartProfileChoiceStore";
import { useDshEnvironment } from "@/hooks/useDshEnvironment";
import type { LaunchProfile } from "@/types";
import { getAvailableSidebarCliToolIds, SIDEBAR_LAUNCH_CLI_TOOLS, type SidebarLaunchCliTool } from "@/components/sidebar/launchMenu";
import {
  NEW_TAB_TERMINAL_ITEM, useNewTabLaunchUsage, useUsageOrderedItems,
} from "./newTabStartOrder";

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

const splitClass = "inline-flex h-9 min-w-0 max-w-full items-stretch overflow-hidden rounded-full border border-[var(--app-border)] "
  + "bg-[var(--app-panel-bg-effective)] text-sm text-[var(--app-text-primary)]";
const splitButtonClass = "inline-flex min-w-0 items-center transition-colors duration-[var(--dur-fast)] hover:bg-[var(--app-hover)] "
  + "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--app-accent)]";

/**
 * 「开始」按钮不带运行配置也不带 YOLO，后端按该 CLI 的默认配置解析（与
 * `LaunchProfileService::resolve_launch_profile` 的默认分支同口径：列表里第一个
 * isDefault 且 targetTools 为空或包含该 CLI 的）。
 */
export function defaultProfileYolo(profiles: LaunchProfile[], cliTool: string): boolean {
  return startProfiles(profiles, cliTool).current?.yoloMode === true;
}

/**
 * 某个 CLI 的运行配置。`fallback` 是没有另选时用的那份（项目 / 工作空间绑定且适用于该 CLI 的优先，
 * 否则是默认配置），`current` 是胶囊当前显示并会启动的那份；选过的配置被删掉就退回 `fallback`。
 */
export function startProfiles(
  profiles: LaunchProfile[], cliTool: string, boundProfileId?: string, chosenProfileId?: string,
) {
  const cli = cliTool.trim().toLowerCase();
  const matching = profiles.filter((item) =>
    (item.targetTools ?? []).length === 0 || (item.targetTools ?? []).includes(cli));
  const bound = matching.find((item) => item.id === boundProfileId);
  const fallback = bound ?? matching.find((item) => item.isDefault);
  const chosen = matching.find((item) => item.id === chosenProfileId);
  return { matching, bound, fallback, chosen, current: chosen ?? fallback };
}

function YoloBadge() {
  return <span data-testid="new-tab-yolo-badge"
    className="shrink-0 rounded-full bg-[var(--app-hover)] px-1.5 text-[10px] font-medium leading-4 text-[var(--app-text-secondary)]">YOLO</span>;
}

function Pill({ label, onClick, icon: Icon, cliTool, profileName, yoloHint, menu }: {
  label: string; onClick: () => void; icon?: LucideIcon; cliTool?: string; yoloHint?: string;
  /** 当前会用的运行配置名，标在 CLI 名后面 */
  profileName?: string;
  /** 右侧「⋯」（改运行配置）；给了就渲染成左右两半的分体按钮 */
  menu?: ReactNode;
}) {
  const name = profileName ? `${label} · ${profileName}` : label;
  const title = yoloHint ? `${name} · ${yoloHint}` : name;
  const button = <button type="button" aria-label={name} title={title} onClick={onClick}
    className={menu ? `${splitButtonClass} gap-2 pl-3.5 pr-2.5` : pillClass}>
    {cliTool ? <CliBrandIcon cliTool={cliTool} className="size-4 shrink-0 text-[var(--app-text-secondary)]" />
      : Icon && <Icon className="size-4 shrink-0 text-[var(--app-text-secondary)]" aria-hidden="true" />}
    <span className="truncate">{label}</span>
    {profileName && <span className="max-w-32 truncate text-[var(--app-text-secondary)]">{profileName}</span>}
    {yoloHint && <YoloBadge />}
  </button>;
  return menu ? <div className={splitClass}>{button}{menu}</div> : button;
}

/** 图形界面的对话入口：整行，和终端类的胶囊区分开。 */
function ChatEntry({ icon: Icon, label, hint, onClick }: { icon: LucideIcon; label: string; hint?: string; onClick: () => void }) {
  return <button type="button" aria-label={label} title={hint ? `${label} · ${hint}` : label} onClick={onClick}
    className="group flex w-full min-w-0 items-center gap-3 rounded-xl border border-[var(--app-border)] bg-[var(--app-panel-bg-effective)] px-3.5 py-2.5 text-left text-sm text-[var(--app-text-primary)] transition-colors duration-[var(--dur-fast)] hover:bg-[var(--app-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]">
    <Icon className="size-4 shrink-0 text-[var(--app-text-secondary)]" aria-hidden="true" />
    <span className="min-w-0 flex-1">
      <span className="block truncate">{label}</span>
      {hint && <span className="block truncate text-xs text-[var(--app-text-tertiary)]">{hint}</span>}
    </span>
    <ArrowRight className="size-4 shrink-0 text-[var(--app-text-tertiary)]" aria-hidden="true" />
  </button>;
}

/** 「⋯」：改这个胶囊用哪份运行配置。只改选择，不启动。 */
function ProfileMenu({ label, matching, fallback, current, onChoose }: {
  label: string; matching: LaunchProfile[]; fallback?: LaunchProfile; current?: LaunchProfile;
  onChoose: (profileId?: string) => void;
}) {
  const { t } = useTranslation("panes");
  const menuLabel = t("newTabPage.chooseProfile", { name: label });
  const defaultTag = <span className="shrink-0 text-xs text-[var(--app-text-tertiary)]">{t("newTabPage.profileDefault")}</span>;
  return <DropdownMenu>
    <DropdownMenuTrigger asChild>
      <button type="button" aria-label={menuLabel} title={menuLabel}
        className={`${splitButtonClass} shrink-0 border-l border-[var(--app-border)] pl-2 pr-2.5 text-[var(--app-text-secondary)]`}>
        <MoreHorizontal className="size-4" aria-hidden="true" />
      </button>
    </DropdownMenuTrigger>
    <DropdownMenuContent align="end" className="max-h-80 w-64 overflow-y-auto">
      <DropdownMenuLabel>{t("newTabPage.profile")}</DropdownMenuLabel>
      <DropdownMenuRadioGroup value={current?.id ?? ""}
        onValueChange={(id) => onChoose(id && id !== fallback?.id ? id : undefined)}>
        {!fallback && <DropdownMenuRadioItem value="">
          <span className="min-w-0 flex-1 truncate">{t("newTabPage.systemDefault")}</span>{defaultTag}
        </DropdownMenuRadioItem>}
        {matching.map((profile) => <DropdownMenuRadioItem key={profile.id} value={profile.id} title={profile.description ?? undefined}>
          <span className="min-w-0 flex-1 truncate">{launchProfileDisplayName(profile)}</span>
          {profile.yoloMode && <YoloBadge />}
          {profile === fallback && defaultTag}
        </DropdownMenuRadioItem>)}
      </DropdownMenuRadioGroup>
    </DropdownMenuContent>
  </DropdownMenu>;
}

export default function NewTabStartSection({ projectPath = "", boundProfileId, compact = false, onLaunchCli, onTerminal, onAgentChat, onDsh, onMore }: {
  projectPath?: string;
  /** 项目 / 工作空间绑定的运行配置：直接点按钮时会用它 */
  boundProfileId?: string;
  /** 窄窗格：对话入口只留图标和名称 */
  compact?: boolean;
  /** launchProfileId 为空 = 按绑定 / 默认配置启动 */
  onLaunchCli: (cliTool: SidebarLaunchCliTool, launchProfileId?: string) => void;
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
  const choices = useStartProfileChoiceStore((s) => s.choices);
  const choose = useStartProfileChoiceStore((s) => s.choose);
  const labelOf = (id: SidebarLaunchCliTool) =>
    t(SIDEBAR_LAUNCH_CLI_TOOLS.find((tool) => tool.id === id)!.labelKey as never, { ns: "sidebar" });
  // 上面一组都在终端里跑：CLI（注册表顺序）→ 终端，再按使用频率重排，「更多…」固定在最后。
  // 图形界面的 Agent 对话 / DeepSeek Harness 是另一类东西，单独一组、位置固定。
  const showDsh = Boolean(onDsh && dsh?.available);
  const defaultOrder = useMemo<string[]>(
    () => [...cliTools, NEW_TAB_TERMINAL_ITEM],
    [cliTools],
  );
  const usage = useNewTabLaunchUsage(projectPath);
  const items = useUsageOrderedItems(defaultOrder, usage);

  const renderItem = (id: string) => {
    if (id === NEW_TAB_TERMINAL_ITEM) return <Pill key={id} icon={Terminal} label={t("newTabPage.terminal")} onClick={onTerminal} />;
    const cli = id as SidebarLaunchCliTool;
    const label = labelOf(cli);
    const { matching, bound } = startProfiles(profiles, cli, boundProfileId);
    const choiceKey = startProfileChoiceKey(cli, bound?.id);
    const { fallback, chosen, current } = startProfiles(profiles, cli, boundProfileId, choices[choiceKey]);
    // 只有一种可能（唯一一份且就是默认）时不必标注，也没什么可改
    const selectable = matching.some((profile) => profile !== fallback);
    return <Pill key={id} cliTool={cli} label={label} onClick={() => onLaunchCli(cli, chosen?.id)}
      profileName={selectable ? (current ? launchProfileDisplayName(current) : t("newTabPage.systemDefault")) : undefined}
      yoloHint={current?.yoloMode ? t("newTabPage.yoloDefault") : undefined}
      menu={selectable
        ? <ProfileMenu label={label} matching={matching} fallback={fallback} current={current}
          onChoose={(profileId) => choose(choiceKey, profileId)} />
        : undefined} />;
  };

  return <><section aria-labelledby="new-tab-start-heading">
    <h2 id="new-tab-start-heading" className="mb-3 text-xs font-medium text-[var(--app-text-tertiary)]">{t("newTabPage.start")}</h2>
    <div className="flex flex-wrap gap-2">
      {items.map(renderItem)}
      <button type="button" onClick={onMore} aria-label={t("newTabPage.moreLaunch")} title={t("newTabPage.moreLaunchHint")}
        className={`${pillClass} border-dashed bg-transparent text-[var(--app-text-secondary)]`}>
        <MoreHorizontal className="size-4 shrink-0" aria-hidden="true" />
        <span className="truncate">{t("newTabPage.more")}</span>
      </button>
    </div>
  </section>
  <section aria-labelledby="new-tab-chat-heading">
    <h2 id="new-tab-chat-heading" className="mb-3 text-xs font-medium text-[var(--app-text-tertiary)]">{t("newTabPage.chat")}</h2>
    <div className="flex flex-col gap-2">
      <ChatEntry icon={MessagesSquare} label={t("newTabPage.agent")} hint={compact ? undefined : t("newTabPage.agentStartHint")} onClick={onAgentChat} />
      {showDsh && onDsh && <ChatEntry icon={Bot} label={t("newTabPage.dsh")} onClick={onDsh} />}
    </div>
  </section></>;
}
