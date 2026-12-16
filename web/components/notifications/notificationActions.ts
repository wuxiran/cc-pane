// 通知卡片/历史行共用的定位与跳转动作。
// 会话定位优先走 panesStore 反查（布局名 + 窗格序号）；跨布局查不到时回退到
// 全局快捷终端登记（F1.4）；两者都查不到时返回 null，UI 省略定位段。
import { toastErr, toastOk } from "@/lib/feedback";
import type { TFunction } from "i18next";
import { focusTab } from "@/hooks/useFocusTab";
import { collectPanels, findSessionInTab } from "@/lib/paneTree";
import {
  closePoppedOutTabWindow,
  focusPoppedOutTab,
  getPopupGeneration,
  getPoppedOutSessionId,
  isPopupWindowAbsent,
  markTabReclaimed,
} from "@/services/popupWindowService";
import type { Tab } from "@/types";
import {
  destroyQuickTerminal,
  focusQuickTerminalWindow,
  getMirroredQuickTerminalSession,
} from "@/services/quickTerminalService";
import { terminalService } from "@/services/terminalService";
import { useActivityBarStore, useOrchestratorStore, usePanesStore } from "@/stores";
import { isQuickTerminalSession } from "@/stores/useQuickTerminalSessionStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { asTabId } from "@/types/ids";

/**
 * 通知能定位到的会话位置。
 *
 * - `layout`：会话在主窗口某个布局的分屏里，有布局名 + 窗格序号。
 * - `quickTerminal`：会话住在全局快捷终端窗口里（docs/105 F1.4）。它不在任何布局，
 *   没有布局名/窗格序号，定位文案与「聚焦」动作都不同（唤出快捷窗口而非切分屏）。
 */
export type NotificationSessionLocation =
  | { kind: "layout"; layoutName: string; paneIndex: number }
  | { kind: "quickTerminal" };

export function locateNotificationSession(
  sessionId: string | undefined,
): NotificationSessionLocation | null {
  if (!sessionId) return null;
  const location = usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId);
  if (location) {
    const panels = collectPanels(location.tree);
    const paneIndex = panels.findIndex((panel) => panel.id === location.panel.id);
    return {
      kind: "layout",
      layoutName: location.layoutName,
      paneIndex: paneIndex >= 0 ? paneIndex + 1 : 1,
    };
  }
  // 回退（F1.4）：跨布局查不到，但这条会话可能住在全局快捷终端窗口里。
  // 快捷终端的 tab 不在任何布局，findTabBySessionAcrossLayouts 永远返回 null，
  // 不回退的话这类通知连「聚焦会话」按钮都不渲染。
  if (isQuickTerminalSession(sessionId)) return { kind: "quickTerminal" };
  return null;
}

/**
 * 分屏终端 tab 里承载该会话的 leaf id：通知指向的会话不一定是 tab 当前激活的 leaf，
 * 定位 / 弹出都要落到这一格，否则用户可能对着另一条会话输入。
 */
function sessionLeafId(tab: Tab, sessionId: string): string | undefined {
  if (tab.contentType !== "terminal" || !tab.terminalRootPane) return undefined;
  return findSessionInTab(tab, sessionId)?.id;
}

/**
 * 确认弹出窗口已不存在才自愈回收。先记下弹出代号再查：查询是异步的，期间同一 tab 若被
 * 重新弹出（新窗口同 label），旧查询的「不存在」不能清掉新窗口的归属——代号变了就放弃。
 */
async function reclaimIfPopupAbsent(tabId: string): Promise<boolean> {
  const generation = getPopupGeneration(tabId);
  if (!(await isPopupWindowAbsent(tabId))) return false;
  if (getPopupGeneration(tabId) !== generation) return false;
  usePanesStore.getState().markTabReclaimed(tabId);
  if (generation == null) markTabReclaimed(tabId);
  else markTabReclaimed(tabId, generation);
  return true;
}

/**
 * 占位符「收回」按钮：与「去布局」同一条确认式回收——先关弹出窗口、确认销毁后才在主窗口重挂；
 * 关不掉 / 状态不明就保留弹出归属，把弹出窗口唤到前台。
 */
