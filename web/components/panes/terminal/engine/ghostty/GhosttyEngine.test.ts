// GhosttyEngine 集成测试：真 ghostty-web Terminal + 真 libghostty-vt WASM，跑在 jsdom 里。
// jsdom 没有 Canvas2D，这里只把 getContext("2d") 换成记账用的空实现（渲染像素不验证，
// 只验证解析 / 缓冲 / 钩子 / 快照 / resize 这些逻辑），其余全部是真实代码路径。
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { readFileSync } from "node:fs";

const writes = vi.hoisted(() => [] as { sessionId: string; data: string }[]);
vi.mock("@/services", () => ({
  terminalService: {
    write: vi.fn(async (sessionId: string, data: string) => {
      writes.push({ sessionId, data });
    }),
  },
}));

import { registerTerminalParserHandlers } from "../../terminalParserHandlers";
import { DARK_TERMINAL_THEME } from "../../../terminalTheme";
import type { TerminalEngine, TerminalEngineCreateOptions } from "../types";
import { loadGhosttyEngineFactory, type GhosttyEngineFactory } from "./ghosttyEngineFactory";
import type { GhosttyEngine } from "./GhosttyEngine";

function stubCanvas2d(): void {
  const ctx = new Proxy(
    {
      measureText: () => ({ width: 8, actualBoundingBoxAscent: 10, actualBoundingBoxDescent: 3 }),
    } as Record<string, unknown>,
    {
      get: (target, key: string) => (key in target ? target[key] : () => {}),
      set: () => true,
    },
  );
  HTMLCanvasElement.prototype.getContext = (() => ctx) as unknown as HTMLCanvasElement["getContext"];
}

let factory: GhosttyEngineFactory;
const engines: TerminalEngine[] = [];

beforeAll(async () => {
  stubCanvas2d();
  factory = await loadGhosttyEngineFactory({ wasmBinary: readFileSync("node_modules/ghostty-web/ghostty-vt.wasm") });
});

afterEach(() => {
  while (engines.length > 0) engines.pop()?.dispose();
  writes.length = 0;
});

const BASE_OPTIONS: TerminalEngineCreateOptions = {
  fontSize: 13,
  fontFamily: "monospace",
  cursorStyle: "block",
  cursorBlink: false,
  scrollback: 1000,
  theme: DARK_TERMINAL_THEME,
  minimumContrastRatio: 4.5,
};

function open(cols = 40, rows = 6, extra: Partial<TerminalEngineCreateOptions> = {}): GhosttyEngine {
  const engine = factory.create({ ...BASE_OPTIONS, ...extra }) as GhosttyEngine;
  engines.push(engine);
  const host = document.createElement("div");
  document.body.appendChild(host);
  engine.open(host);
  engine.resize(cols, rows);
  return engine;
}

function writeAndWait(engine: TerminalEngine, data: string | Uint8Array): Promise<void> {
  return new Promise((resolve) => engine.write(data, resolve));
}

function lines(engine: TerminalEngine): string[] {
  const buffer = engine.buffer.active;
  return Array.from({ length: buffer.length }, (_, y) => buffer.getLine(y)?.translateToString(true) ?? "");
}

