import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { isTauriRuntime, listenIfTauri } from "./runtime";
import type { DiffResult } from "./localHistoryService";
import type {
  AcpChatEvent,
  AcpChatHistoryEntry,
  AcpChatSnapshot,
  AcpContentBlock,
  AcpEngineInfo,
  AcpElicitationResponse,
  AgentChatItem,
  AcpRegistryListing,
} from "@/types/agentChat";

export const ACP_CHAT_EVENT = "acp-chat-event";

export class AgentChatUnavailableError extends Error {
  readonly code = "UNAVAILABLE";

  constructor() {
    super("Agent chat is only available in the desktop app");
  }
}

function requireDesktop(): void {
  if (!isTauriRuntime()) throw new AgentChatUnavailableError();
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  requireDesktop();
  return args === undefined ? invoke<T>(command) : invoke<T>(command, args);
}

export function listAcpEngines(): Promise<AcpEngineInfo[]> {
  return call("list_acp_engines");
}

/** ACP 官方注册表：浏览（失败时退回本地缓存）、安装为自定义引擎、卸载。 */
export function listAcpRegistryAgents(): Promise<AcpRegistryListing> {
  return call("list_acp_registry_agents");
}

/** 返回装好后的引擎 id（`acp-registry-<agentId>`）。 */
export function installAcpRegistryAgent(agentId: string): Promise<string> {
  return call("install_acp_registry_agent", { agentId });
}

export function uninstallAcpRegistryAgent(agentId: string): Promise<void> {
  return call("uninstall_acp_registry_agent", { agentId });
}

/** 远程启动目标：经系统 ssh 在已保存的 SSH 机器上跑引擎；os 缺省按 POSIX 处理。 */
export interface AcpRemoteLaunch {
  machineId: string;
  os?: string | null;
}

/** 启动的附加选项。launchProfileId：运行配置 id；"" = 明确用系统默认；undefined = 新会话用
 * 系统默认、续接沿用该会话启动时的配置（后端读历史 meta）。 */
export interface AcpStartOptions {
  launchProfileId?: string;
}

/**
 * autoApproveKinds：自动放行的 ACP ToolKind 集合（`*` = 全部），缺省每次都问。
 * remote 存在时 cwd 是远端目录（`~`、`~/x`、绝对路径或 `C:\work`）。
 */
export function startAcpChat(
  chatId: string,
  engineId: string,
  cwd: string,
  resumeAcpSessionId?: string,
  autoApproveKinds?: string[],
  remote?: AcpRemoteLaunch,
  options?: AcpStartOptions,
): Promise<AcpChatSnapshot> {
  return call("start_acp_chat", {
    chatId,
    engineId,
    cwd,
    resumeAcpSessionId,
    autoApproveKinds,
    ...(remote ? { machineId: remote.machineId, remoteOs: remote.os ?? undefined } : {}),
    ...(options?.launchProfileId !== undefined ? { launchProfileId: options.launchProfileId } : {}),
  });
}

/** 会话中改自动放行策略，对后续权限请求立即生效。 */
export function setAcpChatAutoApprove(chatId: string, kinds: string[]): Promise<void> {
  return call("set_acp_chat_auto_approve", { chatId, kinds });
}

/** blocks 为 ACP ContentBlock 数组（text / image / resource_link）。 */
export function promptAcpChat(chatId: string, blocks: unknown[]): Promise<void> {
  return call("prompt_acp_chat", { chatId, blocks });
}

export function listAcpChatHistory(): Promise<AcpChatHistoryEntry[]> {
  return call("list_acp_chat_history");
}

export function renameAcpChatHistory(acpSessionId: string, title: string): Promise<void> {
  return call("rename_acp_chat_history", { acpSessionId, title });
}

/** 只删 CC-Panes 侧的历史记录；agent 侧对话数据不动，凭 id 仍可续接。 */
export function deleteAcpChatHistory(acpSessionId: string): Promise<void> {
  return call("delete_acp_chat_history", { acpSessionId });
}

/** 换引擎交接时随转写一并落盘：inherited 替换继承段，engines 写入历史 meta。 */
export interface AcpTranscriptHandoff {
  inherited: AgentChatItem[];
  engines: string[];
}

/** 保存会话的渲染层转写（整段替换；后端钳制大小并随历史删除一起回收）。 */
export function saveAcpChatTranscript(
  acpSessionId: string,
  items: AgentChatItem[],
  handoff?: AcpTranscriptHandoff,
): Promise<void> {
  return call("save_acp_chat_transcript", {
    acpSessionId,
    items,
    ...(handoff ? { inherited: handoff.inherited, engines: handoff.engines } : {}),
  });
}

/** 行级文本 diff（复用 Local History diff 引擎）。 */
export function computeTextDiff(oldText: string, newText: string): Promise<DiffResult> {
  return call("compute_text_diff", { oldText, newText });
}

export interface AcpImageAttachmentContent {
  path: string;
  dataBase64: string;
  mimeType: string;
  size: number;
}