export async function reclaimPoppedOutTabFromPlaceholder(tabId: string): Promise<boolean> {
  if (await reclaimPoppedOutTab(tabId)) return true;
  await focusPoppedOutTab(tabId);
  return false;
}

/** 弹出窗口里是否正是这条会话（承载会话未知时按旧行为视为是）。 */
function popupHoldsSession(tabId: string, sessionId: string): boolean {
  const held = getPoppedOutSessionId(tabId);
  return held === null || held === sessionId;
}

/**
 * 与 OrchestratorTaskCard.focusSessionTab 同款：找到 tab 即聚焦并切回分屏视图。
 *
 * docs/105 F7.3：tab 若已弹出成独立系统窗口，主窗口里那个面板只剩「已弹出」占位符，
 * 聚焦它等于没定位到任何东西——终端真身在 `popup-<tabId>` 窗口里。所以先认弹出态，
 * 把真身窗口唤到前台；唤不回（窗口已关但回收事件丢失）才自愈回收，退回主窗口内定位。
 * 因此返回值是 Promise：定位成功与否需要等窗口聚焦结果。
 *
 * docs/105 F1.4：会话也可能住在全局快捷终端窗口里。那种会话不属于任何布局，
 * 反查必然落空，但终端真身在 `popup-quick-terminal`，所以回退到唤出那个窗口。
 * 先查布局、后查快捷终端：一旦被接管进主窗口，会话就有布局了，该走正常路径。
 */
export async function focusNotificationSession(sessionId: string): Promise<boolean> {
  const location = usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId);
  if (!location) return isQuickTerminalSession(sessionId) && focusQuickTerminalWindow();
  const tabId = location.tab.id;

  if (usePanesStore.getState().isTabPoppedOut(tabId)) {
    // 分屏 tab 只弹出了另一格：弹出窗口里没有这条会话，聚焦它是假成功。
    // 这条会话只能在主窗口布局里看到 → 走「去布局」（确认关窗后收回并定位到那一格）。
    if (!popupHoldsSession(tabId, sessionId)) return goToNotificationLayout(sessionId);
    if (await focusPoppedOutTab(tabId)) {
      // 主窗口内也切到那个面板：用户从弹出窗口切回来时停在同一个 tab 上。
      focusTab(asTabId(tabId), { switchAppView: true, terminalLeafId: sessionLeafId(location.tab, sessionId) });
      return true;
    }
    // 聚焦失败不等于窗口没了：只有确认窗口不存在才自愈回收（store 弹出态 + service 映射，
    // reclaimKey 递增让 TerminalView 在主窗口重挂）；状态不明就保留弹出归属，如实返回 false。
    if (!(await reclaimIfPopupAbsent(tabId))) return false;
  }

  return focusTab(asTabId(tabId), {
    switchAppView: true,
    focusContent: true,
    terminalLeafId: sessionLeafId(location.tab, sessionId),
  });
}

/**
 * 把会话所在的终端标签弹成独立窗口（通知卡片窗口的「弹出终端」/「完成时直接弹出终端」）。
 *
 * 复用标签右键菜单同一条 popOutTerminalTab 路径；已弹出的直接唤到前台，弹出窗口丢了
 * （关闭事件丢失）自愈回收后返回 false。快捷终端里的会话本来就在独立窗口，唤出它即可。
 * 新建的弹出窗口要主动聚焦：应用在后台时新建的窗口会被别的应用盖住，而被遮挡的
 * WKWebView 不绘制（CLAUDE.md 坑），不聚焦就是一块白屏。
 *
 * 返回 false = 无法弹出（会话不在任何布局 / 不是活终端），调用方决定怎么回退。
 */
