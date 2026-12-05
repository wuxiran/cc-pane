// apiVersion 2 的宿主能力：data（持久 JSON 文档）、media（导入媒体）、files.pick、llm、notify。
// 每组在前端按清单权限挡一次；data / media 的后端命令还会按磁盘上的清单再核一遍。
import { useSyncExternalStore } from "react";
import { toastErr, toastInfo, toastOk, toastWarn } from "@/lib/feedback";
import { pluginMediaUrl, pluginService } from "@/services/pluginService";
import { useProvidersStore } from "@/stores/useProvidersStore";
import type { Provider } from "@/types/provider";
import { completeLlm, supportsLlmCompletion } from "./llmCompletion";

export interface CapabilityContext {
  id: string;
  requirePermission: (permission: string) => void;
  alive: (what: string) => void;
  track: (fn: () => void) => () => void;
}

const KEY_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

/** 和 Rust `validate_key` 同一规则：前端先挡，免得一次 IPC 才报错。 */
export function isValidDataKey(key: string): boolean {
  return KEY_RE.test(key) && !key.includes("..");
}

function checkKey(key: string): void {
  if (!isValidDataKey(key)) {
    throw new Error(`Invalid data key "${key}": use letters, digits, . _ - (start with a letter or digit, max 128)`);
  }
}

/** invoke 的拒绝值可能是字符串或 `{ code, message }`：统一成 Error。 */
export function toError(cause: unknown): Error {
  if (cause instanceof Error) return cause;
  if (cause && typeof cause === "object" && "message" in cause) return new Error(String((cause as { message: unknown }).message));
  return new Error(typeof cause === "string" ? cause : JSON.stringify(cause));
}

type DocState = { status: "loading" } | { status: "ready"; value: unknown } | { status: "missing" };

/** host.data：`plugin-data/<id>/<key>.json`。读过的键在内存里缓存，`use` 订阅同一份缓存。 */
export function createDataApi(ctx: CapabilityContext) {
  const docs = new Map<string, DocState>();
  const listeners = new Map<string, Set<() => void>>();
  const notify = (key: string) => listeners.get(key)?.forEach((fn) => fn());
  const subscribe = (key: string, fn: () => void) => {
    const set = listeners.get(key) ?? new Set();
    set.add(fn);
    listeners.set(key, set);
    return () => {
      set.delete(fn);
    };
  };
  const load = async (key: string): Promise<DocState> => {
    const value = await pluginService.dataGet(ctx.id, key);
    const state: DocState = value === null || value === undefined ? { status: "missing" } : { status: "ready", value };
    docs.set(key, state);
    notify(key);
    return state;
  };
  // use(key, fallback) 的快照要稳定：fallback 每次渲染可能是新对象，按 key 记第一次给的
  const fallbacks = new Map<string, unknown>();

  return {
    async get<T = unknown>(key: string, fallback?: T): Promise<T> {
      ctx.requirePermission("data");
      checkKey(key);
      const state = await load(key).catch((cause) => {
        throw toError(cause);
      });
      return (state.status === "ready" ? state.value : fallback) as T;
    },
    async set(key: string, value: unknown): Promise<void> {
      ctx.requirePermission("data");
      ctx.alive("data.set");
      checkKey(key);
      if (value === undefined) throw new Error("data.set: value must not be undefined (use data.delete)");
      try {
        await pluginService.dataSet(ctx.id, key, value);
      } catch (cause) {
        throw toError(cause);
      }
      docs.set(key, { status: "ready", value });
      notify(key);
    },
    async delete(key: string): Promise<boolean> {
      ctx.requirePermission("data");
      ctx.alive("data.delete");
      checkKey(key);
      try {
        const existed = await pluginService.dataDelete(ctx.id, key);
        docs.set(key, { status: "missing" });
        notify(key);
        return existed;
      } catch (cause) {
        throw toError(cause);
      }
    },
    async list(prefix?: string): Promise<string[]> {
      ctx.requirePermission("data");
      try {
        return await pluginService.dataList(ctx.id, prefix);
      } catch (cause) {
        throw toError(cause);
      }
    },
    subscribe(key: string, fn: () => void): () => void {
      ctx.requirePermission("data");
      ctx.alive("data.subscribe");
      return ctx.track(subscribe(key, fn));
    },
    /** React hook：首次渲染返回 fallback，读到后重绘；`set` 之后立即反映新值。 */
    use<T = unknown>(key: string, fallback?: T): T {
      ctx.requirePermission("data");
      checkKey(key);
      if (!fallbacks.has(key)) fallbacks.set(key, fallback);
      if (!docs.has(key)) {
        docs.set(key, { status: "loading" });
        void load(key).catch((cause) => {
          console.error(`[plugin ${ctx.id}] data.use(${key}) failed`, cause);
          docs.set(key, { status: "missing" });
          notify(key);
        });
      }
      return useSyncExternalStore(
        (fn) => subscribe(key, fn),
        () => {
          const state = docs.get(key);
          return (state?.status === "ready" ? state.value : fallbacks.get(key)) as T;
        },
      );
    },
  };
}

