/**
 * 手机「切换运行配置」/「重启会话」的前端入口：后端发 `orchestrator-switch-launch-profile`
 * （会话 id + 配置 id；配置 id 为空 = 用当前配置重启），
 * 这里找到会话所在的标签，用新配置原位重开并续接，再经 `respond_orchestrator_query` 回包。
 * 用户已在手机上确认过，这里不再弹框。失败时旧会话保持原样。
 */
import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import "@/i18n/tabContextMenuResources";
import i18n from "@/i18n";
import { findTerminalPane } from "@/lib/paneTree";
import { profileMatchesCli } from "@/lib/launchProfileDisplay";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { runBackgroundLayoutRestore } from "./backgroundLayoutRestore";
import { relaunchWithProfile, restartClaudeSessionTarget } from "./relaunchClaudeTerminals";

export const SWITCH_PROFILE_EVENT = "orchestrator-switch-launch-profile";

export interface SwitchProfileEvent {
  requestId: string;
  sessionId: string;
  launchProfileId: string;
}

/**
 * `sessionId`：新 PTY 的会话 id，手机据此直接盯新会话（起没起来、是不是一启动就退了）。
 * 等不到（窗口慢 / 后台布局还没拉起）就不带，手机退回按 resumeId 找。
 */
export type SwitchProfileReply =
  | { ok: true; tabId: string; resumeId: string; sessionId?: string }
  | { ok: false; code: string; message: string };

const REASONS = {
  PROFILE_NOT_FOUND: "switchLaunchProfileUnavailable",
  SESSION_NOT_FOUND: "switchLaunchProfileNoTab",
  NO_CONVERSATION: "switchLaunchProfileNoSession",
  SWITCH_FAILED: "switchLaunchProfileFailed",
} as const;

const refuse = (code: keyof typeof REASONS): SwitchProfileReply =>
  ({ ok: false, code, message: i18n.t(REASONS[code], { ns: "panes" }) });

/** 这一格的终端已渲染在页面上（含隐藏的标签 / 布局）：它会自己按新配置重开。 */
function isTerminalMounted(leafId: string): boolean {
  return document.querySelector(`[data-flow-leaf-id="${CSS.escape(leafId)}"]`) !== null;
}

/** 回包前最多等新会话这么久：要落在后端 12s 的回包超时和手机 15s 的请求超时之内。 */
export const NEW_SESSION_WAIT_MS = 8000;

/**
 * 等这一格重开出新的 PTY 会话 id。
 * 续接型的新会话要等 CLI 钩子上报后才会把 resumeId 写进启动记录；启动器一上来就退出
 * （如账号不可用）时永远不会写，手机按 resumeId 就找不到——所以把新 id 直接带回去。
 */
export function waitForRelaunchedSession(
  tabId: string,
  terminalPaneId: string,
  previousSessionId: string,
  timeoutMs: number,
): Promise<string | undefined> {
  const read = (): string | undefined => {
    const tab = usePanesStore.getState().findTabAcrossLayouts(tabId)?.tab;
    const root = tab?.terminalRootPane;
    const leaf = root ? findTerminalPane(root, terminalPaneId) : null;
    if (leaf?.type !== "leaf" || !leaf.sessionId || leaf.sessionId === previousSessionId) return undefined;
    return leaf.sessionId;
  };
  const now = read();
  if (now || timeoutMs <= 0) return Promise.resolve(now);
  return new Promise((resolve) => {
    let unsubscribe: () => void = () => {};
    const timer = setTimeout(() => {
      unsubscribe();
      resolve(read());
    }, timeoutMs);
    unsubscribe = usePanesStore.subscribe(() => {
      const next = read();
      if (!next) return;
      clearTimeout(timer);
      unsubscribe();
      resolve(next);
    });
  });
}

export async function switchSessionProfile(
  sessionId: string,
  launchProfileId: string,
  waitMs: number = NEW_SESSION_WAIT_MS,
): Promise<SwitchProfileReply> {
  // 空配置 id = 「重启会话」：沿用当前配置原位重开（手机上会话出错后的一键恢复）。
  const restart = launchProfileId.trim() === "";
  if (!restart) {
    // 每次重新读：配置可能刚在别处改过。
    await useLaunchProfilesStore.getState().load();
    const profile = useLaunchProfilesStore.getState().profiles.find((item) => item.id === launchProfileId);
    if (!profile || !profileMatchesCli(profile, "claude")) {
      return refuse("PROFILE_NOT_FOUND");
    }
  }
  const target = usePanesStore.getState().collectClaudeRelaunchTargets()
    .find((item) => item.sessionId === sessionId);
  if (!target) return refuse("SESSION_NOT_FOUND");
  if (!target.resumeId) return refuse("NO_CONVERSATION");
  const relaunched = restart
    ? await restartClaudeSessionTarget(target)
    : await relaunchWithProfile(target, launchProfileId);
  if (!relaunched) {
    return refuse("SWITCH_FAILED");
  }
  // 没渲染的布局不会自己重开，在后台只拉起这一格。
  if (!isTerminalMounted(target.terminalPaneId)) {
    void runBackgroundLayoutRestore(target.terminalPaneId)
      .catch((error: unknown) => console.error("[Orchestrator] background relaunch failed:", error));
  }
  const next = await waitForRelaunchedSession(target.tabId, target.terminalPaneId, sessionId, waitMs);
  return next
    ? { ok: true, tabId: target.tabId, resumeId: target.resumeId, sessionId: next }
    : { ok: true, tabId: target.tabId, resumeId: target.resumeId };
}

export async function answerSwitchProfile(payload: SwitchProfileEvent): Promise<void> {
  let reply: SwitchProfileReply;
  try {
    reply = await switchSessionProfile(payload.sessionId, payload.launchProfileId);
  } catch (error: unknown) {
    console.error("[Orchestrator] switch-profile failed:", error);
    reply = refuse("SWITCH_FAILED");
  }
  await invoke("respond_orchestrator_query", {
    requestId: payload.requestId,
    data: JSON.stringify(reply),
  }).catch((error: unknown) => console.error("[Orchestrator] respond switch-profile failed:", error));
}

export function listenSwitchProfile(webview: {
  listen: <T>(event: string, handler: (event: { payload: T }) => void) => Promise<UnlistenFn>;
}): Promise<UnlistenFn> {
  return webview.listen<SwitchProfileEvent>(SWITCH_PROFILE_EVENT, (event) => void answerSwitchProfile(event.payload));
}