export async function popOutNotificationSession(sessionId: string): Promise<boolean> {
  const panes = usePanesStore.getState();
  const location = panes.findTabBySessionAcrossLayouts(sessionId);
  if (!location) return isQuickTerminalSession(sessionId) && focusQuickTerminalWindow();
  const tab = location.tab;
  if (panes.isTabPoppedOut(tab.id)) {
    // 分屏 tab 弹出的是另一格：唤起那个窗口是假成功。确认关窗后收回，交给调用方回退
    // （聚焦会话 → 主窗口里定位到这一格）；收回后紧接着重弹会和主窗口重挂抢同一条会话，故不重弹。
    if (!popupHoldsSession(tab.id, sessionId)) {
      await reclaimPoppedOutTab(tab.id);
      return false;
    }
    if (await focusPoppedOutTab(tab.id)) return true;
    // 窗口确认已不在才回收（同 focusNotificationSession）；聚焦失败但状态不明则保留归属。
    await reclaimIfPopupAbsent(tab.id);
    return false;
  }
  // 动态加载：popOutTerminalTab 经 services 桶文件拖进 i18n 等重依赖，本模块也跑在 node 环境的测试里。
  const { canPopOutTerminalTab, popOutTerminalTab } = await import("@/components/panes/popOutTerminalTab");
  if (!canPopOutTerminalTab(tab)) return false;
  // 显式传会话：分屏 tab 里要弹的是通知指向的那一格，而不是当前激活的 leaf。
  await popOutTerminalTab(tab, location.panel.id, sessionId);
  await focusPoppedOutTab(tab.id);
  return true;
}

/**
 * 「去布局」：回到主窗口里该会话所在的布局，选中那个窗格 + 标签并把键盘焦点移进去。
 *
 * 与 `focusNotificationSession` 的区别在弹出态：那边唤起弹出窗口（终端留在外面），
 * 这里把终端收回布局——关掉 `popup-<tabId>` 窗口，走与「关闭弹出窗口 / 占位符『收回』」
 * 同一条回收路径（store markTabReclaimed 递增 reclaimKey 让主窗口重挂终端 + service
 * 映射清理），再在主窗口内定位。
 *
 * 快捷终端会话没有布局，返回 false：它们走已有的「在主窗口打开」（接管）动作，
 * 那才是把它放进布局的正确路径（需要 claim 写租约、建 tab），这里不代办。
 * 唤主窗口到前台由调用方负责（通知卡片窗口经桥调用时先 focus_ccchan_main）。
 */
export async function goToNotificationLayout(sessionId: string): Promise<boolean> {
  const location = usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId);
  if (!location) return false;
  const tabId = location.tab.id;
  if (usePanesStore.getState().isTabPoppedOut(tabId)) {
    const reclaimed = await reclaimPoppedOutTab(tabId);
    // 没能确认弹出窗口已关：保留弹出归属（主窗口不重挂终端，免得两边同挂一条 PTY），
    // 弹出窗口里正是这条会话才退而唤起它；装的是同 tab 另一格就如实失败，不假装定位到了。
    if (!reclaimed) return popupHoldsSession(tabId, sessionId) && focusPoppedOutTab(tabId);
  }
  return focusTab(asTabId(tabId), {
    switchAppView: true,
    focusContent: true,
    terminalLeafId: sessionLeafId(location.tab, sessionId),
  });
}

/** 同一 tab 的回收去重：连点、桥与卡片同时触发时共用一次关窗 + 回收。 */
const inflightReclaims = new Map<string, Promise<boolean>>();

/**
 * 把弹出的 tab 收回主窗口：关窗并**确认窗口已消失**后才回收（store 弹出态 + reclaimKey、
 * service 映射）。返回 true = 已回收（或期间已被别的路径回收），false = 窗口状态不明，未回收。
 *
 * - 确认销毁：`closePoppedOutTabWindow` 轮询到窗口消失才返回 true；close 报错 / 超时一律 false。
 * - 幂等：窗口销毁会触发 `popup-window-destroyed`，主窗口监听可能先一步回收；store 的
 *   markTabReclaimed 对未弹出 tab 是 no-op，reclaimKey 只跳一次。
 * - 身份：await 期间同一 tab 若被重新弹出（新窗口同 label），弹出代号会变，放弃清理新窗口的归属。
 */
