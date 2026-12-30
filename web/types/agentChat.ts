// ACP（Agent Client Protocol）chat 类型。
//
// 线格式是 ACP v1 的子集镜像：Rust 侧（acp_chat_service.rs）把 `session/update`
// 的 params 原样透传过来，这里只给渲染层需要的字段建型。**未知变体不丢弃**——
// ACP 正处 v1→v2 过渡期，未知 sessionUpdate 要以降级形态可见，不能静默消失。

/** 会话进程相位（Rust AcpChatPhase 的镜像）。 */
export type AcpChatPhase = "starting" | "ready" | "generating" | "exited" | "failed";

/** ACP SessionMode（id 必有，name/description 尽力）。 */
export interface AcpSessionMode {
  id: string;
  name?: string;
  description?: string;
}

export interface AcpSessionModeState {
  currentModeId?: string;
  availableModes?: AcpSessionMode[];
}

export interface AcpSessionModel {
  modelId: string;
  name?: string;
  description?: string;
}

export interface AcpSessionModelState {
  currentModelId?: string;
  availableModels?: AcpSessionModel[];
}

/** ACP Session Config Option 的类别（协议枚举；未知类别按普通选择器渲染）。 */
export type AcpConfigOptionCategory = "mode" | "model" | "model_config" | "thought_level" | string;

export interface AcpConfigOptionChoice {
  value: string;
  name?: string;
  description?: string;
}

/** ACP `configOptions[]` 条目（当前只有 `select` 类型；其他类型原样保留不渲染）。 */
export interface AcpConfigOption {
  configId: string;
  /** claude-agent-acp 实测用 `id` 而非规范的 `configId`；读取一律经 {@link normalizeAcpConfigOptions}。 */
  id?: string;
  name?: string;
  description?: string;
  category?: AcpConfigOptionCategory;
  type?: "select" | string;
  currentValue?: unknown;
  options?: AcpConfigOptionChoice[];
}

/** 只带 `id` 的配置项补上 `configId`（`configId` 优先）；不改入参。 */
export function normalizeAcpConfigOptions(options: AcpConfigOption[] | undefined): AcpConfigOption[] | undefined {
  if (!Array.isArray(options)) return options;
  let changed = false;
  const next = options.map((option) => {
    if (!option || typeof option !== "object") return option;
    if (typeof option.configId === "string" && option.configId) return option;
    if (typeof option.id !== "string" || !option.id) return option;
    changed = true;
    return { ...option, configId: option.id };
  });
  return changed ? next : options;
}

/** 快照里的 configOptions 统一成带 `configId` 的形状。 */
export function normalizeAcpSnapshot<T extends { configOptions?: AcpConfigOption[] }>(snapshot: T): T {
  const configOptions = normalizeAcpConfigOptions(snapshot.configOptions);
  return configOptions === snapshot.configOptions ? snapshot : { ...snapshot, configOptions };
}

/** 当前目标（`/goal`）。ACP 引擎只有 active / ended，其余状态来自 Codex。 */
export interface AcpChatGoal {
  objective: string;
  status: "active" | "paused" | "blocked" | "usageLimited" | "budgetLimited" | "complete" | "ended";
  tokensUsed?: number;
  tokenBudget?: number;
  timeUsedSeconds?: number;
  iterations?: number;
  lastReason?: string;
}

/** Rust AcpChatSnapshot 的镜像。 */
export interface AcpChatSnapshot {
  chatId: string;
  engineId: string;
  phase: AcpChatPhase;
  acpSessionId?: string;
  /** Native Codex thread identity, populated only by a verified App Server response. */
  codexThreadId?: string;
  agentCapabilities?: unknown;
  /** initialize 协商出的 ACP 协议版本（当前恒 1；v2 适配时的分叉依据）。 */
  protocolVersion?: number;
  /** 会话模式（审批行为/plan 等），引擎不广告时缺失。 */
  modes?: AcpSessionModeState;
  /** 模型选择，引擎不广告时缺失。 */
  models?: AcpSessionModelState;
  /** 会话配置项（模式 / 模型 / 思维深度 …）的真源；新版适配器把 mode/model 也放这里。 */
  configOptions?: AcpConfigOption[];
  /** 自动放行的 ACP ToolKind 集合（`*` = 全部）；空/缺失 = 每次都问。 */
  autoApproveKinds?: string[];
  exitCode?: number;
  error?: string;
  /** 会话启动时应用的运行配置 id；缺失 = 系统默认。重启 / 续接沿用。 */
  launchProfileId?: string;
  /** 「Codex」自动改走 ACP 兼容模式的原因（unsupported / startFailed / remote）；缺失 = 未降级。 */
  transportFallback?: string;
  goal?: AcpChatGoal;
  /** 引擎支持的目标动作；缺失 = 不支持。 */
  goalActions?: string[];
}