/** 读本地图片为 base64（附件按钮用；扩展名白名单 + 10MB 上限在后端）。 */
export function readAcpImageAttachment(path: string): Promise<AcpImageAttachmentContent> {
  return call("read_acp_image_attachment", { path });
}

/** 插话结果：accepted 已进当前回合；deferred 留到下一轮；unsupported 引擎没有这个能力。后两者都没有送达。 */
export type AcpSteerOutcome = "accepted" | "deferred" | "unsupported";

export function steerAcpChat(chatId: string, blocks: unknown[]): Promise<AcpSteerOutcome> {
  return call("steer_acp_chat", { chatId, blocks });
}

export type AcpGoalAction = { action: "set"; objective: string } | { action: "clear" | "pause" | "resume" };
/** applied 已生效但没开新回合；started 已开始一轮；unsupported 引擎不支持，什么都没发。 */
export type AcpGoalOutcome = "applied" | "started" | "unsupported";

export function goalAcpChat(chatId: string, goal: AcpGoalAction): Promise<AcpGoalOutcome> {
  return call("goal_acp_chat", { chatId, goal });
}

/** 退回到某条用户消息之前。blocks 里的图片可以不带数据；hasPrevious 时最前面多带一条它的前一条。 */
export interface AcpRewindRequest {
  messages: AcpContentBlock[][];
  hasPrevious: boolean;
  /** false = 只检查能不能退。 */
  apply: boolean;
}
/** ready 能准确退回（仅检查）；rewound 已退回；unsupported 引擎做不到或对不上回合，会话没有改动。 */
export type AcpRewindOutcome = "ready" | "rewound" | "unsupported";

export function rewindAcpChat(chatId: string, request: AcpRewindRequest): Promise<AcpRewindOutcome> {
  return call("rewind_acp_chat", { chatId, request });
}

export function cancelAcpChat(chatId: string): Promise<void> {
  return call("cancel_acp_chat", { chatId });
}

export function setAcpChatMode(chatId: string, modeId: string): Promise<void> {
  return call("set_acp_chat_mode", { chatId, modeId });
}

export function setAcpChatModel(chatId: string, modelId: string): Promise<void> {
  return call("set_acp_chat_model", { chatId, modelId });
}

/** `session/set_config_option`：configId 必须来自 agent 广告的 `configOptions`。 */
export function setAcpChatConfigOption(chatId: string, configId: string, value: unknown): Promise<void> {
  return call("set_acp_chat_config_option", { chatId, configId, value });
}

export function respondAcpPermission(
  chatId: string,
  requestKey: string,
  optionId: string | null,
): Promise<void> {
  return call("respond_acp_permission", {
    chatId,
    requestKey,
    optionId: optionId ?? undefined,
  });
}

export function respondAcpElicitation(chatId: string, requestKey: string, response: AcpElicitationResponse): Promise<void> {
  return call("respond_acp_elicitation", { chatId, requestKey, response });
}

export function getAcpChat(chatId: string): Promise<AcpChatSnapshot | null> {
  return call("get_acp_chat", { chatId });
}

export function stopAcpChat(chatId: string): Promise<void> {
  return call("stop_acp_chat", { chatId });
}

export type AgentChatEventHandler = (event: AcpChatEvent) => void | Promise<void>;

export async function listenAgentChatEvents(
  handler: AgentChatEventHandler,
): Promise<UnlistenFn> {
  requireDesktop();
  return listenIfTauri<AcpChatEvent>(ACP_CHAT_EVENT, (event) => handler(event.payload));
}

/** ACP chat transport（结构化 agent 对话标签）。终端启动不走这里。 */
export const agentChatService = {
  listEngines: listAcpEngines,
  listRegistry: listAcpRegistryAgents,
  installRegistryAgent: installAcpRegistryAgent,
  uninstallRegistryAgent: uninstallAcpRegistryAgent,
  start: startAcpChat,
  /** allowGenerating：源会话还在生成也分叉（侧边对话）；引擎不支持时报 ACP_FORK_BUSY。 */
  fork: (sourceChatId: string, chatId: string, cwd: string, allowGenerating = false): Promise<AcpChatSnapshot> =>
    call("fork_acp_chat", { sourceChatId, chatId, cwd, allowGenerating }),
  prompt: promptAcpChat,
  steer: steerAcpChat,
  goal: goalAcpChat,
  rewind: rewindAcpChat,
  cancel: cancelAcpChat,
  setMode: setAcpChatMode,
  setModel: setAcpChatModel,
  setConfigOption: setAcpChatConfigOption,
  setAutoApprove: setAcpChatAutoApprove,
  respondPermission: respondAcpPermission,
  respondElicitation: respondAcpElicitation,
  get: getAcpChat,
  stop: stopAcpChat,
  listHistory: listAcpChatHistory,
  renameHistory: renameAcpChatHistory,
  deleteHistory: deleteAcpChatHistory,
  saveTranscript: saveAcpChatTranscript,
  computeTextDiff,
  readImageAttachment: readAcpImageAttachment,
  listen: listenAgentChatEvents,
};
