import { describe, expect, it } from "vitest";
import { encodeXtermCompatibleKey, localScrollDirection } from "./ghosttyKeys";

const NONE = { shiftKey: false, ctrlKey: false, altKey: false, metaKey: false, keyCode: 65 };
const CONTEXT = { applicationCursor: false, isMac: true };
type Mods = Partial<typeof NONE>;
const encode = (key: string, mods: Mods = {}, context: Partial<typeof CONTEXT> = {}) =>
  encodeXtermCompatibleKey({ key, ...NONE, ...mods }, { ...CONTEXT, ...context });

describe("encodeXtermCompatibleKey", () => {
  // 期望值取自真 Chrome 里 xterm 对同一按键的输出。
  it.each<[string, Mods, string]>([
    ["Tab", {}, "\t"],
    ["Tab", { shiftKey: true }, "\x1b[Z"],
    ["Tab", { ctrlKey: true }, "\t"],
    ["Enter", { ctrlKey: true }, "\r"],
    ["Enter", { altKey: true }, "\x1b\r"],
    ["Escape", { ctrlKey: true }, "\x1b"],
    ["Home", { shiftKey: true }, "\x1b[1;2H"],
    ["End", { ctrlKey: true }, "\x1b[1;5F"],
    ["Delete", { shiftKey: true }, "\x1b[3;2~"],
    ["F1", { shiftKey: true }, "\x1b[1;2P"],
    ["F5", { shiftKey: true }, "\x1b[15;2~"],
    ["[", { ctrlKey: true }, "\x1b"],
    ["_", { ctrlKey: true, shiftKey: true }, "\x1f"],
    ["A", { ctrlKey: true, shiftKey: true }, ""],
  ])("%s %o → %j", (key, mods, expected) => {
    expect(encode(key, mods)).toBe(expected);
  });

  it("follows application cursor mode for Home / End", () => {
    expect(encode("Home")).toBe("\x1b[H");
    expect(encode("Home", {}, { applicationCursor: true })).toBe("\x1bOH");
    expect(encode("End", {}, { applicationCursor: true })).toBe("\x1bOF");
  });

  it("types Option characters on macOS only", () => {
    expect(encode("å", { altKey: true })).toBe("å");
    expect(encode("a", { altKey: true }, { isMac: false })).toBeNull();
    expect(encode(" ", { altKey: true, keyCode: 32 })).toBeNull();
  });

  it("leaves everything else to ghostty-web", () => {
    expect(encode("a")).toBeNull();
    expect(encode("c", { ctrlKey: true })).toBeNull();
    expect(encode("ArrowUp")).toBeNull();
    expect(encode("F5")).toBeNull();
    expect(encode("Tab", { metaKey: true })).toBeNull();
  });
});

describe("localScrollDirection", () => {
  it("only claims plain Shift+PageUp / PageDown", () => {
    expect(localScrollDirection({ key: "PageUp", ...NONE, shiftKey: true })).toBe(-1);
    expect(localScrollDirection({ key: "PageDown", ...NONE, shiftKey: true })).toBe(1);
    expect(localScrollDirection({ key: "PageUp", ...NONE })).toBe(0);
    expect(localScrollDirection({ key: "PageUp", ...NONE, shiftKey: true, ctrlKey: true })).toBe(0);
  });
});
