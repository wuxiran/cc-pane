// 官方插件 canvas-effects 端到端（假宿主）：注册浮层 / 状态栏 / 设置；没有连线不渲染；
// 有连线画管道，管道事件出标签；关掉、分屏不可见时什么都不画；失焦时暂停。构建产物存在时再用产物跑一遍。
import * as React from "react";
import * as ReactDOM from "react-dom";
import * as jsxRuntime from "react/jsx-runtime";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { ComponentType } from "react";
import manifestJson from "../../../plugins/canvas-effects/plugin.json";
import type { PluginLayoutSnapshot, PluginPipeEvent } from "../../../plugins/types/host";

(globalThis as Record<string, unknown>).__CCPANES_PLUGIN_RUNTIME__ = { React, jsxRuntime, ReactDOM };

// jsdom 没有 canvas：给一个什么都不做的 2D 上下文，让粒子层的绘制代码也跑一遍
const drawCalls: string[] = [];
const fakeContext = new Proxy({} as Record<string | symbol, unknown>, {
  get: (target, key) => (key in target ? target[key] : (...args: unknown[]) => { void args; drawCalls.push(String(key)); }),
  set: (target, key, value) => { target[key] = value; return true; },
});
HTMLCanvasElement.prototype.getContext = (() => fakeContext) as unknown as HTMLCanvasElement["getContext"];

const BUILT = import.meta.glob<{ activate: (host: unknown) => unknown }>("../../../src-tauri/resources/plugins/canvas-effects/web.js");
const loadBuilt = Object.values(BUILT)[0];

function store<T>(initial: T) {
  let value = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    set(next: T) {
      value = next;
      listeners.forEach((fn) => fn());
    },
    subscribe(fn: () => void) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    use: () => React.useSyncExternalStore((fn) => { listeners.add(fn); return () => listeners.delete(fn); }, () => value),
  };
}

const rect = (x: number) => ({ x, y: 0, width: 400, height: 300 });
const pane = (paneId: string, x: number, status = "idle") => ({
  paneId, tabId: null, sessionId: null, title: paneId, parentTabId: null, rect: rect(x), focused: false, status,
});

function fakeHost() {
  const layout = store<PluginLayoutSnapshot>({ visible: true, container: rect(0), panes: [pane("a", 0), pane("b", 404)], edges: [] });
  const appearance = store({ isDark: true, reducedMotion: false, animationIntensity: "full" as const, themeId: "dark" });
  const focused = store(true);
  const storage = new Map<string, ReturnType<typeof store<unknown>>>();
  const slot = (key: string, fallback: unknown) => {
    if (!storage.has(key)) storage.set(key, store<unknown>(undefined));
    const entry = storage.get(key)!;
    return { entry, value: () => entry.get() ?? fallback };
  };
  const pipeListeners = new Set<(event: PluginPipeEvent) => void>();
  const slots: Record<string, ComponentType<object>> = {};
  const disposers: Array<() => void> = [];
  let settingsPanel: ComponentType<object> | null = null;
  const host = {
    id: "canvas-effects",
    useLang: () => "zh",
    t: (zh: string) => zh,
    register: (name: string, component: ComponentType<object>) => {
      slots[name] = component;
      return () => {};
    },
    settings: (component: ComponentType<object>) => {
      settingsPanel = component;
      return () => {};
    },
    storage: {
      get: (key: string, fallback?: unknown) => slot(key, fallback).value(),
      set: (key: string, value: unknown) => slot(key, undefined).entry.set(value),
      use: (key: string, fallback?: unknown) => {
        const { entry } = slot(key, fallback);
        const raw = entry.use();
        return raw ?? fallback;
      },
    },
    layout: {
      get: layout.get,
      use: layout.use,
      subscribe: layout.subscribe,
      onPipeEvent: (fn: (event: PluginPipeEvent) => void) => {
        pipeListeners.add(fn);
        return () => pipeListeners.delete(fn);
      },
    },
    appearance: { get: appearance.get, use: appearance.use, subscribe: appearance.subscribe },
    app: { windowFocused: focused.get, useWindowFocused: focused.use },
    onDispose: (fn: () => void) => {
      disposers.push(fn);
      return () => {};
    },
  };
  return {
    host,
    layout,
    focused,
    slots,
    settingsPanel: () => settingsPanel,
    emit: (event: PluginPipeEvent) => act(() => pipeListeners.forEach((fn) => fn(event))),
    dispose: () => disposers.forEach((fn) => fn()),
  };
}

