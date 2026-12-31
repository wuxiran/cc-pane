// 「手机 / 远程开的会话」：在跑、但桌面上没有标签的 PTY（手机 / 网页 / 编排端开的，或关了标签仍在跑的）。
// 点一下接管成当前布局的标签（reattach 到同一个 PTY，不续接、不新建）。
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronRight, Smartphone } from "lucide-react";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cliDisplayName, resolveSessionNaming } from "@/hooks/ccchanSessionNaming";
import { toLabels } from "@/hooks/useFirstPromptIndex";
import { collectDisplayedSessionIdsAcrossSources } from "@/hooks/sessionReferenceCollector";
import {
  attachLiveSession,
  indexLaunchRecordsByPty,
  notifyAttachOutcome,
  selectTablessSessions,
} from "@/lib/tablessSessions";
import { historyService, type LaunchRecord } from "@/services/historyService";
import { sessionIndexService } from "@/services/sessionIndexService";
import { usePanesStore, useTerminalStatusStore } from "@/stores";
import { useResumeBindingStore } from "@/stores/useResumeBindingStore";
import type { SessionLabel } from "@/components/sidebar/workspaceTerminals";
import { isBusyStatus } from "@/types";
import { handleErrorSilent } from "@/utils";

const HISTORY_LIMIT = 300;

