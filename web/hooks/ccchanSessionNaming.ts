// 任务球会话目录的命名：与侧栏会话卡同一套规则（resolveSessionTitle + 会话索引查标题），
// 另外覆盖「没有标签」的会话（手机端启动、孤儿 PTY、关了标签仍在跑）：
// 经 resume 绑定查会话索引，再退到「项目 · CLI」，最后才是会话 id 前 8 位。纯函数。
import { collectTerminalLeaves } from "@/lib/paneSessions";
import { TOOL_LABELS } from "@/components/providers/launchProfileHelpers";
import { resolveSessionTitle } from "@/components/sidebar/sessionCardModel";
import {
  collectResumeIds,
  lookupLabelByResumeIds,
  resolveProjectName,
  resolveWorkspaceId,
  type SessionLabel,
  type SessionLabelIndex,
} from "@/components/sidebar/workspaceTerminals";
import type { KnownCliTool } from "@/types/terminal";
import type { Tab, Workspace } from "@/types";

export interface SessionNamingInput {
  sessionId: string;
  /** 会话所在标签；没有标签为 null。 */
  tab: Tab | null;
  /** useResumeBindingStore 里该 PTY 的 resume id（权威绑定，标签无关）。 */
  boundResumeId?: string | null;
  labels?: SessionLabelIndex;
  workspaces?: readonly Workspace[];
}

export interface SessionNaming {
  title: string;
  /** 项目显示名；拿不到为 null。 */
  projectName: string | null;
  /** CLI 显示名（Claude / Codex …）；拿不到为 null。 */
  cli: string | null;
}

function validResumeId(id: string | null | undefined): id is string {
  return Boolean(id) && id !== "new";
}

function leafForSession(tab: Tab, sessionId: string) {
  return collectTerminalLeaves(tab.terminalRootPane)
    .find((leaf) => leaf.sessionId === sessionId || leaf.savedSessionId === sessionId) ?? null;
}

/** 会话自己的 resume id 优先；单 leaf 标签再补上标签级的（与侧栏同口径）。 */
export function sessionResumeIds(input: Pick<SessionNamingInput, "sessionId" | "tab" | "boundResumeId">): string[] {
  const { tab, sessionId } = input;
  const ids = new Set<string>();
  if (validResumeId(input.boundResumeId)) ids.add(input.boundResumeId);
  if (tab) {
    const leaf = leafForSession(tab, sessionId);
    if (validResumeId(leaf?.resumeId)) ids.add(leaf.resumeId);
    if (collectTerminalLeaves(tab.terminalRootPane).length <= 1) {
      collectResumeIds(tab).forEach((id) => ids.add(id));
    }
  }
  return [...ids];
}

function anyLabel(ids: readonly string[], labels: SessionLabelIndex | undefined): SessionLabel | null {
  for (const id of ids) {
    const entry = labels?.get(id);
    if (entry && typeof entry !== "string") return entry;
  }
  return null;
}

export function cliDisplayName(cli: string | null | undefined): string | null {
  const id = cli?.trim();
  if (!id || id === "none") return null;
  return TOOL_LABELS[id as KnownCliTool] || id;
}

function oneLine(text: string | null | undefined): string {
  return (text ?? "").replace(/\s+/g, " ").trim();
}

export function resolveSessionNaming(input: SessionNamingInput): SessionNaming {
  const { tab, sessionId } = input;
  const resumeIds = sessionResumeIds(input);
  const naming = lookupLabelByResumeIds(resumeIds, input.labels);
  const label = naming.label ?? anyLabel(resumeIds, input.labels);
  const leaf = tab ? leafForSession(tab, sessionId) : null;
  const cli = cliDisplayName(leaf?.cliTool ?? tab?.cliTool ?? label?.cliTool);

  let projectName: string | null = null;
  if (tab) {
    const workspaces = (input.workspaces ?? []) as Workspace[];
    const workspaceId = resolveWorkspaceId(tab, workspaces);
    const workspace = workspaceId ? workspaces.find((item) => item.id === workspaceId) : undefined;
    projectName = resolveProjectName(tab, workspace) || oneLine(tab.workspaceName) || null;
  }
  projectName = projectName || oneLine(label?.projectName) || null;

  const resolved = resolveSessionTitle({
    title: tab?.title ?? "",
    titleRenamed: tab?.titleRenamed === true,
    sessionTitle: naming.sessionTitle,
    firstPrompt: naming.firstPrompt,
  });
  const fallback = [projectName, cli].filter(Boolean).join(" · ");
  const title = oneLine(resolved.text) || fallback || sessionId.slice(0, 8);
  return { title, projectName, cli };
}
