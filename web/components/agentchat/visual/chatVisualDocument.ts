// Agent Chat 内嵌预览的 iframe 文档。内容是模型输出，可能夹带不可信文本，所以：
// - 只有 CHAT_VISUAL_BRIDGE 这一段固定脚本能跑（CSP 只认它的哈希），模型写的脚本一律不执行。
//   Windows 的 WebView2 会把 Tauri 初始化脚本（含 IPC 入口）注入所有子 frame，
//   放开模型脚本就等于把 IPC 递到它手上。
// - srcdoc 会继承主窗口 CSP，因此同一个哈希也要写进 tauri.conf.json 的 script-src。
// - 正式版主窗口的 style-src 带 nonce，`unsafe-inline` 失效，`<style>` 与 style 属性
//   在继承后会被拦；所以样式都抽出来交给 bridge 经 CSSOM 应用（不受 CSP 限制）。
import { sandboxFrameCsp } from "@/lib/sandboxFrame";

export const CHAT_VISUAL_MESSAGE = "cc-panes:chat-visual-height";
export const CHAT_VISUAL_MAX_REPORTED_HEIGHT = 100_000;

/** 改动这段脚本后要同步 CHAT_VISUAL_BRIDGE_HASH 与 tauri.conf.json（测试会校验）。 */
export const CHAT_VISUAL_BRIDGE = `(() => {
  const root = document.documentElement;
  const frameId = root.dataset.frameId;
  const post = window.parent.postMessage.bind(window.parent);
  const css = JSON.parse(document.getElementById("cc-panes-css").textContent);
  try {
    document.adoptedStyleSheets = css.map((text) => {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(text);
      return sheet;
    });
  } catch {
    for (const text of css) {
      const style = document.createElement("style");
      style.textContent = text;
      document.head.append(style);
    }
  }
  const block = (event) => event.preventDefault();
  for (const name of ["submit", "dragover", "drop"]) window.addEventListener(name, block, true);
  window.addEventListener("click", (event) => {
    if (event.target instanceof Element && event.target.closest("a, area")) block(event);
  }, true);
  window.addEventListener("DOMContentLoaded", () => {
    for (const element of root.querySelectorAll("[data-cc-panes-style]")) {
      element.style.cssText = element.getAttribute("data-cc-panes-style");
    }
    const body = root.querySelector("body");
    let last = -1;
    const report = () => {
      const height = Math.ceil(Math.max(body.getBoundingClientRect().height, body.scrollHeight));
      if (height === last) return;
      last = height;
      post({ type: "cc-panes:chat-visual-height", frameId, height }, "*");
    };
    new ResizeObserver(report).observe(body);
    report();
  });
})();`;

export const CHAT_VISUAL_BRIDGE_HASH = "'sha256-6YbxXj7XNN3Q9a6tJ9Jd/k6gV8blHSvKsOT+nPGYpa4='";

const BASE_CSS = `*{box-sizing:border-box}
html{color:var(--app-text-primary);background:var(--app-content);font:14px/1.6 Inter,system-ui,sans-serif}
body{margin:0;padding:12px;display:flow-root;overflow-wrap:break-word}
button,input,select,textarea{font:inherit}
img{max-width:100%}
svg[viewBox]{max-width:100%;height:auto}
svg text:not([fill]){fill:currentColor}
table{border-collapse:collapse}
th,td{padding:.4em .8em;border-bottom:1px solid var(--app-border);text-align:left}`;

// noscript / template 之类要整个去掉：它们在 DOMParser（脚本关）与 iframe（脚本开）里
// 解析结果不同，留着会让清洗后的内容重新长出标签。
const DROPPED_ELEMENTS = new Set([
  "script", "noscript", "template", "iframe", "frame", "frameset", "fencedframe", "object",
  "embed", "applet", "portal", "link", "meta", "base", "title", "noembed", "noframes",
  "xmp", "plaintext", "annotation-xml",
]);
const ANIMATION_ELEMENTS = new Set(["animate", "set", "animatetransform", "animatemotion"]);
const URL_ATTRIBUTES = new Set([
  "href", "xlink:href", "src", "srcset", "imagesrcset", "action", "formaction", "ping",
  "poster", "background", "data", "cite", "longdesc", "manifest",
]);
const DROPPED_ATTRIBUTES = new Set(["autofocus", "nonce", "target", "download", "style"]);

export interface SanitizedVisual {
  body: string;
  css: string[];
  /** 被去掉的脚本 / 外部资源，界面据此说明「为什么少了东西」。 */
  removedScripts: boolean;
  removedRemote: boolean;
}