/** 客户端 `terminal/*` 能力开的终端输出快照（后端 `terminal_output` 事件）。 */
export interface AcpTerminalOutput {
  terminalId: string;
  output: string;
  truncated: boolean;
  exitStatus?: { exitCode?: number; signal?: string };
}

/** `usage_update` 的上下文用量（ACP session-usage RFD）。size 必有且非零。 */
export interface AcpUsage {
  used: number;
  size: number;
  cost?: { amount: number; currency: string } | null;
}

/** 引擎注册表条目（Rust AcpEngineInfo 的镜像）。 */
export interface AcpEngineInfo {
  id: string;
  label: string;
  available: boolean;
  requirement: string;
  /** 可接收哪个 CLI 的运行配置（codex / claude）；缺失 = 此引擎不支持运行配置。 */
  launchProfileCli?: string;
}

/** ACP 官方注册表条目（Rust AcpRegistryAgentInfo 的镜像）。 */
export interface AcpRegistryAgentInfo {
  id: string;
  name: string;
  version: string;
  description: string;
  repository: string | null;
  website: string | null;
  license: string | null;
  iconUrl: string | null;
  /** 当前平台可用的分发方式；null = 本机装不了 */
  distribution: "npx" | "uvx" | "binary" | null;
  /** 已被内置引擎覆盖时的内置 id */
  builtInEngineId: string | null;
  /** 已从注册表安装的版本 */
  installedVersion: string | null;
  featured: boolean;
}

export interface AcpRegistryListing {
  agents: AcpRegistryAgentInfo[];
  /** 拉取失败、退回本地缓存 */
  fromCache: boolean;
}

/** 后端事件信封（`acp-chat-event`）。payload 形状由 kind 决定。 */
export interface AcpChatEvent {
  chatId: string;
  kind: string;
  payload: unknown;
}

/** ACP ContentBlock 子集：MVP 只渲染 text，其余变体降级为占位文本。 */
export interface AcpContentBlock {
  type: string;
  text?: string;
  [key: string]: unknown;
}

export type AcpToolCallStatus = "pending" | "in_progress" | "completed" | "failed";

/** ACP ToolCallContent：content（嵌 ContentBlock）与 diff 两种已建型。 */
export interface AcpToolCallContent {
  type: string;
  content?: AcpContentBlock;
  path?: string;
  oldText?: string | null;
  newText?: string;
  [key: string]: unknown;
}

/** tool_call / tool_call_update 的合并视图（按 toolCallId 就地更新）。 */
export interface AcpToolCall {
  toolCallId: string;
  title?: string;
  kind?: string;
  status?: AcpToolCallStatus;
  content?: AcpToolCallContent[];
  locations?: { path: string; line?: number }[];
  rawInput?: unknown;
  rawOutput?: unknown;
}

export interface AcpPlanEntry {
  content: string;
  priority?: string;
  status?: string;
}

/** `session/update` 通知的 params（sessionUpdate 为判别键）。
 *
 * `content` 按变体携带两种形态：`agent_*_chunk` 是单个 ContentBlock，
 * `tool_call` / `tool_call_update` 是 ToolCallContent 数组——所以这里是
 * union 而不是交叉（交叉会得到一个不可能满足的类型），消费点用
 * `Array.isArray` 收窄。 */
export interface AcpSessionUpdate {
  sessionId?: string;
  update?: {
    sessionUpdate: string;
    content?: AcpContentBlock | AcpToolCallContent[];
    entries?: AcpPlanEntry[];
    [key: string]: unknown;
  } & Partial<Omit<AcpToolCall, "content">>;
}

export interface AcpPermissionOption {
  optionId: string;
  name: string;
  kind: "allow_once" | "allow_always" | "reject_once" | "reject_always" | string;
}

/** `permission_request` 事件的 payload。 */
export interface AcpPermissionRequest {
  requestKey: string;
  params: {
    sessionId?: string;
    toolCall?: Partial<AcpToolCall>;
    options?: AcpPermissionOption[];
    [key: string]: unknown;
  };
}

