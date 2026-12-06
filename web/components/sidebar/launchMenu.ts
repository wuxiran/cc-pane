import type {
  CliLauncherOverride,
  CliToolInfo,
  KnownCliTool,
  WorkspaceLaunchEnvironment,
} from "@/types";
import { supportsSshLaunch } from "@/lib/cliInjectionRules";
import { injectionProfileFor } from "@/stores/useCliInjectionProfilesStore";

export type SidebarLaunchCliTool = Exclude<KnownCliTool, "none">;
export type SidebarLaunchActionEnvironment = WorkspaceLaunchEnvironment;
export type SidebarLaunchActionId =
  | "terminal-default"
  | "terminal-local"
  | "terminal-wsl"
  | "terminal-ssh"
  | `${SidebarLaunchCliTool}-default`
  | `${SidebarLaunchCliTool}-local`
  | `${SidebarLaunchCliTool}-wsl`
  | `${SidebarLaunchCliTool}-ssh`;

export interface SidebarLaunchAction {
  id: SidebarLaunchActionId;
  cliTool?: SidebarLaunchCliTool;
  environment?: SidebarLaunchActionEnvironment;
  kind: "terminal" | "cli";
  label: string;
}

export interface SidebarCliLaunchItem {
  key: string;
  cliTool: SidebarLaunchCliTool;
  environment?: SidebarLaunchActionEnvironment;
  label: string;
}

// SSH 能否启动读 CLI 注入描述的 `runtimes.ssh.launch`（docs/110 单源），不在这里写死。
export const SIDEBAR_LAUNCH_CLI_TOOLS: ReadonlyArray<{
  id: SidebarLaunchCliTool;
  labelKey: string;
}> = [
  { id: "claude", labelKey: "cliToolClaude" },
  { id: "codex", labelKey: "cliToolCodex" },
  { id: "pi", labelKey: "cliToolPi" },
  { id: "omp", labelKey: "cliToolOmp" },
  { id: "gemini", labelKey: "cliToolGemini" },
  { id: "kimi", labelKey: "cliToolKimi" },
  { id: "opencode", labelKey: "cliToolOpenCode" },
  { id: "cursor", labelKey: "cliToolCursor" },
  { id: "grok", labelKey: "cliToolGrok" },
  { id: "jcode", labelKey: "cliToolJcode" },
  { id: "antigravity", labelKey: "cliToolAntigravity" },
  // 终端 CLI（裸启动）：SSH 是否可启动同样读注入描述（runtimes.ssh.launch=false）
  { id: "kiro", labelKey: "cliToolKiro" },
  { id: "fx", labelKey: "cliToolFx" },
  { id: "muse", labelKey: "cliToolMuse" },
  // Freehand：Provider / effort / resume；SSH 同样读注入描述（runtimes.ssh.launch=false）
  { id: "freehand", labelKey: "cliToolFreehand" },
];

const LEGACY_DEFAULT_FAVORITES = ["terminal-default", "claude-local", "codex-local"];

export function getDefaultSidebarFavoriteLaunchActionIds(): SidebarLaunchActionId[] {
  return ["terminal-default", "claude-default", "codex-default"];
}

export function normalizeSidebarFavoriteLaunchActionIds(favoriteIds: string[]): string[] {
  if (
    favoriteIds.length === LEGACY_DEFAULT_FAVORITES.length
    && favoriteIds.every((id, index) => id === LEGACY_DEFAULT_FAVORITES[index])
  ) {
    return getDefaultSidebarFavoriteLaunchActionIds();
  }
  return favoriteIds;
}

/**
 * 将环境探测结果和用户配置的 launcher override 合并成菜单可用的 CLI 集合。
 *
 * `tools` 为 undefined 表示探测尚未完成，调用方应暂时保留原有菜单；空数组
 * 则表示探测已完成但没有可用 CLI。显式配置的命令可以覆盖 PATH 探测结果，
 * 因为 launcher override 的用途正是支持 PATH 外的可执行文件。
 */
export function getAvailableSidebarCliToolIds(
  tools: ReadonlyArray<Pick<CliToolInfo, "id" | "installed">> | undefined,
  overrides?: Readonly<Record<string, CliLauncherOverride>>,
): ReadonlySet<string> | undefined {
  if (tools === undefined) return undefined;

  const available = new Set(
    tools.filter((tool) => tool.installed).map((tool) => tool.id),
  );
  for (const [cliToolId, override] of Object.entries(overrides ?? {})) {
    if (override?.command?.trim()) available.add(cliToolId);
  }
  return available;
}

