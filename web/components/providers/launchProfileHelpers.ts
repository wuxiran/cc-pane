import type { TFunction } from "i18next";
import type {
  DiscoveredExternalSkill,
  InstalledUserSkill,
  LaunchProfile,
  LaunchProfileDraft,
  SkillMarketEntry,
} from "@/types";
import type { KnownCliTool } from "@/types/terminal";
import type { Workspace, WorkspaceLaunchEnvironment } from "@/types/workspace";
import { CLI_TOOL_TABS } from "@/types/provider";
import { nativeSkillSources } from "@/lib/cliInjectionRules";
import { injectionProfileFor } from "@/stores/useCliInjectionProfilesStore";

export type ProfilesT = TFunction<["providers", "common"]>;

export const SYSTEM_DEFAULT_PROFILE_ID = "__system_default__";
export const WORKSPACE_FILTER_ALL = "__all_workspaces__";
/**
 * Radix Select 不允许 item value 为空字符串，"不指定/继承默认" 类选项统一用该哨兵值，
 * 在 onValueChange 回调里转换回 null / ""。
 */
export const SELECT_NONE = "__none__";

export const BUILTIN_SKILLS = [
  "ccpanes-launch-task",
  "ccpanes-dispatch-task",
  "ccpanes-codex",
  "ccpanes-dispatch-todos",
  "ccpanes-browse-sessions",
  "ccpanes-memory-dual-write",
  "ccpanes-mcp-guide",
  "ccpanes-admin",
];

/** 启动档里有开关的来源；其余来源只在资源库里列出 */
export type ExternalSkillSourceKind = "claude" | "codex" | "plugin";

export const EXTERNAL_SKILL_GROUPS: Array<{
  kind: ExternalSkillSourceKind;
  label: string;
  policyKey: "includeExternalClaudeSkills" | "includeExternalCodexSkills" | "includeExternalPluginSkills";
}> = [
  { kind: "claude", label: "Claude", policyKey: "includeExternalClaudeSkills" },
  { kind: "codex", label: "Codex", policyKey: "includeExternalCodexSkills" },
  { kind: "plugin", label: "Plugin", policyKey: "includeExternalPluginSkills" },
];

/** 这个 CLI 自己会读的外部技能组：读注入描述的 `skills.nativeSources`（docs/110 单源）。 */
export function externalSkillGroupsFor(tool: KnownCliTool | string): typeof EXTERNAL_SKILL_GROUPS {
  const sources = nativeSkillSources(injectionProfileFor(tool));
  return EXTERNAL_SKILL_GROUPS.filter((group) => sources.includes(group.kind));
}

export const TOOL_LABELS: Record<KnownCliTool, string> = {
  none: "",
  claude: "Claude",
  codex: "Codex",
  pi: "Pi",
  omp: "Oh My Pi",
  gemini: "Gemini",
  kimi: "Kimi",
  opencode: "OpenCode",
  cursor: "Cursor",
  grok: "Grok",
  jcode: "Jcode",
  antigravity: "Antigravity",
  kiro: "Kiro",
  fx: "fx",
  muse: "Muse Code",
  freehand: "Freehand",
};

export const inputClass = "h-9 w-full rounded-md border bg-background px-3 text-sm disabled:opacity-70";

export function toolLabel(tool: KnownCliTool | string, t: ProfilesT): string {
  if (tool === "none") return t("toolNone");
  return TOOL_LABELS[tool as KnownCliTool] || tool;
}

export function profileMatchesTool(
  profile: Pick<LaunchProfile, "targetTools">,
  tool: KnownCliTool,
): boolean {
  return profile.targetTools.length === 0 || profile.targetTools.includes(tool);
}

/** 每个 CLI tab 的运行配置数（统一 header 的 chips 计数用） */
export function countProfilesPerTool(profiles: LaunchProfile[]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const tab of CLI_TOOL_TABS) {
    counts[tab.id] = profiles.filter((profile) => profileMatchesTool(profile, tab.id)).length;
  }
  return counts;
}

export function launchEnvironmentLabel(targetTools: string[], fallbackTool: KnownCliTool, t: ProfilesT): string {
  return toolLabel(targetTools[0] ?? fallbackTool, t);
}

