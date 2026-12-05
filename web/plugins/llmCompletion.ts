// host.llm 的一次性补全：「prompt 进、文本出」，走用户已保存的供应商。
// 与内置短剧制作台用过的 promptCopilotService 同一套协议选择（Anthropic Messages / OpenAI 兼容），
// 单独放在插件宿主里，内置功能删掉后插件照样能用。密钥只在这一次调用里从系统凭据库取出。
import { providerService } from "@/services/providerService";
import { providerHasSecret, type Provider, type ProviderApiCredentials } from "@/types/provider";

export interface LlmCompletion {
  provider: Provider;
  modelId: string;
  system?: string;
  prompt: string;
  maxTokens?: number;
}

const ANTHROPIC_DEFAULT_BASE = "https://api.anthropic.com";
/** baseUrl 讲 Anthropic Messages 协议的供应商类型。 */
const ANTHROPIC_PROTOCOL_TYPES = new Set(["anthropic", "proxy", "kimi"]);

const normalizeBase = (url: string) => url.trim().replace(/\/+$/, "");
const endpointFor = (base: string, suffix: string) => (/\/v\d+$/.test(base) ? `${base}${suffix}` : `${base}/v1${suffix}`);

async function readError(response: Response): Promise<string> {
  const body = await response.text().catch(() => "");
  return `HTTP ${response.status}: ${body.slice(0, 300)}`;
}

async function completeAnthropic(request: LlmCompletion, credentials: ProviderApiCredentials): Promise<string> {
  const base = normalizeBase(credentials.baseUrl?.trim() || ANTHROPIC_DEFAULT_BASE);
  const response = await fetch(endpointFor(base, "/messages"), {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-api-key": credentials.apiKey ?? "",
      authorization: `Bearer ${credentials.apiKey ?? ""}`,
      "anthropic-version": "2023-06-01",
      "anthropic-dangerous-direct-browser-access": "true",
    },
    body: JSON.stringify({
      model: request.modelId,
      max_tokens: request.maxTokens ?? 2048,
      ...(request.system?.trim() ? { system: request.system } : {}),
      messages: [{ role: "user", content: request.prompt }],
    }),
  });
  if (!response.ok) throw new Error(await readError(response));
  const payload = (await response.json()) as { content?: Array<{ type?: string; text?: string }> };
  const text = (payload.content ?? [])
    .filter((block) => block.type === "text" && typeof block.text === "string")
    .map((block) => block.text)
    .join("");
  if (!text.trim()) throw new Error("Empty completion response");
  return text.trim();
}

async function completeOpenAi(request: LlmCompletion, credentials: ProviderApiCredentials): Promise<string> {
  const rawBase = credentials.baseUrl?.trim();
  if (!rawBase) throw new Error("Provider has no base URL");
  const messages = [
    ...(request.system?.trim() ? [{ role: "system", content: request.system }] : []),
    { role: "user", content: request.prompt },
  ];
  const response = await fetch(endpointFor(normalizeBase(rawBase), "/chat/completions"), {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${credentials.apiKey ?? ""}` },
    body: JSON.stringify({ model: request.modelId, max_tokens: request.maxTokens ?? 2048, messages }),
  });
  if (!response.ok) throw new Error(await readError(response));
  const payload = (await response.json()) as { choices?: Array<{ message?: { content?: string } }> };
  const text = payload.choices?.[0]?.message?.content;
  if (typeof text !== "string" || !text.trim()) throw new Error("Empty completion response");
  return text.trim();
}

/** 供应商存了 API key 且协议能直连时才算可用（列表里只有「有 key」标记，没有 key 本身）。 */
export function supportsLlmCompletion(provider: Provider): boolean {
  if (!providerHasSecret(provider)) return false;
  if (ANTHROPIC_PROTOCOL_TYPES.has(provider.providerType)) return true;
  return Boolean(provider.baseUrl?.trim());
}

export async function completeLlm(request: LlmCompletion): Promise<string> {
  const credentials = await providerService.resolveApiCredentials(request.provider.id);
  return ANTHROPIC_PROTOCOL_TYPES.has(request.provider.providerType)
    ? completeAnthropic(request, credentials)
    : completeOpenAi(request, credentials);
}
