// Terminal-sensitive 会话恢复链路（从 App.tsx 原样搬出，勿在此做行为改动）：
// - runBackgroundLayoutRestore / restoreLiveDaemonSessionsFromBackend：后台补建
//   非当前布局的终端会话，出队时重检避免重复建会话
// - useTerminalResumeIdBridge：桥接后端 history-updated 事件并带退避重试地回写
//   tab 的 agent resumeId
import { usePanesStore, useTerminalStatusStore } from "@/stores";
import { sessionRestoreService, terminalService } from "@/services";
import type {
  SavedSession,
  TerminalAdoptionSnapshot,
  TerminalPaneLeaf,
  TerminalRestoreBlockedReason,
} from "@/types";
import { collectTerminalLeaves } from "@/lib/paneSessions";
import { resolveRuntimeKind } from "@/utils/desktopRuntime";
import { writeTerminalRestoreLog as writeRestoreLog } from "@/stores/useTerminalRestoreLogStore";
import { recordAdoptionSnapshot } from "@/lib/adoptionSnapshotReuse";
import { resolveSessionOwner } from "@/stores/panes/sessionReferences";
import { verifyIdentity, type IdentityLeafFacts } from "./terminalIdentityVerification";
export { runBackgroundLayoutRestore } from "./backgroundLayoutRestore";

export async function restoreLiveDaemonSessionsFromBackend(): Promise<number> {
  // 用一次共享刷新预热 useTerminalStatusStore.statusMap：各 TerminalView 的
  // findLiveSavedSessionId 直接读这个缓存，避免每个 tab 各自再发 getAllStatus，
  // 否则重启时几十个 tab 并发打 IPC 会把后端拖住、导致恢复 stall。
  await useTerminalStatusStore.getState().refreshLiveStatuses();
  const statuses = Array.from(useTerminalStatusStore.getState().statusMap.values());
  return usePanesStore.getState().restoreLiveDaemonSessions(statuses);
}

export interface AdoptionReport {
  /** 挂回原锚点的会话数 */
  attached: number;
  /** 活着但本实例无法安全认领的会话数（无记录 / 锚点不在 / 项目不符 / 运行时不符） */
  skipped: number;
  blocked: number;
}

export interface ReconcileTerminalSessionsOptions {
  autoAdopt: boolean;
}

/** 判据所需事实（见 IdentityLeafFacts）+ 恢复流程自己要用的锚点与原始 leaf。 */
interface RestorableLeaf extends IdentityLeafFacts {
  layoutId: string;
  tabId: string;
  resumeId?: string;
  leaf: TerminalPaneLeaf;
}

function restorableLeaves(): RestorableLeaf[] {
  return usePanesStore.getState().getRestorableTabs().flatMap(({ tab, layoutId }) =>
    collectTerminalLeaves(tab.terminalRootPane).map((leaf) => {
      const runtimeKind = resolveRuntimeKind({
        ssh: leaf.ssh ?? tab.ssh,
        wsl: leaf.wsl ?? tab.wsl,
      });
      return {
        layoutId,
        tabId: tab.id,
        projectPath: tab.projectPath,
        cliToolEvidence:
          leaf.cliTool ?? tab.cliTool ?? (leaf.launchClaude || tab.launchClaude ? "claude" : undefined),
        runtimeEvidence: runtimeKind === "ssh" || runtimeKind === "wsl" ? runtimeKind : undefined,
        resumeId: leaf.resumeId ?? tab.resumeId,
        leaf,
      };
    }),
  );
}

function setBlocked(
  leaf: RestorableLeaf,
  reason: TerminalRestoreBlockedReason,
  /** 已定位到具体候选时一并记下，阻断面板据此提供手动接管出口 */
  sessionId?: string,
): void {
  usePanesStore.getState().setTerminalRestoreBlocked(leaf.tabId, leaf.leaf.id, reason, sessionId);
}

function blockPendingLeaves(reason: TerminalRestoreBlockedReason): number {
  let blocked = 0;
  for (const leaf of restorableLeaves()) {
    if (leaf.leaf.sessionId || (!leaf.leaf.restoring && !leaf.leaf.savedSessionId)) continue;
    setBlocked(leaf, reason);
    blocked += 1;
  }
  return blocked;
}

function anchorMatches(record: SavedSession, leaf: RestorableLeaf): boolean {
  return Boolean(
    record.layoutId
    && record.terminalPaneId
    && record.layoutId === leaf.layoutId
    && record.tabId === leaf.tabId
    && record.terminalPaneId === leaf.leaf.id
  );
}


