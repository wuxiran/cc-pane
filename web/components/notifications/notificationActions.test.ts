import { describe, it, expect, beforeEach, vi } from "vitest";

// focusTab 是被测函数在主窗口内定位的统一出口；这里 mock 掉以隔离分屏 store 逻辑。
const focusTab = vi.fn();
vi.mock("@/hooks/useFocusTab", () => ({
  focusTab: (...args: unknown[]) => focusTab(...args),
}));

// 弹出窗口服务：focusPoppedOutTab 决定「真身窗口能否唤到前台」，markTabReclaimed 是
// 自愈回退时要清掉的 service 侧 label 映射。
const focusPoppedOutTab = vi.fn();
const serviceMarkTabReclaimed = vi.fn();
const closePoppedOutTabWindow = vi.fn();
const getPopupGeneration = vi.fn();
const getPoppedOutSessionId = vi.fn();
const isPopupWindowAbsent = vi.fn();
vi.mock("@/services/popupWindowService", () => ({
  getPoppedOutSessionId: (...args: unknown[]) => getPoppedOutSessionId(...args),
  isPopupWindowAbsent: (...args: unknown[]) => isPopupWindowAbsent(...args),
  getPopupGeneration: (...args: unknown[]) => getPopupGeneration(...args),
  closePoppedOutTabWindow: (...args: unknown[]) => closePoppedOutTabWindow(...args),
  focusPoppedOutTab: (...args: unknown[]) => focusPoppedOutTab(...args),
  markTabReclaimed: (...args: unknown[]) => serviceMarkTabReclaimed(...args),
}));

// panesStore：只 stub 被测函数真正读到的几个方法/字段。
const findTabBySessionAcrossLayouts = vi.fn();
const isTabPoppedOut = vi.fn();
const storeMarkTabReclaimed = vi.fn();
const adoptSession = vi.fn();
const setSessionLeaseReadOnly = vi.fn();
vi.mock("@/stores", () => ({
  usePanesStore: {
    getState: () => ({
      findTabBySessionAcrossLayouts,
      isTabPoppedOut,
      markTabReclaimed: storeMarkTabReclaimed,
      adoptSession,
      setSessionLeaseReadOnly,
    }),
  },
  useOrchestratorStore: { getState: () => ({ setSelectedTaskId: vi.fn() }) },
  useActivityBarStore: { getState: () => ({ openOrchestrationOverlay: vi.fn() }) },
}));

// 快捷终端镜像登记（F1.4）：定位回退与接管元信息都读它。
const mirroredRecord: { current: QuickTerminalRecordStub | null } = { current: null };
interface QuickTerminalRecordStub {
  sessionId: string;
  projectPath: string;
  title?: string;
}
const focusQuickTerminalWindow = vi.fn();
const destroyQuickTerminal = vi.fn();
vi.mock("@/services/quickTerminalService", () => ({
  focusQuickTerminalWindow: (...args: unknown[]) => focusQuickTerminalWindow(...args),
  destroyQuickTerminal: (...args: unknown[]) => destroyQuickTerminal(...args),
  getMirroredQuickTerminalSession: () => mirroredRecord.current,
}));

// 写租约 claim：接管前必须先拿到，拿不到就不敢在主窗口 reattach 这条 PTY。
const serviceAdoptSession = vi.fn();
const releaseSession = vi.fn();
vi.mock("@/services/terminalService", () => ({
  terminalService: {
    adoptSession: (...args: unknown[]) => serviceAdoptSession(...args),
    releaseSession: (...args: unknown[]) => releaseSession(...args),
  },
}));

// 活会话状态缓存：接管前要 markSessionLive，否则主窗口会 relaunch 出一条重复 PTY。
const markSessionLive = vi.fn();
vi.mock("@/stores/useTerminalStatusStore", () => ({
  useTerminalStatusStore: { getState: () => ({ markSessionLive }) },
}));

const toastErr = vi.fn();
const toastOk = vi.fn();
vi.mock("@/lib/feedback", () => ({
  toastErr: (...args: unknown[]) => toastErr(...args),
  toastOk: (...args: unknown[]) => toastOk(...args),
}));

