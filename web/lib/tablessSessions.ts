// 没有桌面标签的活会话（手机 / 网页 / 编排端开的，或关了标签仍在跑的 PTY）：
// 列出它们、把其中一个接管成桌面标签（reattach，不新建 PTY），以及续接前先查「这个对话是不是已经在跑」。
import { focusTab } from "@/hooks/useFocusTab";
import i18n from "@/i18n";
import { toastErr, toastInfo } from "@/lib/feedback";
import { historyService, type LaunchRecord } from "@/services/historyService";
import { sessionRestoreService } from "@/services/sessionRestoreService";
import { terminalService } from "@/services/terminalService";
import { usePanesStore, useTerminalStatusStore } from "@/stores";
import { asTabId } from "@/types/ids";
import { resolveWorkspaceLaunchLayout } from "@/utils/layoutWorkspace";
import type {
  CliTool,
  SavedSession,
  SshConnectionInfo,
  TerminalStatusInfo,
  WslLaunchInfo,
} from "@/types";
import type { AdoptSessionMeta } from "@/stores/panesStoreTypes";

/**
 * 判断一条待接管会话的运行时指纹是否足以在日后重建。
 * 接管本身只是 reattach 到已存在的 PTY，与运行时无关；但接管后的 tab 一旦被重建，
 * 缺指纹就会在本地错误目录启动。所以指纹不全一律拒绝，不做静默降级。
 *
 * 老记录（migration 26 之前保存的）没有 wslConfig，会走到拒绝分支——这是有意的，
 * 下一次周期保存就会把指纹补上。
 */
export function resolveAdoptRuntime(
  saved: Partial<SavedSession> | undefined,
):
  | { ok: true; ssh?: SshConnectionInfo; wsl?: WslLaunchInfo }
  | { ok: false; kind: string } {
  const kind = saved?.runtimeKind ?? "local";
  if (kind === "local") return { ok: true };
  if (kind === "wsl") {
    if (!saved?.wslConfig) return { ok: false, kind };
    try {
      const wsl = JSON.parse(saved.wslConfig) as WslLaunchInfo;
      // remotePath 是重建时的 cwd，缺它等于没有指纹
      return wsl?.remotePath ? { ok: true, wsl } : { ok: false, kind };
    } catch {
      return { ok: false, kind };
    }
  }
  if (kind === "ssh") {
    if (!saved?.sshConfig) return { ok: false, kind };
    try {
      const ssh = JSON.parse(saved.sshConfig) as SshConnectionInfo;
      return ssh?.host ? { ok: true, ssh } : { ok: false, kind };
    } catch {
      return { ok: false, kind };
    }
  }
  return { ok: false, kind };
}

/**
 * 活着（未退出）且桌面上没有任何地方显示的会话，最近有动静的在前。
 * 侧栏列表给 `displayed` 传「有标签 / Self-Chat / Runner 在显示」的口径
 * （collectDisplayedSessionIdsAcrossSources），不是杀会话的保护集：
 * 只被 TaskBinding 指着、没有标签的会话仍然要列出来。
 */
export function selectTablessSessions(
  statuses: Iterable<TerminalStatusInfo>,
  displayed: ReadonlySet<string>,
): TerminalStatusInfo[] {
  return [...statuses]
    .filter((info) => info.status !== "exited" && !displayed.has(info.sessionId))
    .sort((a, b) => activity(b) - activity(a));
}

function activity(info: TerminalStatusInfo): number {
  return Math.max(info.lastOutputAt ?? 0, info.updatedAt ?? 0);
}

/** 启动记录按 PTY id 建索引（同一 PTY 多条时取最新那条，list 已按时间倒序）。 */
export function indexLaunchRecordsByPty(records: readonly LaunchRecord[]): Map<string, LaunchRecord> {
  const map = new Map<string, LaunchRecord>();
  for (const record of records) {
    const pty = record.ptySessionId;
    if (pty && !map.has(pty)) map.set(pty, record);
  }
  return map;
}

/** 接管时用的归属信息：会话恢复表（桌面建的）优先，没有就用启动记录（手机 / 网页建的）。 */
export function adoptMetaFor(
  saved: SavedSession | undefined,
  record: LaunchRecord | undefined,
): { meta: Omit<AdoptSessionMeta, "ssh" | "wsl">; runtime: ReturnType<typeof resolveAdoptRuntime> } {
  if (saved) {
    return {
      runtime: resolveAdoptRuntime(saved),
      meta: {
        launchCwd: saved.launchCwd,
        projectPath: saved.projectPath ?? "",
        workspaceName: saved.workspaceName,
        workspacePath: saved.workspacePath,
        workspaceSnapshotId: saved.workspaceSnapshotId,
        providerId: saved.providerId,
        providerAccountId: saved.providerAccountId,
        providerSelection: saved.providerSelection,
        launchProfileId: saved.launchProfileId,
        cliTool: saved.cliTool as CliTool | undefined,
        resumeId: saved.resumeId,
        customTitle: saved.customTitle,
      },
    };
  }
  return {
    // 启动记录没有 SSH / WSL 的完整指纹：非本地的一律按指纹不全拒绝
    runtime: resolveAdoptRuntime({ runtimeKind: record?.runtimeKind ?? "local" }),
    meta: {
      launchCwd: record?.launchCwd ?? undefined,
      projectPath: record?.projectPath ?? "",
      workspaceName: record?.workspaceName ?? undefined,
      workspacePath: record?.workspacePath ?? undefined,
      providerId: record?.providerId ?? undefined,
      providerAccountId: record?.providerAccountId ?? undefined,
      providerSelection: record?.providerSelection,
      launchProfileId: record?.launchProfileId ?? undefined,
      cliTool: (record?.cliTool ?? undefined) as CliTool | undefined,
      resumeId: record?.resumeSessionId ?? undefined,
    },
  };
}

