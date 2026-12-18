import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/services/runtime", () => ({ listenIfTauri: vi.fn(async () => () => {}) }));
const settings = { shortcuts: { bindings: { "focus-pane-left": "Alt+Left" } as Record<string, string> } };
vi.mock("@/stores/useSettingsStore", () => ({ useSettingsStore: { getState: () => ({ settings }) } }));

import { listenIfTauri } from "@/services/runtime";
import { installNavInput, isTextEntryTarget, NAV_BACK_EVENT } from "./navInput";

let clock = 0;
const back = vi.fn();
const forward = vi.fn();
let uninstall: (() => void) | null = null;

function install(isMac: boolean) {
  uninstall = installNavInput({ back, forward, isMac, now: () => clock });
}

function mouseUp(button: number, target: EventTarget = document.body): MouseEvent {
  const event = new MouseEvent("mouseup", { button, bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event;
}

function key(init: KeyboardEventInit, target: EventTarget = document.body): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  return event;
}

beforeEach(() => {
  clock = 1000;
  vi.clearAllMocks();
  document.body.innerHTML = "";
});

afterEach(() => {
  uninstall?.();
  uninstall = null;
});

describe("nav input", () => {
  it("鼠标侧键 3 = 后退、4 = 前进，并阻止默认行为", () => {
    install(true);
    const event = mouseUp(3);
    expect(back).toHaveBeenCalledTimes(1);
    expect(event.defaultPrevented).toBe(true);
    clock += 500;
    mouseUp(4);
    expect(forward).toHaveBeenCalledTimes(1);
    mouseUp(0);
    mouseUp(1);
    expect(back).toHaveBeenCalledTimes(1);
  });

  it("鼠标在终端上方也生效", () => {
    install(true);
    document.body.innerHTML = `<div class="xterm"><textarea data-cc-panes-terminal-input="true"></textarea></div>`;
    mouseUp(3, document.querySelector(".xterm")!);
    expect(back).toHaveBeenCalledTimes(1);
  });

  it("同方向 150ms 内去重（原生 + DOM 双发）", async () => {
    install(true);
    const handler = vi.mocked(listenIfTauri).mock.calls.find(([name]) => name === NAV_BACK_EVENT)![1];
    await handler({ payload: null } as never);
    mouseUp(3);
    expect(back).toHaveBeenCalledTimes(1);
    clock += 200;
    mouseUp(3);
    expect(back).toHaveBeenCalledTimes(2);
  });

  it("macOS ⌘[ / ⌘]", () => {
    install(true);
    const event = key({ key: "[", code: "BracketLeft", metaKey: true });
    expect(back).toHaveBeenCalledTimes(1);
    expect(event.defaultPrevented).toBe(true);
    key({ key: "]", code: "BracketRight", metaKey: true });
    expect(forward).toHaveBeenCalledTimes(1);
    key({ key: "ArrowLeft", altKey: true });
    expect(back).toHaveBeenCalledTimes(1);
  });

  it("Windows / Linux Alt+← / →；与快捷键绑定冲突时让给绑定", () => {
    install(false);
    key({ key: "ArrowRight", altKey: true });
    expect(forward).toHaveBeenCalledTimes(1);
    key({ key: "ArrowLeft", altKey: true });
    expect(back).not.toHaveBeenCalled();
    delete settings.shortcuts.bindings["focus-pane-left"];
    clock += 500;
    key({ key: "ArrowLeft", altKey: true });
    expect(back).toHaveBeenCalledTimes(1);
    settings.shortcuts.bindings["focus-pane-left"] = "Alt+Left";
  });

  it("焦点在输入框 / 终端 / 可编辑区里不抢键盘", () => {
    install(true);
    document.body.innerHTML = `
      <input id="i" />
      <textarea id="t"></textarea>
      <div id="c" contenteditable="true"></div>
      <div class="xterm"><span id="x"></span></div>`;
    for (const id of ["i", "t", "c", "x"]) {
      const event = key({ key: "[", code: "BracketLeft", metaKey: true }, document.getElementById(id)!);
      expect(event.defaultPrevented).toBe(false);
    }
    expect(back).not.toHaveBeenCalled();
    expect(isTextEntryTarget(document.body)).toBe(false);
  });
});