// 标签弹出（通知卡片窗口「弹出终端」复用的同一条路径）。
const canPopOutTerminalTab = vi.fn();
const popOutTerminalTab = vi.fn();
vi.mock("@/components/panes/popOutTerminalTab", () => ({
  canPopOutTerminalTab: (...args: unknown[]) => canPopOutTerminalTab(...args),
  popOutTerminalTab: (...args: unknown[]) => popOutTerminalTab(...args),
}));

import {
  adoptQuickTerminalSession,
  focusNotificationSession,
  goToNotificationLayout,
  handleAdoptQuickTerminal,
  locateNotificationSession,
  popOutNotificationSession,
  popOutOrFocusNotificationSession,
  reclaimPoppedOutTabFromPlaceholder,
} from "./notificationActions";
import { useQuickTerminalSessionStore } from "@/stores/useQuickTerminalSessionStore";

function stubLocation(tabId: string) {
  findTabBySessionAcrossLayouts.mockReturnValue({
    tab: { id: tabId },
    panel: { id: "pane-1" },
    tree: {},
    layoutName: "Layout A",
    layoutId: "layout-a",
  });
}

/**
 * 同时驱动登记的两个读取口：
 * - `isQuickTerminalSession`（定位回退）读的是真 store，本文件没 mock 它；
 * - `getMirroredQuickTerminalSession`（接管取 projectPath/title）被 mock 成读 `mirroredRecord`。
 * 两处必须一起设，否则用例里很容易出现「定位得到但取不到元信息」这种生产环境不会出现的状态。
 */
function stubQuickTerminalSession(record: QuickTerminalRecordStub | null): void {
  mirroredRecord.current = record;
  useQuickTerminalSessionStore.getState().setSession(record);
}

beforeEach(() => {
  vi.clearAllMocks();
  focusTab.mockReturnValue(true);
  // 默认：弹出窗口承载会话未知（按旧行为视为就是目标会话）、窗口存在性查不到。
  getPoppedOutSessionId.mockReturnValue(null);
  getPopupGeneration.mockReturnValue(null);
  isPopupWindowAbsent.mockResolvedValue(false);
  mirroredRecord.current = null;
  useQuickTerminalSessionStore.getState().resetForTest();
  // 默认走 happy path，各用例只覆盖自己要验的那一段。
  focusQuickTerminalWindow.mockResolvedValue(true);
  serviceAdoptSession.mockResolvedValue(true);
  releaseSession.mockResolvedValue(undefined);
  destroyQuickTerminal.mockResolvedValue(undefined);
  adoptSession.mockReturnValue("tab-adopted");
});

describe("focusNotificationSession (F7.3 弹出窗口)", () => {
  it("会话不在任何布局时返回 false，不碰任何聚焦路径", async () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);

    await expect(focusNotificationSession("gone")).resolves.toBe(false);
    expect(focusTab).not.toHaveBeenCalled();
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
  });

  it("未弹出的 tab 直接走主窗口内定位", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(false);

    await expect(focusNotificationSession("s-1")).resolves.toBe(true);
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true, focusContent: true });
  });

  it("已弹出且窗口仍在：聚焦弹出窗口 + 主窗口内对齐，返回 true", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    focusPoppedOutTab.mockResolvedValue(true);

    await expect(focusNotificationSession("s-1")).resolves.toBe(true);
    expect(focusPoppedOutTab).toHaveBeenCalledWith("tab-1");
    // 真身在弹出窗口里：主窗口只对齐指针，不抢主窗口的键盘焦点。
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true });
    // 窗口还活着就不该回收。
    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
  });

  it("已弹出但窗口已不存在：自愈回收两份状态后退回主窗口内定位", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    focusPoppedOutTab.mockResolvedValue(false);
    isPopupWindowAbsent.mockResolvedValue(true);

    await expect(focusNotificationSession("s-1")).resolves.toBe(true);
    // store 弹出态 + service label 映射都要清，否则下次仍以为它弹出着。
    expect(storeMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
    expect(serviceMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true, focusContent: true });
  });

  it("聚焦失败但窗口存在性不明：不回收、不在主窗口重挂，如实返回 false", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    focusPoppedOutTab.mockResolvedValue(false);
    isPopupWindowAbsent.mockResolvedValue(false);

    await expect(focusNotificationSession("s-1")).resolves.toBe(false);
    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
    expect(focusTab).not.toHaveBeenCalled();
  });

  it("缺席查询期间同一 tab 被重新弹出（代号变了）：旧查询的「不存在」不清新窗口归属", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    focusPoppedOutTab.mockResolvedValue(false);
    getPopupGeneration.mockReturnValueOnce(1).mockReturnValue(2);
    isPopupWindowAbsent.mockResolvedValue(true);

    await expect(focusNotificationSession("s-1")).resolves.toBe(false);
    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
    expect(focusTab).not.toHaveBeenCalled();
  });

  it("分屏 tab 弹出的是另一格：不聚焦那个窗口，改走去布局（确认关窗后在主窗口定位）", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    getPoppedOutSessionId.mockReturnValue("other");
    closePoppedOutTabWindow.mockResolvedValue(true);
    getPopupGeneration.mockReturnValue(3);

    await expect(focusNotificationSession("s-1")).resolves.toBe(true);
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
    expect(closePoppedOutTabWindow).toHaveBeenCalledWith("tab-1");
    expect(storeMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true, focusContent: true });
  });

  it("主窗口内也找不到该 tab 时透传 focusTab 的 false", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(false);
    focusTab.mockReturnValue(false);

    await expect(focusNotificationSession("s-1")).resolves.toBe(false);
  });
});

