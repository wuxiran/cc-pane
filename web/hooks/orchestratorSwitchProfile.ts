/**
 * 手机「切换运行配置」的前端入口：后端发 `orchestrator-switch-launch-profile`（会话 id + 配置 id），
 * 这里找到会话所在的标签，用新配置原位重开并续接，再经 `respond_orchestrator_query` 回包。
 * 用户已在手机上确认过，这里不再弹框。失败时旧会话保持原样。
 */
import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import "@/i18n/tabContextMenuResources";
import i18n from "@/i18n";
import { profileMatchesCli } from "@/lib/launchProfileDisplay";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { runBackgroundLayoutRestore } from "./backgroundLayoutRestore";
import { relaunchWithProfile } from "./relaunchClaudeTerminals";

export const SWITCH_PROFILE_EVENT = "orchestrator-switch-launch-profile";

export interface SwitchProfileEvent {
  requestId: string;
  sessionId: string;
  launchProfileId: string;
}

export type SwitchProfileReply =
  | { ok: true; tabId: string; resumeId: string }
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

export async function switchSessionProfile(
  sessionId: string,
  launchProfileId: string,
): Promise<SwitchProfileReply> {
  // 每次重新读：配置可能刚在别处改过。
  await useLaunchProfilesStore.getState().load();
  const profile = useLaunchProfilesStore.getState().profiles.find((item) => item.id === launchProfileId);
  if (!profile || !profileMatchesCli(profile, "claude")) {
    return refuse("PROFILE_NOT_FOUND");
  }
  const target = usePanesStore.getState().collectClaudeRelaunchTargets()
    .find((item) => item.sessionId === sessionId);
  if (!target) return refuse("SESSION_NOT_FOUND");
  if (!target.resumeId) return refuse("NO_CONVERSATION");
  if (!(await relaunchWithProfile(target, launchProfileId))) {
    return refuse("SWITCH_FAILED");
  }
  // 没渲染的布局不会自己重开，在后台只拉起这一格。
  if (!isTerminalMounted(target.terminalPaneId)) {
    void runBackgroundLayoutRestore(target.terminalPaneId)
      .catch((error: unknown) => console.error("[Orchestrator] background relaunch failed:", error));
  }
  return { ok: true, tabId: target.tabId, resumeId: target.resumeId };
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
