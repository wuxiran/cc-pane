// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { createHash } from "node:crypto";
// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  buildChatVisualSrcDoc,
  CHAT_VISUAL_BRIDGE,
  CHAT_VISUAL_BRIDGE_HASH,
  CHAT_VISUAL_MESSAGE,
  hasVisibleContent,
  readHeightMessage,
  sanitizeVisual,
} from "./chatVisualDocument";

const clean = (source: string) => sanitizeVisual(source)!;

describe("bridge script hash", () => {
  it("matches the script and is allowed by the desktop CSP the frame inherits", () => {
    const hash = `'sha256-${createHash("sha256").update(CHAT_VISUAL_BRIDGE).digest("base64")}'`;
    expect(CHAT_VISUAL_BRIDGE_HASH).toBe(hash);
    const config = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
    const scriptSrc = (config.app.security.csp as string).split(";").find((part) => part.trim().startsWith("script-src"))!;
    expect(scriptSrc).toContain(hash);
    expect(scriptSrc).not.toContain("'unsafe-inline'");
  });
});

describe("sanitizeVisual", () => {
  it("drops scripts, handlers and everything that can navigate or embed", () => {
    const result = clean(`<div onclick="x()">ok</div><script>x()</script>
      <meta http-equiv="refresh" content="0;url=https://evil.test"><base href="https://evil.test">
      <iframe src="https://evil.test"></iframe><object data="x"></object><embed src="x"><link rel="stylesheet" href="https://evil.test/a.css">
      <a href="https://evil.test" ping="https://evil.test" target="_blank">link</a>
      <form action="https://evil.test"><button formaction="https://evil.test">go</button></form>
      <input autofocus><div data-tauri-drag-region>drag</div>`);
    expect(result.body).not.toMatch(/evil|<script|<meta|<base|<iframe|<object|<embed|<link|onclick|autofocus|tauri/i);
    expect(result.body).toContain("ok");
    expect(result.body).toContain("link");
    expect(result.removedScripts).toBe(true);
    expect(result.removedRemote).toBe(true);
  });

  it("does not let noscript / template smuggle markup past the scripting-disabled parser", () => {
    for (const source of [
      '<noscript><p title="</noscript><meta http-equiv=refresh content=0;url=//evil.test>"></noscript>hi',
      '<template><meta http-equiv="refresh" content="0;url=//evil.test"></template>hi',
      '<svg><style><img title="</style><meta http-equiv=refresh content=0;url=//evil.test>"></style></svg>hi',
    ]) {
      const reparsed = new DOMParser().parseFromString(sanitizeVisual(source)?.body ?? "", "text/html");
      expect(reparsed.querySelector("meta, noscript, template")).toBeNull();
    }
  });

  it("keeps local references and data images, removes remote ones", () => {
    const result = clean('<svg viewBox="0 0 1 1"><use href="#a"/><image href="https://evil.test/a.png"/></svg><img src="data:image/png;base64,AA"><img src="//evil.test/a.png" srcset="https://evil.test/b.png 2x">');
    expect(result.body).toContain('href="#a"');
    expect(result.body).toContain('viewBox="0 0 1 1"');
    expect(result.body).toContain("data:image/png;base64,AA");
    expect(result.body).not.toContain("evil");
    expect(result.removedRemote).toBe(true);
  });

  it("removes SMIL that rewrites links and keeps ordinary animation", () => {
    const result = clean('<svg><a><set attributeName="xlink:href" to="javascript:1"/></a><circle r="1"><animate attributeName="r" to="3"/></circle></svg>');
    expect(result.body).not.toContain("<set");
    expect(result.body).toContain("<animate");
  });

  it("moves styles out for the bridge, including those of a full document", () => {
    const result = clean('<!doctype html><html><head><title>T</title><style>.a{color:red}</style></head><body style="padding:0"><p class="a" style="color:blue">x</p></body></html>');
    expect(result.css).toEqual([".a{color:red}"]);
    expect(result.body).toMatch(/^<body data-cc-panes-style="padding:0">/);
    expect(result.body).toContain('data-cc-panes-style="color:blue"');
    expect(result.body).not.toMatch(/ style=|<style/);
    expect(result.removedRemote).toBe(false);
  });

  it("recognises content with nothing to show", () => {
    expect(hasVisibleContent(clean("<script>1</script>"))).toBe(false);
    expect(hasVisibleContent(clean("<svg></svg>"))).toBe(true);
    expect(hasVisibleContent(clean("hello"))).toBe(true);
  });
});

describe("buildChatVisualSrcDoc", () => {
  it("allows only the bridge script and keeps model CSS from closing its data block", () => {
    const html = buildChatVisualSrcDoc(
      { body: "<body>x</body>", css: ["</script><script>alert(1)</script>"], removedScripts: false, removedRemote: false },
      { frameId: "f1", themeCss: "--app-content:#000;", isDark: true },
    );
    const csp = /Content-Security-Policy" content="([^"]+)"/.exec(html)![1];
    expect(csp).toContain("default-src 'none'");
    expect(csp).toContain(`script-src ${CHAT_VISUAL_BRIDGE_HASH};`);
    expect(csp).toContain("connect-src 'none'");
    expect(html).not.toContain("<script>alert");
    expect(html.match(/<script/g)).toHaveLength(2);
    expect(html).toContain("color-scheme:dark");
  });
});

describe("readHeightMessage", () => {
  const frame = {} as Window;
  const event = (data: unknown, overrides: object = {}) => ({ source: frame, origin: "null", data, ...overrides });
  const good = { type: CHAT_VISUAL_MESSAGE, frameId: "f1", height: 300 };

  it("accepts a well-formed height from its own frame", () => {
    expect(readHeightMessage(event(good), frame, "f1")).toBe(300);
  });

  it.each([
    ["another window", event(good, { source: {} })],
    ["a real origin", event(good, { origin: "https://evil.test" })],
    ["another type", event({ ...good, type: "x" })],
    ["another frame id", event({ ...good, frameId: "f2" })],
    ["a string height", event({ ...good, height: "300" })],
    ["NaN", event({ ...good, height: Number.NaN })],
    ["a negative height", event({ ...good, height: -1 })],
    ["an absurd height", event({ ...good, height: 1e9 })],
    ["no data", event(null)],
  ])("ignores %s", (_name, message) => {
    expect(readHeightMessage(message as MessageEvent, frame, "f1")).toBeNull();
  });
});