describe("locateNotificationSession", () => {
  it("布局内命中时回布局定位（布局名 + 窗格序号）", () => {
    findTabBySessionAcrossLayouts.mockReturnValue({
      tab: { id: "tab-1" },
      panel: { id: "pane-1" },
      tree: { type: "panel", id: "pane-1", tabs: [] },
      layoutName: "Layout A",
      layoutId: "layout-a",
    });

    expect(locateNotificationSession("s-1")).toMatchObject({
      kind: "layout",
      layoutName: "Layout A",
    });
  });

  it("跨布局查不到但住在快捷终端时回退到 quickTerminal", () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);
    stubQuickTerminalSession({ sessionId: "quick-1", projectPath: "/repo" });

    expect(locateNotificationSession("quick-1")).toEqual({ kind: "quickTerminal" });
  });

  it("两边都查不到时返回 null（UI 不渲染定位段）", () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);
    stubQuickTerminalSession({ sessionId: "quick-1", projectPath: "/repo" });

    // 快捷终端里住的是别的会话，这条通知的会话谁也不认。
    expect(locateNotificationSession("s-other")).toBeNull();
  });

  it("布局优先于快捷终端：已接管的会话走正常布局路径", () => {
    findTabBySessionAcrossLayouts.mockReturnValue({
      tab: { id: "tab-1" },
      panel: { id: "pane-1" },
      tree: { type: "panel", id: "pane-1", tabs: [] },
      layoutName: "Layout A",
      layoutId: "layout-a",
    });
    // 登记还没被后端清掉时的共存态：此时不能再把人引到快捷窗口。
    stubQuickTerminalSession({ sessionId: "s-1", projectPath: "/repo" });

    expect(locateNotificationSession("s-1")?.kind).toBe("layout");
  });

  it("无 sessionId 直接返回 null", () => {
    expect(locateNotificationSession(undefined)).toBeNull();
    expect(findTabBySessionAcrossLayouts).not.toHaveBeenCalled();
  });
});

describe("focusNotificationSession (F1.4 快捷终端回退)", () => {
  it("会话住在快捷终端时唤出那个窗口", async () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);
    stubQuickTerminalSession({ sessionId: "quick-1", projectPath: "/repo" });

    await expect(focusNotificationSession("quick-1")).resolves.toBe(true);
    expect(focusQuickTerminalWindow).toHaveBeenCalled();
    // 它不在任何布局里，不该去切分屏。
    expect(focusTab).not.toHaveBeenCalled();
  });

  it("快捷窗口已不存在（登记过期）时诚实返回 false", async () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);
    stubQuickTerminalSession({ sessionId: "quick-1", projectPath: "/repo" });
    focusQuickTerminalWindow.mockResolvedValue(false);

    await expect(focusNotificationSession("quick-1")).resolves.toBe(false);
  });

  it("布局内有会话时不走快捷终端回退", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(false);

    await focusNotificationSession("s-1");

    expect(focusQuickTerminalWindow).not.toHaveBeenCalled();
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true, focusContent: true });
  });
});

