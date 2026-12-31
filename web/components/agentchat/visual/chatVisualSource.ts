// 从聊天 markdown 的代码围栏判断「能不能预览、要不要自动预览」。
import type { Element, ElementContent } from "hast";

/** 预览源码上限；再大就只给代码。 */
export const CHAT_VISUAL_MAX_BYTES = 256 * 1024;

export type ChatFenceKind =
  /** 专用围栏：写完即内嵌渲染。 */
  | "auto"
  /** 普通 html / svg 代码：默认是代码，给「预览」按钮。 */
  | "manual"
  | "mermaid"
  | null;

export function fenceKind(language: string): ChatFenceKind {
  switch (language.toLowerCase()) {
    case "html-preview":
    case "svg-preview":
      return "auto";
    case "html":
    case "svg":
      return "manual";
    case "mermaid":
      return "mermaid";
    default:
      return null;
  }
}

function hastText(node: Element | ElementContent): string {
  if (node.type === "text") return node.value;
  return "children" in node ? node.children.map(hastText).join("") : "";
}

/** `<pre>` 里的语言与源码；没有 language- class（缩进代码、无语言围栏）返回空语言。 */
export function readFence(pre: Element | undefined): { language: string; code: string } {
  const code = pre?.children.find(
    (child): child is Element => child.type === "element" && child.tagName === "code",
  );
  const classes = code?.properties.className;
  const language = (Array.isArray(classes) ? classes : [])
    .map(String)
    .find((name) => name.startsWith("language-"))
    ?.slice("language-".length) ?? "";
  return { language, code: code ? hastText(code).replace(/\n$/, "") : "" };
}

/**
 * 围栏是否已经写完。`source` 必须是喂给 ReactMarkdown 的同一份文本（按 offset 取）。
 * 流式中最后一行刚好是 ``` 时还可能继续长（```js 是正文），要等到换行才算数。
 */
export function isFenceClosed(pre: Element | undefined, source: string, streaming: boolean): boolean {
  const start = pre?.position?.start.offset;
  const end = pre?.position?.end.offset;
  if (start === undefined || end === undefined) return false;
  const lines = source.slice(start, end).split(/\r\n|\r|\n/);
  const opening = /^(`{3,}|~{3,})/.exec(lines[0])?.[1];
  if (!opening || lines.length < 2) return false;
  // 列表 / 引用里的围栏行首带缩进或 `>`。
  const closing = /^[\s>]*(`{3,}|~{3,})[ \t]*$/.exec(lines[lines.length - 1])?.[1];
  if (!closing || closing[0] !== opening[0] || closing.length < opening.length) return false;
  return !streaming || /^[ \t]*[\r\n]/.test(source.slice(end));
}

/** 写完后默认显示成图的围栏（mermaid、html-preview、svg-preview）；普通 html / svg 默认显示代码，不算。 */
export function isRenderedFence(pre: Element, source: string): boolean {
  const { language, code } = readFence(pre);
  const kind = fenceKind(language);
  return (kind === "auto" || kind === "mermaid") && Boolean(code.trim()) && isFenceClosed(pre, source, false);
}
