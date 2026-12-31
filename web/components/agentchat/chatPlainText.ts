// 消息 → 纯文本：查找和朗读共用。Markdown 走与 ChatMarkdown 同一个解析器，
// 查找在未渲染的回合里数出来的匹配，才能和渲染后 DOM 里的第 N 处一一对上。
import type { Nodes, Root } from "hast";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { normalizeWindowsLinkDestinations } from "./ChatMarkdown";
import { isRenderedFence } from "./visual/chatVisualSource";

/** 块之间的分隔符：不是空白字符，一次匹配不会跨段落。 */
export const BLOCK_BREAK = "\u0000";

const BLOCK_TAGS = new Set([
  "blockquote", "dd", "div", "dl", "dt", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "li", "ol", "p", "pre",
  "section", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
]);

export const isBlockTag = (tag: string): boolean => BLOCK_TAGS.has(tag.toLowerCase());

function parseMarkdown(source: string): Root {
  let captured: Root = { type: "root", children: [] };
  // ReactMarkdown 是不带 hooks 的同步函数；末位插件取走语法树并清空，省掉生成元素。
  const capture = () => (tree: Root): Root => {
    captured = tree;
    return { type: "root", children: [] };
  };
  ReactMarkdown({ children: source, remarkPlugins: [remarkGfm], rehypePlugins: [capture] });
  return captured;
}

export function markdownPlainText(text: string, { skipCodeBlocks = false } = {}): string {
  const source = normalizeWindowsLinkDestinations(text);
  let out = "";
  const visit = (node: Nodes) => {
    if (node.type === "text" || (node.type as string) === "raw") {
      out += (node as { value: string }).value;
      return;
    }
    if (!("children" in node)) return;
    const block = node.type === "element" && isBlockTag(node.tagName);
    if (block) out += BLOCK_BREAK;
    // 画成图的围栏在界面上没有源码可看，不算正文。
    const skipped = node.type === "element" && node.tagName === "pre" && (skipCodeBlocks || isRenderedFence(node, source));
    if (!skipped) node.children.forEach(visit);
    if (block) out += BLOCK_BREAK;
  };
  visit(parseMarkdown(source));
  return out;
}