describe("adoptQuickTerminalSession (F1.4 在主窗口打开)", () => {
  const record: QuickTerminalRecordStub = {
    sessionId: "quick-1",
    projectPath: "/repo/app",
    title: "Quick Terminal",
  };

  it("成功路径：claim → markLive → 建 tab → 清租约 → 销毁快捷窗口 → 聚焦", async () => {
    stubQuickTerminalSession(record);

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("adopted");

    // 写租约先拿，否则主窗口无权 reattach 这条 PTY。
    expect(serviceAdoptSession).toHaveBeenCalledWith("quick-1");
    // markLive 必须发生在建 tab 之前，否则 TerminalView 读不到活会话会 relaunch 出重复 PTY。
    expect(markSessionLive).toHaveBeenCalledWith("quick-1");
    expect(markSessionLive.mock.invocationCallOrder[0]).toBeLessThan(
      adoptSession.mock.invocationCallOrder[0],
    );
    // projectPath/title 来自登记项（这条会话不进 savedSessions，别处查不到它的 cwd）。
    expect(adoptSession).toHaveBeenCalledWith("quick-1", {
      projectPath: "/repo/app",
      cliTool: "none",
      customTitle: "Quick Terminal",
    });
    expect(setSessionLeaseReadOnly).toHaveBeenCalledWith("quick-1", false);
    // 主窗口已落地才撤快捷窗口；销毁只关窗，不杀 PTY。
    expect(destroyQuickTerminal).toHaveBeenCalled();
    expect(focusTab).toHaveBeenCalledWith("tab-adopted", { switchAppView: true, focusContent: true });
    expect(releaseSession).not.toHaveBeenCalled();
  });

  it("登记已失效 / 会话不匹配时不接管（没有 projectPath 就不建 tab）", async () => {
    stubQuickTerminalSession({ ...record, sessionId: "quick-other" });

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("not-found");

    expect(serviceAdoptSession).not.toHaveBeenCalled();
    expect(adoptSession).not.toHaveBeenCalled();
    expect(destroyQuickTerminal).not.toHaveBeenCalled();
  });

  it("完全没有登记时也回 not-found", async () => {
    stubQuickTerminalSession(null);

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("not-found");
    expect(adoptSession).not.toHaveBeenCalled();
  });

  it("claim 被拒时不建 tab，也不销毁快捷窗口", async () => {
    stubQuickTerminalSession(record);
    serviceAdoptSession.mockResolvedValue(false);

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("claim-failed");

    expect(markSessionLive).not.toHaveBeenCalled();
    expect(adoptSession).not.toHaveBeenCalled();
    // 接管没成，用户还得继续在快捷窗口里干活。
    expect(destroyQuickTerminal).not.toHaveBeenCalled();
  });

  it("claim 报错（IPC 异常）同样当 claim-failed，不抛给用户", async () => {
    stubQuickTerminalSession(record);
    serviceAdoptSession.mockRejectedValue(new Error("daemon down"));

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("claim-failed");
    expect(adoptSession).not.toHaveBeenCalled();
  });

  it("建 tab 失败时释放写租约，且不销毁快捷窗口（否则用户两头落空）", async () => {
    stubQuickTerminalSession(record);
    adoptSession.mockReturnValue(null);

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("adopt-failed");

    expect(releaseSession).toHaveBeenCalledWith("quick-1");
    expect(destroyQuickTerminal).not.toHaveBeenCalled();
    expect(focusTab).not.toHaveBeenCalled();
  });

  it("释放租约失败也不抛：它 30 秒后自动过期，不值得阻断", async () => {
    stubQuickTerminalSession(record);
    adoptSession.mockReturnValue(null);
    releaseSession.mockRejectedValue(new Error("release failed"));

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("adopt-failed");
  });

  it("销毁快捷窗口失败不影响接管结果：tab 已可用", async () => {
    stubQuickTerminalSession(record);
    destroyQuickTerminal.mockRejectedValue(new Error("window gone"));

    await expect(adoptQuickTerminalSession("quick-1")).resolves.toBe("adopted");
    expect(focusTab).toHaveBeenCalledWith("tab-adopted", { switchAppView: true, focusContent: true });
  });
});

