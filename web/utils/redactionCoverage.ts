// 脱敏网关（docs/117）覆盖面判定：开关开着时，哪些会话**不**经网关、为什么。
//
// 路由口径以后端 `redact_gateway::plan_gateway_route` 为准（只认本机 + Claude/Codex +
// 带 key 的 API key 账号）；这里只把能从 tab 元数据直接看出的原因前置出来，
// 其余情况以后端「该会话有没有网关统计」为准（没有 = 没走网关，原因归 notRouted）。

/** 未脱敏原因。 */
export type RedactionGapReason =
  /** WSL / SSH 会话：网关只在本机进程里接管。 */
  | "remoteRuntime"
  /** Claude / Codex 之外的 CLI。 */
  | "unsupportedCli"
  /** 订阅登录 / CLI 自己的登录（没用 CC-Panes 的 API key 账号）。 */
  | "subscriptionLogin"
  /** 看起来该走网关，但后端确认这个会话没有路由（例如账号没存密钥、供应商类型不支持）。 */
  | "notRouted";

/** 走网关的 CLI。 */
export const REDACTION_GATEWAY_CLIS: readonly string[] = ["claude", "codex"];

/** 不是 AI CLI 的终端（纯 shell），谈不上脱敏，不标。 */
const NON_AGENT_CLIS = new Set(["none", "shell"]);

export interface RedactionCoverageInput {
  /** 设置 → 隐私 → 脱敏网关 开关。 */
  featureOn: boolean;
  cliTool: string | null;
  ssh: boolean;
  wsl: boolean;
  /** 托管启动用的供应商；null = 原生启动（CLI 自己的登录）。 */
  providerId: string | null;
  /** 这次用的账号类型；null = 供应商未加载 / 找不到，判断不了。 */
  accountKind: "api_key" | "login" | null;
}

/** 是否值得去问后端要网关统计（只有可能被路由的会话才问）。 */
export function isRedactionCandidate(input: RedactionCoverageInput): boolean {
  return redactionGapFromMetadata(input) === null && input.featureOn && isAgentCli(input.cliTool);
}

function isAgentCli(cliTool: string | null): boolean {
  return !!cliTool && !NON_AGENT_CLIS.has(cliTool);
}

/** 只凭 tab 元数据就能断定的未脱敏原因；判断不了 / 不适用时返回 null。 */
export function redactionGapFromMetadata(input: RedactionCoverageInput): RedactionGapReason | null {
  if (!input.featureOn || !isAgentCli(input.cliTool)) return null;
  if (input.ssh || input.wsl) return "remoteRuntime";
  if (!REDACTION_GATEWAY_CLIS.includes(input.cliTool ?? "")) return "unsupportedCli";
  if (!input.providerId || input.accountKind === "login") return "subscriptionLogin";
  return null;
}

/**
 * 最终原因：元数据能断定的直接返回；否则在后端统计已读到、且该会话没有统计
 * （= 没登记网关路由）时返回 notRouted。`statsLoaded` 为 false 时不下结论。
 */
export function redactionGapReason(
  input: RedactionCoverageInput,
  backend: { statsLoaded: boolean; routed: boolean },
): RedactionGapReason | null {
  const fromMetadata = redactionGapFromMetadata(input);
  if (fromMetadata) return fromMetadata;
  if (!isRedactionCandidate(input)) return null;
  if (backend.statsLoaded && !backend.routed) return "notRouted";
  return null;
}