export function reclaimPoppedOutTab(tabId: string): Promise<boolean> {
  const existing = inflightReclaims.get(tabId);
  if (existing) return existing;
  const run = (async () => {
    const generation = getPopupGeneration(tabId);
    const closed = await closePoppedOutTabWindow(tabId);
    if (!closed) return false;
    const currentGeneration = getPopupGeneration(tabId);
    // 已被重新弹出成一个新窗口：那是新归属，不能清。
    if (currentGeneration !== null && currentGeneration !== generation) return false;
    usePanesStore.getState().markTabReclaimed(tabId);
    if (generation !== null) markTabReclaimed(tabId, generation);
    return true;
  })().finally(() => {
    inflightReclaims.delete(tabId);
  });
  inflightReclaims.set(tabId, run);
  return run;
}

/**
 * 主窗口内通知卡的「弹出终端」：弹不出（不是活终端 / 弹出窗口丢失刚自愈回收）就退回
 * 聚焦会话，让这一下点击总有结果（与通知卡片窗口经桥走的 popOutSessionFromPopup 同口径）。
 */
export async function popOutOrFocusNotificationSession(
  sessionId: string,
  t: TFunction<"notifications">,
): Promise<boolean> {
  let popped = false;
  try {
    popped = await popOutNotificationSession(sessionId);
  } catch (error) {
    toastErr(t("notifyPopup.popOutFailed", { error: String(error) }));
  }
  return popped || focusNotificationSession(sessionId);
}

export function jumpToNotificationTask(taskBindingId: string): void {
  useOrchestratorStore.getState().setSelectedTaskId(taskBindingId);
  useActivityBarStore.getState().openOrchestrationOverlay();
}

export type AdoptQuickTerminalResult =
  | "adopted"
  | "not-found"
  | "claim-failed"
  | "adopt-failed";

/**
 * 把住在快捷终端窗口里的会话接进主窗口（docs/105 F1.4）。
 *
 * 与状态栏资源管理器的 `adoptSession`（SystemResourceSegment）同构，但有两点差异，
 * 都来自「快捷终端会话不进 savedSessions」这个事实：
 *
 * 1. **元信息来源**：那里读 `savedSessions.get(sessionId)`，这里读后端广播来的登记项
 *    （`getMirroredQuickTerminalSession`）。`projectPath` 必须自带，否则建出的 tab 一旦
 *    被重建会在错误目录里重启。
 * 2. **不需要 runtimeKind 指纹校验**：`resolveAdoptRuntime` 那道关是为 wsl/ssh 会话准备的
 *    （重建时要 cwd/host 才能起对东西）。快捷终端窗口给 TerminalView 传的是纯 shell
 *    （不传 cliTool/launchClaude/wsl/ssh → `resolveCliTool` 落到 `"none"`、
 *    `resolveRuntimeKind` 落到 `"local"`），所以恒为 local，无指纹可缺。
 *
 * 顺序要点：
 *
 * - **先 claim 再建 tab**：拿到写权限才敢让主窗口去 reattach 这条 PTY。claim 的 owner
 *   是 `DaemonClient.instance_id`，而 backend 是 Tauri 进程级 managed state，主窗口与快捷
 *   窗口共享同一个 → 同 owner → 重入放行。
 * - **`markSessionLive`**：主窗口的 `useTerminalStatusStore` 最多 15s 才全量刷一次，
 *   刚建的快捷会话可能还不在缓存里；`findLiveSavedSessionId` 读不到就会判定非 live，
 *   走 relaunch **新建一条重复 PTY**（用户在两个窗口里看到两个 shell）。先标 live 逼它
 *   走 reattach。该函数只在 key 不存在时写入，不会覆盖已有的真实状态。
 * - **最后才销毁快捷窗口**：反过来会在 adopt 失败时同时丢掉窗口和 tab，用户两头落空。
 *   销毁只关窗 + 清登记，不杀 PTY（`destroy_quick_terminal` / lib.rs:2867 同此语义）；
 *   TerminalView 的 unmount 也不杀会话（`killSessionOnUnmounted*` 只用于 init 期间的
 *   竞态回滚），回调解绑是 per-view 的，不会影响主窗口刚挂上的那份。
 *
 * 纯动作层：不做翻译，失败原因以联合类型返回，由 UI 包装（`handleAdoptQuickTerminal`）
 * 决定怎么呈现，这样测试与复用时都不必塞一个 i18n 函数进来。
 */