/**
 * 这个工作空间的会话可能落在哪些远端运行时（WSL / SSH）。
 * 来源：工作空间默认环境、按 CLI 的环境默认（运行配置本身不区分运行位置）。
 * 工作空间层 MCP / skills 目前只注入本机会话，页面用它来提示"配了也进不去"。
 */
export function workspaceRemoteRuntimes(
  workspace: Workspace | undefined,
): Array<Exclude<WorkspaceLaunchEnvironment, "local">> {
  const found = new Set<Exclude<WorkspaceLaunchEnvironment, "local">>();
  const add = (env: WorkspaceLaunchEnvironment | null | undefined) => {
    if (env === "wsl" || env === "ssh") found.add(env);
  };
  add(workspace?.defaultEnvironment);
  add(workspace?.cliEnvironmentDefaults?.claude);
  add(workspace?.cliEnvironmentDefaults?.codex);
  return Array.from(found);
}

/** 工作空间绑定的启动档；没绑就是默认档；都没有则 null */
export function resolveWorkspaceLaunchProfile(
  workspace: Workspace | undefined,
  profiles: readonly LaunchProfile[],
): LaunchProfile | null {
  if (workspace?.launchProfileId) {
    const bound = profiles.find((profile) => profile.id === workspace.launchProfileId);
    if (bound) return bound;
  }
  return profiles.find((profile) => profile.isDefault) ?? null;
}

export function isSharedMcpServerSelected(policy: LaunchProfileDraft["mcpPolicy"], name: string): boolean {
  if (!policy.includeSharedMcp || policy.mode === "disabled") return false;
  if (policy.mode === "custom") return policy.enabledServerIds.includes(name);
  return !policy.disabledServerIds.includes(name);
}

export function selectedSharedMcpCount(policy: LaunchProfileDraft["mcpPolicy"], names: string[]): number {
  return names.filter((name) => isSharedMcpServerSelected(policy, name)).length;
}

export function builtinSkillId(name: string): string {
  return `builtin:${name}`;
}

export function isBuiltinSkillSelected(policy: LaunchProfileDraft["skillPolicy"], name: string): boolean {
  const id = builtinSkillId(name);
  if (policy.mode === "disabled") return false;
  if (policy.mode === "custom") return policy.enabledSkillIds.includes(id);
  return !policy.disabledSkillIds.includes(id);
}

export function selectedBuiltinSkillCount(policy: LaunchProfileDraft["skillPolicy"]): number {
  return BUILTIN_SKILLS.filter((name) => isBuiltinSkillSelected(policy, name)).length;
}

export function profileSkillId(id: string): string {
  return `profile:${id}`;
}

export function isProfileSkillSelected(policy: LaunchProfileDraft["skillPolicy"], id: string): boolean {
  const skillId = profileSkillId(id);
  if (policy.mode === "disabled") return false;
  if (policy.mode === "custom") return policy.enabledSkillIds.includes(skillId);
  return !policy.disabledSkillIds.includes(skillId);
}

export function selectedProfileSkillCount(policy: LaunchProfileDraft["skillPolicy"]): number {
  return policy.profileSkills.filter((skill) => isProfileSkillSelected(policy, skill.id)).length;
}

export function userSkillId(id: string): string {
  return `user:${id}`;
}

export function isUserSkillSelected(policy: LaunchProfileDraft["skillPolicy"], id: string): boolean {
  if (policy.mode === "disabled") return false;
  return policy.enabledSkillIds.includes(userSkillId(id));
}

export function selectedUserSkillCount(policy: LaunchProfileDraft["skillPolicy"], skills: InstalledUserSkill[]): number {
  return skills.filter((skill) => isUserSkillSelected(policy, skill.id)).length;
}

/** 该技能归哪个启动档开关管；没有开关的来源（pi、omp 等）返回 null。 */
export function externalSkillSourceKind(skill: DiscoveredExternalSkill): ExternalSkillSourceKind | null {
  return EXTERNAL_SKILL_GROUPS.find((group) => group.kind === skill.source.kind)?.kind ?? null;
}

