import { describe, expect, it, vi } from "vitest";
import { parseCsiParams, VtSequenceHooks } from "./vtSequenceHooks";

describe("parseCsiParams", () => {
  it("matches xterm.js param shapes", () => {
    expect(parseCsiParams("")).toEqual([0]);
    expect(parseCsiParams("6")).toEqual([6]);
    expect(parseCsiParams("1;;3")).toEqual([1, 0, 3]);
    expect(parseCsiParams("38:2:10:20:30")).toEqual([[38, 2, 10, 20, 30]]);
  });
});

describe("VtSequenceHooks", () => {
  it("passes data through untouched without handlers", () => {
    const hooks = new VtSequenceHooks();
    const data = "a\x1b[6nb\x1b]11;?\x07";
    expect(hooks.process(data)).toBe(data);
  });

  it("dispatches CSI with prefix and strips handled sequences", () => {
    const hooks = new VtSequenceHooks();
    const plain = vi.fn(() => true);
    const priv = vi.fn(() => true);
    hooks.registerCsiHandler({ final: "n" }, plain);
    hooks.registerCsiHandler({ prefix: "?", final: "n" }, priv);
    expect(hooks.process("x\x1b[6ny\x1b[?6nz")).toBe("xyz");
    expect(plain).toHaveBeenCalledWith([6]);
    expect(priv).toHaveBeenCalledWith([6]);
  });

  it("keeps unhandled CSI and other sequences in order", () => {
    const hooks = new VtSequenceHooks();
    hooks.registerCsiHandler({ final: "n" }, () => false);
    const data = "\x1b[31mred\x1b[0m\x1b[5n\x1b[2J";
    expect(hooks.process(data)).toBe(data);
  });

  it("runs later handlers first and falls back on false", () => {
    const hooks = new VtSequenceHooks();
    const order: string[] = [];
    hooks.registerCsiHandler({ final: "c" }, () => {
      order.push("first");
      return true;
    });
    const second = hooks.registerCsiHandler({ final: "c" }, () => {
      order.push("second");
      return false;
    });
    expect(hooks.process("\x1b[c")).toBe("");
    expect(order).toEqual(["second", "first"]);
    second.dispose();
    order.length = 0;
    hooks.process("\x1b[c");
    expect(order).toEqual(["first"]);
  });

  it("distinguishes intermediates", () => {
    const hooks = new VtSequenceHooks();
    const handler = vi.fn(() => true);
    hooks.registerCsiHandler({ intermediates: "$", final: "p" }, handler);
    expect(hooks.process("\x1b[2004$p\x1b[2004p")).toBe("\x1b[2004p");
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("reassembles sequences split across chunks", () => {
    const hooks = new VtSequenceHooks();
    const handler = vi.fn(() => true);
    hooks.registerCsiHandler({ prefix: "?", final: "u" }, handler);
    expect(hooks.process("ab\x1b")).toBe("ab");
    expect(hooks.pendingLength).toBe(1);
    expect(hooks.process("[?")).toBe("");
    expect(hooks.process("uc")).toBe("c");
    expect(handler).toHaveBeenCalledWith([0]);
    expect(hooks.pendingLength).toBe(0);
  });

  it("flushes a split unhandled sequence intact", () => {
    const hooks = new VtSequenceHooks();
    hooks.registerCsiHandler({ final: "n" }, () => true);
    expect(hooks.process("\x1b[3")).toBe("");
    expect(hooks.process("1mX")).toBe("\x1b[31mX");
  });

  it("captures OSC payload for BEL and ST terminators", () => {
    const hooks = new VtSequenceHooks();
    const handler = vi.fn(() => true);
    hooks.registerOscHandler(11, handler);
    expect(hooks.process("a\x1b]11;?\x07b\x1b]11;rgb:00/00/00\x1b\\c")).toBe("abc");
    expect(handler.mock.calls).toEqual([["?"], ["rgb:00/00/00"]]);
  });

  it("captures OSC split across chunks including the ST", () => {
    const hooks = new VtSequenceHooks();
    const handler = vi.fn(() => true);
    hooks.registerOscHandler(4, handler);
    expect(hooks.process("\x1b]4")).toBe("");
    expect(hooks.process(";1;?\x1b")).toBe("");
    expect(hooks.process("\\done")).toBe("done");
    expect(handler).toHaveBeenCalledWith("1;?");
  });

  it("streams unregistered OSC without buffering", () => {
    const hooks = new VtSequenceHooks();
    hooks.registerOscHandler(11, () => true);
    expect(hooks.process("\x1b]52;c;aGVs")).toBe("\x1b]52;c;aGVs");
    expect(hooks.pendingLength).toBe(0);
    expect(hooks.process("bG8=\x07\x1b]11;?\x07")).toBe("bG8=\x07");
  });

  it("passes unhandled OSC through verbatim", () => {
    const hooks = new VtSequenceHooks();
    hooks.registerOscHandler(10, () => false);
    expect(hooks.process("\x1b]10;?\x1b\\")).toBe("\x1b]10;?\x1b\\");
  });

  it("does not interpret sequences inside DCS / APC strings", () => {
    const hooks = new VtSequenceHooks();
    const handler = vi.fn(() => true);
    hooks.registerCsiHandler({ final: "n" }, handler);
    const dcs = "\x1bPq\x1b[6n#data\x1b\\";
    expect(hooks.process(dcs)).toBe(dcs);
    expect(handler).not.toHaveBeenCalled();
    expect(hooks.process("\x1b[6n")).toBe("");
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("isolates handler exceptions", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const hooks = new VtSequenceHooks();
    hooks.registerCsiHandler({ final: "n" }, () => {
      throw new Error("boom");
    });
    expect(hooks.process("\x1b[6n")).toBe("\x1b[6n");
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });

  it("handles CJK and emoji text around sequences", () => {
    const hooks = new VtSequenceHooks();
    hooks.registerCsiHandler({ final: "n" }, () => true);
    const cjk = String.fromCodePoint(0x4e2d, 0x6587, 0x1f600);
    expect(hooks.process(`${cjk}\x1b[6n${cjk}`)).toBe(cjk + cjk);
  });

  it("flushes preceding text to the sink before running a handler", () => {
    const hooks = new VtSequenceHooks();
    const sunk: string[] = [];
    const seenAtDispatch: string[] = [];
    hooks.registerCsiHandler({ final: "n" }, () => {
      seenAtDispatch.push(sunk.join(""));
      return true;
    });
    hooks.registerOscHandler(11, () => {
      seenAtDispatch.push(sunk.join(""));
      return false;
    });
    const rest = hooks.process("abc\x1b[6ndef\x1b]11;?\x07ghi", (text) => sunk.push(text));
    expect(seenAtDispatch).toEqual(["abc", "abcdef"]);
    expect(sunk.join("") + rest).toBe("abcdef\x1b]11;?\x07ghi");
  });

  it("reset drops a pending partial sequence", () => {
    const hooks = new VtSequenceHooks();
    hooks.registerCsiHandler({ final: "n" }, () => true);
    hooks.process("\x1b[");
    hooks.reset();
    expect(hooks.process("6n")).toBe("6n");
  });

  it("gives the same result for whole chunks (fast path) and one character at a time", () => {
    const pieces = [
      "text", "中文😀", "\r\n", "\x1b[0m", "\x1b[38;2;1;2;3m", "\x1b[12;4H", "\x1b[K", "\x1b[6n", "\x1b[?6n", "\x1b[c",
      "\x1b[>1u", "\x1b[?25l", "\x1b]11;?\x07", "\x1b]11;?\x1b\\", "\x1b]0;title\x07", "\x1b]8;;http://a\x1b\\", "\x1bPq#0\x1b\\",
      "\x1b[1\x1b[6n", "\x1b[3\x18", "\x1b\x1b[6n", "\x1b7", "\x1b", "\x1b[", "\x1b[1;", `\x1b[${"1;".repeat(200)}m`,
    ];
    let seed = 7;
    const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
    const run = (chunks: string[]) => {
      const hooks = new VtSequenceHooks();
      const calls: string[] = [];
      for (const id of [{ final: "n" }, { prefix: "?", final: "n" }, { final: "c" }, { prefix: ">", final: "u" }]) {
        hooks.registerCsiHandler(id, (params) => (calls.push(`${id.prefix ?? ""}${id.final}:${JSON.stringify(params)}`), id.final !== "c"));
      }
      hooks.registerOscHandler(11, (data) => (calls.push(`osc:${data}`), true));
      return { out: chunks.map((chunk) => hooks.process(chunk)).join(""), calls, pending: hooks.pendingLength };
    };
    for (let round = 0; round < 300; round++) {
      const data = Array.from({ length: 12 }, () => pieces[Math.floor(random() * pieces.length)]).join("");
      expect(run([data]), JSON.stringify(data)).toEqual(run(data.split("")));
    }
  });
});
