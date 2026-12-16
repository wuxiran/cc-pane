import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toastErr, toastOk } from "@/lib/feedback";
import { Popover, PopoverTrigger } from "@/components/ui/popover";
import { focusTab } from "@/hooks/useFocusTab";
import { sessionRestoreService } from "@/services/sessionRestoreService";
import { systemStatsService } from "@/services/systemStatsService";
import { terminalService } from "@/services/terminalService";
import { usePanesStore, useTerminalStatusStore } from "@/stores";
import { useResourcePopoverStore } from "@/stores/useResourcePopoverStore";
import { asTabId } from "@/types/ids";
import type {
  CliTool,
  ResourceTree,
  SavedSession,
  SystemStats,
  Tab,
  TerminalPaneLeaf,
  TerminalPaneNode,
} from "@/types";
import { handleErrorSilent } from "@/utils";
import { resolveAdoptRuntime } from "@/lib/tablessSessions";
import type { SessionView, WorkspaceGroup } from "./SystemResourcePopover";

const SystemResourcePopover = lazy(() => import("./SystemResourcePopover")
  .then((module) => ({ default: module.SystemResourcePopover })));

const POLL_INTERVAL_MS = 3_000;
const GIB = 1024 ** 3;

export { resolveAdoptRuntime };

function formatGib(bytes: number): string {
  const value = Math.round((bytes / GIB) * 10) / 10;
  return Number.isInteger(value) ? value.toFixed(0) : value.toFixed(1);
}

function findSessionLeaf(
  node: TerminalPaneNode | undefined,
  sessionId: string,
): TerminalPaneLeaf | null {
  if (!node) return null;
  if (node.type === "leaf") return node.sessionId === sessionId ? node : null;
  for (const child of node.children) {
    const found = findSessionLeaf(child, sessionId);
    if (found) return found;
  }
  return null;
}

function sessionMetadata(tab: Tab, sessionId: string) {
  const leaf = findSessionLeaf(tab.terminalRootPane, sessionId);
  return {
    workspaceName: leaf?.workspaceName ?? tab.workspaceName,
    cliTool: leaf?.cliTool ?? tab.cliTool ?? "none",
  };
}

