// 脱敏网关（docs/117）覆盖面判定：开关开着时，哪些会话**不**经网关、为什么。
//
// 三态：走网关 / 确定没走 / 不知道。只有两类能凭 tab 元数据**确定**没走（WSL·SSH 会话、
// Claude/Codex 以外的 CLI）；其余一律以后端为准——后端明确答「没登记路由」才算未脱敏。
// 后端答不了（web 端、旧 daemon、读取失败）或还没读到时是「不知道」，不标「未脱敏」。
// 供应商 / 账号元数据只用来给「确定没走」挑一个更具体的原因，不单独下结论
// （providerId 可能还在从启动历史回填，见 terminalLeafActions.syncTerminalProviderAccount）。

/** 未脱敏原因。 */
export type RedactionGapReason =
  /** WSL / SSH 会话：网关只在本机进程里接管。 */
  | "remoteRuntime"
  /** Claude / Codex 之外的 CLI。 */
  | "unsupportedCli"
  /** 后端确认没路由，且会话是订阅登录 / CLI 自己的登录（没用 CC-Panes 的 API key 账号）。 */
  | "subscriptionLogin"
  /** 后端确认没路由（例如账号没存密钥、供应商类型不支持）。 */
  | "notRouted";

/** 后端对该会话的回答；`pending` = 还没读到。 */
export type RedactionBackendRoute = "pending" | "routed" | "notRouted" | "unknown";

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
  /** 托管启动用的供应商；null = 原生启动，或还没从启动历史回填。 */
  providerId: string | null;
  /** 这次用的账号类型；null = 供应商未加载 / 找不到，判断不了。 */
  accountKind: "api_key" | "login" | null;
}

/** 是否值得去问后端（本机 Claude / Codex 会话都问，账号元数据不足以下结论）。 */
export function isRedactionCandidate(input: RedactionCoverageInput): boolean {
  return redactionGapFromMetadata(input) === null && input.featureOn && isAgentCli(input.cliTool);
}

function isAgentCli(cliTool: string | null): boolean {
  return !!cliTool && !NON_AGENT_CLIS.has(cliTool);
}

/** 只凭 tab 元数据就能**确定**的未脱敏原因；判断不了 / 不适用时返回 null。 */
export function redactionGapFromMetadata(input: RedactionCoverageInput): RedactionGapReason | null {
  if (!input.featureOn || !isAgentCli(input.cliTool)) return null;
  if (input.ssh || input.wsl) return "remoteRuntime";
  if (!REDACTION_GATEWAY_CLIS.includes(input.cliTool ?? "")) return "unsupportedCli";
  return null;
}

/**
 * 最终原因：元数据能确定的直接返回；否则只有后端明确答 `notRouted` 才返回原因
 * （原生启动 / 登录账号归 subscriptionLogin，其余 notRouted）。后端未答、答不了时返回 null。
 */
export function redactionGapReason(
  input: RedactionCoverageInput,
  backend: RedactionBackendRoute,
): RedactionGapReason | null {
  const fromMetadata = redactionGapFromMetadata(input);
  if (fromMetadata) return fromMetadata;
  if (!isRedactionCandidate(input) || backend !== "notRouted") return null;
  if (!input.providerId || input.accountKind === "login") return "subscriptionLogin";
  return "notRouted";
}