export function buildSidebarLaunchActions(
  t: any,
  includeWslVariant: boolean,
  includeSshVariant = false,
  availableCliToolIds?: ReadonlySet<string>,
): SidebarLaunchAction[] {
  const terminalLabel = t("openTerminal", { ns: "sidebar" });
  const actions: SidebarLaunchAction[] = [
    {
      id: "terminal-default",
      kind: "terminal",
      label: terminalLabel,
    },
    {
      id: "terminal-local",
      kind: "terminal",
      environment: "local",
      label: t("cliLocalVariant", {
        ns: "sidebar",
        label: terminalLabel,
        defaultValue: `${terminalLabel} (Local)`,
      }),
    },
  ];

  if (includeWslVariant) {
    actions.push({
      id: "terminal-wsl",
      kind: "terminal",
      environment: "wsl",
      label: t("cliWslVariant", {
        ns: "sidebar",
        label: terminalLabel,
        defaultValue: `${terminalLabel} (WSL)`,
      }),
    });
  }
  if (includeSshVariant) {
    actions.push({
      id: "terminal-ssh",
      kind: "terminal",
      environment: "ssh",
      label: t("cliSshVariant", {
        ns: "sidebar",
        label: terminalLabel,
        defaultValue: `${terminalLabel} (SSH)`,
      }),
    });
  }

  for (const tool of SIDEBAR_LAUNCH_CLI_TOOLS) {
    if (availableCliToolIds && !availableCliToolIds.has(tool.id)) continue;
    const label = t(tool.labelKey, { ns: "sidebar" });
    actions.push({
      id: `${tool.id}-default`,
      kind: "cli",
      cliTool: tool.id,
      label,
    });
    actions.push({
      id: `${tool.id}-local`,
      kind: "cli",
      cliTool: tool.id,
      environment: "local",
      label: t("cliLocalVariant", {
        ns: "sidebar",
        label,
        defaultValue: `${label} (Local)`,
      }),
    });
    if (includeWslVariant) {
      actions.push({
        id: `${tool.id}-wsl`,
        kind: "cli",
        cliTool: tool.id,
        environment: "wsl",
        label: t("cliWslVariant", {
          ns: "sidebar",
          label,
          defaultValue: `${label} (WSL)`,
        }),
      });
    }
    if (includeSshVariant && supportsSshLaunch(injectionProfileFor(tool.id))) {
      actions.push({
        id: `${tool.id}-ssh`,
        kind: "cli",
        cliTool: tool.id,
        environment: "ssh",
        label: t("cliSshVariant", {
          ns: "sidebar",
          label,
          defaultValue: `${label} (SSH)`,
        }),
      });
    }
  }

  return actions;
}

export function filterSidebarFavoriteLaunchActions(
  actions: SidebarLaunchAction[],
  favoriteIds: string[],
): SidebarLaunchAction[] {
  const actionMap = new Map(actions.map((action) => [action.id, action]));
  return normalizeSidebarFavoriteLaunchActionIds(favoriteIds)
    .map((favoriteId) => actionMap.get(favoriteId as SidebarLaunchActionId))
    .filter((action): action is SidebarLaunchAction => action !== undefined);
}

export interface GroupedSidebarCliLaunchItems {
  /** 常用项（favorites 命中），右键菜单顶层平铺 */
  primary: SidebarCliLaunchItem[];
  /** 其余项，折叠进"更多启动方式"子菜单 */
  more: SidebarCliLaunchItem[];
}

/**
 * 按常用启动项（launchFavorites，与全局"显示在常用"体系同源）把 CLI 启动项
 * 分成"顶层平铺"与"更多"两组，避免右键菜单一次平铺 20+ 项（issue #36）。
 */
export function groupSidebarCliLaunchItems(
  items: SidebarCliLaunchItem[],
  favoriteIds: string[],
): GroupedSidebarCliLaunchItems {
  const favorites = new Set(normalizeSidebarFavoriteLaunchActionIds(favoriteIds));
  const primary: SidebarCliLaunchItem[] = [];
  const more: SidebarCliLaunchItem[] = [];
  for (const item of items) {
    (favorites.has(item.key) ? primary : more).push(item);
  }
  return { primary, more };
}

export function buildSidebarCliLaunchItems(
  t: any,
  includeWslVariant: boolean,
  includeSshVariant = false,
  availableCliToolIds?: ReadonlySet<string>,
): SidebarCliLaunchItem[] {
  return buildSidebarLaunchActions(t, includeWslVariant, includeSshVariant, availableCliToolIds)
    .filter((action): action is SidebarLaunchAction & { cliTool: SidebarLaunchCliTool } =>
      action.kind === "cli" && !!action.cliTool,
    )
    .map((action) => ({
      key: action.id,
      cliTool: action.cliTool,
      environment: action.environment,
      label: action.label,
    }));
}