function useSystemStats(): SystemStats | null {
  const [stats, setStats] = useState<SystemStats | null>(null);

  useEffect(() => {
    let disposed = false;
    let refreshing = false;
    let timer: ReturnType<typeof setInterval> | null = null;

    const refresh = async () => {
      if (disposed || refreshing || document.hidden) return;
      refreshing = true;
      try {
        const next = await systemStatsService.get();
        if (!disposed && next) setStats(next);
      } catch (error) {
        handleErrorSilent(error, "get system stats");
      } finally {
        refreshing = false;
      }
    };
    const stop = () => {
      if (timer !== null) clearInterval(timer);
      timer = null;
    };
    const start = () => {
      if (timer !== null || document.hidden) return;
      void refresh();
      timer = setInterval(() => void refresh(), POLL_INTERVAL_MS);
    };
    const onVisibilityChange = () => {
      if (document.hidden) stop();
      else start();
    };

    document.addEventListener("visibilitychange", onVisibilityChange);
    start();
    return () => {
      disposed = true;
      stop();
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, []);

  return stats;
}

export default function SystemResourceSegment() {
  const { t } = useTranslation("common");
  const stats = useSystemStats();
  const statusMap = useTerminalStatusStore((state) => state.statusMap);
  const open = useResourcePopoverStore((state) => state.open);
  const setOpen = useResourcePopoverStore((state) => state.setOpen);
  const [popoverMounted, setPopoverMounted] = useState(false);
  useEffect(() => { if (open) setPopoverMounted(true); }, [open]);
  // 状态栏卸载（切视图 / 测试 cleanup）时收起：open 现在是全局的，不随组件消失自动归零。
  useEffect(() => () => useResourcePopoverStore.getState().setOpen(false), []);
  const [tree, setTree] = useState<ResourceTree | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(new Set());
  const [orphansExpanded, setOrphansExpanded] = useState(false);
  const [expandedSessionIds, setExpandedSessionIds] = useState<Set<string>>(new Set());
  const [armedSessionId, setArmedSessionId] = useState<string | null>(null);
  const [killingSessionId, setKillingSessionId] = useState<string | null>(null);
  const [orphanKillArmed, setOrphanKillArmed] = useState(false);
  const [killingOrphans, setKillingOrphans] = useState(false);
  // 无主会话（本实例没有 tab 引用）的归属元数据，来自跨实例共享的 session_restore 表。
  // 没有它，这些会话只能显示成「终端 <pid>」/「其他工作区」，也无法被接管到正确的项目下。
  const [savedSessions, setSavedSessions] = useState<Map<string, SavedSession>>(new Map());
  const [sessionClaims, setSessionClaims] = useState<Record<string, string>>({});
  const [claimOwnerInstanceId, setClaimOwnerInstanceId] = useState<string | undefined>();
  const [claimsSupported, setClaimsSupported] = useState(false);
  const refreshingRef = useRef(false);

  const refreshResourceTree = useCallback(async () => {
    if (!open || document.hidden || refreshingRef.current) return;
    refreshingRef.current = true;
    setRefreshing(true);
    try {
      const next = await systemStatsService.getResourceTree();
      if (next) setTree(next);
    } catch (error) {
      handleErrorSilent(error, "get resource tree");
    } finally {
      refreshingRef.current = false;
      setRefreshing(false);
    }
  }, [open]);

  // 只在面板打开时拉一次：这张表变动很慢（60s 自动保存），没必要跟着 3s 轮询走。
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    Promise.all([
      sessionRestoreService.load(),
      terminalService.getAdoptionSnapshot(),
    ])
      .then(([sessions, snapshot]) => {
        if (cancelled) return;
        if (Array.isArray(sessions)) {
          setSavedSessions(
            new Map(sessions.map((session) => [session.sessionId, session])),
          );
        }
        setSessionClaims(snapshot.claims);
        setClaimOwnerInstanceId(snapshot.ownerInstanceId);
        setClaimsSupported(snapshot.claimsSupported && snapshot.complete);
      })
      .catch((error) => {
        if (!cancelled) {
          setSessionClaims({});
          setClaimOwnerInstanceId(undefined);
          setClaimsSupported(false);
        }
        handleErrorSilent(error, "load adoption snapshot");
      });
    return () => {
      cancelled = true;
    };
  }, [open]);

  useEffect(() => {
    if (!open) {
      setArmedSessionId(null);
      setOrphanKillArmed(false);
      return;
    }
    let timer: ReturnType<typeof setInterval> | null = null;
    const stop = () => {
      if (timer !== null) clearInterval(timer);
      timer = null;
    };
    const start = () => {
      if (timer !== null || document.hidden) return;
      void refreshResourceTree();
      timer = setInterval(() => void refreshResourceTree(), POLL_INTERVAL_MS);
    };
    const onVisibilityChange = () => {
      if (document.hidden) stop();
      else start();
    };

    document.addEventListener("visibilitychange", onVisibilityChange);
    start();
    return () => {
      stop();
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [open, refreshResourceTree]);

  const groups = useMemo<WorkspaceGroup[]>(() => {
    if (!tree) return [];
    const panes = usePanesStore.getState();
    const byWorkspace = new Map<string, SessionView[]>();
    for (const session of tree.sessions) {
      const location = panes.findTabBySessionAcrossLayouts(session.sessionId);
      const metadata = location
        ? sessionMetadata(location.tab, session.sessionId)
        : null;
      // 本实例没引用时回退到 session_restore 的归属记录，而不是直接判成「其他工作区」
      const saved = location ? undefined : savedSessions.get(session.sessionId);
      const workspaceName =
        metadata?.workspaceName ??
        saved?.workspaceName ??
        t("resourceManagerOtherWorkspace");
      const status = statusMap.get(session.sessionId);
      const claimOwner = sessionClaims[session.sessionId];
      const claimBlocked = Boolean(
        !location &&
        (!claimsSupported ||
          (claimOwner && claimOwner !== claimOwnerInstanceId)),
      );
      const item: SessionView = {
        ...session,
        title:
          location?.tab.title ||
          saved?.customTitle ||
          `${t("resourceManagerTerminal")} ${session.rootPid}`,
        workspaceName,
        adoptable: !location && !claimBlocked,
        claimBlocked,
        cliTool: metadata?.cliTool ?? saved?.cliTool ?? "none",
        status: status?.status ?? null,
        toolName: status?.currentToolName ?? null,
      };
      const items = byWorkspace.get(workspaceName) ?? [];
      items.push(item);
      byWorkspace.set(workspaceName, items);
    }

    return [...byWorkspace.entries()]
      .map(([name, sessions]) => ({
        name,
        sessions,
        cpuPercent: sessions.reduce(
          (sum, session) => sum + session.cpuPercent,
          0,
        ),
        memoryBytes: sessions.reduce(
          (sum, session) => sum + session.memoryBytes,
          0,
        ),
      }))
      .sort((left, right) => left.name.localeCompare(right.name));
  }, [
    claimOwnerInstanceId,
    claimsSupported,
    savedSessions,
    sessionClaims,
    statusMap,
    t,
    tree,
  ]);

  const toggleGroup = (name: string) => {
    setCollapsedGroups((current) => {
      const next = new Set(current);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  const toggleSessionProcesses = (sessionId: string) => {
    setExpandedSessionIds((current) => {
      const next = new Set(current);
      if (next.has(sessionId)) next.delete(sessionId);
      else next.add(sessionId);
      return next;
    });
  };

  const focusSession = async (sessionId: string) => {
    const panes = usePanesStore.getState();
    const location = panes.findTabBySessionAcrossLayouts(sessionId);
    if (!location) {
      const claimOwner = sessionClaims[sessionId];
      if (
        !claimsSupported ||
        (claimOwner && claimOwner !== claimOwnerInstanceId)
      ) {
        toastErr(t("resourceManagerAdoptClaimed"));
        return;
      }
      // 无主会话：先接管成当前布局的一个 tab（复用 restore 的 reattach，不新建 PTY），再聚焦。
      const saved = savedSessions.get(sessionId);
      const runtime = resolveAdoptRuntime(saved);
      if (!runtime.ok) {
        // 指纹不完整就拒绝：接管本身安全（只是 reattach），但这个 tab 之后被重建时
        // 会在本地错误目录重启。宁可不接管，也不要让 agent 在错误的仓库里干活。
        toastErr(
          t("resourceManagerAdoptIncompleteRuntime", { runtime: runtime.kind }),
        );
        return;
      }
      let granted = false;
      try {
        granted = await terminalService.adoptSession(sessionId);
      } catch (error) {
        handleErrorSilent(error, "claim session for manual adoption");
      }
      if (!granted) {
        toastErr(t("resourceManagerAdoptClaimed"));
        return;
      }

      const adoptedTabId = panes.adoptSession(sessionId, {
        launchCwd: saved?.launchCwd,
        projectPath: saved?.projectPath ?? "",
        workspaceName: saved?.workspaceName,
        workspacePath: saved?.workspacePath,
        workspaceSnapshotId: saved?.workspaceSnapshotId,
        providerId: saved?.providerId,
        providerAccountId: saved?.providerAccountId,
        providerSelection: saved?.providerSelection,
        launchProfileId: saved?.launchProfileId,
        cliTool: saved?.cliTool as CliTool | undefined,
        resumeId: saved?.resumeId,
        customTitle: saved?.customTitle,
        ssh: runtime.ssh,
        wsl: runtime.wsl,
      });
      if (!adoptedTabId) {
        await terminalService.releaseSession(sessionId).catch((error) => {
          handleErrorSilent(error, "release failed manual adoption");
        });
        toastErr(t("resourceManagerAdoptFailed"));
        return;
      }
      panes.setSessionLeaseReadOnly(sessionId, false);
      // adoptSession 可能返回**已有**的 tab（未激活布局里待 reattach 的引用，归属规则
      // 不再新建第二个）——必须显式聚焦返回的 tab，不能假定它就是当前布局的新活动 tab。
      focusTab(asTabId(adoptedTabId), { switchAppView: true, focusContent: true });
      setOpen(false);
      return;
    }
    focusTab(asTabId(location.tab.id), { switchAppView: true, focusContent: true });
    setOpen(false);
  };

  const killSession = async (sessionId: string) => {
    setKillingSessionId(sessionId);
    try {
      await terminalService.killSession(sessionId, "user-close");
      setArmedSessionId(null);
      await refreshResourceTree();
    } catch (error) {
      toastErr(t("resourceManagerKillSessionFailed"));
      handleErrorSilent(error, "kill managed session");
    } finally {
      setKillingSessionId(null);
    }
  };

  const killOrphans = async () => {
    if (!tree || tree.orphans.length === 0) return;
    setKillingOrphans(true);
    try {
      const results = await systemStatsService.killOrphans(
        tree.orphans.map((orphan) => orphan.pid),
      );
      const failed = results.filter((result) => !result.success).length;
      if (failed > 0)
        toastErr(t("resourceManagerKillOrphansPartial", { count: failed }));
      else
        toastOk(
          t("resourceManagerKillOrphansSuccess", { count: results.length }),
        );
      setOrphanKillArmed(false);
      await refreshResourceTree();
    } catch (error) {
      toastErr(t("resourceManagerKillOrphansFailed"));
      handleErrorSilent(error, "kill orphan processes");
    } finally {
      setKillingOrphans(false);
    }
  };

  if (!stats) return null;
  const cpuPercent = Math.round(stats.cpuPercent);
  const memoryPercent =
    stats.memTotal > 0 ? (stats.memUsed / stats.memTotal) * 100 : 0;
  const cpuWarning = stats.cpuPercent > 85;
  const memoryWarning = memoryPercent > 90;
  const headerStats = tree?.system ?? stats;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="system-resource-segment"
          aria-label={t("resourceManagerOpen")}
          className="flex h-full w-[150px] shrink-0 items-center justify-end whitespace-nowrap px-1.5 tabular-nums transition-colors duration-[var(--dur-fast)] hover:bg-[var(--app-hover)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--app-accent)]"
        >
          <span>{t("cpuShort")} </span>
          <span
            style={
              cpuWarning ? { color: "var(--app-status-warning)" } : undefined
            }
          >
            {cpuPercent}%
          </span>
          <span> · {t("memoryShort")} </span>
          <span
            style={
              memoryWarning ? { color: "var(--app-status-warning)" } : undefined
            }
          >
            {formatGib(stats.memUsed)}/{formatGib(stats.memTotal)}G
          </span>
        </button>
      </PopoverTrigger>

      {(open || popoverMounted) && (
        <Suspense fallback={null}>
          <SystemResourcePopover
            headerStats={headerStats}
            tree={tree}
            groups={groups}
            collapsedGroups={collapsedGroups}
            refreshing={refreshing}
            armedSessionId={armedSessionId}
            killingSessionId={killingSessionId}
            orphansExpanded={orphansExpanded}
            orphanKillArmed={orphanKillArmed}
            killingOrphans={killingOrphans}
            expandedSessionIds={expandedSessionIds}
            onRefresh={() => void refreshResourceTree()}
            onToggleGroup={toggleGroup}
            onToggleSessionProcesses={toggleSessionProcesses}
            onFocusSession={(sessionId) => void focusSession(sessionId)}
            onArmSession={setArmedSessionId}
            onKillSession={(sessionId) => void killSession(sessionId)}
            onToggleOrphans={() => setOrphansExpanded((value) => !value)}
            onArmOrphanKill={() => {
              setOrphansExpanded(true);
              setOrphanKillArmed(true);
            }}
            onKillOrphans={() => void killOrphans()}
          />
        </Suspense>
      )}
    </Popover>
  );
}
