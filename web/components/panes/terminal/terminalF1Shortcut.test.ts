// 终端聚焦时 F1（copy-ccp-id）必须被应用拦下，不能作为 "\x1bOP" 写进 PTY。
// 用真实 xterm + 真实 shouldTerminalHandleKey（不 mock @/stores），观察 onData 是否产出字节。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { handleKeydown, useSettingsStore, useShortcutsStore } from "@/stores";
import { DEFAULT_SHORTCUT_BINDINGS } from "@/stores/shortcutDefaults";
import { createTerminalCustomKeyHandler } from "./terminalCustomKeyHandler";

vi.mock("@/services", () => ({
  settingsService: { getSettings: vi.fn(), updateSettings: vi.fn() },
}));
vi.mock("../terminalClipboard", () => ({ copyTerminalSelection: vi.fn() }));

const terminals: Terminal[] = [];
const copyHandler = vi.fn();

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.stubGlobal("matchMedia", vi.fn(() => ({
    matches: false, addListener: vi.fn(), removeListener: vi.fn(),
    addEventListener: vi.fn(), removeEventListener: vi.fn(),
  })));
  const defaults = useSettingsStore.getState().getDefaults();
  useSettingsStore.setState({
    settings: { ...defaults, shortcuts: { bindings: { ...DEFAULT_SHORTCUT_BINDINGS } } },
  });
  useShortcutsStore.setState({ actions: new Map(), terminalFocused: true });
  useShortcutsStore.getState().registerAction({ id: "copy-ccp-id", label: "Copy CCP ID", handler: copyHandler });
});

afterEach(() => {
  terminals.splice(0).forEach((term) => term.dispose());
  document.body.replaceChildren();
  copyHandler.mockReset();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function createTerminal(withApplicationHandler: boolean) {
  const { Terminal: TerminalClass } = await import("@xterm/xterm");
  const term = new TerminalClass();
  terminals.push(term);
  const host = document.createElement("div");
  document.body.append(host);
  term.open(host);
  const data: string[] = [];
  term.onData((value) => data.push(value));
  if (withApplicationHandler) {
    const guard = { handleKeyEvent: vi.fn(() => true), clearNativeEditState: vi.fn(), dispose: vi.fn() };
    term.attachCustomKeyEventHandler(createTerminalCustomKeyHandler({
      term, getImeGuard: () => guard as never, debugLog: vi.fn(), pasteTerminalPayload: vi.fn(),
    }));
  }
  return { term, data };
}

function pressF1(term: Terminal) {
  const event = new KeyboardEvent("keydown", { key: "F1", code: "F1", keyCode: 112, bubbles: true, cancelable: true });
  term.textarea!.dispatchEvent(event);
  return event;
}

describe("终端聚焦时的 F1", () => {
  it("对照组：不挂应用处理器时 xterm 会把 F1 编码成 ESC O P 写进 PTY", async () => {
    const { term, data } = await createTerminal(false);
    pressF1(term);
    expect(data.join("")).toBe("\x1bOP");
  });

  it("xterm 自定义按键处理器拦下 F1，不产生任何 PTY 输入", async () => {
    const { term, data } = await createTerminal(true);
    pressF1(term);
    expect(data).toEqual([]);
  });

  it("全局捕获阶段监听命中 F1：执行命令并阻止默认行为与继续传播", async () => {
    window.addEventListener("keydown", handleKeydown, true);
    try {
      const { term, data } = await createTerminal(false);
      const event = pressF1(term);
      expect(copyHandler).toHaveBeenCalledTimes(1);
      expect(event.defaultPrevented).toBe(true);
      // 捕获阶段 stopPropagation 后事件到不了 xterm 的 textarea，即便没有自定义处理器也不写 PTY。
      expect(data).toEqual([]);
    } finally {
      window.removeEventListener("keydown", handleKeydown, true);
    }
  });
});
