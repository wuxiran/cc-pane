// 端到端：官方插件示例 hello-view（plugins/hello-view）用真实宿主接口激活——
// 登记活动栏视图、读写 host.data、保存后 host.notify。构建产物存在时再用产物跑一遍（验证 React 垫片）。
import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import manifestJson from "../../plugins/hello-view/plugin.json";
import type { PluginManifest, PluginViewSpec } from "@/types/plugin";

const service = vi.hoisted(() => ({ dataGet: vi.fn(), dataSet: vi.fn(), dataDelete: vi.fn(), dataList: vi.fn(), mediaDir: vi.fn() }));
vi.mock("@/services/pluginService", () => ({ pluginService: service, pluginFileUrl: () => "", pluginMediaUrl: () => "" }));
const toasts = vi.hoisted(() => ({ toastOk: vi.fn(), toastInfo: vi.fn(), toastWarn: vi.fn(), toastErr: vi.fn() }));
vi.mock("@/lib/feedback", () => toasts);

import { createPluginHost } from "./pluginHost";

// 构建产物不进 git（npm run build:plugins 生成）；没有时 glob 为空，跳过那条用例
const BUILT = import.meta.glob<{ activate: (host: unknown) => unknown }>("../../src-tauri/resources/plugins/hello-view/web.js");
const loadBuilt = Object.values(BUILT)[0];

async function runPlugin(activate: (host: unknown) => unknown) {
  const views: PluginViewSpec[] = [];
  const { host, dispose } = createPluginHost(manifestJson as unknown as PluginManifest, {
    register: () => () => {},
    setSettings: () => {},
    registerView: (spec) => {
      views.push(spec);
      return () => views.splice(views.indexOf(spec), 1);
    },
  });
  activate(host);
  expect(views.map((v) => v.id)).toEqual(["main"]);
  expect(views[0].icon).toBe("Sparkles");

  const View = views[0].component;
  render(<View />);
  await act(async () => {});
  const box = screen.getByRole("textbox") as HTMLTextAreaElement;
  expect(box.value).toBe("saved before");
  fireEvent.change(box, { target: { value: "hello" } });
  await act(async () => {
    fireEvent.click(screen.getByRole("button"));
  });
  expect(service.dataSet).toHaveBeenCalledWith("hello-view", "note", expect.objectContaining({ text: "hello" }));
  expect(toasts.toastOk).toHaveBeenCalled();
  dispose();
  expect(views).toHaveLength(0);
}

describe("hello-view official plugin", () => {
  beforeEach(() => {
    Object.values(service).forEach((fn) => fn.mockReset());
    service.dataGet.mockResolvedValue({ text: "saved before", savedAt: null });
    service.dataSet.mockResolvedValue(undefined);
    toasts.toastOk.mockReset();
  });

  it("works from source with the real host", async () => {
    const { activate } = await import("../../plugins/hello-view/src/index");
    await runPlugin(activate as (host: unknown) => unknown);
  });

  it.skipIf(!loadBuilt)("works from the built web.js (shared React shim)", async () => {
    const mod = await loadBuilt!();
    await runPlugin(mod.activate);
  });
});
