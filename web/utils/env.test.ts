import { describe, it, expect } from "vitest";
import { parseEnvLines, formatEnvLines } from "./env";

describe("parseEnvLines", () => {
  it.each<[string, string, Record<string, string>]>([
    [
      "多行 KEY=VALUE 解析为键值对",
      "HOST=localhost\nPORT=3000\nDEBUG=true",
      { HOST: "localhost", PORT: "3000", DEBUG: "true" },
    ],
    ["空字符串返回空对象", "", {}],
    ["仅空白字符返回空对象", "   \n  \n  ", {}],
    ["无等号的行被忽略", "VALID=value\ninvalid_line\nANOTHER=ok", { VALID: "value", ANOTHER: "ok" }],
    ["值中含等号 - 只在第一个等号处分割", "KEY=a=b=c", { KEY: "a=b=c" }],
    ["键值两端空格被 trim", "  KEY  =  value  ", { KEY: "value" }],
    ["混合场景：空行、无等号行、正常行", "\nFOO=bar\n\nno-equals\nBAZ=qux\n", { FOO: "bar", BAZ: "qux" }],
    ["等号开头的行被忽略（idx === 0，不大于 0）", "=value\nKEY=ok", { KEY: "ok" }],
    ["单行解析", "SINGLE=val", { SINGLE: "val" }],
  ])("%s", (_label, text, expected) => {
    expect(parseEnvLines(text)).toEqual(expected);
  });
});

describe("formatEnvLines", () => {
  it.each<[string, Record<string, string>, string]>([
    // 对象属性顺序在现代 JS 引擎中按插入顺序
    ["键值对格式化为多行文本", { A: "1", B: "2" }, "A=1\nB=2"],
    ["空对象返回空字符串", {}, ""],
    ["单个键值对", { KEY: "value" }, "KEY=value"],
    ["值中包含等号", { KEY: "a=b" }, "KEY=a=b"],
    ["值为空字符串", { EMPTY: "" }, "EMPTY="],
  ])("%s", (_label, env, expected) => {
    expect(formatEnvLines(env)).toBe(expected);
  });
});