describe("handleAdoptQuickTerminal", () => {
  // t 是纯透传的键名拼接器，这里只关心调了哪个键，不关心真实文案。
  const t = ((key: string) => key) as never;

  it("成功：ok toast + 返回 true（调用方据此 dismiss 卡片）", async () => {
    stubQuickTerminalSession({ sessionId: "quick-1", projectPath: "/repo" });

    await expect(handleAdoptQuickTerminal("quick-1", t)).resolves.toBe(true);
    expect(toastOk).toHaveBeenCalled();
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("失败：err toast + 返回 false（卡片要留着让用户重试）", async () => {
    stubQuickTerminalSession(null);

    await expect(handleAdoptQuickTerminal("quick-1", t)).resolves.toBe(false);
    expect(toastErr).toHaveBeenCalled();
    expect(toastOk).not.toHaveBeenCalled();
  });

  it("无 sessionId 时直接 false，不弹 toast", async () => {
    await expect(handleAdoptQuickTerminal(undefined, t)).resolves.toBe(false);
    expect(toastErr).not.toHaveBeenCalled();
    expect(toastOk).not.toHaveBeenCalled();
    expect(serviceAdoptSession).not.toHaveBeenCalled();
  });
});

describe("popOutNotificationSession (通知卡片窗口「弹出终端」)", () => {
  beforeEach(() => {
    canPopOutTerminalTab.mockReturnValue(true);
    popOutTerminalTab.mockResolvedValue(undefined);
    focusPoppedOutTab.mockResolvedValue(true);
    isTabPoppedOut.mockReturnValue(false);
  });

  it("未弹出：走 popOutTerminalTab 后主动聚焦新窗口（后台建窗不聚焦会白屏）", async () => {
    stubLocation("tab-1");
    await expect(popOutNotificationSession("s-1")).resolves.toBe(true);
    // P2-4：显式传通知指向的会话，分屏 tab 里不会弹成当前激活的那一格
    expect(popOutTerminalTab).toHaveBeenCalledWith({ id: "tab-1" }, "pane-1", "s-1");
    expect(focusPoppedOutTab).toHaveBeenCalledWith("tab-1");
  });

  it("已弹出：只把那个窗口唤到前台，不重复弹出", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    await expect(popOutNotificationSession("s-1")).resolves.toBe(true);
    expect(popOutTerminalTab).not.toHaveBeenCalled();
    expect(focusPoppedOutTab).toHaveBeenCalledWith("tab-1");
  });

  it("已弹出但窗口丢了：回收两份状态并返回 false，交给调用方回退", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    focusPoppedOutTab.mockResolvedValue(false);
    isPopupWindowAbsent.mockResolvedValue(true);
    getPopupGeneration.mockReturnValue(null);
    await expect(popOutNotificationSession("s-1")).resolves.toBe(false);
    expect(storeMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
    expect(serviceMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
    expect(popOutTerminalTab).not.toHaveBeenCalled();
  });

  it("缺席查询期间被重新弹出：pop out 也不清新窗口归属", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    focusPoppedOutTab.mockResolvedValue(false);
    getPopupGeneration.mockReturnValueOnce(1).mockReturnValue(2);
    isPopupWindowAbsent.mockResolvedValue(true);

    await expect(popOutNotificationSession("s-1")).resolves.toBe(false);
    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
  });

  it("聚焦失败但窗口存在性不明：不回收，返回 false", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    focusPoppedOutTab.mockResolvedValue(false);
    await expect(popOutNotificationSession("s-1")).resolves.toBe(false);
    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
  });

  it("分屏 tab 弹出的是另一格：不聚焦那个窗口报成功，确认关窗收回后返回 false 交给回退", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    getPoppedOutSessionId.mockReturnValue("A");
    closePoppedOutTabWindow.mockResolvedValue(true);
    getPopupGeneration.mockReturnValue(4);

    await expect(popOutNotificationSession("s-1")).resolves.toBe(false);
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
    expect(popOutTerminalTab).not.toHaveBeenCalled();
    expect(storeMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
  });

  it("不能弹出（不是活终端）时返回 false", async () => {
    stubLocation("tab-1");
    canPopOutTerminalTab.mockReturnValue(false);
    await expect(popOutNotificationSession("s-1")).resolves.toBe(false);
    expect(popOutTerminalTab).not.toHaveBeenCalled();
  });

  it("会话住在快捷终端：唤出快捷窗口", async () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);
    stubQuickTerminalSession({ sessionId: "q-1", projectPath: "/p" });
    await expect(popOutNotificationSession("q-1")).resolves.toBe(true);
    expect(focusQuickTerminalWindow).toHaveBeenCalled();
  });

  it("哪儿都找不到：返回 false", async () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);
    await expect(popOutNotificationSession("ghost")).resolves.toBe(false);
  });
});