export function isExternalSourceIncluded(
  policy: LaunchProfileDraft["skillPolicy"],
  kind: ExternalSkillSourceKind | null,
): boolean {
  const group = EXTERNAL_SKILL_GROUPS.find((item) => item.kind === kind);
  return group ? policy[group.policyKey] ?? true : false;
}

export function isExternalSkillSelected(policy: LaunchProfileDraft["skillPolicy"], skill: DiscoveredExternalSkill): boolean {
  if (policy.mode === "disabled" || !isExternalSourceIncluded(policy, externalSkillSourceKind(skill))) return false;
  if (policy.mode === "custom") return policy.enabledSkillIds.includes(skill.id);
  return !policy.disabledSkillIds.includes(skill.id);
}

export function selectedExternalSkillCount(policy: LaunchProfileDraft["skillPolicy"], skills: DiscoveredExternalSkill[]): number {
  return skills.filter((skill) => isExternalSkillSelected(policy, skill)).length;
}

export function installableMarketEntry(entry: SkillMarketEntry): boolean {
  return Boolean(entry.license?.trim() && entry.contentUrl?.trim() && entry.sha256?.trim());
}

export function profileDisplayName(profile: Pick<LaunchProfile, "name" | "alias">): string {
  return profile.alias?.trim() || profile.name;
}

export function draftDisplayName(draft: Pick<LaunchProfileDraft, "name" | "alias">, t: ProfilesT): string {
  return draft.alias?.trim() || draft.name?.trim() || t("profileFallbackName");
}

export function workspaceProfileIds(workspace: Workspace | null): Set<string> {
  const ids = new Set<string>();
  if (!workspace) return ids;
  if (workspace.launchProfileId) ids.add(workspace.launchProfileId);
  for (const project of workspace.projects) {
    if (project.launchProfileId) ids.add(project.launchProfileId);
  }
  return ids;
}

export function systemDefaultLaunchProfileDraft(
  tool: KnownCliTool,
  t: ProfilesT,
): LaunchProfileDraft {
  return {
    name: t("systemDefaultName", { tool: toolLabel(tool, t) }),
    alias: t("systemDefaultName", { tool: toolLabel(tool, t) }),
    description: t("systemDefaultDescription"),
    providerId: null,
    providerAccountId: null,
    modelId: null,
    adapterOptions: {},
    targetTools: [tool],
    targetRuntime: null,
    yoloMode: false,
    mcpPolicy: {
      mode: "default",
      enabledServerIds: [],
      disabledServerIds: [],
      includeCcpanesMcp: true,
      includeSharedMcp: true,
      delivery: "direct",
    },
    skillPolicy: {
      mode: "core",
      enabledSkillIds: [],
      disabledSkillIds: [],
      profileSkills: [],
      includeProjectSkills: true,
      includeWorkspaceSkills: true,
      includeExternalClaudeSkills: true,
      includeExternalCodexSkills: true,
      includeExternalPluginSkills: true,
      target: "session",
    },
    isDefault: false,
  };
}

export function toDraft(profile: LaunchProfile): LaunchProfileDraft {
  return {
    name: profile.name,
    alias: profile.alias ?? profile.name,
    description: profile.description ?? "",
    providerId: profile.providerId ?? null,
    providerAccountId: profile.providerAccountId ?? null,
    modelId: profile.modelId ?? null,
    adapterOptions: { ...(profile.adapterOptions ?? {}) },
    targetTools: profile.targetTools,
    // 已弃用：旧数据可能带值，草稿一律归 null（保存时后端也会忽略）
    targetRuntime: null,
    yoloMode: profile.yoloMode ?? false,
    mcpPolicy: profile.mcpPolicy,
    skillPolicy: profile.skillPolicy,
    nativeOverrides: { ...(profile.nativeOverrides ?? {}) },
    isDefault: profile.isDefault,
  };
}

/** 运行配置页区块锚点：吸顶导航按 id 跳转 */
export const SECTION_IDS = {
  basics: "launch-profile-section-basics",
  mcp: "launch-profile-section-mcp",
  skill: "launch-profile-section-skill",
} as const;
