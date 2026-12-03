// 端到端：用真实的宿主接口和会话 store 激活随包示例「边缘光」，确认它随会话状态亮灭、设置能关掉某种状态。
import { act, render } from "@testing-library/react";
import type { ComponentType } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import manifestJson from "../../src-tauri/resources/plugins/edge-glow/plugin.json";
// @ts-expect-error 示例插件是纯 JS 模块，没有类型声明
import { activate } from "../../src-tauri/resources/plugins/edge-glow/web.js";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import type { TerminalStatusType } from "@/types";
import type { PluginManifest } from "@/types/plugin";
import { createPluginHost } from "./pluginHost";

vi.mock("@/services/pluginService", () => ({ pluginFileUrl: (id: string, p: string) => `ccplugin://localhost/${id}/${p}` }));

function setStatus(status: TerminalStatusType | null) {
  const map = new Map();
  if (status) map.set("s1", { sessionId: "s1", status, lastOutputAt: 0, updatedAt: 0 });
  act(() => useTerminalStatusStore.setState({ statusMap: map }));
}

describe("edge-glow example plugin", () => {
  beforeEach(() => {
    localStorage.clear();
    useTerminalStatusStore.setState({ statusMap: new Map() });
  });

  it("glows for waiting input and errors, not for plain running, and respects its settings", () => {
    const slots: Record<string, ComponentType<object>> = {};
    let settings: ComponentType<object> | null = null;
    const { host, dispose } = createPluginHost(manifestJson as unknown as PluginManifest, {
      register: (slot, component) => {
        slots[slot] = component;
        return () => delete slots[slot];
      },
      setSettings: (component) => {
        settings = component;
      },
    });
    activate(host);
    expect(Object.keys(slots).sort()).toEqual(["app.overlay", "statusbar.item"]);
    expect(settings).not.toBeNull();

    const Glow = slots["app.overlay"];
    const Dot = slots["statusbar.item"];
    const view = render(<><Glow /><Dot /></>);
    const glow = () => view.container.querySelector(".ccp-edge-glow");

    expect(glow()).toBeNull();
    setStatus("waitingInput");
    expect(glow()?.getAttribute("data-state")).toBe("needsInput");
    expect(view.container.querySelector(".ccp-edge-glow-dot")?.textContent).toBe("1");

    setStatus("thinking"); // running 默认不亮
    expect(glow()).toBeNull();

    setStatus("error");
    expect(glow()?.getAttribute("data-state")).toBe("blocked");

    // 设置里关掉「出错」
    act(() => (host.storage as { set: (k: string, v: unknown) => void }).set("states", { needsInput: true, blocked: false, ready: true, running: false }));
    expect(glow()).toBeNull();

    dispose();
    expect(slots).toEqual({});
  });
});