function baseName(path: string | null | undefined): string {
  return (path ?? "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? "";
}

export interface TablessRow {
  sessionId: string;
  title: string;
  meta: string;
  busy: boolean;
  record?: LaunchRecord;
}

/** 纯函数：活会话 + 启动记录 + 会话索引标题 → 列表行。 */
export function buildTablessRows(
  sessions: ReturnType<typeof selectTablessSessions>,
  records: ReadonlyMap<string, LaunchRecord>,
  bindings: Readonly<Record<string, { resumeId?: string | null } | undefined>>,
  labels: ReadonlyMap<string, SessionLabel>,
): TablessRow[] {
  return sessions.map((info) => {
    const record = records.get(info.sessionId);
    const resumeId = bindings[info.sessionId]?.resumeId ?? record?.resumeSessionId ?? null;
    const naming = resolveSessionNaming({
      sessionId: info.sessionId,
      tab: null,
      boundResumeId: resumeId,
      labels: labels as Map<string, SessionLabel>,
    });
    const project = naming.projectName || record?.projectName || baseName(record?.projectPath);
    const cli = naming.cli ?? cliDisplayName(record?.cliTool);
    const fallback = [project, cli].filter(Boolean).join(" · ");
    const title = naming.title === info.sessionId.slice(0, 8) && fallback ? fallback : naming.title;
    const meta = [record?.workspaceName || project, cli].filter(Boolean).join(" · ");
    return { sessionId: info.sessionId, title, meta, busy: isBusyStatus(info.status), record };
  });
}

interface TablessSessionsSectionProps {
  /**
   * Explorer 侧栏用：分区头可点击收起（只剩「标题 (N)」一行），列表限高滚动，
   * 不把下面的工作空间树 / 任务面板挤出视野。会话视图里不传，保持原样平铺。
   */
  collapsible?: boolean;
}

export default function TablessSessionsSection({ collapsible = false }: TablessSessionsSectionProps = {}) {
  const { t } = useTranslation("sidebar");
  const [collapsed, setCollapsed] = useState(false);
  const statusMap = useTerminalStatusStore((s) => s.statusMap);
  const rootPane = usePanesStore((s) => s.rootPane);
  // 后台接管（手机会话自动落成别的布局里的标签）只改 layouts、不动当前 rootPane：也要触发重算，
  // 否则已经有标签的会话还挂在这个列表里。
  const layouts = usePanesStore((s) => s.layouts);
  const bindings = useResumeBindingStore((s) => s.bindings);
  const [referenced, setReferenced] = useState<Set<string> | null>(null);
  const [records, setRecords] = useState<Map<string, LaunchRecord>>(new Map());
  const [labels, setLabels] = useState<Map<string, SessionLabel>>(new Map());
  const [opening, setOpening] = useState<string | null>(null);

  // 只在会话集合 / 布局变化时重算引用（状态每秒都在变，不能跟着它打 IPC）
  const liveKey = useMemo(() => [...statusMap.keys()].sort().join(","), [statusMap]);

  // 哪些会话在桌面上有地方显示（标签 / 自聊 / runner）。任务绑定不算：
  // 只被 TaskBinding 指着、没有标签的会话正是这里要列出来的。
  useEffect(() => {
    let cancelled = false;
    collectDisplayedSessionIdsAcrossSources()
      .then((ids) => { if (!cancelled) setReferenced(ids); })
      .catch((error) => handleErrorSilent(error, "collect displayed sessions"));
    return () => { cancelled = true; };
  }, [liveKey, rootPane, layouts]);

  const sessions = useMemo(
    () => (referenced ? selectTablessSessions(statusMap.values(), referenced) : []),
    [statusMap, referenced],
  );
  const idsKey = sessions.map((info) => info.sessionId).join(",");

  // 启动记录：会话属于哪个项目 / 工作空间、用的哪个 CLI、续接的哪个对话
  useEffect(() => {
    if (!idsKey) return;
    let cancelled = false;
    historyService.list(HISTORY_LIMIT)
      .then((list) => { if (!cancelled) setRecords(indexLaunchRecordsByPty(list)); })
      .catch((error) => handleErrorSilent(error, "list launch history for tabless sessions"));
    return () => { cancelled = true; };
  }, [idsKey]);

  const resumeIds = useMemo(() => {
    const ids = new Set<string>();
    for (const info of sessions) {
      const id = bindings[info.sessionId]?.resumeId ?? records.get(info.sessionId)?.resumeSessionId;
      if (id) ids.add(id);
    }
    return [...ids].sort();
  }, [sessions, bindings, records]);
  const resumeKey = resumeIds.join(",");

  useEffect(() => {
    if (!resumeKey) return;
    let cancelled = false;
    sessionIndexService.lookup(resumeKey.split(","))
      .then((found) => { if (!cancelled) setLabels(toLabels(found)); })
      .catch((error) => handleErrorSilent(error, "lookup tabless session titles"));
    return () => { cancelled = true; };
  }, [resumeKey]);

  const rows = useMemo(
    () => buildTablessRows(sessions, records, bindings, labels),
    [sessions, records, bindings, labels],
  );
  if (rows.length === 0) return null;

  const open = async (row: TablessRow) => {
    if (opening) return;
    setOpening(row.sessionId);
    try {
      notifyAttachOutcome(await attachLiveSession(row.sessionId, { record: row.record }));
    } catch (error) {
      handleErrorSilent(error, "attach tabless session");
    } finally {
      setOpening(null);
    }
  };

  const Chevron = collapsed ? ChevronRight : ChevronDown;
  const heading = `${t("remoteSessions.title")} (${rows.length})`;
  const listHidden = collapsible && collapsed;

  return (
    <div className={collapsible ? "shrink-0 px-3 pb-1" : "px-3 mb-3"} data-testid="tabless-sessions">
      <Tooltip>
        <TooltipTrigger asChild>
          {collapsible ? (
            <button
              type="button"
              aria-expanded={!collapsed}
              className="flex w-full min-w-0 items-center gap-1 rounded-md px-1 py-1 text-left text-[length:var(--text-caption)] font-medium text-[var(--app-text-tertiary)] transition-colors duration-[var(--dur-fast)] hover:text-[var(--app-text-secondary)]"
              onClick={() => setCollapsed((value) => !value)}
            >
              <Chevron className="size-3.5 shrink-0" strokeWidth={1.8} />
              <span className="truncate">{heading}</span>
            </button>
          ) : (
            <span className="text-[length:var(--text-micro)] font-bold tracking-wider px-1 text-[var(--app-text-tertiary)]">
              {heading}
            </span>
          )}
        </TooltipTrigger>
        <TooltipContent side="right">{t("remoteSessions.hint")}</TooltipContent>
      </Tooltip>
      {!listHidden && (
      <div className={collapsible ? "app-scrollbar mt-0.5 max-h-40 space-y-0.5 overflow-y-auto" : "mt-1 space-y-0.5"}>
        {rows.map((row) => (
          <button
            key={row.sessionId}
            type="button"
            disabled={opening !== null}
            title={t("remoteSessions.open")}
            className="w-full flex items-center gap-[var(--density-gap)] px-[var(--density-pad-x)] py-[var(--density-pad-y)] rounded-lg transition-colors text-left hover:bg-[var(--app-hover)] text-[var(--app-text-secondary)] disabled:opacity-60"
            onClick={() => void open(row)}
          >
            <div className="relative shrink-0">
              <Smartphone className="w-3.5 h-3.5" />
              <div className={`absolute -bottom-0.5 -right-0.5 w-1.5 h-1.5 rounded-full ${
                row.busy ? "bg-[var(--app-status-success)]" : "bg-[var(--app-text-tertiary)]"
              }`} />
            </div>
            <span className="min-w-0 flex-1">
              <span className="block text-[length:var(--text-small)] truncate">{row.title}</span>
              {row.meta && (
                <span className="block text-[length:var(--text-micro)] truncate text-[var(--app-text-tertiary)]">{row.meta}</span>
              )}
            </span>
          </button>
        ))}
      </div>
      )}
    </div>
  );
}
