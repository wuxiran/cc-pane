import type { Tab } from "@/types";
import type { PrepareChatForkRequest, PreparedChatFork } from "@/types/forkReview";
import type { CreateTabOptions } from "@/stores/panesStoreTypes";
import { terminalForkSource, type ChatForkMode } from "./chatForkService";
import { forkReviewService } from "./forkReviewService";

export async function forkWorkingDirectory(
  cwd: string,
  mode: ChatForkMode,
): Promise<string> {
  return (await forkReviewService.prepare({ cwd, mode })).cwd;
}

/**
 * 分叉的默认名：父标签名 + 「 (n)」，n 取同名分叉里最小的空位（父名自带的 (n) 先剥掉，
 * 分叉的分叉不会叠成 (1) (1)）。
 */
export function nextForkTitle(parentTitle: string, existingTitles: Iterable<string>): string {
  const base = parentTitle.replace(/\s\(\d+\)$/, "").trim() || parentTitle;
  const taken = new Set(existingTitles);
  let n = 1;
  while (taken.has(`${base} (${n})`)) n += 1;
  return `${base} (${n})`;
}

/** 源会话在 WSL 里实际所在的目录：显式启动目录优先，否则是项目的 guest 路径。 */
async function prepareWslWorktree(
  request: PrepareChatForkRequest,
  wsl: NonNullable<Tab["wsl"]>,
  launchCwd?: string,
): Promise<PreparedChatFork & { wsl: NonNullable<PreparedChatFork["wsl"]> }> {
  const prepared = await forkReviewService.prepare({
    ...request,
    cwd: launchCwd ?? wsl.remotePath,
    wsl: { distro: wsl.distro },
  });
  // 没带回 guest 目标说明后端不认识 WSL 分叉；继续启动会落到错误的目录。
  if (!prepared.wsl) throw new Error("This CC-Panes host cannot create WSL worktrees");
  return { ...prepared, wsl: prepared.wsl };
}

export async function buildTerminalFork(
  tab: Tab,
  mode: ChatForkMode,
  leafId?: string,
  existingTitles: Iterable<string> = [],
): Promise<CreateTabOptions> {
  const source = terminalForkSource(tab, leafId);
  if (!source)
    throw new Error("This terminal has no supported conversation to fork");
  if (source.ssh)
    throw new Error("SSH conversation forks are not supported yet");
  const cwd =
    source.launchExtras?.launchCwd ??
    source.workspacePath ??
    source.projectPath;
  const childTabId = `tab-${crypto.randomUUID()}`;
  const request: PrepareChatForkRequest = {
    cwd, mode, sourceTabId: tab.id, childTabId,
    sourceSessionId: source.resumeId, title: tab.title, engineId: source.cliTool,
  };
  // WSL paths belong to the distro; host-side snapshots must not inspect them.
  const prepared: PreparedChatFork = !source.wsl
    ? await forkReviewService.prepare(request)
    : mode === "worktree"
      ? await prepareWslWorktree(request, source.wsl, source.launchExtras?.launchCwd)
      : { cwd, record: null };
  const destination = prepared.cwd;
  return {
    projectId: `proj-${crypto.randomUUID()}`,
    tabId: childTabId,
    forkReviewId: prepared.record?.id,
    projectPath: mode === "worktree" ? destination : source.projectPath,
    parentTabId: tab.id,
    workspaceName: source.workspaceName,
    providerId: source.providerId,
    providerAccountId: source.providerAccountId,
    modelId: source.modelId,
    providerSelection: source.providerSelection,
    launchProfileId: source.launchProfileId,
    workspacePath: mode === "worktree" ? undefined : source.workspacePath,
    cliTool: source.cliTool,
    customTitle: nextForkTitle(tab.title, existingTitles),
    titleRenamed: true,
    // 新工作树换掉整个 WSL 目标：remotePath 还用于会话 ID 回填，留着旧值会认错目录。
    wsl: prepared.wsl ?? source.wsl,
    machineName: source.machineName,
    // Deliberately no sessionId/resumeId/savedSessionId: these belong to the parent.
    launchExtras: {
      ...source.launchExtras,
      launchCwd: destination,
      initialPrompt: undefined,
      adapterOptions: {
        ...source.launchExtras?.adapterOptions,
        forkSessionId: source.resumeId,
        forkCwd: destination,
      },
    },
  };
}
