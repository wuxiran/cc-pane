// 手机上新开 / 续接的会话自动落成桌面标签（接管同一个 PTY，不续接、不新建）。
//
// 只认手机发起的（launchId 以 `ios-` 开头）：编排端、网页开的无标签会话可能是有意不露面的，
// 仍留在侧栏「手机 / 远程开的会话」里手动打开。每个 PTY 只自动开一次，不抢焦点。
import { useEffect, useMemo } from "react";
import i18n from "@/i18n";
import { focusTab } from "@/hooks/useFocusTab";
import { collectReferencedSessionIdsAcrossSources } from "@/hooks/sessionReferenceCollector";
import { toastInfo } from "@/lib/feedback";
import { attachLiveSession, indexLaunchRecordsByPty, selectTablessSessions } from "@/lib/tablessSessions";
import { historyService, type LaunchRecord } from "@/services/historyService";
import { isTauriRuntime } from "@/services/runtime";
import { waitForTerminalRestoreBarrier } from "@/services/terminalRestoreBarrier";
import { useTerminalStatusStore } from "@/stores";
import { asTabId } from "@/types/ids";
import { handleErrorSilent } from "@/utils";

const PHONE_LAUNCH_PREFIX = "ios-";
const HISTORY_LIMIT = 300;
const OPENED_KEY = "cc-panes-phone-session-tabs";
const OPENED_LIMIT = 200;
/** 会话先出现、启动记录稍后才写好（或写权限暂时被占）：隔一会儿再看几次。 */
const RETRY_DELAYS_MS = [0, 2_000, 6_000, 35_000];

export function isPhoneLaunch(record: Pick<LaunchRecord, "projectId"> | undefined): boolean {
  return record?.projectId.startsWith(PHONE_LAUNCH_PREFIX) === true;
}

function loadOpened(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(OPENED_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

function rememberOpened(sessionId: string): void {
  try {
    const next = [...loadOpened().filter((id) => id !== sessionId), sessionId].slice(-OPENED_LIMIT);
    localStorage.setItem(OPENED_KEY, JSON.stringify(next));
  } catch {
    // 存不下只会让它在标签关掉、会话仍在跑时再开一次
  }
}

function announce(opened: Array<{ tabId: string; title: string }>): void {
  if (opened.length === 0) return;
  if (opened.length > 1) {
    toastInfo(i18n.t("remoteSessions.autoOpenedMany", { ns: "sidebar", count: opened.length }));
    return;
  }
  const [{ tabId, title }] = opened;
  toastInfo(i18n.t("remoteSessions.autoOpened", { ns: "sidebar", title }), {
    action: {
      label: i18n.t("remoteSessions.goTo", { ns: "sidebar" }),
      onClick: () => focusTab(asTabId(tabId), { switchAppView: true, focusContent: true }),
    },
  });
}

/** 扫一遍，返回是否还有没处理完、值得稍后再看的会话。 */
export async function openPhoneSessionTabs(isCancelled: () => boolean = () => false): Promise<boolean> {
  await waitForTerminalRestoreBarrier();
  const known = new Set(loadOpened());
  const live = () => useTerminalStatusStore.getState().statusMap.values();
  const candidates = selectTablessSessions(live(), known);
  if (candidates.length === 0) return false;

  const referenced = await collectReferencedSessionIdsAcrossSources();
  const tabless = candidates.filter((info) => !referenced.has(info.sessionId));
  if (tabless.length === 0) return false;

  const records = indexLaunchRecordsByPty(await historyService.list(HISTORY_LIMIT));
  const opened: Array<{ tabId: string; title: string }> = [];
  let pending = false;
  for (const { sessionId } of tabless) {
    if (isCancelled()) break;
    const record = records.get(sessionId);
    if (!record) {
      pending = true;
      continue;
    }
    if (!isPhoneLaunch(record)) continue;
    const outcome = await attachLiveSession(sessionId, { record, background: true });
    if (outcome.kind === "adopted" || outcome.kind === "focused") {
      rememberOpened(sessionId);
      if (outcome.kind === "adopted" && outcome.tabId) {
        opened.push({ tabId: outcome.tabId, title: record.workspaceName || record.projectName });
      }
    } else if (outcome.kind !== "incompleteRuntime") {
      pending = true;
    }
  }
  announce(opened);
  return pending;
}

let queue: Promise<unknown> = Promise.resolve();

/** 串行执行：两轮扫描交错会重复提示。 */
function enqueueSweep(isCancelled: () => boolean): Promise<boolean> {
  const run = queue.then(() => (isCancelled() ? false : openPhoneSessionTabs(isCancelled)));
  queue = run.catch(() => undefined);
  return run;
}

export function usePhoneSessionTabs(): void {
  const statusMap = useTerminalStatusStore((s) => s.statusMap);
  // 只在会话集合变化时重扫（状态每秒都在变）
  const liveKey = useMemo(() => [...statusMap.keys()].sort().join(","), [statusMap]);

  useEffect(() => {
    if (!isTauriRuntime() || !liveKey) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const attempt = (index: number) => {
      timer = setTimeout(() => {
        enqueueSweep(() => cancelled)
          .catch((error) => {
            handleErrorSilent(error, "open phone sessions as tabs");
            return true;
          })
          .then((pending) => {
            if (pending && !cancelled && index + 1 < RETRY_DELAYS_MS.length) attempt(index + 1);
          });
      }, RETRY_DELAYS_MS[index]);
    };
    attempt(0);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [liveKey]);
}