export async function adoptQuickTerminalSession(
  sessionId: string,
): Promise<AdoptQuickTerminalResult> {
  const record = getMirroredQuickTerminalSession();
  // 登记已失效（窗口被关 / 会话已退出）：没有 projectPath 就不建 tab，
  // 宁可不接管也不要让它在错误的仓库里重启。
  if (!record || record.sessionId !== sessionId) return "not-found";

  let granted = false;
  try {
    granted = await terminalService.adoptSession(sessionId);
  } catch {
    granted = false;
  }
  if (!granted) return "claim-failed";

  // 接管前先把这条会话在主窗口侧标成 live，逼 TerminalView 走 reattach 而不是 relaunch。
  useTerminalStatusStore.getState().markSessionLive(sessionId);

  const adoptedTabId = usePanesStore.getState().adoptSession(sessionId, {
    projectPath: record.projectPath,
    // 如实标注：快捷终端起的是纯 shell（见函数注释第 2 点）。
    cliTool: "none",
    customTitle: record.title,
  });
  if (!adoptedTabId) {
    await terminalService.releaseSession(sessionId).catch(() => {
      // 释放失败只影响写租约，30 秒后自动过期，不值得把错误抛给用户。
    });
    return "adopt-failed";
  }
  usePanesStore.getState().setSessionLeaseReadOnly(sessionId, false);

  // 主窗口这边已落地，快捷窗口可以撤了。失败不回报：tab 已可用，
  // 用户大不了自己按热键把那个窗口收起来。
  await destroyQuickTerminal().catch(() => {});

  focusTab(asTabId(adoptedTabId), { switchAppView: true, focusContent: true });
  return "adopted";
}

/** 「在主窗口打开」的 UI 入口：接管并把失败原因翻译成 toast。 */
export async function handleAdoptQuickTerminal(
  sessionId: string | undefined,
  t: TFunction<"notifications">,
): Promise<boolean> {
  if (!sessionId) return false;
  const result = await adoptQuickTerminalSession(sessionId);
  if (result === "adopted") {
    toastOk(t("center.adoptFromQuickTerminal.ok", { defaultValue: "已在主窗口打开" }));
    return true;
  }
  toastErr(
    t(`center.adoptFromQuickTerminal.${result}` as never, {
      defaultValue: "无法在主窗口打开该会话",
    }),
  );
  return false;
}

export function formatRelativeTime(timestamp: number, t: TFunction<"notifications">): string {
  const diffMs = Date.now() - timestamp;
  const mins = Math.floor(diffMs / 60_000);
  if (mins < 1) return t("center.timeJustNow", { defaultValue: "刚刚" });
  if (mins < 60) return t("center.timeMinutesAgo", { count: mins, defaultValue: `${mins} 分钟前` });
  const hours = Math.floor(mins / 60);
  if (hours < 24) return t("center.timeHoursAgo", { count: hours, defaultValue: `${hours} 小时前` });
  const days = Math.floor(hours / 24);
  return t("center.timeDaysAgo", { count: days, defaultValue: `${days} 天前` });
}

const KIND_TITLE_KEYS = new Set([
  "session_exited",
  "waiting_input",
  "turn_end",
  "error",
  "slow_tool",
]);

/** 内置 kind 用本地化标题（后端 title 是英文硬编码）；任意 MCP kind 用其自带 title。 */
export function displayTitle(
  kind: string,
  title: string,
  t: TFunction<"notifications">,
): string {
  if (KIND_TITLE_KEYS.has(kind)) {
    return t(`center.kindTitle.${kind}` as never, { defaultValue: title });
  }
  return title;
}
