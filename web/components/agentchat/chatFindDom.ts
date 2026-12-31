// 对话内查找的 DOM 侧：把匹配换成 Range、高亮、滚动。
// 高亮用 CSS Custom Highlight API，不改 React 管着的节点；旧 WebView 没有时只给当前匹配所在的块描边。
import { BLOCK_BREAK, isBlockTag } from "./chatPlainText";

export const FIND_ID_ATTR = "data-chat-find-id";
/** 查找不看的子树：画成图的围栏、预览块自己的按钮文字。计数侧见 chatPlainText。 */
const SKIPPED = "style, script, svg, [data-chat-find-skip]";
const FALLBACK_ATTR = "data-chat-find-active";
const ALL = "agent-chat-find";
const ACTIVE = "agent-chat-find-active";

/** 已渲染的可查找文本，按条目 id 归组（计划等一条对应多个节点）。 */
export function renderedFindElements(root: HTMLElement): Map<string, HTMLElement[]> {
  const byId = new Map<string, HTMLElement[]>();
  for (const element of root.querySelectorAll<HTMLElement>(`[${FIND_ID_ATTR}]`)) {
    const id = element.getAttribute(FIND_ID_ATTR) ?? "";
    const list = byId.get(id);
    if (list) list.push(element);
    else byId.set(id, [element]);
  }
  return byId;
}

export function collectFindRanges(elements: readonly HTMLElement[], pattern: RegExp): Range[] {
  let text = "";
  const nodes: { node: Text; start: number }[] = [];
  const visit = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      nodes.push({ node: node as Text, start: text.length });
      text += (node as Text).data;
      return;
    }
    const block = isBlockTag(node.nodeName);
    // 围栏在计数侧是一个空块，这里同样留下分隔，免得前后文字连成一处匹配。
    if (node instanceof Element && node.matches(SKIPPED)) {
      if (node.hasAttribute("data-chat-find-skip")) text += BLOCK_BREAK;
      return;
    }
    if (block) text += BLOCK_BREAK;
    for (let child = node.firstChild; child; child = child.nextSibling) visit(child);
    if (block) text += BLOCK_BREAK;
  };
  for (const element of elements) {
    visit(element);
    text += BLOCK_BREAK;
  }

  const ranges: Range[] = [];
  let from = 0;
  for (const match of text.matchAll(pattern)) {
    const start = match.index;
    const end = start + match[0].length;
    while (nodes[from].start + nodes[from].node.length <= start) from += 1;
    let to = from;
    while (nodes[to].start + nodes[to].node.length < end) to += 1;
    const range = document.createRange();
    range.setStart(nodes[from].node, start - nodes[from].start);
    range.setEnd(nodes[to].node, end - nodes[to].start);
    ranges.push(range);
  }
  return ranges;
}

// 高亮表是整个页面共用的：分屏里两个对话同时查找时各记各的，再合并写入。
const owners = new Map<object, { all: Range[]; active: Range | null; outlined: Element | null }>();

const supportsHighlights = () => typeof CSS !== "undefined" && "highlights" in CSS && typeof Highlight === "function";

function writeHighlights(): void {
  if (!supportsHighlights()) return;
  const all = [...owners.values()].flatMap((owner) => owner.all);
  const active = [...owners.values()].flatMap((owner) => owner.active ?? []);
  const write = (name: string, ranges: Range[], priority: number) => {
    if (ranges.length === 0) { CSS.highlights.delete(name); return; }
    const highlight = new Highlight(...ranges);
    highlight.priority = priority;
    CSS.highlights.set(name, highlight);
  };
  write(ALL, all, 0);
  write(ACTIVE, active, 1);
}

export function setFindHighlights(owner: object, all: Range[], active: Range | null): void {
  owners.get(owner)?.outlined?.removeAttribute(FALLBACK_ATTR);
  let outlined: Element | null = null;
  if (active && !supportsHighlights()) {
    outlined = active.startContainer.parentElement;
    while (outlined && !isBlockTag(outlined.tagName) && outlined.parentElement) outlined = outlined.parentElement;
    outlined?.setAttribute(FALLBACK_ATTR, "");
  }
  owners.set(owner, { all, active, outlined });
  writeHighlights();
}

export function clearFindHighlights(owner: object): void {
  owners.get(owner)?.outlined?.removeAttribute(FALLBACK_ATTR);
  owners.delete(owner);
  writeHighlights();
}

/** 匹配在收起的代码里时没有自己的位置，用外面第一个看得见的块代替。 */
function rangeRect(range: Range): DOMRect {
  const rect = range.getBoundingClientRect();
  if (rect.width > 0 || rect.height > 0) return rect;
  for (let element = range.startContainer.parentElement; element; element = element.parentElement) {
    const box = element.getBoundingClientRect();
    if (box.width > 0 || box.height > 0) return box;
  }
  return rect;
}

/** 只滚消息区和它里面的滚动块（代码、思考），不碰外层布局。 */
export function scrollToRange(root: HTMLElement, range: Range): void {
  for (let element = range.startContainer.parentElement; element && element !== root; element = element.parentElement) {
    const overflowsX = element.scrollWidth > element.clientWidth;
    const overflowsY = element.scrollHeight > element.clientHeight;
    if (!overflowsX && !overflowsY) continue;
    const style = getComputedStyle(element);
    const box = element.getBoundingClientRect();
    const rect = rangeRect(range);
    if (overflowsY && /auto|scroll/.test(style.overflowY) && (rect.top < box.top || rect.bottom > box.bottom)) {
      element.scrollTop += rect.top - box.top - element.clientHeight / 3;
    }
    if (overflowsX && /auto|scroll/.test(style.overflowX) && (rect.left < box.left || rect.right > box.right)) {
      element.scrollLeft += rect.left - box.left - element.clientWidth / 3;
    }
  }
  const box = root.getBoundingClientRect();
  const rect = rangeRect(range);
  // 顶部留出查找条的高度。
  if (rect.top < box.top + 56 || rect.bottom > box.bottom - 24) {
    root.scrollTop += rect.top - box.top - root.clientHeight / 3;
  }
}

/** 当前视口最上面那个回合的序号；量不到时返回 Infinity（取最后一处匹配）。 */
export function topVisibleTurn(root: HTMLElement): number {
  const top = root.getBoundingClientRect().top;
  for (const element of root.querySelectorAll<HTMLElement>("[data-chat-turn-index]")) {
    if (element.getBoundingClientRect().bottom > top) return Number(element.dataset.chatTurnIndex);
  }
  return Number.POSITIVE_INFINITY;
}