describe("goToNotificationLayout (通知卡「去布局」)", () => {
  beforeEach(() => {
    isTabPoppedOut.mockReturnValue(false);
    closePoppedOutTabWindow.mockResolvedValue(true);
    getPopupGeneration.mockReturnValue(7);
    focusPoppedOutTab.mockResolvedValue(true);
  });

  it("未弹出：切到会话所在布局并选中 + 聚焦该 tab，不碰弹出窗口", async () => {
    stubLocation("tab-1");
    await expect(goToNotificationLayout("s-1")).resolves.toBe(true);
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true, focusContent: true });
    expect(closePoppedOutTabWindow).not.toHaveBeenCalled();
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
  });

  it("已弹出：先关弹出窗口，再回收两份状态，最后在布局里聚焦（不唤起弹出窗口）", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    const order: string[] = [];
    closePoppedOutTabWindow.mockImplementation(async () => { order.push("close"); return true; });
    storeMarkTabReclaimed.mockImplementation(() => { order.push("store-reclaim"); });
    serviceMarkTabReclaimed.mockImplementation(() => { order.push("service-reclaim"); });
    focusTab.mockImplementation(() => { order.push("focus"); return true; });

    await expect(goToNotificationLayout("s-1")).resolves.toBe(true);

    expect(closePoppedOutTabWindow).toHaveBeenCalledWith("tab-1");
    expect(storeMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
    // 带弹出代号回收：只清这一代窗口的归属
    expect(serviceMarkTabReclaimed).toHaveBeenCalledWith("tab-1", 7);
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true, focusContent: true });
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
    expect(order).toEqual(["close", "store-reclaim", "service-reclaim", "focus"]);
  });

  it("P1-1 关窗未确认（报错 / 超时）：不回收、不在主窗口重挂，改为唤起弹出窗口", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    closePoppedOutTabWindow.mockResolvedValue(false);

    await expect(goToNotificationLayout("s-1")).resolves.toBe(true);

    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
    expect(focusTab).not.toHaveBeenCalled();
    expect(focusPoppedOutTab).toHaveBeenCalledWith("tab-1");
  });

  it("关窗未确认且弹出窗口装的是同 tab 另一格：如实失败，不唤起那个窗口", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    getPoppedOutSessionId.mockReturnValue("A");
    closePoppedOutTabWindow.mockResolvedValue(false);

    await expect(goToNotificationLayout("s-1")).resolves.toBe(false);
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
    expect(focusTab).not.toHaveBeenCalled();
  });

  it("P2-3 同一 tab 并发两次去布局：只关一次窗、只回收一次", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    let release: (value: boolean) => void = () => {};
    closePoppedOutTabWindow.mockImplementation(() => new Promise<boolean>((resolve) => { release = resolve; }));

    const first = goToNotificationLayout("s-1");
    const second = goToNotificationLayout("s-1");
    await Promise.resolve();
    release(true);
    await expect(Promise.all([first, second])).resolves.toEqual([true, true]);

    expect(closePoppedOutTabWindow).toHaveBeenCalledTimes(1);
    expect(storeMarkTabReclaimed).toHaveBeenCalledTimes(1);
    expect(serviceMarkTabReclaimed).toHaveBeenCalledTimes(1);
  });

  it("P2-3 关窗期间同一 tab 被重新弹出（代号变了）：不清新窗口的归属", async () => {
    stubLocation("tab-1");
    isTabPoppedOut.mockReturnValue(true);
    getPopupGeneration.mockReturnValueOnce(7).mockReturnValue(8);

    await goToNotificationLayout("s-1");

    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
    expect(focusPoppedOutTab).toHaveBeenCalledWith("tab-1");
  });

  it("P2-4 分屏 tab：定位到承载该会话的 leaf，而不是当前激活的 leaf", async () => {
    findTabBySessionAcrossLayouts.mockReturnValue({
      tab: {
        id: "tab-1",
        contentType: "terminal",
        activeTerminalPaneId: "leaf-a",
        terminalRootPane: {
          type: "split", id: "split", direction: "horizontal", sizes: [50, 50],
          children: [
            { type: "leaf", id: "leaf-a", sessionId: "A" },
            { type: "leaf", id: "leaf-b", sessionId: "B" },
          ],
        },
      },
      panel: { id: "pane-1" },
      tree: {},
      layoutName: "Layout A",
      layoutId: "layout-a",
    });

    await goToNotificationLayout("B");

    expect(focusTab).toHaveBeenCalledWith("tab-1", {
      switchAppView: true,
      focusContent: true,
      terminalLeafId: "leaf-b",
    });
  });

  it("快捷终端会话没有布局：返回 false，不唤快捷窗口也不接管", async () => {
    findTabBySessionAcrossLayouts.mockReturnValue(null);
    stubQuickTerminalSession({ sessionId: "q-1", projectPath: "/p" });
    await expect(goToNotificationLayout("q-1")).resolves.toBe(false);
    expect(focusQuickTerminalWindow).not.toHaveBeenCalled();
    expect(serviceAdoptSession).not.toHaveBeenCalled();
    expect(focusTab).not.toHaveBeenCalled();
  });
});