export interface PickOptions {
  title?: string;
  filters?: Array<{ name: string; extensions: string[] }>;
  multiple?: boolean;
  directory?: boolean;
}

/** host.files.pick / host.media：原生选文件、导入到 `plugin-data/<id>/media/`。 */
export function createMediaApi(ctx: CapabilityContext, mediaDir: () => Promise<string>, mediaDirSync: () => string | null) {
  return {
    /** 走后端的原生选择框：选文件夹时后端把它记为本插件的 fs 授权目录（host.fs.writeTree 用）。 */
    pick: async (options: PickOptions = {}): Promise<string[]> => {
      ctx.requirePermission("files");
      ctx.alive("files.pick");
      try {
        return await pluginService.filesPick(ctx.id, {
          title: options.title,
          filters: options.filters ?? [],
          multiple: Boolean(options.multiple),
          directory: Boolean(options.directory),
        });
      } catch (cause) {
        throw toError(cause);
      }
    },
    media: {
      async import(path: string): Promise<{ name: string; url: string }> {
        ctx.requirePermission("files");
        ctx.alive("media.import");
        try {
          const file = await pluginService.mediaImport(ctx.id, path);
          return { name: file.name, url: pluginMediaUrl(await mediaDir(), file.name) };
        } catch (cause) {
          throw toError(cause);
        }
      },
      /** 同步拿地址；激活时已预取媒体目录，所以组件里可以直接用。 */
      url(name: string): string {
        ctx.requirePermission("files");
        const dir = mediaDirSync();
        if (!dir) throw new Error("Media directory is not ready yet; call await host.media.urlAsync(name)");
        return pluginMediaUrl(dir, name);
      },
      async urlAsync(name: string): Promise<string> {
        ctx.requirePermission("files");
        return pluginMediaUrl(await mediaDir(), name);
      },
      async remove(name: string): Promise<boolean> {
        ctx.requirePermission("files");
        ctx.alive("media.remove");
        try {
          return await pluginService.mediaRemove(ctx.id, name);
        } catch (cause) {
          throw toError(cause);
        }
      },
      async list(): Promise<string[]> {
        ctx.requirePermission("files");
        try {
          return await pluginService.mediaList(ctx.id);
        } catch (cause) {
          throw toError(cause);
        }
      },
    },
  };
}

export interface LlmProviderInfo {
  id: string;
  name: string;
  defaultModelId: string | null;
  models: Array<{ id: string; label: string }>;
}

export interface LlmCompleteRequest {
  prompt: string;
  system?: string;
  maxTokens?: number;
  /** 不填时用第一个能直连的供应商（与内置短剧制作台相同的选法）。 */
  providerId?: string;
  /** 不填时用供应商的默认模型，再不行用它的第一个模型。 */
  modelId?: string;
}

async function eligibleProviders(): Promise<Provider[]> {
  const store = useProvidersStore.getState();
  if (store.providers.length === 0) await store.loadProviders();
  return useProvidersStore.getState().providers.filter(supportsLlmCompletion);
}

/** host.llm：一次性补全，走用户已配置的供应商（见 llmCompletion.ts）。 */
export function createLlmApi(ctx: CapabilityContext) {
  return {
    async providers(): Promise<LlmProviderInfo[]> {
      ctx.requirePermission("llm");
      return (await eligibleProviders()).map((provider) => ({
        id: provider.id,
        name: provider.name,
        defaultModelId: provider.defaultModelId ?? null,
        models: (provider.models ?? []).map((model) => ({ id: model.id, label: model.label || model.id })),
      }));
    },
    async complete(request: LlmCompleteRequest): Promise<string> {
      ctx.requirePermission("llm");
      ctx.alive("llm.complete");
      if (!request || typeof request.prompt !== "string" || !request.prompt.trim()) {
        throw new Error("llm.complete: prompt is required");
      }
      const providers = await eligibleProviders();
      const provider = request.providerId
        ? providers.find((candidate) => candidate.id === request.providerId)
        : providers[0];
      if (!provider) {
        throw new Error(
          request.providerId
            ? `Provider ${request.providerId} is not available for direct completion`
            : "No configured provider supports direct completion (add an API key in Providers)",
        );
      }
      const modelId = request.modelId ?? provider.defaultModelId ?? provider.models?.[0]?.id;
      if (!modelId) throw new Error(`Provider ${provider.name} has no model configured`);
      try {
        return await completeLlm({
          provider,
          modelId,
          system: request.system,
          prompt: request.prompt,
          maxTokens: request.maxTokens,
        });
      } catch (cause) {
        throw toError(cause);
      }
    },
  };
}

export type NotifyKind = "info" | "success" | "warning" | "error";

export function createNotify(ctx: CapabilityContext) {
  return (message: string, kind: NotifyKind = "info") => {
    ctx.requirePermission("ui");
    ctx.alive("notify");
    const text = String(message);
    if (kind === "success") toastOk(text);
    else if (kind === "warning") toastWarn(text);
    else if (kind === "error") toastErr(text);
    else toastInfo(text);
  };
}