/**
 * 启动认领轮（docs/61 阶段 3）——本项修复的正主。
 *
 * 重启后 `restoreLiveDaemonSessions` 只能靠本 webview 自己的 `savedSessionId` 匹配，
 * 新实例手里没有上个实例生成的 id，于是把每个 tab 的会话**重建一遍**（事故根因）。
 * 这一轮改从**跨实例共享**的 `session_restore` 表反查归属，把仍活着的会话挂回原位。
 *
 * 判据严格：锚点精确 + 项目身份等价 + 运行时一致。任一不满足就保持无主，
 * 留给用户在资源管理器里手动确认——**认领错会话意味着 agent 在错误的仓库里
 * 继续对话，不可逆，比重建一条新会话严重得多**。
 *
 * 必须在 `runBackgroundLayoutRestore()` 之前完成，否则那边看到 `!tab.sessionId`
 * 照样重建。
 */
export async function reconcileTerminalSessions(
  options: ReconcileTerminalSessionsOptions,
): Promise<AdoptionReport> {
  const report: AdoptionReport = { attached: 0, skipped: 0, blocked: 0 };
  const leaves = restorableLeaves();
  let backendMode: "in-process" | "daemon" = "daemon";
  try {
    backendMode = (await terminalService.getDaemonClientInfo()).mode;
  } catch (error) {
    console.warn("[SessionAdopt] backend mode lookup failed; assuming daemon:", error);
  }
  for (const leaf of leaves) {
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "daemon-snapshot.begin", {
      savedSessionId: leaf.leaf.savedSessionId ?? null,
    });
  }
  let snapshot: TerminalAdoptionSnapshot;
  try {
    snapshot = await terminalService.getAdoptionSnapshot();
  } catch (error) {
    for (const leaf of leaves) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "daemon-snapshot.failed", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
    console.warn("[SessionAdopt] adoption snapshot failed:", error);
    report.blocked = blockPendingLeaves("reconciliation-failed");
    return report;
  }

  for (const leaf of leaves) {
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "daemon-snapshot.end", {
      sessionCount: snapshot.sessions.length,
      claimsSupported: snapshot.claimsSupported,
      complete: snapshot.complete,
      daemonGeneration: snapshot.daemonGeneration ?? null,
    });
  }

  useTerminalStatusStore.getState().replaceLiveStatuses(snapshot.sessions);
  // 记下快照，供各标签「旧会话还活着吗」复用（世代/时效校验见 adoptionSnapshotReuse）。
  recordAdoptionSnapshot(snapshot);
  const liveIds = new Set(
    snapshot.sessions
      .filter((status) => status.status !== "exited")
      .map((status) => status.sessionId),
  );

  if (!snapshot.claimsSupported) {
    if (backendMode === "in-process") {
      report.attached += usePanesStore.getState().restoreLiveDaemonSessions(snapshot.sessions);
    }
    // In-process sessions are exclusive to this app and can reattach directly.
    // An old daemon cannot arbitrate cross-instance ownership, so its live ids
    // remain blocked until the user explicitly terminates the old PTY.
    for (const leaf of leaves) {
      if (leaf.leaf.sessionId) continue;
      const liveSavedSession = Boolean(
        leaf.leaf.savedSessionId && liveIds.has(leaf.leaf.savedSessionId),
      );
      if (backendMode === "in-process" && liveSavedSession) {
        usePanesStore.getState().setTerminalRestoreBlocked(leaf.tabId, leaf.leaf.id, undefined);
        writeRestoreLog(leaf.tabId, leaf.leaf.id, "in-process-session.reattach-ready", {
          savedSessionId: leaf.leaf.savedSessionId,
        });
        continue;
      }
      if (liveSavedSession) {
        writeRestoreLog(leaf.tabId, leaf.leaf.id, "daemon-snapshot.blocked", {
          reason: "claims-unsupported",
          savedSessionId: leaf.leaf.savedSessionId,
        });
        setBlocked(leaf, "claims-unsupported");
        report.blocked += 1;
      } else {
        writeRestoreLog(leaf.tabId, leaf.leaf.id, "daemon-snapshot.cold-restore-ready", {
          reason: "claims-unsupported",
          savedSessionId: leaf.leaf.savedSessionId ?? null,
        });
        usePanesStore.getState().setTerminalRestoreBlocked(leaf.tabId, leaf.leaf.id, undefined);
      }
    }
    return report;
  }

  if (
    !snapshot.complete
    || snapshot.daemonGeneration === undefined
    || !snapshot.ownerInstanceId
  ) {
    for (const leaf of leaves) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "daemon-snapshot.blocked", {
        reason: "reconciliation-failed",
      });
    }
    report.blocked = blockPendingLeaves("reconciliation-failed");
    return report;
  }

  if (liveIds.size === 0) {
    // 快照完整且没有存活会话：候选 = 存活 ∩ 锚点匹配，必然为空，读本地会话档案
    // （常见几十条）只是空转，还会在日志里多刷三行。结果与走完整流程逐项一致——
    // 每个待恢复 leaf 解除阻断、交给新建路径；身份核对的各道门只作用于候选，
    // 这里没有候选，不涉及放行任何会话。
    for (const leaf of leaves) {
      if (leaf.leaf.sessionId) continue;
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "daemon-snapshot.no-live-sessions");
      usePanesStore.getState().setTerminalRestoreBlocked(leaf.tabId, leaf.leaf.id, undefined);
    }
    void sessionRestoreService.prune(
      snapshot.daemonGeneration,
      snapshot.capturedAtMs,
      [],
    ).catch((error) => console.warn("[SessionAdopt] stale row prune failed:", error));
    return report;
  }

  let saved: SavedSession[];
  try {
    for (const leaf of leaves) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "saved-observations.begin");
    }
    saved = await sessionRestoreService.load();
    if (!Array.isArray(saved)) throw new Error("invalid saved session response");
  } catch (error) {
    for (const leaf of leaves) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "saved-observations.failed", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
    console.warn("[SessionAdopt] ownership lookup failed:", error);
    report.blocked = blockPendingLeaves("reconciliation-failed");
    return report;
  }
  for (const leaf of leaves) {
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "saved-observations.end", {
      count: saved.length,
    });
  }

  const unanchoredLive: RestorableLeaf[] = [];
  for (const leaf of leaves) {
    if (leaf.leaf.sessionId) continue;
    const candidates = saved.filter(
      (record) => liveIds.has(record.sessionId) && anchorMatches(record, leaf),
    );
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "candidate.scan", {
      count: candidates.length,
      candidateSessionIds: candidates.map((candidate) => candidate.sessionId),
    });

    if (candidates.length === 0) {
      if (leaf.leaf.savedSessionId && liveIds.has(leaf.leaf.savedSessionId)) {
        // 先别判 missing-provenance：同一会话可能被另一个带有效锚点的格子认领
        // （旧版本留下的重复引用）。循环结束后按归属规则再决定。
        unanchoredLive.push(leaf);
      } else {
        usePanesStore.getState().setTerminalRestoreBlocked(leaf.tabId, leaf.leaf.id, undefined);
      }
      continue;
    }
    let record: SavedSession;
    if (candidates.length > 1) {
      const savedSessionMatches = candidates.filter(
        (candidate) => candidate.sessionId === leaf.leaf.savedSessionId,
      );
      if (savedSessionMatches.length !== 1) {
        writeRestoreLog(leaf.tabId, leaf.leaf.id, "candidate.blocked", {
          reason: "ambiguous-candidates",
        });
        setBlocked(leaf, "ambiguous-candidates");
        report.blocked += 1;
        continue;
      }
      [record] = savedSessionMatches;
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "candidate.selected", {
        sessionId: record.sessionId,
        source: "savedSessionId",
      });
    } else {
      [record] = candidates;
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "candidate.selected", {
        sessionId: record.sessionId,
        source: "unique-anchor",
      });
    }
    const provenance = snapshot.provenance[record.sessionId];
    if (!provenance) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "identity.blocked", {
        reason: "missing-provenance",
        sessionId: record.sessionId,
      });
      setBlocked(leaf, "missing-provenance", record.sessionId);
      report.blocked += 1;
      continue;
    }
    const verdict = verifyIdentity(record, provenance, leaf, snapshot);
    if (!verdict.ok) {
      // 出生锚点缺失是**策略**（该会话按设计只能人工接管），不是身份对不上。
      // 混报成 identity-mismatch 会让日志指向 CLI/运行环境/项目路径这些实际
      // 完全正确的字段，把排查引向死路。
      const reason: TerminalRestoreBlockedReason =
        verdict.gate === "birth-anchor" ? "anchorless-session" : "identity-mismatch";
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "identity.blocked", {
        reason,
        sessionId: record.sessionId,
        gate: verdict.gate,
        field: verdict.field,
        values: verdict.values,
      });
      setBlocked(leaf, reason, record.sessionId);
      report.blocked += 1;
      continue;
    }
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "identity.accepted", {
      sessionId: record.sessionId,
    });

    const owner = snapshot.claims[record.sessionId];
    if (owner && owner !== snapshot.ownerInstanceId) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "claim.blocked", {
        reason: "claim-conflict",
        owner,
      });
      setBlocked(leaf, "claim-conflict", record.sessionId);
      report.blocked += 1;
      continue;
    }
    if (!owner && !options.autoAdopt) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "claim.blocked", {
        reason: "auto-adopt-disabled",
      });
      setBlocked(leaf, "auto-adopt-disabled", record.sessionId);
      report.blocked += 1;
      continue;
    }

    let granted = owner === snapshot.ownerInstanceId;
    if (!granted) {
      try {
        writeRestoreLog(leaf.tabId, leaf.leaf.id, "claim.begin", {
          sessionId: record.sessionId,
        });
        granted = await terminalService.adoptSession(record.sessionId);
      } catch (error) {
        writeRestoreLog(leaf.tabId, leaf.leaf.id, "claim.failed", {
          sessionId: record.sessionId,
          error: error instanceof Error ? error.message : String(error),
        });
        console.warn(`[SessionAdopt] claim failed for ${record.sessionId}:`, error);
      }
    }
    if (!granted) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "claim.blocked", {
        reason: "claim-conflict",
        sessionId: record.sessionId,
      });
      setBlocked(leaf, "claim-conflict", record.sessionId);
      report.blocked += 1;
      continue;
    }
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "claim.end", {
      sessionId: record.sessionId,
      granted: true,
    });

    writeRestoreLog(leaf.tabId, leaf.leaf.id, "attach.begin", {
      sessionId: record.sessionId,
    });
    const attached = usePanesStore.getState().attachSessionToAnchor({
      sessionId: record.sessionId,
      layoutId: record.layoutId,
      tabId: record.tabId,
      terminalPaneId: record.terminalPaneId,
      expectedProjectPath: record.projectPath,
    });
    if (!attached) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "attach.failed", {
        sessionId: record.sessionId,
      });
      await terminalService.releaseSession(record.sessionId).catch((error) => {
        console.warn(`[SessionAdopt] failed to release unattached ${record.sessionId}:`, error);
      });
      // 身份此刻是**通过**的，失败在挂载。报 identity-mismatch 会指向一组完全
      // 正确的字段，和出生锚点那处是同一类误标。
      setBlocked(leaf, "attach-rejected", record.sessionId);
      report.blocked += 1;
      continue;
    }
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "attach.end", {
      sessionId: record.sessionId,
    });
    usePanesStore.getState().setSessionLeaseReadOnly(record.sessionId, false);
    report.attached += 1;
  }

  // 归属规则（stores/panes/sessionReferences）：会话已归别的（锚点核验通过的）格子
  // 所有 → 本格是指针视图，不阻断；没有拥有者才是真的缺出生证据。
  for (const leaf of unanchoredLive) {
    const sessionId = leaf.leaf.savedSessionId!;
    const owner = resolveSessionOwner(usePanesStore.getState(), sessionId);
    if (owner && (owner.layoutId !== leaf.layoutId || owner.tabId !== leaf.tabId || owner.leafId !== leaf.leaf.id)) {
      writeRestoreLog(leaf.tabId, leaf.leaf.id, "candidate.pointer", {
        sessionId,
        ownerLayoutId: owner.layoutId,
        ownerTabId: owner.tabId,
        ownerPaneId: owner.leafId,
      });
      usePanesStore.getState().setTerminalRestoreBlocked(leaf.tabId, leaf.leaf.id, undefined);
      continue;
    }
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "candidate.blocked", {
      reason: "missing-provenance",
    });
    setBlocked(leaf, "missing-provenance", sessionId);
    report.blocked += 1;
  }

  for (const leaf of leaves) {
    writeRestoreLog(leaf.tabId, leaf.leaf.id, "reconcile.end", { ...report });
  }

  void sessionRestoreService.prune(
    snapshot.daemonGeneration,
    snapshot.capturedAtMs,
    [...liveIds],
  ).catch((error) => console.warn("[SessionAdopt] stale row prune failed:", error));

  return report;
}

export async function adoptUnownedDaemonSessions(): Promise<AdoptionReport> {
  return reconcileTerminalSessions({ autoAdopt: true });
}

// 桥接实现已抽到独立文件（行数棘轮 + 职责独立），入口在此 re-export 保持消费方无感。
export { useTerminalResumeIdBridge } from "./useTerminalResumeIdBridge";