const REMOTE_CSS = /@import|url\(\s*["']?\s*(?:https?:)?\/\//i;

function cleanAttributes(element: Element, result: SanitizedVisual) {
  const tag = element.localName.toLowerCase();
  const style = element.getAttribute("style");
  for (const { name, value } of Array.from(element.attributes)) {
    const key = name.toLowerCase();
    if (key.startsWith("on")) {
      result.removedScripts = true;
      element.removeAttribute(name);
    } else if (DROPPED_ATTRIBUTES.has(key) || key.startsWith("data-tauri")) {
      element.removeAttribute(name);
    } else if (URL_ATTRIBUTES.has(key)) {
      const isLink = tag === "a" || tag === "area";
      if (!isLink && /^\s*(?:#|data:image\/)/i.test(value) && !/srcset$/.test(key)) continue;
      if (!isLink && /^\s*(?:https?:)?\/\//i.test(value)) result.removedRemote = true;
      element.removeAttribute(name);
    }
  }
  if (style) {
    if (REMOTE_CSS.test(style)) result.removedRemote = true;
    element.setAttribute("data-cc-panes-style", style);
  }
}

function parseAndClean(source: string, result: SanitizedVisual): string {
  const parsed = new DOMParser().parseFromString(source, "text/html");
  for (const element of Array.from(parsed.querySelectorAll("*"))) {
    const tag = element.localName.toLowerCase();
    if (tag === "style") {
      const text = element.textContent ?? "";
      if (REMOTE_CSS.test(text)) result.removedRemote = true;
      if (text.trim()) result.css.push(text);
      element.remove();
    } else if (DROPPED_ELEMENTS.has(tag)) {
      if (tag === "script") result.removedScripts = true;
      if (tag === "link" || tag === "iframe") result.removedRemote = true;
      element.remove();
    } else if (
      ANIMATION_ELEMENTS.has(tag)
      && /href|^on|^style$/i.test(element.getAttribute("attributeName") ?? "")
    ) {
      element.remove();
    } else {
      cleanAttributes(element, result);
    }
  }
  return parsed.body?.outerHTML ?? "";
}

/**
 * 清洗模型给的 HTML / SVG。返回 null = 清洗后重新解析仍会变（畸形嵌套），按不安全处理。
 * 这是 CSP 之外的第二层：主要防自跳转（meta refresh、链接）和外部请求。
 */
export function sanitizeVisual(source: string): SanitizedVisual | null {
  const result: SanitizedVisual = { body: "", css: [], removedScripts: false, removedRemote: false };
  let html = parseAndClean(source, result);
  for (let round = 0; round < 3; round += 1) {
    const again = parseAndClean(html, result);
    if (again === html) return { ...result, body: html };
    html = again;
  }
  return null;
}

export function hasVisibleContent(visual: SanitizedVisual): boolean {
  const body = new DOMParser().parseFromString(visual.body, "text/html").body;
  return body.children.length > 0 || Boolean(body.textContent?.trim());
}

export function buildChatVisualSrcDoc(
  visual: SanitizedVisual,
  options: { frameId: string; themeCss: string; isDark: boolean },
): string {
  const scheme = options.isDark ? "dark" : "light";
  const css = JSON.stringify([`:root{${options.themeCss}color-scheme:${scheme}}\n${BASE_CSS}`, ...visual.css])
    .replace(/</g, "\\u003c");
  return `<!doctype html>
<html data-frame-id="${options.frameId}" data-theme="${scheme}">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${sandboxFrameCsp(CHAT_VISUAL_BRIDGE_HASH)}">
<script type="application/json" id="cc-panes-css">${css}</script>
<script>${CHAT_VISUAL_BRIDGE}</script>
</head>
${visual.body}
</html>`;
}

/** 只认本 frame 发来的、格式完整且数值在界内的高度；其余一律忽略。 */
export function readHeightMessage(
  event: Pick<MessageEvent, "source" | "origin" | "data">,
  frameWindow: Window | null | undefined,
  frameId: string,
): number | null {
  if (!frameWindow || event.source !== frameWindow || event.origin !== "null") return null;
  const data = event.data as { type?: unknown; frameId?: unknown; height?: unknown } | null;
  if (!data || typeof data !== "object") return null;
  if (data.type !== CHAT_VISUAL_MESSAGE || data.frameId !== frameId) return null;
  const { height } = data;
  if (typeof height !== "number" || !Number.isFinite(height)) return null;
  return height >= 0 && height <= CHAT_VISUAL_MAX_REPORTED_HEIGHT ? height : null;
}