const dispatch: PluginPipeEvent = {
  schemaVersion: 1, eventId: "e1", correlationId: "c1", sequence: 1, workspaceId: "w", kind: "dispatch", phase: "flowing",
  fromBinding: "m", toBinding: "w1", summary: "Refactor the parser", createdAt: new Date().toISOString(), fromPaneId: "a", toPaneId: "b",
};

async function runPlugin(activate: (host: unknown) => unknown) {
  const fake = fakeHost();
  activate(fake.host);
  expect(Object.keys(fake.slots).sort()).toEqual(["panes.overlay", "statusbar.item"]);
  expect(fake.settingsPanel()).not.toBeNull();
  const Overlay = fake.slots["panes.overlay"];
  const Toggle = fake.slots["statusbar.item"];
  const Settings = fake.settingsPanel()!;

  const { container } = render(<div><Overlay /><Toggle /><Settings /></div>);
  // 没有连线：浮层不渲染任何东西
  expect(container.querySelector(".ccp-canvas-fx")).toBeNull();

  // 编排连线出现：画一条管道
  act(() => fake.layout.set({ ...fake.layout.get(), edges: [{ fromPaneId: "a", toPaneId: "b" }] }));
  const root = container.querySelector(".ccp-canvas-fx")!;
  expect(root.getAttribute("data-edge-count")).toBe("1");
  expect(container.querySelector("[data-pipe-count='1']")).not.toBeNull();
  expect(container.querySelectorAll(".ccp-cfx-outline")).toHaveLength(2);
  // 常驻流动粒子：第一帧同步画出
  expect(drawCalls).toContain("arc");

  // 管道事件：中点出现载荷标签
  fake.emit(dispatch);
  expect(screen.getByText("Refactor the parser")).toBeTruthy();
  expect(screen.getByText("派发")).toBeTruthy();

  // 失焦：暂停
  act(() => fake.focused.set(false));
  expect(container.querySelector(".ccp-canvas-fx")!.classList.contains("ccp-cfx-paused")).toBe(true);
  act(() => fake.focused.set(true));

  // 分屏不可见：卸载
  act(() => fake.layout.set({ ...fake.layout.get(), visible: false }));
  expect(container.querySelector(".ccp-canvas-fx")).toBeNull();
  act(() => fake.layout.set({ ...fake.layout.get(), visible: true }));
  expect(container.querySelector(".ccp-canvas-fx")).not.toBeNull();

  // 状态栏开关：关掉后什么都不画
  const toggle = container.querySelector(".ccp-cfx-status") as HTMLButtonElement;
  expect(toggle.getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(toggle);
  expect(container.querySelector(".ccp-canvas-fx")).toBeNull();
  expect((screen.getByLabelText("启用画布特效") as HTMLInputElement).checked).toBe(false);

  // 设置面板：重新打开、关掉管道层、强度改 off
  fireEvent.click(screen.getByLabelText("启用画布特效"));
  fireEvent.click(screen.getByLabelText("管道连线"));
  expect(container.querySelector(".ccp-canvas-fx-pipes")).toBeNull();
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "off" } });
  expect(container.querySelector(".ccp-canvas-fx")!.getAttribute("data-intensity")).toBe("off");
  fireEvent.click(screen.getByText("恢复默认"));
  expect(container.querySelector(".ccp-canvas-fx-pipes")).not.toBeNull();

  fake.dispose();
}

describe("canvas-effects official plugin", () => {
  afterEach(() => cleanup());

  it("declares apiVersion 2 with ui + layout", () => {
    expect(manifestJson.id).toBe("canvas-effects");
    expect(manifestJson.apiVersion).toBe(2);
    expect(manifestJson.permissions).toEqual(["ui", "layout"]);
    expect(manifestJson.entries.styles).toEqual(["styles.css"]);
  });

  it("works from source", async () => {
    const { activate } = await import("../../../plugins/canvas-effects/src/index");
    await runPlugin(activate as (host: unknown) => unknown);
  });

  it.skipIf(!loadBuilt)("works from the built web.js (shared React shim)", async () => {
    const mod = await loadBuilt!();
    await runPlugin(mod.activate);
  });
});