export type AttachOutcome =
  | { kind: "focused" | "adopted"; tabId: string | null }
  | { kind: "claimed" }
  | { kind: "incompleteRuntime"; runtime: string }
  | { kind: "failed" };

/**
 * 把一个活会话放到桌面上：已有标签就聚焦；没有就接管成当前布局的新标签（reattach，不新建 PTY）。
 * `record` 可预先传入（列表里已经查过），否则按需查启动记录。
 * `background`：落进会话所属工作空间的布局，不切布局、不改选中、不抢焦点。
 */
export async function attachLiveSession(
  sessionId: string,
  hint?: { record?: LaunchRecord; background?: boolean },
): Promise<AttachOutcome> {
  const background = hint?.background === true;
  // 未激活布局里等待 reattach 的格子（只有 savedSessionId）也算已有标签：
  // 聚焦它（切过去就会自行 reattach），绝不再接管出第二个标签。
  const location = usePanesStore.getState().findTabReferencingSessionAcrossLayouts(sessionId);
  if (location) {
    if (!background) focusTab(asTabId(location.tab.id), { switchAppView: true, focusContent: true });
    return { kind: "focused", tabId: location.tab.id };
  }

  const snapshot = await terminalService.getAdoptionSnapshot().catch(() => null);
  const owner = snapshot?.claims?.[sessionId];
  if (!snapshot || !(snapshot.claimsSupported && snapshot.complete)
    || (owner && owner !== snapshot.ownerInstanceId)) {
    return { kind: "claimed" };
  }

  const saved = (await sessionRestoreService.load().catch(() => [] as SavedSession[]))
    .find((item) => item.sessionId === sessionId);
  let record = hint?.record;
  if (!saved && !record) {
    const records = await historyService.list(500).catch(() => [] as LaunchRecord[]);
    record = indexLaunchRecordsByPty(records).get(sessionId);
  }
  const { meta, runtime } = adoptMetaFor(saved, record);
  if (!runtime.ok) return { kind: "incompleteRuntime", runtime: runtime.kind };

  let granted = false;
  try {
    granted = await terminalService.adoptSession(sessionId);
  } catch {
    granted = false;
  }
  if (!granted) return { kind: "claimed" };

  useTerminalStatusStore.getState().markSessionLive(sessionId);
  const panes = usePanesStore.getState();
  const adoptMeta = { ...meta, ssh: runtime.ssh, wsl: runtime.wsl };
  const tabId = background
    ? panes.adoptSession(sessionId, adoptMeta, {
        background: true,
        layoutId: resolveWorkspaceLaunchLayout(
          panes.listLayouts(), panes.currentLayoutId, meta.workspaceName ?? "",
        )?.id,
      })
    : panes.adoptSession(sessionId, adoptMeta);
  if (!tabId) {
    await terminalService.releaseSession(sessionId).catch(() => undefined);
    return { kind: "failed" };
  }
  usePanesStore.getState().setSessionLeaseReadOnly(sessionId, false);
  // adoptSession 可能复活的是别的布局里已有的格子（归属规则不新建第二份）：显式聚焦。
  if (!background) focusTab(asTabId(tabId), { switchAppView: true, focusContent: true });
  return { kind: "adopted", tabId };
}

/**
 * 续接前的去重：这个对话已有 PTY 在跑（不论有没有标签）就把它放到桌面上，返回 true，
 * 调用方不再续接（同一个对话开两个终端会各自往下聊、分叉）。查不到 / 查询失败返回 false。
 */
export async function openLiveResumeSession(
  cliTool: string | undefined,
  resumeId: string | undefined,
  onOutcome?: (outcome: AttachOutcome) => void,
): Promise<boolean> {
  const id = resumeId?.trim();
  if (!id || !cliTool || cliTool === "none") return false;
  const live = await terminalService.findLiveSessionForResume(cliTool, id).catch(() => null);
  if (!live) return false;
  const outcome = await attachLiveSession(live);
  onOutcome?.(outcome);
  return true;
}

/** 接管结果的用户提示（续接被改成打开在跑的那个时也告诉用户一声）。 */
export function notifyAttachOutcome(outcome: AttachOutcome, reason: "resume" | "open" = "open"): void {
  switch (outcome.kind) {
    case "focused":
    case "adopted":
      if (reason === "resume") toastInfo(i18n.t("remoteSessions.alreadyRunning", { ns: "sidebar" }));
      return;
    case "claimed":
      toastErr(i18n.t("resourceManagerAdoptClaimed", { ns: "common" }));
      return;
    case "incompleteRuntime":
      toastErr(i18n.t("resourceManagerAdoptIncompleteRuntime", { ns: "common", runtime: outcome.runtime }));
      return;
    default:
      toastErr(i18n.t("resourceManagerAdoptFailed", { ns: "common" }));
  }
}
