// host.data（缓存 + hook）与 host.llm（供应商选择）。
import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const service = vi.hoisted(() => ({
  dataGet: vi.fn(),
  dataSet: vi.fn(),
  dataDelete: vi.fn(),
  dataList: vi.fn(),
}));
vi.mock("@/services/pluginService", () => ({ pluginService: service, pluginMediaUrl: () => "" }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
const llm = vi.hoisted(() => ({ completeLlm: vi.fn(), supportsLlmCompletion: vi.fn() }));
vi.mock("./llmCompletion", () => llm);
const providers = vi.hoisted(() => ({ state: { providers: [] as unknown[], loadProviders: vi.fn() } }));
vi.mock("@/stores/useProvidersStore", () => ({ useProvidersStore: { getState: () => providers.state } }));

import { createDataApi, createLlmApi, isValidDataKey, type CapabilityContext } from "./hostCapabilities";

function ctx(permissions: string[] = ["data", "llm"]): CapabilityContext {
  return {
    id: "demo",
    requirePermission: (p) => {
      if (!permissions.includes(p)) throw new Error(`needs "${p}"`);
    },
    alive: () => {},
    track: (fn) => fn,
  };
}

describe("host.data", () => {
  beforeEach(() => Object.values(service).forEach((fn) => fn.mockReset()));

  it("validates keys like the backend", () => {
    for (const ok of ["projects", "drama.v1", "a_b-c", "legacy-import"]) expect(isValidDataKey(ok)).toBe(true);
    for (const bad of ["", "../x", "a/b", ".h", "-x", "a..b", "中文", "a b"]) expect(isValidDataKey(bad)).toBe(false);
  });

  it("get returns fallback when missing, set/delete/list go to the backend", async () => {
    const data = createDataApi(ctx());
    service.dataGet.mockResolvedValueOnce(null).mockResolvedValueOnce({ a: 1 });
    expect(await data.get("doc", { empty: true })).toEqual({ empty: true });
    expect(await data.get("doc", null)).toEqual({ a: 1 });
    await data.set("doc", { a: 2 });
    expect(service.dataSet).toHaveBeenCalledWith("demo", "doc", { a: 2 });
    await expect(data.set("doc", undefined)).rejects.toThrow(/undefined/);
    await expect(data.set("../x", 1)).rejects.toThrow(/Invalid data key/);
    service.dataList.mockResolvedValue(["p.1"]);
    expect(await data.list("p.")).toEqual(["p.1"]);
    expect(service.dataList).toHaveBeenCalledWith("demo", "p.");
    service.dataDelete.mockResolvedValue(true);
    expect(await data.delete("doc")).toBe(true);
  });

  it("surfaces backend errors as Error", async () => {
    const data = createDataApi(ctx());
    service.dataSet.mockRejectedValue("插件 demo 没有声明「data」权限");
    await expect(data.set("doc", 1)).rejects.toThrow(/data/);
  });

  it("use(key) renders the fallback, then the stored value, then the value just set", async () => {
    const data = createDataApi(ctx());
    let resolve!: (value: unknown) => void;
    service.dataGet.mockReturnValue(new Promise((r) => (resolve = r)));
    function Doc() {
      const value = data.use<{ n: number }>("counter", { n: 0 });
      return <span data-testid="n">{value.n}</span>;
    }
    render(<Doc />);
    expect(screen.getByTestId("n").textContent).toBe("0");
    await act(async () => resolve({ n: 5 }));
    expect(screen.getByTestId("n").textContent).toBe("5");
    service.dataSet.mockResolvedValue(undefined);
    await act(async () => data.set("counter", { n: 6 }));
    expect(screen.getByTestId("n").textContent).toBe("6");
    expect(service.dataGet).toHaveBeenCalledTimes(1);
  });
});

describe("host.llm", () => {
  const anthropic = { id: "a", name: "Anthropic", defaultModelId: "claude", models: [{ id: "claude" }] };
  const openai = { id: "o", name: "OpenAI", defaultModelId: null, models: [{ id: "gpt", label: "GPT" }] };
  const keyless = { id: "k", name: "No key", models: [] };

  beforeEach(() => {
    llm.completeLlm.mockReset().mockResolvedValue("reply");
    llm.supportsLlmCompletion.mockReset().mockImplementation((p: { id: string }) => p.id !== "k");
    providers.state = { providers: [keyless, anthropic, openai], loadProviders: vi.fn() };
  });

  it("defaults to the first provider that can complete directly (same pick as the old drama studio)", async () => {
    const api = createLlmApi(ctx());
    expect(await api.complete({ prompt: "hi", system: "s", maxTokens: 10 })).toBe("reply");
    expect(llm.completeLlm).toHaveBeenCalledWith({ provider: anthropic, modelId: "claude", system: "s", prompt: "hi", maxTokens: 10 });
  });

  it("honours providerId / modelId and lists eligible providers", async () => {
    const api = createLlmApi(ctx());
    await api.complete({ prompt: "hi", providerId: "o" });
    expect(llm.completeLlm).toHaveBeenLastCalledWith(expect.objectContaining({ provider: openai, modelId: "gpt" }));
    await api.complete({ prompt: "hi", providerId: "o", modelId: "gpt-x" });
    expect(llm.completeLlm).toHaveBeenLastCalledWith(expect.objectContaining({ modelId: "gpt-x" }));
    expect((await api.providers()).map((p) => p.id)).toEqual(["a", "o"]);
    expect((await api.providers())[1].models).toEqual([{ id: "gpt", label: "GPT" }]);
  });

  it("throws readable errors", async () => {
    const api = createLlmApi(ctx());
    await expect(api.complete({ prompt: "" })).rejects.toThrow(/prompt/);
    await expect(api.complete({ prompt: "x", providerId: "k" })).rejects.toThrow(/not available/);
    llm.completeLlm.mockRejectedValue(new Error("HTTP 401: bad key"));
    await expect(api.complete({ prompt: "x" })).rejects.toThrow("HTTP 401: bad key");
    providers.state = { providers: [], loadProviders: vi.fn() };
    await expect(api.complete({ prompt: "x" })).rejects.toThrow(/No configured provider/);
    expect(providers.state.loadProviders).toHaveBeenCalled();
  });
});