describe("popOutOrFocusNotificationSession (主窗口通知卡「弹出终端」)", () => {
  const t = ((key: string) => key) as never;
  beforeEach(() => {
    canPopOutTerminalTab.mockReturnValue(true);
    popOutTerminalTab.mockResolvedValue(undefined);
    focusPoppedOutTab.mockResolvedValue(true);
    isTabPoppedOut.mockReturnValue(false);
  });

  it("弹出成功：行为与 popOutNotificationSession 相同，不再聚焦主窗口内 tab", async () => {
    stubLocation("tab-1");
    await expect(popOutOrFocusNotificationSession("s-1", t)).resolves.toBe(true);
    expect(popOutTerminalTab).toHaveBeenCalledWith({ id: "tab-1" }, "pane-1", "s-1");
    expect(focusTab).not.toHaveBeenCalled();
    expect(closePoppedOutTabWindow).not.toHaveBeenCalled();
  });

  it("弹不出：退回聚焦会话", async () => {
    stubLocation("tab-1");
    canPopOutTerminalTab.mockReturnValue(false);
    await expect(popOutOrFocusNotificationSession("s-1", t)).resolves.toBe(true);
    expect(focusTab).toHaveBeenCalledWith("tab-1", { switchAppView: true, focusContent: true });
  });

  it("弹出抛错：提示后同样退回聚焦会话", async () => {
    stubLocation("tab-1");
    popOutTerminalTab.mockRejectedValue(new Error("boom"));
    await expect(popOutOrFocusNotificationSession("s-1", t)).resolves.toBe(true);
    expect(toastErr).toHaveBeenCalledWith("notifyPopup.popOutFailed");
    expect(focusTab).toHaveBeenCalled();
  });
});

describe("reclaimPoppedOutTabFromPlaceholder (占位符「收回」)", () => {
  beforeEach(() => {
    getPopupGeneration.mockReturnValue(5);
    focusPoppedOutTab.mockResolvedValue(true);
  });

  it("关窗确认后才回收（store + 带代号的 service）", async () => {
    closePoppedOutTabWindow.mockResolvedValue(true);
    await expect(reclaimPoppedOutTabFromPlaceholder("tab-1")).resolves.toBe(true);
    expect(closePoppedOutTabWindow).toHaveBeenCalledWith("tab-1");
    expect(storeMarkTabReclaimed).toHaveBeenCalledWith("tab-1");
    expect(serviceMarkTabReclaimed).toHaveBeenCalledWith("tab-1", 5);
    expect(focusPoppedOutTab).not.toHaveBeenCalled();
  });

  it("关窗未确认：不回收（主窗口不重挂），把弹出窗口唤到前台", async () => {
    closePoppedOutTabWindow.mockResolvedValue(false);
    await expect(reclaimPoppedOutTabFromPlaceholder("tab-1")).resolves.toBe(false);
    expect(storeMarkTabReclaimed).not.toHaveBeenCalled();
    expect(serviceMarkTabReclaimed).not.toHaveBeenCalled();
    expect(focusPoppedOutTab).toHaveBeenCalledWith("tab-1");
  });
});