describe("GhosttyEngine (real ghostty-web + WASM)", () => {
  it("declares honest capabilities", () => {
    expect(factory.kind).toBe("ghostty");
    expect(factory.capabilities).toMatchObject({
      gpuRenderer: false,
      inlineImages: false,
      serialize: true,
      parserHooks: true,
      linkProvider: false,
      inputFallback: false,
    });
    const engine = open();
    expect(engine.kind).toBe("ghostty");
    expect(engine.textarea).toBeInstanceOf(HTMLTextAreaElement);
    expect(engine.element).toBeInstanceOf(HTMLElement);
  });

  it("parses output into an xterm-shaped buffer and fires callbacks without rAF", async () => {
    const engine = open(20, 4);
    const parsed = vi.fn();
    engine.onWriteParsed(parsed);
    await writeAndWait(engine, "hello\r\nworld");
    expect(parsed).toHaveBeenCalled();
    const buffer = engine.buffer.active;
    expect(buffer.type).toBe("normal");
    expect(buffer.cursorX).toBe(5);
    expect(buffer.cursorY).toBe(1);
    expect(lines(engine).slice(0, 2)).toEqual(["hello", "world"]);
    expect(buffer.getLine(0)?.getCell(1)?.getChars()).toBe("e");
  });

  it("answers CPR / DA / OSC colour queries through the app's real parser handlers, exactly once", async () => {
    const engine = open(20, 4);
    const fromEmulator: string[] = [];
    engine.onData((data) => fromEmulator.push(data));
    const disposables = registerTerminalParserHandlers({
      term: engine,
      currentSessionIdRef: { current: "s1" },
      transparentCliSurfaceRef: { current: false },
      effectiveCliToolRef: { current: "none" as never },
      debugLog: () => {},
    });
    await writeAndWait(engine, "abc\x1b[6n\x1b[c\x1b]11;?\x1b\\");
    await Promise.resolve();
    const replies = writes.map((w) => w.data);
    expect(replies[0]).toBe("\x1b[1;4R");
    expect(replies.some((r) => r.startsWith("\x1b[?"))).toBe(true); // DA
    expect(replies.some((r) => r.startsWith("\x1b]11;rgb:"))).toBe(true);
    // WASM 自己不再应答（否则 CLI 会收到两份 CPR）。
    expect(fromEmulator).toEqual([]);
    expect(lines(engine)[0]).toBe("abc");
    disposables.forEach((d) => d.dispose());
  });

  it("treats async handler results as handled", async () => {
    const engine = open(20, 4);
    const fromEmulator: string[] = [];
    engine.onData((data) => fromEmulator.push(data));
    engine.onCsi({ final: "n" }, async () => true);
    await writeAndWait(engine, "\x1b[6n");
    expect(fromEmulator).toEqual([]);
  });

  it("snapshots to ANSI that restores into a fresh engine, including modes", async () => {
    const source = open(30, 5);
    await writeAndWait(source, "\x1b[1;31mred\x1b[0m plain\r\n\x1b[?2004h\x1b[?1h$ ");
    const snapshot = source.snapshot();
    expect(snapshot).toContain("\x1b[?2004h");
    expect(snapshot).toContain("\x1b[?1h");
    const target = open(30, 5);
    await writeAndWait(target, snapshot);
    expect(lines(target)).toEqual(lines(source));
    expect(target.buffer.active.cursorX).toBe(source.buffer.active.cursorX);
  });

  it("maps scrollback onto baseY / viewportY / scrollToLine", async () => {
    const engine = open(20, 3);
    for (let i = 0; i < 10; i++) await writeAndWait(engine, `row${i}\r\n`);
    const buffer = engine.buffer.active;
    expect(buffer.baseY).toBe(8);
    expect(buffer.length).toBe(11);
    expect(buffer.viewportY).toBe(8);
    expect(buffer.getLine(0)?.translateToString(true)).toBe("row0");
    engine.scrollToLine(2);
    expect(engine.buffer.active.viewportY).toBe(2);
    engine.scrollToBottom();
    expect(engine.buffer.active.viewportY).toBe(8);
  });

  it("reports the alternate screen as its own buffer", async () => {
    const engine = open(20, 3);
    await writeAndWait(engine, "shell\r\n\x1b[?1049h\x1b[HTUI");
    expect(engine.buffer.active.type).toBe("alternate");
    expect(engine.buffer.active.baseY).toBe(0);
    expect(lines(engine)[0]).toBe("TUI");
  });

  it("uses bracketed paste when the app enabled it", async () => {
    const engine = open(20, 3);
    const sent: string[] = [];
    engine.onData((data) => sent.push(data));
    await writeAndWait(engine, "\x1b[?2004h");
    engine.paste("a\nb");
    expect(sent).toEqual(["\x1b[200~a\rb\x1b[201~"]);
  });

  it("inverts the custom key handler to xterm semantics without blocking app shortcuts", () => {
    const engine = open(20, 3);
    const sent: string[] = [];
    engine.onData((data) => sent.push(data));
    engine.attachCustomKeyEventHandler((event) => event.key !== "w");
    const target = engine.element!;
    const blocked = new KeyboardEvent("keydown", { key: "w", code: "KeyW", metaKey: true, bubbles: true, cancelable: true });
    target.dispatchEvent(blocked);
    expect(blocked.defaultPrevented).toBe(false);
    target.dispatchEvent(new KeyboardEvent("keydown", { key: "x", code: "KeyX", bubbles: true, cancelable: true }));
    expect(sent).toEqual(["x"]);
  });

  it("reset() clears in place (no WASM free + recreate)", async () => {
    const engine = open(20, 3);
    await writeAndWait(engine, "old\r\nstuff");
    engine.reset();
    await writeAndWait(engine, "new");
    expect(lines(engine).filter(Boolean)).toEqual(["new"]);
  });

  it("provides a no-op renderer controller and remeasure", () => {
    const engine = open(20, 3);
    const logger = vi.fn();
    const controller = engine.createRendererController({ logger, onRendererChanged: () => {} });
    controller.configure("webgl");
    expect(controller.getActiveRenderer()).toBe("dom");
    expect(controller.getDiagnostics().requestedMode).toBe("webgl");
    expect(controller.refreshDisplay("test")).toBe(true);
    expect(controller.recreateWebgl("test")).toBe(false);
    expect(engine.getCellSize()).toEqual({ width: 8, height: expect.any(Number) });
    expect(engine.remeasureCellSize()).toBe(true);
  });

  it("compensates ConPTY repaints when rows grow on Windows (fake build number)", async () => {
    const platform = Object.getOwnPropertyDescriptor(Navigator.prototype, "platform");
    Object.defineProperty(navigator, "platform", { value: "Win32", configurable: true });
    try {
      const engine = open(20, 4, { windowsConptyBuildNumber: 22631 });
      for (let i = 0; i < 6; i++) await writeAndWait(engine, `L${i}\r\n`);
      await writeAndWait(engine, "$ ");
      engine.resize(20, 6);
      expect(lines(engine)).toEqual(["L0", "L1", "L2", "L3", "L4", "L5", "$", "", ""]);
      // 同样的流在非 Windows 下：libghostty-vt 把 L1/L2 拉回屏幕（与 xterm 非 Windows 行为一致）。
      Object.defineProperty(navigator, "platform", { value: "MacIntel", configurable: true });
      const mac = open(20, 4, { windowsConptyBuildNumber: 22631 });
      for (let i = 0; i < 6; i++) await writeAndWait(mac, `L${i}\r\n`);
      await writeAndWait(mac, "$ ");
      mac.resize(20, 6);
      expect(mac.buffer.active.baseY).toBe(1);
    } finally {
      delete (navigator as unknown as Record<string, unknown>).platform;
      if (platform) Object.defineProperty(Navigator.prototype, "platform", platform);
    }
  });

  it("forwards runtime option changes", () => {
    const engine = open(20, 3);
    engine.options.fontSize = 16;
    expect(engine.options.fontSize).toBe(16);
    engine.options.theme = { ...DARK_TERMINAL_THEME, background: "#000000" };
    expect(engine.options.theme?.background).toBe("#000000");
  });

  it("keeps the viewport on the same lines while output arrives, and returns to bottom on input", async () => {
    const engine = open(20, 3);
    for (let i = 0; i < 10; i++) await writeAndWait(engine, `row${i}\r\n`);
    engine.scrollToLine(2);
    expect(engine.buffer.active.viewportY).toBe(2);
    await writeAndWait(engine, "more\r\nlines\r\n");
    expect(engine.buffer.active.viewportY).toBe(2);
    engine.input("x", true);
    expect(engine.buffer.active.viewportY).toBe(engine.buffer.active.baseY);
    engine.scrollToLine(2);
    await writeAndWait(engine, "\x1b[?1049h");
    expect(engine.raw.getViewportY()).toBe(0);
  });

  it("applies the whole backlog before snapshot and resize", () => {
    const engine = open(40, 6);
    for (let i = 0; i < 400; i++) engine.write(`${"x".repeat(1024)}\r\n`);
    engine.write("THE-END");
    expect(engine.snapshot()).toContain("THE-END");
    for (let i = 0; i < 400; i++) engine.write(`${"y".repeat(1024)}\r\n`);
    engine.write("AFTER");
    engine.resize(50, 6);
    expect(lines(engine).join("\n")).toContain("AFTER");
  });

  // 0.4.0 自带的内核在这组操作里会死循环（coder/ghostty-web#240），卡死整个窗口。
  it("survives width changes over many colours and hyperlinks", () => {
    const engine = open(119, 45);
    const line = (n: number) =>
      `\x1b[38;2;${(n * 31) % 256};${(n >> 8) % 256};22ma\x1b[0m \x1b]8;;https://example.com/${n}\x07link-${n}\x1b]8;;\x07\r\n`;
    for (let n = 0; n < 1000; n++) engine.write(line(n));
    for (const cols of [118, 57, 40, 210, 119]) {
      engine.resize(cols, 45);
      for (let n = 0; n < 250; n++) engine.write(line(n));
    }
    expect(engine.snapshot()).toContain("link-249");
  });

  describe("text input surface", () => {
    function openWithData(cols = 20, rows = 4) {
      const engine = open(cols, rows);
      const sent: string[] = [];
      engine.onData((data) => sent.push(data));
      return { engine, sent, textarea: engine.textarea as HTMLTextAreaElement, root: engine.element as HTMLElement };
    }
    const composition = (type: string, data = "") => new CompositionEvent(type, { data, bubbles: true });
    const key = (init: KeyboardEventInit) => new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });

    it("keeps focus on the textarea, never on the container", () => {
      const { engine, textarea, root } = openWithData();
      expect(document.activeElement).not.toBe(textarea); // open() 不抢焦点
      expect(root.hasAttribute("contenteditable")).toBe(false);
      engine.focus();
      expect(document.activeElement).toBe(textarea);
      textarea.blur();
      root.focus();
      expect(document.activeElement).toBe(textarea);
    });

    it("commits a composition exactly once and leaves nothing behind in the textarea", async () => {
      const { engine, sent, textarea } = openWithData();
      await writeAndWait(engine, "\r\n> abc");
      engine.focus();
      textarea.dispatchEvent(composition("compositionstart"));
      textarea.dispatchEvent(composition("compositionupdate", "sxs"));
      expect(sent).toEqual([]);
      textarea.value = "陕西省";
      textarea.dispatchEvent(new InputEvent("input", { inputType: "insertFromComposition", data: "陕西省", bubbles: true }));
      textarea.dispatchEvent(composition("compositionend", "陕西省"));
      expect(sent).toEqual(["陕西省"]);
      await new Promise((resolve) => setTimeout(resolve, 5));
      expect(textarea.value).toBe("");
    });

    it("sends text inserted without a composition (CJK punctuation, dictation)", () => {
      const { sent, textarea } = openWithData();
      const before = new InputEvent("beforeinput", { inputType: "insertText", data: "，", bubbles: true, cancelable: true });
      textarea.dispatchEvent(before);
      // ghostty-web 自己发送并取消默认行为，浏览器就不会再触发 input。
      expect(before.defaultPrevented).toBe(true);
      expect(sent).toEqual(["，"]);
      expect(textarea.value).toBe("");
    });

    it("sends xterm-compatible keys, after the app had its say", () => {
      const { engine, sent, textarea } = openWithData();
      textarea.dispatchEvent(key({ key: "Tab", code: "Tab", shiftKey: true }));
      expect(sent).toEqual(["\x1b[Z"]);
      engine.attachCustomKeyEventHandler(() => false);
      const event = key({ key: "Tab", code: "Tab", shiftKey: true });
      textarea.dispatchEvent(event);
      expect(sent).toHaveLength(1);
      expect(event.defaultPrevented).toBe(false);
    });

    it("hands the context menu to the app without touching the textarea or focus", () => {
      const { textarea, root } = openWithData();
      const style = textarea.style.cssText;
      const onMenu = vi.fn((event: Event) => event.preventDefault());
      root.parentElement?.addEventListener("contextmenu", onMenu);
      const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: 40, clientY: 12 });
      root.querySelector("canvas")?.dispatchEvent(event);
      expect(onMenu).toHaveBeenCalledTimes(1);
      expect(onMenu.mock.calls[0][0]).toMatchObject({ clientX: 40, clientY: 12, button: 2 });
      expect(event.defaultPrevented).toBe(true);
      expect(textarea.style.cssText).toBe(style);
      expect(document.activeElement).not.toBe(textarea);
    });

    it("pastes with carriage returns", () => {
      const { engine, sent } = openWithData();
      engine.paste("a\r\nb\nc");
      expect(sent).toEqual(["a\rb\rc"]);
    });

    it("never touches the system clipboard on click or drag, and a click selects nothing", async () => {
      const { engine, root } = openWithData();
      await writeAndWait(engine, "hello world");
      const writeText = vi.fn(async () => {});
      vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
      const canvas = root.querySelector("canvas") as HTMLCanvasElement;
      const cell = engine.getCellSize()?.width ?? 0;
      const mouse = (type: string, x: number) => {
        const event = new MouseEvent(type, { bubbles: true, button: 0 });
        Object.defineProperties(event, { offsetX: { value: x }, offsetY: { value: 1 } });
        canvas.dispatchEvent(event);
      };
      try {
        mouse("mousedown", 1);
        mouse("mouseup", 1);
        expect(engine.getSelection()).toBe("");
        mouse("mousedown", 1);
        mouse("mousemove", cell * 4 + 1);
        mouse("mouseup", cell * 4 + 1);
        expect(engine.getSelection()).toBe("hello");
        expect(writeText).not.toHaveBeenCalled();
      } finally {
        vi.unstubAllGlobals();
      }

      const copy = new Event("copy", { bubbles: true, cancelable: true });
      const setData = vi.fn();
      Object.defineProperty(copy, "clipboardData", { value: { setData } });
      engine.textarea?.dispatchEvent(copy);
      expect(setData).toHaveBeenCalledWith("text/plain", "hello");
      expect(copy.defaultPrevented).toBe(true);
    });

    it("removes everything it added to the host on dispose", () => {
      const { engine, root } = openWithData();
      const host = root.parentElement as HTMLElement;
      engine.dispose();
      expect(host.childElementCount).toBe(0);
      expect(host.hasAttribute("contenteditable")).toBe(false);
      expect(host.hasAttribute("tabindex")).toBe(false);
    });
  });
});