/** A real ACP `elicitation/create` form, kept separate from tool approval. */
export interface AcpElicitationRequest {
  requestKey: string;
  params: {
    mode: string;
    message: string;
    requestedSchema?: unknown;
    sessionId?: string;
    toolCallId?: string;
    [key: string]: unknown;
  };
}

export type AcpElicitationValue = string | number | boolean | string[];
export type AcpElicitationDraft = Record<string, string | boolean | string[]>;
export type AcpElicitationResponse =
  | { action: "accept"; content: Record<string, AcpElicitationValue> }
  | { action: "decline" | "cancel" };

/** agent 广告的斜杠命令（available_commands_update）。 */
export interface AcpAvailableCommand {
  name: string;
  description?: string;
  input?: unknown;
}

/** 会话历史元数据（Rust list_chat_history 的条目镜像）。 */
export interface AcpChatHistoryEntry {
  acpSessionId: string;
  engineId: string;
  cwd: string;
  title: string;
  createdAt: number;
  updatedAt: number;
  /** 本对话用过的引擎序列（按切换顺序，相邻去重；旧 meta 缺失时按 [engineId] 处理）。 */
  engines?: string[];
  /** 会话启动时应用的运行配置（续接时后端自动沿用）。 */
  launchProfileId?: string;
}

/** 发送附件。image：data 为 base64（不带 dataURL 前缀）；file：只带
 * path，发送时转 resource_link（不内嵌内容）。kind 缺省 = image。 */
export interface AgentChatAttachment {
  name: string;
  mimeType: string;
  data: string;
  kind?: "image" | "file";
  path?: string;
  /** An explicit directory reference; contents are not read or expanded on attach. */
  isDirectory?: boolean;
}

/** 渲染层消息条目。tool_call 按 toolCallId 就地合并；plan 整表替换。
 * `at` 是条目首次入列的本地时间戳（ms），回合头部据此显示时间。
 * `parentToolCallId`：由子 agent 产出的条目指向派出它的 Task/Agent 工具调用
 * （claude-agent-acp 经 `_meta.claudeCode.parentToolUseId` 标注），渲染时嵌套其下。 */
export type AgentChatItem =
  | {
      type: "user";
      id: string;
      at: number;
      text: string;
      attachmentLabels?: string[];
      /** 发送时的完整附件（气泡回显缩略图用）；labels 是它的名字投影。 */
      attachments?: AgentChatAttachment[];
      /** 真正交给 agent 的完整内容；重试保留图片、引用以及启动指令。 */
      promptBlocks?: AcpContentBlock[];
      /** 非本窗口输入的消息来源（Bot 经 IM 收到 = "im"；别的对话里 @Bot 交来 = "chat"）。 */
      origin?: "im" | "chat";
    }
  | { type: "assistant"; id: string; at: number; text: string; parentToolCallId?: string }
  /** doneAt：思考流被后续条目或回合结束收口的时刻，用于"思考了 N 秒"。 */
  | { type: "thought"; id: string; at: number; text: string; doneAt?: number; parentToolCallId?: string }
  | { type: "image"; id: string; at: number; mimeType: string; data: string; parentToolCallId?: string }
  | { type: "tool_call"; id: string; at: number; call: AcpToolCall; parentToolCallId?: string }
  | { type: "plan"; id: string; at: number; entries: AcpPlanEntry[] }
  /** divider：恢复的本地转写与新会话之间的分隔线（只读前缀的边界）。
   * handoff：换引擎上下文交接的分隔线（text 是可读回退文案，旧数据没有该字段）。 */
  | { type: "notice"; id: string; at: number; text: string; divider?: boolean; handoff?: AgentChatHandoff };

/** 上下文交接分隔线：from/to 是「引擎 · 模型」展示名，engineId 用于图标映射。 */
export interface AgentChatHandoff {
  from: string;
  to: string;
  fromEngineId?: string;
  toEngineId?: string;
}

/** 从 session/update 的 `_meta` 里取子 agent 归属（仅 claude-agent-acp 提供）。 */
export function parentToolCallIdOf(update: AcpSessionUpdate["update"]): string | undefined {
  const meta = update?._meta as { claudeCode?: { parentToolUseId?: unknown } } | undefined;
  const parent = meta?.claudeCode?.parentToolUseId;
  return typeof parent === "string" && parent ? parent : undefined;
}
